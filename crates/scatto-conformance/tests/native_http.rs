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
use scatto_cranelift::{
    CodegenProfile, NativeExport, emit_program_object, emit_program_object_with_profile,
};
use scatto_hir::{ModuleSource, analyze};
use scatto_link::SystemLinker;
use scatto_mir::{lower, verify};
use scatto_types::check;

mod common;

#[derive(Clone, Copy)]
enum ServerMode {
    Respond(&'static [u8]),
    Agencies,
    RespondWithHeaders(&'static [u8], &'static [(&'static str, &'static str)]),
    BodyStall(&'static [u8], usize, Duration),
    Stall(Duration),
    TypedJsonPost,
}

struct TlsServer {
    url: String,
    ca_path: PathBuf,
    stop: Arc<AtomicBool>,
    last_request: Arc<Mutex<Vec<u8>>>,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    peer_closed: Arc<AtomicBool>,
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
        let requests = Arc::new(Mutex::new(Vec::new()));
        let thread_requests = Arc::clone(&requests);
        let peer_closed = Arc::new(AtomicBool::new(false));
        let thread_peer_closed = Arc::clone(&peer_closed);
        let handle = thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if let Err(error) = serve(
                            stream,
                            Arc::clone(&config),
                            mode,
                            Arc::clone(&thread_request),
                            Arc::clone(&thread_requests),
                            Arc::clone(&thread_peer_closed),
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
            requests,
            peer_closed,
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

    fn requests(&self) -> Vec<Vec<u8>> {
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for TlsServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn serve(
    stream: TcpStream,
    config: Arc<ServerConfig>,
    mode: ServerMode,
    last_request: Arc<Mutex<Vec<u8>>>,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    peer_closed: Arc<AtomicBool>,
) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let connection = ServerConnection::new(config).map_err(std::io::Error::other)?;
    let mut tls = StreamOwned::new(connection, stream);
    let request = read_request(&mut tls)?;
    *last_request
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = request.clone();
    let request_number = if matches!(mode, ServerMode::TypedJsonPost) {
        let mut transcript = requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if transcript.len() < 3 {
            transcript.push(request.clone());
        }
        transcript.len()
    } else {
        0
    };
    if let ServerMode::Agencies = mode {
        return serve_agencies(&mut tls, &request);
    }
    if matches!(mode, ServerMode::TypedJsonPost) {
        return serve_typed_json_post(&mut tls, &request, request_number);
    }
    if let ServerMode::BodyStall(prefix, content_length, delay) = mode {
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {content_length}\r\nX-Stream: stalled\r\nConnection: close\r\n\r\n"
        );
        tls.write_all(head.as_bytes())?;
        tls.write_all(prefix)?;
        tls.flush()?;
        tls.get_ref()
            .set_read_timeout(Some(Duration::from_millis(10)))?;
        let started = Instant::now();
        let mut probe = [0_u8; 1];
        while started.elapsed() < delay {
            match tls.read(&mut probe) {
                Ok(0) => {
                    peer_closed.store(true, Ordering::Release);
                    return Ok(());
                }
                Ok(_) => return Err(std::io::Error::other("unexpected client data after GET")),
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::ConnectionAborted
                            | std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::BrokenPipe
                            | std::io::ErrorKind::UnexpectedEof
                    ) =>
                {
                    peer_closed.store(true, Ordering::Release);
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
        }
        return Ok(());
    }
    let (body, headers) = match mode {
        ServerMode::Respond(body) => (body, &[][..]),
        ServerMode::RespondWithHeaders(body, headers) => (body, headers),
        ServerMode::BodyStall(_, _, _) | ServerMode::Agencies | ServerMode::TypedJsonPost => {
            unreachable!("handled above")
        }
        ServerMode::Stall(delay) => {
            thread::sleep(delay);
            return Ok(());
        }
    };
    let mut head = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    if !headers.is_empty() {
        head = format!(
            "HTTP/1.1 200 OK\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n",
            headers
                .iter()
                .map(|(name, value)| format!("{name}: {value}\r\n"))
                .collect::<String>(),
            body.len()
        );
    }
    tls.write_all(head.as_bytes())?;
    tls.write_all(body)?;
    tls.flush()
}

const TYPED_JSON_POST_REQUEST: &str = r#"{"order_id":18446744073709551615,"item":{"name":"caffè \"speciale\"\n","quantity":2},"note":null}"#;
const TYPED_JSON_POST_RESPONSE: &str = r#"{"order_id":18446744073709551615,"summary":{"name":"caffè \"speciale\"\n","quantity":3},"confirmed":true}"#;
const TYPED_JSON_POST_WRONG_TYPE_RESPONSE: &str = r#"{"order_id":18446744073709551615,"summary":{"name":"caffè \"speciale\"\n","quantity":"3"},"confirmed":true}"#;

fn serve_typed_json_post(
    tls: &mut StreamOwned<ServerConnection, TcpStream>,
    request: &[u8],
    request_number: usize,
) -> std::io::Result<()> {
    let (path, body) = match request_number {
        1 => ("/json/round-trip", TYPED_JSON_POST_RESPONSE.as_bytes()),
        2 => (
            "/json/wrong-type",
            TYPED_JSON_POST_WRONG_TYPE_RESPONSE.as_bytes(),
        ),
        _ => return write_json_response(tls, "500 Internal Server Error", b"unexpected request"),
    };

    if !typed_json_post_matches(request, path) {
        return write_json_response(tls, "400 Bad Request", b"unexpected request shape");
    }
    write_json_response(tls, "200 OK", body)
}

fn typed_json_post_matches(request: &[u8], path: &str) -> bool {
    let Some(head_end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") else {
        return false;
    };
    let Ok(head) = std::str::from_utf8(&request[..head_end]) else {
        return false;
    };
    let body = &request[head_end + 4..];
    let mut lines = head.split("\r\n");
    let expected_request_line = format!("POST {path} HTTP/1.1");
    if lines.next() != Some(expected_request_line.as_str()) {
        return false;
    }

    let mut content_type = None;
    let mut content_length = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return false;
        };
        if name.eq_ignore_ascii_case("Content-Type") {
            if content_type.replace(value.trim()).is_some() {
                return false;
            }
        } else if name.eq_ignore_ascii_case("Content-Length") {
            if content_length.replace(value.trim()).is_some() {
                return false;
            }
        } else if name.eq_ignore_ascii_case("Transfer-Encoding") {
            return false;
        }
    }
    content_type == Some("application/json")
        && content_length.and_then(|length| length.parse::<usize>().ok()) == Some(body.len())
        && body == TYPED_JSON_POST_REQUEST.as_bytes()
}

fn write_json_response(
    tls: &mut StreamOwned<ServerConnection, TcpStream>,
    status: &str,
    body: &[u8],
) -> std::io::Result<()> {
    write!(
        tls,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    tls.write_all(body)?;
    tls.flush()
}

fn read_request(tls: &mut StreamOwned<ServerConnection, TcpStream>) -> std::io::Result<Vec<u8>> {
    let mut request = Vec::new();
    let mut chunk = [0_u8; 2048];
    let head_end = loop {
        if let Some(offset) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
            break offset + 4;
        }
        let count = tls.read(&mut chunk)?;
        if count == 0 || request.len() >= 16 * 1024 {
            return Err(std::io::Error::other("incomplete test request head"));
        }
        request.extend_from_slice(&chunk[..count]);
    };
    let head = String::from_utf8_lossy(&request[..head_end]);
    let length = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find_map(|(name, value)| {
            if name.eq_ignore_ascii_case("Content-Length") {
                value.trim().parse::<usize>().ok()
            } else {
                None
            }
        })
        .unwrap_or(0);
    if length > 16 * 1024 || request.len() > head_end + length {
        return Err(std::io::Error::other("unexpected test request size"));
    }
    let have = request.len();
    request.resize(head_end + length, 0);
    tls.read_exact(&mut request[have..])?;
    Ok(request)
}

fn serve_agencies(
    tls: &mut StreamOwned<ServerConnection, TcpStream>,
    request: &[u8],
) -> std::io::Result<()> {
    let request = std::str::from_utf8(request).map_err(std::io::Error::other)?;
    let (head, request_body) = request.split_once("\r\n\r\n").expect("read one request");
    let headers = head.to_ascii_lowercase();
    let (status, extra, body) = if head.starts_with("GET /ok ") {
        ("302 Found", "Location: /sso/start\r\n", "")
    } else if head.starts_with("GET /sso/start ") {
        (
            "200 OK",
            "",
            r#"<form action="verify" method="post"><input name="csrf" value="a&amp;b"></form>"#,
        )
    } else if head.starts_with("POST /sso/verify ")
        && request_body == "csrf=a%26b&user=fixture%2Btest&password=synthetic+only"
        && headers.contains("content-type: application/x-www-form-urlencoded")
    {
        (
            "303 See Other",
            "Location: /app/index\r\nSet-Cookie: session=fixture; Path=/app; Secure; HttpOnly\r\n",
            "",
        )
    } else if head.starts_with("GET /app/index ") && headers.contains("cookie: session=fixture") {
        (
            "200 OK",
            "",
            r#"<input name="user" value="fixture-token"><script>WinContainers[4] = wcon;</script>"#,
        )
    } else if head.starts_with("POST /app/cmd.ashx?view=main&filter=citt%C3%A0+%2B ")
        && headers.contains("cookie: session=fixture")
        && request_body == "gettitoli=1&user=fixture-token&query=Roma+%2B+Lazio&query="
    {
        (
            "200 OK",
            "X-Agenzie: fixture\r\n",
            r#"<div data-idnotizia="42">Titolo di prova</div>"#,
        )
    } else {
        ("401 Unauthorized", "", "")
    };
    write!(
        tls,
        "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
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
    compile_and_run_with_profile(
        source,
        directory,
        adapter,
        ca,
        environment,
        CodegenProfile::Debug,
    )
}

fn compile_and_run_with_profile(
    source: &str,
    directory: &Path,
    adapter: &Path,
    ca: &Path,
    environment: &[(&str, &str)],
    profile: CodegenProfile,
) -> std::process::Output {
    let executable = compile_http_program(source, directory, adapter, profile);
    let mut command = Command::new(executable);
    command.env("SCATTO_NET_TEST_CA", ca);
    for (key, value) in environment {
        command.env(key, value);
    }
    run_with_deadline(command, Duration::from_secs(10))
}

fn compile_http_program(
    source: &str,
    directory: &Path,
    adapter: &Path,
    profile: CodegenProfile,
) -> PathBuf {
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
    let object = emit_program_object_with_profile(&program, Some(&export), profile)
        .expect("native HTTP object");
    let object_path = directory.join("http.o");
    fs::write(&object_path, object).expect("write HTTP object");
    let runtime = common::build_runtime_archive(directory);
    let executable = directory.join("http-program");
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    SystemLinker::new(&linker)
        .link_objects_with_adapter(&[&object_path], &runtime, Some(adapter), &executable)
        .expect("link HTTP program");
    executable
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
fn native_http_session_creates_and_closes_a_real_adapter_client() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("session-lifecycle");
    fs::create_dir_all(&directory).expect("create HTTP session directory");
    let server = TlsServer::start(&directory, ServerMode::Respond(b"unused"));
    let source = "\
import std.http
import std.io

fn create_session() -> Result<Int, HttpError> effects [Network] {
    let options = (http.session_options(10, 3, 15000, true))?
    let redirected_options = (http.with_redirect_origin(options, \"https://example.com\"))?
    using _session = (http.session(redirected_options))?
    return Ok(0)
}

fn main() -> Unit effects [Console, Network] {
    let _status = match create_session() {
        Ok(code) => io.print_int(code),
        Err(_) => io.print_int(1),
    }
    return
}
";
    let output = compile_and_run(
        source,
        &directory,
        &adapter,
        &server.ca_path,
        &[("SCATTO_GC_STRESS", "1")],
    );
    assert_success_with_status(&output, '0', None);
    assert!(server.request_text().is_empty(), "session creation did I/O");
    fs::remove_dir_all(directory).expect("remove HTTP session directory");
}

#[test]
fn native_http_session_get_serves_a_real_local_tls_request() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("session-get");
    fs::create_dir_all(&directory).expect("create HTTP session directory");
    let server = TlsServer::start(&directory, ServerMode::Respond(b"session-body"));
    let source = format!(
        r#"import std.http
import std.io

async fn fetch(url: String) -> Result<Unit, HttpError> effects [Console, Network, Task] {{
    let session_options = (http.session_options(10, 3, 15000, false))?
    using session = (http.session(session_options))?
    let response = (await http.session_get(session, url, http.defaults()))?
    let body = (await http.body_text(response, 1024))?
    io.print(body)
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let outcome = await fetch("{}")
    let _status = match outcome {{
        Ok(_) => io.print_int(0),
        Err(HttpError.InvalidUrl) => io.print_int(1),
        Err(HttpError.Denied) => io.print_int(2),
        Err(HttpError.DNS) => io.print_int(3),
        Err(HttpError.Connect) => io.print_int(4),
        Err(HttpError.TLS) => io.print_int(5),
        Err(HttpError.Timeout) => io.print_int(6),
        Err(HttpError.Protocol) => io.print_int(7),
        Err(HttpError.BodyLimit) => io.print_int(8),
        Err(HttpError.InvalidUtf8) => io.print_int(9),
        Err(HttpError.Cancelled) => io.print_int(10),
    }}
    return
}}
"#,
        server.url
    );
    let output = compile_and_run(&source, &directory, &adapter, &server.ca_path, &[]);
    assert_success_with_status(&output, '0', Some("session-body"));
    let request = server.request_text();
    assert!(request.contains("GET /ok HTTP/1.1"), "{request:?}");
    fs::remove_dir_all(directory).expect("remove HTTP session directory");
}

#[test]
fn native_typed_json_post_round_trips_under_gc_stress() {
    let adapter = if env::var_os("SCATTO_NET_ADAPTER_TEST_SUPPORT").is_some() {
        adapter_archive().expect("test-support requires a native HTTP adapter archive")
    } else if let Some(adapter) = adapter_or_skip() {
        adapter
    } else {
        return;
    };
    assert!(adapter.is_file(), "missing archive {}", adapter.display());
    let source = include_str!("../../../examples/extensions/http-post-json/src/main.sctt");

    for (label, profile) in [
        ("typed-json-post-debug", CodegenProfile::Debug),
        ("typed-json-post-release", CodegenProfile::Release),
    ] {
        let directory = test_directory(label);
        let mut server = TlsServer::start(&directory, ServerMode::TypedJsonPost);
        let origin = server
            .url
            .strip_suffix("/ok")
            .expect("test server URL ends with /ok");
        let executable = compile_http_program(source, &directory, &adapter, profile);
        for (path, expected) in [
            ("/json/round-trip", "caffè \"speciale\"\n\n3\n"),
            ("/json/wrong-type", "/summary/quantity\n"),
        ] {
            let mut command = Command::new(&executable);
            command
                .env("SCATTO_NET_TEST_CA", &server.ca_path)
                .env_remove("SCATTO_NET_TEST_TIMEOUT_MS")
                .env("SCATTO_ENV_ARGS_ALLOWED", "1")
                .env("SCATTO_GC_STRESS", "1")
                .arg(format!("{origin}{path}"));
            let output = run_with_deadline(command, Duration::from_secs(10));
            assert!(output.status.success(), "{label} {path}: {output:?}");
            assert_eq!(output.stdout, expected.as_bytes(), "{label} {path}");
            assert!(output.stderr.is_empty(), "{label} {path}: {output:?}");
        }

        server.stop();
        let requests = server.requests();
        assert_eq!(requests.len(), 2, "{label}: {requests:?}");
        assert!(
            typed_json_post_matches(&requests[0], "/json/round-trip"),
            "{label}: first request was {:?}",
            String::from_utf8_lossy(&requests[0])
        );
        assert!(
            typed_json_post_matches(&requests[1], "/json/wrong-type"),
            "{label}: second request was {:?}",
            String::from_utf8_lossy(&requests[1])
        );

        fs::remove_dir_all(directory).expect("remove typed JSON POST directory");
    }
}

#[test]
fn native_http_response_stream_pulls_chunks_and_repeats_eof() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("response-stream");
    fs::create_dir_all(&directory).expect("create response stream directory");
    let server = TlsServer::start(
        &directory,
        ServerMode::RespondWithHeaders(b"ab", &[("X-Stream", "ready")]),
    );
    let source = format!(
        r#"import std.array
import std.http
import std.io
import std.text

fn print_bytes(bytes: Bytes) -> Unit effects [Console] {{
    let decoded = text.from_utf8(bytes)
    let _ = match decoded {{
        Ok(value) => io.print(value),
        Err(_) => io.print("invalid"),
    }}
}}

fn print_chunk(item: Option<Bytes>) -> Unit effects [Console] {{
    let _ = match item {{
        Some(bytes) => print_bytes(bytes),
        None => io.print("unexpected-eof"),
    }}
}}

async fn fetch(url: String) -> Result<Unit, HttpError> effects [Console, Network, Task] {{
    let options = (http.session_options(10, 3, 15000, false))?
    using session = (http.session(options))?
    using stream = (await http.session_stream(session, url, http.defaults()))?
    io.print_int(http.stream_status(stream))
    let _header = match array.get(http.stream_header_values(stream, "x-stream"), 0) {{
        Some(value) => io.print(value),
        None => io.print("missing"),
    }}

    let first = (await http.stream_next(stream, 1))?
    print_chunk(first)
    let second = (await http.stream_next(stream, 1))?
    print_chunk(second)
    let first_eof = (await http.stream_next(stream, 1))?
    let _first_eof = match first_eof {{
        Some(_) => io.print("not-eof"),
        None => io.print("eof"),
    }}
    let second_eof = (await http.stream_next(stream, 1))?
    let _second_eof = match second_eof {{
        Some(_) => io.print("not-eof"),
        None => io.print("eof"),
    }}
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let outcome = await fetch("{}")
    let _status = match outcome {{
        Ok(_) => io.print_int(0),
        Err(_) => io.print_int(1),
    }}
    return
}}
"#,
        server.url
    );
    let output = compile_and_run(
        &source,
        &directory,
        &adapter,
        &server.ca_path,
        &[("SCATTO_GC_STRESS", "1")],
    );
    assert_success_with_status(&output, '0', None);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "200\nready\na\nb\neof\neof\n0\n"
    );
    assert!(server.request_text().contains("GET /ok HTTP/1.1"));
    fs::remove_dir_all(directory).expect("remove response stream directory");
}

#[test]
fn native_http_stream_timeout_cancels_the_blocked_read_and_closes_scope() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("response-stream-timeout");
    fs::create_dir_all(&directory).expect("create response stream directory");
    let server = TlsServer::start(
        &directory,
        ServerMode::BodyStall(b"a", 2, Duration::from_millis(1_000)),
    );
    let source = format!(
        r#"import std.http
import std.io
import std.task

async fn fetch(url: String) -> Result<Unit, HttpError> effects [Console, Network, Task] {{
    let options = (http.session_options(10, 3, 15000, false))?
    using session = (http.session(options))?
    using stream = (await http.session_stream(session, url, http.defaults()))?
    let outcome = await task.timeout(http.stream_next(stream, 1024), 50)
    let _status = match outcome {{
        Err(TaskError.Timeout) => io.print("timeout"),
        Ok(Ok(Some(_))) => io.print("unexpected-chunk"),
        Ok(Ok(None)) => io.print("unexpected-eof"),
        Ok(Err(_)) => io.print("stream-error"),
        Err(_) => io.print("other-error"),
    }}
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let result = await fetch("{}")
    let _status = match result {{
        Ok(_) => io.print_int(0),
        Err(_) => io.print_int(1),
    }}
    return
}}
"#,
        server.url
    );
    let output = compile_and_run(
        &source,
        &directory,
        &adapter,
        &server.ca_path,
        &[("SCATTO_GC_STRESS", "1")],
    );
    assert_success_with_status(&output, '0', None);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "timeout\n0\n");
    assert!(
        server.peer_closed.load(Ordering::Acquire),
        "task.timeout must close the stalled stream before the server deadline"
    );
    assert!(server.request_text().contains("GET /ok HTTP/1.1"));
    fs::remove_dir_all(directory).expect("remove response stream directory");
}

