#![cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64")
))]

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use scatto_cranelift::{NativeExport, emit_program_object};
use scatto_diagnostics::Severity;
use scatto_hir::{ModuleSource, analyze};
use scatto_link::SystemLinker;
use scatto_mir::{lower, verify};
use scatto_types::check;

mod common;

struct Program {
    child: Option<Child>,
}

impl Program {
    fn wait(mut self) -> Output {
        self.child
            .take()
            .expect("program child")
            .wait_with_output()
            .expect("collect server program output")
    }

    fn wait_timeout(mut self, limit: Duration) -> Output {
        let mut child = self.child.take().expect("program child");
        let started = Instant::now();
        loop {
            if child.try_wait().expect("poll server program").is_some() {
                return child
                    .wait_with_output()
                    .expect("collect server program output");
            }
            if started.elapsed() >= limit {
                let _ = child.kill();
                let output = child
                    .wait_with_output()
                    .expect("collect killed server program");
                panic!(
                    "server program did not exit within {limit:?}: stdout={:?} stderr={:?}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn work_dir(label: &str) -> PathBuf {
    let root = env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"));
    root.join(format!("native-http-server-{}-{label}", std::process::id()))
}

fn target_root() -> PathBuf {
    env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"))
}

fn server_adapter_archive() -> PathBuf {
    if let Some(path) = env::var_os("SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE") {
        return PathBuf::from(path);
    }
    let root = target_root();
    for profile in ["debug", "release"] {
        let candidate = root
            .join(profile)
            .join(scatto_abi::http_server::HTTP_SERVER_ADAPTER_ARCHIVE_BASENAME);
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!(
        "missing HTTP server adapter archive; build scatto-http-server-adapter or set \
         SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE"
    );
}

fn free_loopback_port() -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind free port");
    listener.local_addr().expect("free port address").port()
}

fn compile_program(source: &str, directory: &Path) -> PathBuf {
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(
        checked
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity != Severity::Error),
        "{:?}",
        checked.diagnostics
    );
    let program = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&program).expect("verified MIR");
    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let object = emit_program_object(&program, Some(&NativeExport::process_main(main.id)))
        .expect("native server object");
    let object_path = directory.join("server.o");
    fs::write(&object_path, object).expect("write server object");
    let runtime = common::build_runtime_archive(directory);
    let adapter = server_adapter_archive();
    let executable = directory.join("server-program");
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    SystemLinker::new(&linker)
        .link_objects_with_adapters(&[&object_path], &runtime, None, Some(&adapter), &executable)
        .expect("link server program");
    executable
}

fn start_program(executable: &Path, policy: Option<&str>) -> Program {
    let mut command = Command::new(executable);
    command
        .env_remove("SCATTO_NETWORK_LISTEN_COUNT")
        .env_remove("SCATTO_NETWORK_LISTEN_ENDPOINT_0");
    if let Some(endpoint) = policy {
        command
            .env("SCATTO_NETWORK_LISTEN_COUNT", "1")
            .env("SCATTO_NETWORK_LISTEN_ENDPOINT_0", endpoint);
    }
    command.env("SCATTO_GC_STRESS", "1");
    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start server program");
    Program { child: Some(child) }
}

fn compile_and_start(source: &str, directory: &Path, port: u16) -> Program {
    let executable = compile_program(source, directory);
    let endpoint = format!("127.0.0.1:{port}");
    start_program(&executable, Some(&endpoint))
}

fn request(port: u16, request: &[u8]) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, port).into(),
            Duration::from_millis(100),
        ) {
            Ok(mut stream) => {
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .expect("read timeout");
                stream.write_all(request).expect("write request");
                let mut response = Vec::new();
                stream.read_to_end(&mut response).expect("read response");
                return response;
            }
            Err(error) if Instant::now() < deadline => {
                let _ = error;
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("server did not accept a request: {error}"),
        }
    }
}

fn connect_server(port: u16) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, port).into(),
            Duration::from_millis(100),
        ) {
            Ok(stream) => return stream,
            Err(error) if Instant::now() < deadline => {
                let _ = error;
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("server did not accept a connection: {error}"),
        }
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("utf-8 response")
}

