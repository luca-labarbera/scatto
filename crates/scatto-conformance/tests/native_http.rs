#![cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64")
))]

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rcgen::{CertificateParams, KeyPair, SanType};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use scatto_cranelift::{NativeExport, emit_program_object};
use scatto_hir::{ModuleSource, analyze};
use scatto_link::SystemLinker;
use scatto_mir::{lower, verify};
use scatto_types::check;

mod common;

#[derive(Clone, Copy)]
enum ServerMode {
    Respond(&'static [u8]),
    Stall(Duration),
}

struct TlsServer {
    url: String,
    ca_path: PathBuf,
    stop: Arc<AtomicBool>,
    last_request: Arc<Mutex<Vec<u8>>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl TlsServer {
    fn start(directory: &Path, mode: ServerMode) -> Self {
        let mut params = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
        params
            .subject_alt_names
            .push(SanType::IpAddress("127.0.0.1".parse().unwrap()));
        let signing_key = KeyPair::generate().unwrap();
        let cert = params.self_signed(&signing_key).unwrap();
        let ca_path = directory.join("test-ca.pem");
        fs::write(&ca_path, cert.pem()).expect("write test CA");
        let config = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(signing_key.serialize_der().into()),
            )
            .unwrap();
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let last_request = Arc::new(Mutex::new(Vec::new()));
        let thread_request = Arc::clone(&last_request);
        let handle = thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if let Err(error) = serve(
                            stream,
                            Arc::clone(&config),
                            mode,
                            Arc::clone(&thread_request),
                        ) {
                            eprintln!("native-http server: {error}");
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            url: format!("https://127.0.0.1:{port}/ok"),
            ca_path,
            stop,
            last_request,
            handle: Some(handle),
        }
    }

    fn request_text(&self) -> String {
        String::from_utf8_lossy(
            &self
                .last_request
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
        .into_owned()
    }
}

impl Drop for TlsServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn serve(
    stream: TcpStream,
    config: Arc<ServerConfig>,
    mode: ServerMode,
    last_request: Arc<Mutex<Vec<u8>>>,
) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let connection = ServerConnection::new(config).map_err(std::io::Error::other)?;
    let mut tls = StreamOwned::new(connection, stream);
    let mut request = [0_u8; 2048];
    let read = tls.read(&mut request)?;
    *last_request
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = request[..read].to_vec();
    let body = match mode {
        ServerMode::Respond(body) => body,
        ServerMode::Stall(delay) => {
            thread::sleep(delay);
            return Ok(());
        }
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    tls.write_all(head.as_bytes())?;
    tls.write_all(body)?;
    tls.flush()
}

fn work_dir(label: &str) -> PathBuf {
    let root = env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"));
    root.join(format!("native-http-{}-{label}", std::process::id()))
}

fn adapter_archive() -> Option<PathBuf> {
    if let Some(path) = env::var_os("SCATTO_NET_ADAPTER_ARCHIVE") {
        return Some(PathBuf::from(path));
    }
    let target = env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let candidate = target.join("debug/libscatto_net_adapter.a");
    candidate.is_file().then_some(candidate)
}

fn compile_and_run(
    source: &str,
    directory: &Path,
    adapter: &Path,
    ca: &Path,
    environment: &[(&str, &str)],
) -> std::process::Output {
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&program).expect("verified MIR");
    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let export = NativeExport::process_main(main.id);
    let object = emit_program_object(&program, Some(&export)).expect("native HTTP object");
    let object_path = directory.join("http.o");
    fs::write(&object_path, object).expect("write HTTP object");
    let runtime = common::build_runtime_archive(directory);
    let executable = directory.join("http-program");
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    SystemLinker::new(&linker)
        .link_objects_with_adapter(&[&object_path], &runtime, Some(adapter), &executable)
        .expect("link HTTP program");
    let mut command = Command::new(executable);
    command.env("SCATTO_NET_TEST_CA", ca);
    for (key, value) in environment {
        command.env(key, value);
    }
    run_with_deadline(command, Duration::from_secs(10))
}

fn compile_and_run_without_adapter(
    source: &str,
    directory: &Path,
    environment: &[(&str, &str)],
) -> std::process::Output {
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&program).expect("verified MIR");
    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let export = NativeExport::process_main(main.id);
    let object = emit_program_object(&program, Some(&export)).expect("native HTTP object");
    let object_path = directory.join("http.o");
    fs::write(&object_path, object).expect("write HTTP object");
    let runtime = common::build_runtime_archive(directory);
    let executable = directory.join("http-program");
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    SystemLinker::new(&linker)
        .link_objects(&[&object_path], &runtime, &executable)
        .expect("link HTTP program");
    let mut command = Command::new(executable);
    for (key, value) in environment {
        command.env(key, value);
    }
    run_with_deadline(command, Duration::from_secs(10))
}