#[test]
fn native_http_stream_loop_checkpoint_cancellation_closes_the_task_owned_stream() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("response-stream-checkpoint-cancel");
    fs::create_dir_all(&directory).expect("create response stream directory");
    let server = TlsServer::start(&directory, ServerMode::Respond(b"body"));
    let source = format!(
        r#"import std.http
import std.io
import std.task

async fn spin(url: String) -> Result<Unit, HttpError> effects [Network, Task] {{
    let options = (http.session_options(10, 3, 15000, false))?
    using session = (http.session(options))?
    let stream = (await http.session_stream(session, url, http.defaults()))?
    while true {{
        let chunk = await http.stream_next(stream, 1024)
        let _handled = match chunk {{
            Ok(Some(_)) => (),
            Ok(None) => (),
            Err(_) => (),
        }}
    }}
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    // Let the local TLS stream start even under x86_64 emulation, then cancel
    // the still-running loop at its next cooperative checkpoint.
    let outcome = await task.timeout(spin("{}"), 1000)
    let _status = match outcome {{
        Err(TaskError.Timeout) => io.print_int(0),
        _ => io.print_int(1),
    }}
    return
}}
"#,
        server.url
    );
    let output = compile_and_run(
        &source,
        &directory,
        &adapter,
        &server.ca_path,
        &[("SCATTO_GC_STRESS", "1")],
    );
    assert_success_with_status(&output, '0', None);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "0\n");
    assert!(server.request_text().contains("GET /ok HTTP/1.1"));
    fs::remove_dir_all(directory).expect("remove response stream directory");
}