fn server_source(port: u16) -> String {
    format!(
        "\
import std.http_server
import std.array as array
import std.io

async fn dispatch(route_id: Int, request: ServerRequest)
    -> Result<ServerAction, ServerError> effects [Task] {{
    if route_id == 1 {{
        let request_headers = http_server.headers(request)
        let multi = http_server.header_values(request, \"X-Multi\")
        if array.len(request_headers) < 2 || array.len(multi) != 2 {{
            return Err(ServerError.InvalidResponse)
        }}
    }}
    let headers = array.empty<ServerHeader>()
    let header = (http_server.header(\"X-Test\", \"yes\"))?
    let with_header = array.push(headers, header)
    let response = (http_server.response(200, with_header, http_server.body(request)))?
    if route_id == 3 {{
        return Ok(ServerAction.Stop(response))
    }}
    return Ok(ServerAction.Reply(response))
}}

async fn serve() -> Result<Unit, ServerError> effects [Network, Task] {{
    let options = (http_server.defaults({port}))?
    let routes = array.empty<ServerRoute>()
    let health = (http_server.route(ServerMethod.Get, \"/health\", 1))?
    let with_health = array.push(routes, health)
    let echo = (http_server.route(ServerMethod.Post, \"/echo\", 2))?
    let with_echo = array.push(with_health, echo)
    let stop = (http_server.route(ServerMethod.Get, \"/stop\", 3))?
    let with_stop = array.push(with_echo, stop)
    let server = (await http_server.start(options, with_stop))?
    let _ = (await http_server.run(server, dispatch))?
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let outcome = await serve()
    let _status = match outcome {{
        Ok(_) => io.print_int(0),
        Err(_) => io.print_int(1),
    }}
    return
}}
"
    )
}

fn bounded_server_source(port: u16) -> String {
    format!(
        "\
import std.http_server
import std.array as array
import std.io

async fn dispatch(route_id: Int, request: ServerRequest)
    -> Result<ServerAction, ServerError> effects [Task] {{
    let headers = array.empty<ServerHeader>()
    let response = (http_server.response(200, headers, http_server.body(request)))?
    if route_id == 2 {{
        return Ok(ServerAction.Stop(response))
    }}
    return Ok(ServerAction.Reply(response))
}}

async fn serve() -> Result<Unit, ServerError> effects [Network, Task] {{
    let options = (http_server.options({port}, 16, 1024, 8, 262144, 100, 5000, 10000, 2000))?
    let routes = array.empty<ServerRoute>()
    let health = (http_server.route(ServerMethod.Get, \"/health\", 1))?
    let with_health = array.push(routes, health)
    let stop = (http_server.route(ServerMethod.Get, \"/stop\", 2))?
    let with_stop = array.push(with_health, stop)
    let server = (await http_server.start(options, with_stop))?
    let _ = (await http_server.run(server, dispatch))?
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let outcome = await serve()
    let _status = match outcome {{
        Ok(_) => io.print_int(0),
        Err(_) => io.print_int(1),
    }}
    return
}}
"
    )
}

fn handler_timeout_server_source(port: u16) -> String {
    format!(
        "\
import std.http_server
import std.array as array
import std.io

async fn dispatch(_route_id: Int, _request: ServerRequest)
    -> Result<ServerAction, ServerError> effects [Task] {{
    let mut counter = 0
    while counter < 1_000_000_000 {{
        counter = counter + 1
    }}
    return Err(ServerError.Timeout)
}}

async fn serve() -> Result<Unit, ServerError> effects [Network, Task] {{
    let options = (http_server.options({port}, 16, 8192, 262144, 262144, 5000, 5000, 100, 2000))?
    let routes = array.empty<ServerRoute>()
    let health = (http_server.route(ServerMethod.Get, \"/health\", 1))?
    let with_health = array.push(routes, health)
    let server = (await http_server.start(options, with_health))?
    let _ = (await http_server.run(server, dispatch))?
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let outcome = await serve()
    let _status = match outcome {{
        Ok(_) => io.print_int(0),
        Err(_) => io.print_int(1),
    }}
    return
}}
"
    )
}

#[test]
fn scatto_source_server_serves_static_routes_and_stops() {
    let port = free_loopback_port();
    let directory = work_dir("end-to-end");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create server test directory");
    let source = server_source(port);
    let program = compile_and_start(&source, &directory, port);

    let health = text(&request(
        port,
        b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Multi: one\r\nX-Multi: two\r\nConnection: close\r\n\r\n",
    ));
    assert!(health.starts_with("HTTP/1.1 200 OK\r\n"), "{health}");
    assert!(health.contains("X-Test: yes\r\n"), "{health}");

    let echo = text(&request(
        port,
        b"POST /echo HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 9\r\n\r\necho-body",
    ));
    assert!(echo.starts_with("HTTP/1.1 200 OK\r\n"), "{echo}");
    assert!(echo.ends_with("echo-body"), "{echo}");

    let missing = text(&request(
        port,
        b"GET /missing HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    ));
    assert!(
        missing.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "{missing}"
    );
    assert!(missing.ends_with("not found"), "{missing}");

    let wrong_method = text(&request(
        port,
        b"POST /health HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n",
    ));
    assert!(
        wrong_method.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"),
        "{wrong_method}"
    );
    assert!(
        wrong_method.ends_with("method not allowed"),
        "{wrong_method}"
    );

    let unsupported = text(&request(
        port,
        b"TRACE /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    ));
    assert!(
        unsupported.starts_with("HTTP/1.1 501 Not Implemented\r\n"),
        "{unsupported}"
    );
    assert!(unsupported.ends_with("not implemented"), "{unsupported}");

    let stop = text(&request(
        port,
        b"GET /stop HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    ));
    assert!(stop.starts_with("HTTP/1.1 200 OK\r\n"), "{stop}");
    let output = program.wait();
    assert!(
        output.status.success(),
        "server program failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "unexpected server stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::remove_dir_all(directory).expect("remove server test directory");
}

#[test]
fn direct_server_binary_requires_the_exact_network_listen_policy() {
    let port = free_loopback_port();
    let wrong_port = if port == u16::MAX { port - 1 } else { port + 1 };
    let directory = work_dir("listen-policy");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create listen policy test directory");
    let executable = compile_program(&server_source(port), &directory);

    let missing = start_program(&executable, None).wait_timeout(Duration::from_secs(3));
    assert!(
        missing.status.success(),
        "server program failed: {}",
        String::from_utf8_lossy(&missing.stderr)
    );
    assert_eq!(text(&missing.stdout).trim(), "1");

    let wrong = format!("127.0.0.1:{wrong_port}");
    let mismatch = start_program(&executable, Some(&wrong)).wait_timeout(Duration::from_secs(3));
    assert!(
        mismatch.status.success(),
        "server program failed: {}",
        String::from_utf8_lossy(&mismatch.stderr)
    );
    assert_eq!(text(&mismatch.stdout).trim(), "1");

    fs::remove_dir_all(directory).expect("remove listen policy test directory");
}

#[test]
fn bounded_input_errors_are_answered_without_stopping_the_server() {
    let port = free_loopback_port();
    let directory = work_dir("bounded-input");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create bounded input test directory");
    let program = compile_and_start(&bounded_server_source(port), &directory, port);

    let malformed = text(&request(port, b"BROKEN\r\n\r\n"));
    assert!(
        malformed.starts_with("HTTP/1.1 400 Bad Request\r\n"),
        "{malformed}"
    );

    let mut slow = connect_server(port);
    slow.write_all(b"GET /hea").expect("write slow headers");
    thread::sleep(Duration::from_millis(250));
    let mut slow_response = Vec::new();
    slow.read_to_end(&mut slow_response)
        .expect("read slow response");
    let slow_response = text(&slow_response);
    assert!(
        slow_response.starts_with("HTTP/1.1 408 Request Timeout\r\n"),
        "{slow_response}"
    );

    let oversized_body = text(&request(
        port,
        b"POST /health HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 9\r\n\r\n123456789",
    ));
    assert!(
        oversized_body.starts_with("HTTP/1.1 413 Payload Too Large\r\n"),
        "{oversized_body}"
    );

    let oversized_header = text(&request(
        port,
        format!(
            "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Fill: {}\r\n\r\n",
            "a".repeat(1024)
        )
        .as_bytes(),
    ));
    assert!(
        oversized_header.starts_with("HTTP/1.1 431 Request Header Fields Too Large\r\n"),
        "{oversized_header}"
    );

    let mut disconnected = connect_server(port);
    disconnected
        .write_all(b"GET /hea")
        .expect("write disconnected request");
    drop(disconnected);

    let health = text(&request(
        port,
        b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    ));
    assert!(health.starts_with("HTTP/1.1 200 OK\r\n"), "{health}");

    let stop = text(&request(
        port,
        b"GET /stop HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    ));
    assert!(stop.starts_with("HTTP/1.1 200 OK\r\n"), "{stop}");
    let output = program.wait();
    assert!(
        output.status.success(),
        "bounded server program failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "unexpected bounded server stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::remove_dir_all(directory).expect("remove bounded input test directory");
}

#[test]
fn handler_deadline_terminates_the_server_with_timeout() {
    let port = free_loopback_port();
    let directory = work_dir("handler-timeout");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create handler timeout test directory");
    let program = compile_and_start(&handler_timeout_server_source(port), &directory, port);

    let mut stream = connect_server(port);
    stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
        .expect("write handler timeout request");
    drop(stream);

    let output = program.wait_timeout(Duration::from_secs(5));
    assert!(
        output.status.success(),
        "handler timeout program failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(text(&output.stdout).trim(), "1");
    assert!(
        output.stderr.is_empty(),
        "unexpected handler timeout stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::remove_dir_all(directory).expect("remove handler timeout test directory");
}