fn run_with_deadline(mut command: Command, deadline: Duration) -> std::process::Output {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().expect("run HTTP program");
    let started = Instant::now();
    loop {
        if child.try_wait().expect("poll HTTP program").is_some() {
            return child
                .wait_with_output()
                .expect("collect HTTP program output");
        }
        if started.elapsed() >= deadline {
            let _ = child.kill();
            let output = child
                .wait_with_output()
                .expect("collect killed HTTP program output");
            panic!(
                "HTTP program exceeded {deadline:?}: stdout={:?} stderr={:?}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn adapter_or_skip() -> Option<PathBuf> {
    let adapter = adapter_archive();
    if adapter.is_none() {
        eprintln!(
            "skipping native HTTP test: build scatto-net-adapter with \
             --features test-support or set SCATTO_NET_ADAPTER_ARCHIVE"
        );
    }
    adapter
}

fn test_directory(label: &str) -> PathBuf {
    let directory = work_dir(label);
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create HTTP test directory");
    directory
}

#[test]
fn http_error_values_match_natively() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("error-match");
    let source = "\
import std.io

fn classify(error: HttpError) -> Int {
    return match error {
        HttpError.Timeout => 0,
        _ => 1,
    }
}

fn main() -> Unit effects [Console] {
    let error = HttpError.Timeout
    io.print_int(classify(error))
}
";
    let missing_ca = directory.join("unused-ca.pem");
    let output = compile_and_run(source, &directory, &adapter, &missing_ca, &[]);
    assert_success_with_status(&output, '0', None);
    fs::remove_dir_all(directory).expect("remove HTTP test directory");
}

fn assert_success_with_status(output: &std::process::Output, status: char, body: Option<&str>) {
    assert!(
        output.status.success(),
        "HTTP program failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    if let Some(body) = body {
        assert!(
            stdout.contains(body),
            "missing response body: stdout={stdout:?} stderr={:?}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert!(
        stdout.trim_end().ends_with(status),
        "unexpected status {status}: {stdout:?}"
    );
}

#[test]
fn local_tls_program_runs_through_get_and_body_text() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("body-text");
    let server = TlsServer::start(&directory, ServerMode::Respond(b"hello"));
    let source = format!(
        "\
import std.http
import std.io

async fn fetch(url: String) -> Result<Unit, HttpError> effects [Console, Network, Task] {{
    let response = (await http.get(url, http.defaults()))?
    let text = (await http.body_text(response, 1024))?
    io.print(text)
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let task = fetch(\"{}\")
    let outcome = await task
    let _status = match outcome {{
        Ok(_) => io.print_int(0),
        Err(_) => io.print_int(1),
    }}
    return
}}
",
        server.url
    );
    let output = compile_and_run(&source, &directory, &adapter, &server.ca_path, &[]);
    assert_success_with_status(&output, '0', Some("hello"));
    fs::remove_dir_all(directory).expect("remove HTTP test directory");
}

#[test]
fn local_tls_program_sends_custom_request_options_and_headers() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("request-options");
    let server = TlsServer::start(&directory, ServerMode::Respond(b"hello"));
    let source = format!(
        "\
import std.http
import std.io

async fn fetch(url: String) -> Result<Unit, HttpError> effects [Console, Network, Task] {{
    let header = http.header(\"X-Agent\", \"scatto\")
    let options = http.with_header(http.options(2000, 3, 1024), header)
    let response = (await http.get(url, options))?
    let text = (await http.body_text(response, 1024))?
    io.print(text)
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let task = fetch(\"{}\")
    let outcome = await task
    let _status = match outcome {{
        Ok(_) => io.print_int(0),
        Err(_) => io.print_int(1),
    }}
    return
}}
",
        server.url
    );
    let output = compile_and_run(&source, &directory, &adapter, &server.ca_path, &[]);
    assert_success_with_status(&output, '0', Some("hello"));
    let request = server.request_text();
    assert!(
        request.to_ascii_lowercase().contains("x-agent: scatto\r\n"),
        "{request:?}"
    );
    fs::remove_dir_all(directory).expect("remove HTTP test directory");
}

#[test]
fn native_session_options_builder_reports_canonical_and_error_paths() {
    let directory = test_directory("session-options");
    fs::create_dir_all(&directory).expect("create session options directory");
    let source = "\
import std.http
import std.io

fn classify(result: Result<Int, HttpError>) -> Int {
    return match result {
        Ok(code) => code,
        Err(HttpError.InvalidUrl) => 1,
        Err(HttpError.Protocol) => 2,
        Err(_) => 3,
    }
}

fn valid() -> Result<Int, HttpError> {
    let options = (http.session_options(10, 3, 15000, false))?
    let widened = (http.with_redirect_origin(options, \"HTTPS://Example.COM:443/\"))?
    let _ = widened
    return Ok(0)
}

fn invalid_origin() -> Result<Int, HttpError> {
    let options = (http.session_options(10, 3, 15000, false))?
    let _ = (http.with_redirect_origin(options, \"https://example.com/path\"))?
    return Ok(9)
}

fn invalid_pool() -> Result<Int, HttpError> {
    let _ = (http.session_options(65, 3, 15000, false))?
    return Ok(9)
}

fn main() -> Unit effects [Console] {
    let _ = io.print_int(classify(valid()))
    let _ = io.print_int(classify(invalid_origin()))
    let _ = io.print_int(classify(invalid_pool()))
    return
}
";
    let output = compile_and_run_without_adapter(source, &directory, &[("SCATTO_GC_STRESS", "1")]);
    assert!(
        output.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "0\n1\n2\n",
        "stderr={:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::remove_dir_all(directory).expect("remove session options directory");
}

#[test]
fn local_tls_program_runs_through_get_and_body_bytes() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("body-bytes");
    let server = TlsServer::start(&directory, ServerMode::Respond(b"hello"));
    let source = format!(
        "\
import std.http
import std.io
import std.text

async fn fetch(url: String) -> Result<Unit, HttpError> effects [Console, Network, Task] {{
    let response = (await http.get(url, http.defaults()))?
    let bytes = (await http.body_bytes(response, 1024))?
    let decoded = text.from_utf8(bytes)
    let _decoded_status = match decoded {{
        Ok(value) => io.print(value),
        Err(_) => io.print_int(2),
    }}
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let task = fetch(\"{}\")
    let outcome = await task
    let _status = match outcome {{
        Ok(_) => io.print_int(0),
        Err(_) => io.print_int(1),
    }}
    return
}}
",
        server.url
    );
    let output = compile_and_run(&source, &directory, &adapter, &server.ca_path, &[]);
    assert_success_with_status(&output, '0', Some("hello"));
    assert!(
        !String::from_utf8_lossy(&output.stdout).contains('2'),
        "body_bytes UTF-8 decoding failed: {:?}",
        String::from_utf8_lossy(&output.stdout)
    );
    fs::remove_dir_all(directory).expect("remove HTTP test directory");
}

#[test]
fn local_tls_task_timeout_cancels_a_stalled_request() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("task-timeout");
    let server = TlsServer::start(&directory, ServerMode::Stall(Duration::from_millis(1_000)));
    let source = format!(
        "\
import std.http
import std.io
import std.task

async fn fetch(url: String) -> Result<Unit, HttpError> effects [Console, Network, Task] {{
    let response = (await http.get(url, http.defaults()))?
    let text = (await http.body_text(response, 1024))?
    io.print(text)
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let request = fetch(\"{}\")
    let outcome = await task.timeout(request, 200)
    let _status = match outcome {{
        Ok(_) => io.print_int(1),
        Err(TaskError.Timeout) => io.print_int(0),
        Err(_) => io.print_int(2),
    }}
    return
}}
",
        server.url
    );
    let output = compile_and_run(&source, &directory, &adapter, &server.ca_path, &[]);
    assert_success_with_status(&output, '0', None);
    fs::remove_dir_all(directory).expect("remove HTTP test directory");
}

#[test]
fn local_tls_http_timeout_returns_a_network_error() {
    if env::var_os("SCATTO_NET_ADAPTER_TEST_SUPPORT").is_none() {
        eprintln!(
            "skipping native HTTP timeout test: set SCATTO_NET_ADAPTER_TEST_SUPPORT=1 \
             with the test-support adapter"
        );
        return;
    }
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("http-timeout");
    let server = TlsServer::start(&directory, ServerMode::Stall(Duration::from_millis(1_000)));
    let source = format!(
        "\
import std.http
import std.io

async fn fetch(url: String) -> Result<Unit, HttpError> effects [Console, Network, Task] {{
    let response = (await http.get(url, http.defaults()))?
    let text = (await http.body_text(response, 1024))?
    io.print(text)
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let task = fetch(\"{}\")
    let outcome = await task
    let _status = match outcome {{
        Ok(_) => io.print_int(1),
        Err(HttpError.Timeout) => io.print_int(0),
        Err(_) => io.print_int(2),
    }}
    return
}}
",
        server.url
    );
    let output = compile_and_run(
        &source,
        &directory,
        &adapter,
        &server.ca_path,
        &[("SCATTO_NET_TEST_TIMEOUT_MS", "150")],
    );
    assert_success_with_status(&output, '0', None);
    fs::remove_dir_all(directory).expect("remove HTTP test directory");
}