#[test]
fn native_http_stream_enforces_the_cumulative_body_limit_across_pulls() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("response-stream-body-limit");
    fs::create_dir_all(&directory).expect("create response stream directory");
    let server = TlsServer::start(&directory, ServerMode::Respond(b"ab"));
    let source = format!(
        r#"import std.http
import std.io

async fn fetch(url: String) -> Result<Unit, HttpError> effects [Console, Network, Task] {{
    let session_options = (http.session_options(10, 3, 15000, false))?
    using session = (http.session(session_options))?
    let request_options = http.options(30000, 0, 1)
    using stream = (await http.session_stream(session, url, request_options))?
    let first = await http.stream_next(stream, 1)
    let _first_status = match first {{
        Ok(Some(_)) => io.print_int(1),
        _ => io.print_int(2),
    }}
    let second = await http.stream_next(stream, 1)
    let _second_status = match second {{
        Err(HttpError.BodyLimit) => io.print_int(0),
        Ok(Some(_)) => io.print_int(3),
        Ok(None) => io.print_int(4),
        Err(_) => io.print_int(5),
    }}
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let result = await fetch("{}")
    let _status = match result {{
        Ok(_) => io.print_int(0),
        Err(_) => io.print_int(1),
    }}
    return
}}
"#,
        server.url
    );
    let output = compile_and_run(
        &source,
        &directory,
        &adapter,
        &server.ca_path,
        &[("SCATTO_GC_STRESS", "1")],
    );
    assert_success_with_status(&output, '0', None);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "1\n0\n0\n");
    fs::remove_dir_all(directory).expect("remove response stream directory");
}

#[test]
fn native_http_stream_scope_close_interrupts_a_body_before_the_server_finishes() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("response-stream-early-close");
    fs::create_dir_all(&directory).expect("create response stream directory");
    let server = TlsServer::start(
        &directory,
        ServerMode::BodyStall(b"a", 128, Duration::from_millis(1_000)),
    );
    let source = format!(
        r#"import std.http
import std.io

async fn fetch(url: String) -> Result<Unit, HttpError> effects [Console, Network, Task] {{
    let session_options = (http.session_options(10, 3, 15000, false))?
    using session = (http.session(session_options))?
    using stream = (await http.session_stream(session, url, http.defaults()))?
    let first = await http.stream_next(stream, 16)
    let _status = match first {{
        Ok(Some(_)) => io.print_int(0),
        _ => io.print_int(1),
    }}
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let result = await fetch("{}")
    let _status = match result {{
        Ok(_) => io.print_int(0),
        Err(_) => io.print_int(1),
    }}
    return
}}
"#,
        server.url
    );
    let output = compile_and_run(
        &source,
        &directory,
        &adapter,
        &server.ca_path,
        &[("SCATTO_GC_STRESS", "1")],
    );
    assert_success_with_status(&output, '0', None);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "0\n0\n");
    assert!(server.peer_closed.load(Ordering::Acquire));
    fs::remove_dir_all(directory).expect("remove response stream directory");
}

#[test]
fn native_http_stream_and_session_get_share_only_the_opt_in_cookie_jar() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("response-stream-cookie-jar");
    fs::create_dir_all(&directory).expect("create response stream directory");
    let server = TlsServer::start(
        &directory,
        ServerMode::RespondWithHeaders(b"body", &[("Set-Cookie", "stream=ok; Path=/; Secure")]),
    );
    let source = format!(
        r#"import std.http
import std.io

async fn fetch(url: String) -> Result<Unit, HttpError> effects [Console, Network, Task] {{
    let session_options = (http.session_options(10, 3, 15000, true))?
    using session = (http.session(session_options))?
    using stream = (await http.session_stream(session, url, http.defaults()))?
    let _chunk = await http.stream_next(stream, 32)
    let response = (await http.session_get(session, url, http.defaults()))?
    let body = (await http.body_text(response, 1024))?
    io.print(body)
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let result = await fetch("{}")
    let _status = match result {{
        Ok(_) => io.print_int(0),
        Err(_) => io.print_int(1),
    }}
    return
}}
"#,
        server.url
    );
    let output = compile_and_run(
        &source,
        &directory,
        &adapter,
        &server.ca_path,
        &[("SCATTO_GC_STRESS", "1")],
    );
    assert_success_with_status(&output, '0', Some("body"));
    assert!(
        server
            .request_text()
            .to_ascii_lowercase()
            .contains("cookie: stream=ok"),
        "expected the second request to reuse the opt-in session cookie"
    );
    fs::remove_dir_all(directory).expect("remove response stream directory");
}

#[test]
fn native_http_session_timeout_closes_the_task_owned_session() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("session-timeout");
    fs::create_dir_all(&directory).expect("create HTTP session directory");
    let server = TlsServer::start(&directory, ServerMode::Stall(Duration::from_millis(1_000)));
    let source = format!(
        r#"import std.http
import std.io
import std.task

fn close_response(response: Response) -> Int effects [Network] {{
    http.close(response)
    return 1
}}

async fn fetch(url: String) -> Result<Unit, HttpError> effects [Console, Network, Task] {{
    let options = (http.session_options(10, 3, 15000, false))?
    using session = (http.session(options))?
    let outcome = await task.timeout(
        http.session_get(session, url, http.defaults()),
        100
    )
    let _status = match outcome {{
        Err(TaskError.Timeout) => io.print_int(0),
        Ok(Ok(response)) => io.print_int(close_response(response)),
        Ok(Err(_)) => io.print_int(2),
        Err(_) => io.print_int(3),
    }}
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let outcome = await fetch("{}")
    let _status = match outcome {{
        Ok(_) => io.print_int(0),
        Err(_) => io.print_int(1),
    }}
    return
}}
"#,
        server.url
    );
    let output = compile_and_run(&source, &directory, &adapter, &server.ca_path, &[]);
    assert_success_with_status(&output, '0', None);
    fs::remove_dir_all(directory).expect("remove HTTP session directory");
}

#[test]
fn using_http_session_closes_on_async_checkpoint_cancellation() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("session-checkpoint-cleanup");
    fs::create_dir_all(&directory).expect("create HTTP session directory");
    let server = TlsServer::start(&directory, ServerMode::Respond(b"unused"));
    let source = "\
import std.http
import std.io
import std.task

async fn spin() -> Result<Unit, HttpError> effects [Network] {
    let options = (http.session_options(10, 3, 15000, true))?
    using _session = (http.session(options))?
    while true {
    }
}

async fn main() -> Unit effects [Console, Network, Task] {
    let outcome = await task.timeout(spin(), 50)
    let _status = match outcome {
        Err(TaskError.Timeout) => io.print_int(0),
        _ => io.print_int(1),
    }
    return
}
";
    let output = compile_and_run(
        source,
        &directory,
        &adapter,
        &server.ca_path,
        &[("SCATTO_GC_STRESS", "1")],
    );
    assert_success_with_status(&output, '0', None);
    assert!(
        server.request_text().is_empty(),
        "session cleanup did network I/O"
    );
    fs::remove_dir_all(directory).expect("remove HTTP session directory");
}

#[test]
fn native_response_header_values_preserve_repeated_fields_under_gc_stress() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("response-headers");
    fs::create_dir_all(&directory).expect("create response header directory");
    let server = TlsServer::start(
        &directory,
        ServerMode::RespondWithHeaders(b"body", &[("X-Multi", "first"), ("X-Multi", "second")]),
    );
    let source = format!(
        "\
import std.http
import std.array
import std.io

async fn fetch(url: String) -> Result<Unit, HttpError> effects [Console, Network, Task] {{
    let response = (await http.get(url, http.defaults()))?
    let _count = io.print_int(array.len(http.response_header_values(response, \"x-multi\")))
    let body = (await http.body_text(response, 1024))?
    let _body = io.print(body)
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let outcome = await fetch(\"{}\")
    let _status = match outcome {{
        Ok(_) => io.print_int(0),
        Err(_) => io.print_int(1),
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
        &[("SCATTO_GC_STRESS", "1")],
    );
    assert_success_with_status(&output, '0', Some("body"));
    assert!(
        String::from_utf8_lossy(&output.stdout).starts_with("2\n"),
        "expected two repeated response headers, got {:?}",
        String::from_utf8_lossy(&output.stdout)
    );
    fs::remove_dir_all(directory).expect("remove response header directory");
}

#[test]
fn native_http_content_type_charset_decodes_real_response_under_gc_stress() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("response-charset");
    let server = TlsServer::start(
        &directory,
        ServerMode::RespondWithHeaders(
            b"caff\xe8 \x80",
            &[(
                "Content-Type",
                "Text/Plain; note=\"x;y\"; ChArSeT=\"Windows-1252\"",
            )],
        ),
    );
    let source = format!(
        r#"
import std.array
import std.http
import std.io
import std.text

fn show(decoded: Result<String, CharsetError>) -> Unit effects [Console] {{
    let value = match decoded {{
        Ok(text) => text,
        Err(CharsetError.UnknownEncoding) => "unknown",
        Err(CharsetError.InvalidSequence) => "invalid",
        Err(CharsetError.Limit) => "limit",
    }}
    io.print(value)
}}

fn show_utf8_default() -> Unit effects [Console] {{
    show(text.decode_http(text.to_utf8("utf-8 di default"), array.empty<String>()))
}}

async fn fetch(url: String) -> Result<Unit, HttpError> effects [Console, Network, Task] {{
    let response = (await http.get(url, http.defaults()))?
    let types = http.response_header_values(response, "content-type")
    let bytes = (await http.body_bytes(response, 1024))?
    show(text.decode_http(bytes, types))
    let repeated = array.push(types, "text/plain;charset=utf-8")
    show(text.decode_http(bytes, repeated))
    show(text.decode_http(bytes, array.empty<String>()))
    show_utf8_default()
    return Ok(())
}}

async fn main() -> Unit effects [Console, Network, Task] {{
    let outcome = await fetch("{}")
    let _status = match outcome {{
        Ok(_) => io.print_int(0),
        Err(_) => io.print_int(1),
    }}
}}
"#,
        server.url
    );
    for profile in [CodegenProfile::Debug, CodegenProfile::Release] {
        let output = compile_and_run_with_profile(
            &source,
            &directory,
            &adapter,
            &server.ca_path,
            &[("SCATTO_GC_STRESS", "1")],
            profile,
        );
        assert_success_with_status(&output, '0', None);
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "caffè €\ninvalid\ninvalid\nutf-8 di default\n0\n",
            "{profile:?}"
        );
    }
    drop(server);
    fs::remove_dir_all(directory).expect("remove HTTP charset test directory");
}

#[test]
fn native_html_charset_meta_decodes_a_real_response_for_html_extraction() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("html-charset");
    let server = TlsServer::start(
        &directory,
        ServerMode::RespondWithHeaders(
            b"<!doctype html><!-- <meta charset=utf8> --><meta charset=iso-8859-1><p>caf\xe9 \x80</p>",
            &[("Content-Type", "text/html")],
        ),
    );
    let source =
        include_str!("fixtures/http-html-charset.sctt").replace("__TEST_URL__", &server.url);
    for profile in [CodegenProfile::Debug, CodegenProfile::Release] {
        let output = compile_and_run_with_profile(
            &source,
            &directory,
            &adapter,
            &server.ca_path,
            &[("SCATTO_GC_STRESS", "1")],
            profile,
        );
        assert_success_with_status(&output, '0', None);
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "café €\n0\n",
            "{profile:?}"
        );
    }
    drop(server);
    fs::remove_dir_all(directory).expect("remove HTML charset test directory");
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
fn bundled_http_recipe_handles_success_and_timeout() {
    if env::var_os("SCATTO_NET_ADAPTER_TEST_SUPPORT").is_none() {
        eprintln!("skipping bundled HTTPS recipe: a test-support adapter is required");
        return;
    }
    let adapter = adapter_archive().expect("bundled HTTPS recipe requires a test-support archive");
    let directory = test_directory("bundled-http-recipe");
    let source = include_str!("../../../examples/extensions/http-get-timeout/src/main.sctt");
    let executable = compile_http_program(source, &directory, &adapter, CodegenProfile::Debug);
    for (mode, expected_stdout) in [
        (ServerMode::Respond(b"local TLS reply"), "http-ok\n"),
        (ServerMode::Stall(Duration::from_secs(3)), "http-timeout\n"),
    ] {
        let server = TlsServer::start(&directory, mode);
        let mut command = Command::new(&executable);
        command
            .env("SCATTO_NET_TEST_CA", &server.ca_path)
            .env_remove("SCATTO_NET_TEST_TIMEOUT_MS")
            .env("SCATTO_ENV_ARGS_ALLOWED", "1")
            .arg(&server.url);
        let output = run_with_deadline(command, Duration::from_secs(6));
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, expected_stdout.as_bytes());
        assert!(output.stderr.is_empty(), "{output:?}");
        assert!(server.request_text().starts_with("GET /ok HTTP/1.1\r\n"));
    }
    fs::remove_dir_all(directory).expect("remove bundled HTTP recipe directory");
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

#[test]
fn native_agency_login_and_streaming_query_under_gc_stress() {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory("agency-login");
    let server = TlsServer::start(&directory, ServerMode::Agencies);
    let source = r#"import std.array
import std.html
import std.http
import std.io
import std.text

fn form_field(page: String, selector: String, attr: String) -> Result<String, HttpError> {
    let parsed_result: Result<HtmlDocument, HttpError> = match html.parse(page) {
        Ok(doc) => Ok(doc),
        Err(_) => Err(HttpError.Protocol),
    }
    let parsed = parsed_result?
    let nodes_result: Result<Array<HtmlNode>, HttpError> = match html.select(parsed, selector) {
        Ok(nodes) => Ok(nodes),
        Err(_) => Err(HttpError.Protocol),
    }
    let nodes = nodes_result?
    let node_result: Result<HtmlNode, HttpError> = match array.get(nodes, 0) {
        Some(node) => Ok(node),
        None => Err(HttpError.Protocol),
    }
    let node = node_result?
    return match html.attribute(node, attr) {
        Some(value) => Ok(value),
        None => Err(HttpError.Protocol),
    }
}

async fn agency(start: String) -> Result<Unit, HttpError> effects [Console, Network, Task] {
    let options = http.with_header(http.defaults(), http.header("Content-Type", "application/x-www-form-urlencoded"))
    let session_options = (http.session_options(10, 3, 15000, true))?
    using session = (http.session(session_options))?
    let login = (await http.session_get(session, start, http.defaults()))?
    let login_status = http.response_status(login)
    let login_url = http.response_url(login)
    let html = (await http.body_text(login, 8192))?
    if login_status != 200 {
        return Err(HttpError.Protocol)
    }
    let action = (http.resolve_url(login_url, (form_field(html, "form", "action"))?))?
    let csrf = (form_field(html, "input[name=csrf]", "value"))?
    let mut fields: Array<(String, String)> = array.empty()
    fields = array.push(fields, ("csrf", csrf))
    fields = array.push(fields, ("user", "fixture+test"))
    fields = array.push(fields, ("password", "synthetic only"))
    let logged_in = (await http.session_post(session, action, (http.form_encode(fields))?, options))?
    let effective = http.response_url(logged_in)
    let status = http.response_status(logged_in)
    let app = (await http.body_text(logged_in, 8192))?
    if status != 200 {
        return Err(HttpError.Protocol)
    }
    let token = (form_field(app, "input[name=user]", "value"))?
    let command = (http.resolve_url(effective, "./cmd.ashx?view=main#unused"))?
    let empty: Array<(String, String)> = array.empty()
    let filter = array.push(empty, ("filter", "città +"))
    let url = (http.with_query(command, filter))?
    let mut query: Array<(String, String)> = array.empty()
    query = array.push(query, ("gettitoli", "1"))
    query = array.push(query, ("user", token))
    query = array.push(query, ("query", "Roma + Lazio"))
    query = array.push(query, ("query", ""))
    let snapshot = (http.cookie_snapshot(session))?
    using restored = (http.session(session_options))?
    let _ = (http.restore_cookies(restored, snapshot))?
    using stream = (await http.session_request_stream(restored, HttpMethod.Post, url, (http.form_encode(query))?, options))?
    if http.stream_status(stream) != 200 || http.stream_url(stream) != url {
        return Err(HttpError.Protocol)
    }
    let chunk = (await http.stream_next(stream, 8192))?
    let _printed = match chunk {
        Some(bytes) => io.print(match text.from_utf8(bytes) { Ok(text) => text, Err(_) => "" }),
        None => io.print("missing"),
    }
    return Ok(())
}

async fn main() -> Unit effects [Console, Network, Task] {
    let result = await agency("__URL__")
    let _status = match result {
        Ok(_) => io.print_int(0),
        Err(_) => io.print_int(1),
    }
}
"#.replace("__URL__", &server.url);
    let output = compile_and_run(
        &source,
        &directory,
        &adapter,
        &server.ca_path,
        &[("SCATTO_GC_STRESS", "1")],
    );
    assert_success_with_status(&output, '0', Some("Titolo di prova"));
    assert!(server.request_text().starts_with("POST /app/cmd.ashx"));
    fs::remove_dir_all(directory).expect("remove agency fixture directory");
}
