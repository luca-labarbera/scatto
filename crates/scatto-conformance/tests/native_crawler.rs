#![cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64")
))]

use std::collections::VecDeque;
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
use scatto_cranelift::{CodegenProfile, NativeExport, emit_program_object_with_profile};
use scatto_hir::{ModuleSource, analyze};
use scatto_link::SystemLinker;
use scatto_mir::{lower, verify};
use scatto_types::check;

mod common;

#[derive(Clone)]
struct ScriptedReply {
    status: u16,
    headers: Vec<(String, String)>,
    body: &'static [u8],
}

struct CapturedRequest {
    received_at: Instant,
    bytes: Vec<u8>,
}

struct TlsPki {
    ca_path: PathBuf,
    server_config: Arc<ServerConfig>,
}

impl TlsPki {
    fn create(directory: &Path) -> Self {
        let mut params = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
        params
            .subject_alt_names
            .push(SanType::IpAddress("127.0.0.1".parse().unwrap()));
        let signing_key = KeyPair::generate().unwrap();
        let certificate = params.self_signed(&signing_key).unwrap();
        let ca_path = directory.join("crawler-test-ca.pem");
        fs::write(&ca_path, certificate.pem()).expect("write local test CA");
        let server_config = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate.der().clone()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(signing_key.serialize_der().into()),
            )
            .expect("configure local TLS server");
        Self {
            ca_path,
            server_config: Arc::new(server_config),
        }
    }
}

struct ScriptedTlsServer {
    port: u16,
    replies: Arc<Mutex<VecDeque<ScriptedReply>>>,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl ScriptedTlsServer {
    fn start(server_config: Arc<ServerConfig>, replies: Vec<ScriptedReply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local TLS listener");
        listener
            .set_nonblocking(true)
            .expect("set listener nonblocking");
        let port = listener.local_addr().expect("listener address").port();
        let replies = Arc::new(Mutex::new(VecDeque::from(replies)));
        let thread_replies = Arc::clone(&replies);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let thread_requests = Arc::clone(&requests);
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !thread_stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if let Err(error) = serve_request(
                            stream,
                            Arc::clone(&server_config),
                            &thread_replies,
                            &thread_requests,
                        ) {
                            eprintln!("native-crawler TLS server: {error}");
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
            port,
            replies,
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("https://127.0.0.1:{}{path}", self.port)
    }

    fn requests(&self) -> Vec<CapturedRequest> {
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|request| CapturedRequest {
                received_at: request.received_at,
                bytes: request.bytes.clone(),
            })
            .collect()
    }

    fn unused_replies(&self) -> usize {
        self.replies
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }
}

impl Drop for ScriptedTlsServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn serve_request(
    stream: TcpStream,
    server_config: Arc<ServerConfig>,
    replies: &Mutex<VecDeque<ScriptedReply>>,
    requests: &Mutex<Vec<CapturedRequest>>,
) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let connection = ServerConnection::new(server_config).map_err(std::io::Error::other)?;
    let mut tls = StreamOwned::new(connection, stream);
    let mut request = Vec::with_capacity(1024);
    let mut chunk = [0_u8; 1024];
    while request.len() < 8 * 1024 && !request.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = tls.read(&mut chunk)?;
        if read == 0 {
            return Ok(());
        }
        request.extend_from_slice(&chunk[..read]);
    }
    requests
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push(CapturedRequest {
            received_at: Instant::now(),
            bytes: request,
        });
    let reply = replies
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .pop_front()
        .unwrap_or(ScriptedReply {
            status: 500,
            headers: Vec::new(),
            body: b"unexpected extra request",
        });

    let reason = match reply.status {
        200 => "OK",
        302 => "Found",
        404 => "Not Found",
        408 => "Request Timeout",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Test Response",
    };
    let mut response = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        reply.status,
        reason,
        reply.body.len()
    );
    for (name, value) in reply.headers {
        response.push_str(&name);
        response.push_str(": ");
        response.push_str(&value);
        response.push_str("\r\n");
    }
    response.push_str("\r\n");
    tls.write_all(response.as_bytes())?;
    tls.write_all(reply.body)?;
    tls.flush()
}

fn work_dir(label: &str) -> PathBuf {
    let root = env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"));
    root.join(format!("native-crawler-{}-{label}", std::process::id()))
}

fn test_directory(label: &str) -> PathBuf {
    let directory = work_dir(label);
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create crawler test directory");
    directory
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

fn adapter_or_skip() -> Option<PathBuf> {
    let adapter = adapter_archive();
    if adapter.is_none() {
        eprintln!(
            "skipping native crawler test: build scatto-net-adapter with \
             --features test-support or set SCATTO_NET_ADAPTER_ARCHIVE"
        );
    }
    adapter
}

fn crawler_source() -> String {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/scatto-crawler/src/lib.sctt");
    fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read crawler package source {}: {error}", path.display()))
}

fn compile_and_run(
    crawler: &str,
    main: &str,
    directory: &Path,
    adapter: &Path,
    ca: &Path,
    profile: CodegenProfile,
) -> std::process::Output {
    let analysis = analyze([
        ModuleSource::new("src/crawler.sctt", crawler),
        ModuleSource::new("src/main.sctt", main),
    ]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&program).expect("verified MIR");
    let entry = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let object = emit_program_object_with_profile(
        &program,
        Some(&NativeExport::process_main(entry.id)),
        profile,
    )
    .expect("native crawler object");
    let object_path = directory.join("crawler.o");
    fs::write(&object_path, object).expect("write crawler object");
    let runtime = common::build_runtime_archive(directory);
    let executable = directory.join("crawler-program");
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    SystemLinker::new(&linker)
        .link_objects_with_adapter(&[&object_path], &runtime, Some(adapter), &executable)
        .expect("link crawler program");
    let mut command = Command::new(executable);
    command
        .env("SCATTO_NET_TEST_CA", ca)
        .env("SCATTO_GC_STRESS", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    run_with_deadline(command, Duration::from_secs(10))
}

fn run_with_deadline(mut command: Command, deadline: Duration) -> std::process::Output {
    let mut child = command.spawn().expect("run crawler program");
    let started = Instant::now();
    loop {
        if child.try_wait().expect("poll crawler program").is_some() {
            return child
                .wait_with_output()
                .expect("collect crawler program output");
        }
        if started.elapsed() >= deadline {
            let _ = child.kill();
            let output = child
                .wait_with_output()
                .expect("collect killed crawler output");
            panic!(
                "crawler exceeded {deadline:?}: stdout={:?} stderr={:?}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn scripted_reply(
    status: u16,
    headers: &[(&'static str, &'static str)],
    body: &'static [u8],
) -> ScriptedReply {
    ScriptedReply {
        status,
        headers: headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        body,
    }
}

fn scripted_redirect(location: String) -> ScriptedReply {
    ScriptedReply {
        status: 302,
        headers: vec![("Location".to_owned(), location)],
        body: b"redirect",
    }
}

#[test]
fn retry_and_host_rate_limit_in_debug() {
    check_retry_and_host_rate_limit(CodegenProfile::Debug, "debug");
}

#[test]
fn retry_and_host_rate_limit_in_release() {
    check_retry_and_host_rate_limit(CodegenProfile::Release, "release");
}

fn check_retry_and_host_rate_limit(profile: CodegenProfile, label: &str) {
    let Some(adapter) = adapter_or_skip() else {
        return;
    };
    let directory = test_directory(label);
    let pki = TlsPki::create(&directory);
    let retry_server = ScriptedTlsServer::start(
        Arc::clone(&pki.server_config),
        vec![
            scripted_reply(503, &[("Retry-After", "1")], b"retry"),
            scripted_reply(200, &[], b"retry-ok"),
            scripted_reply(
                503,
                &[("Retry-After", "Wed, 21 Oct 2015 07:28:00 GMT")],
                b"deferred",
            ),
        ],
    );
    let permanent_server = ScriptedTlsServer::start(
        Arc::clone(&pki.server_config),
        vec![
            scripted_reply(404, &[], b"not-found"),
            scripted_reply(
                429,
                &[("Retry-After", "0"), ("Retry-After", "1")],
                b"ambiguous",
            ),
            scripted_reply(503, &[("Retry-After", "0")], b"first failure"),
            scripted_reply(503, &[("Retry-After", "0")], b"second failure"),
            scripted_reply(503, &[("Retry-After", "0")], b"last failure"),
        ],
    );
    assert_ne!(retry_server.port, permanent_server.port);
    {
        let mut replies = retry_server
            .replies
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        replies.push_back(scripted_reply(503, &[], b"local-retry"));
        replies.push_back(scripted_reply(200, &[], b"local-ok"));
        replies.push_back(scripted_redirect(permanent_server.url("/redirected")));
    }

    let source = r#"import crawler
import std.io
import std.text

fn emit_reply(reply: crawler.FetchReply) -> Int effects [Console] {
    let status = reply.status
    let body = match text.from_utf8(reply.body) {
        Ok(value) => value,
        Err(_) => "invalid-body",
    }
    let _status = io.print_int(status)
    let _body = io.print(body)
    return status
}

fn emit_code(code: Int) -> Int effects [Console] {
    let _printed = io.print_int(code)
    return code
}

fn emit_report(
    result: Result<crawler.FetchReply, crawler.FetchError>,
    attempts: Int,
) -> Int effects [Console] {
    let _attempts = io.print_int(attempts)
    return match result {
        Ok(reply) => emit_reply(reply),
        Err(crawler.FetchError.Status(status)) => emit_code(status),
        Err(crawler.FetchError.Deferred(status)) => emit_code(0 - status),
        Err(_) => emit_code(-1),
    }
}

async fn main() -> Unit effects [Clock, Console, Network, Task] {
    let policy = crawler.RetryPolicy {
        max_attempts: 3,
        initial_delay_ms: 200,
        max_delay_ms: 2000,
        jitter_ms: 0,
        seed: 0,
    }
    let options = crawler.FetchOptions {
        retry: policy,
        min_interval_ms: 700,
        timeout_ms: 5000,
        max_body_bytes: 4096,
    }
    let no_rate_options = crawler.FetchOptions {
        retry: policy,
        min_interval_ms: 0,
        timeout_ms: 5000,
        max_body_bytes: 4096,
    }
    let state0 = crawler.rate_empty()
    let first = await crawler.fetch(state0, "__RETRY_URL__", options)
    let state1 = first.state
    let _first_code = emit_report(first.result, first.attempts)

    let second = await crawler.fetch(state1, "__PERMANENT_URL__", options)
    let state2 = second.state
    let _second_code = emit_report(second.result, second.attempts)

    let third = await crawler.fetch(state2, "__DEFER_URL__", options)
    let state3 = third.state
    let _third_code = emit_report(third.result, third.attempts)

    let fourth = await crawler.fetch(state3, "__LOCAL_RETRY_URL__", no_rate_options)
    let state4 = fourth.state
    let _fourth_code = emit_report(fourth.result, fourth.attempts)

    let fifth = await crawler.fetch(state4, "__REDIRECT_URL__", no_rate_options)
    let _fifth_code = emit_report(fifth.result, fifth.attempts)

    let sixth = await crawler.fetch(fifth.state, "__AMBIGUOUS_URL__", no_rate_options)
    let _sixth_code = emit_report(sixth.result, sixth.attempts)

    let zero_policy = crawler.RetryPolicy {
        max_attempts: 3,
        initial_delay_ms: 0,
        max_delay_ms: 0,
        jitter_ms: 0,
        seed: 0,
    }
    let zero_delay_options = crawler.FetchOptions {
        retry: zero_policy,
        min_interval_ms: 0,
        timeout_ms: 5000,
        max_body_bytes: 4096,
    }
    let exhausted = await crawler.fetch(sixth.state, "__EXHAUSTED_URL__", zero_delay_options)
    let _exhausted_code = emit_report(exhausted.result, exhausted.attempts)
}
"#
    .replace("__RETRY_URL__", &retry_server.url("/retry"))
    .replace("__PERMANENT_URL__", &permanent_server.url("/permanent"))
    .replace("__DEFER_URL__", &retry_server.url("/defer"))
    .replace("__LOCAL_RETRY_URL__", &retry_server.url("/local-retry"))
    .replace("__REDIRECT_URL__", &retry_server.url("/redirect"))
    .replace("__AMBIGUOUS_URL__", &permanent_server.url("/ambiguous"))
    .replace("__EXHAUSTED_URL__", &permanent_server.url("/exhausted"));

    let output = compile_and_run(
        &crawler_source(),
        &source,
        &directory,
        &adapter,
        &pki.ca_path,
        profile,
    );
    assert!(
        output.status.success(),
        "crawler failed: stdout={:?} stderr={:?}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "2\n200\nretry-ok\n1\n404\n1\n-503\n2\n200\nlocal-ok\n1\n302\n1\n-429\n3\n503\n",
        "unexpected crawler outcomes; stderr={:?}",
        String::from_utf8_lossy(&output.stderr)
    );

    let retry_requests = retry_server.requests();
    let permanent_requests = permanent_server.requests();
    assert_eq!(
        retry_requests.len(),
        6,
        "unexpected retry/defer request count"
    );
    assert_eq!(
        permanent_requests.len(),
        5,
        "unexpected terminal or exhausted requests"
    );
    assert_eq!(retry_server.unused_replies(), 0);
    assert_eq!(permanent_server.unused_replies(), 0);
    let retry_request_lines = retry_requests
        .iter()
        .map(|request| String::from_utf8_lossy(&request.bytes).into_owned())
        .collect::<Vec<_>>();
    assert!(retry_request_lines[0].starts_with("GET /retry HTTP/1.1"));
    assert!(retry_request_lines[1].starts_with("GET /retry HTTP/1.1"));
    assert!(retry_request_lines[2].starts_with("GET /defer HTTP/1.1"));
    assert!(retry_request_lines[3].starts_with("GET /local-retry HTTP/1.1"));
    assert!(retry_request_lines[4].starts_with("GET /local-retry HTTP/1.1"));
    assert!(retry_request_lines[5].starts_with("GET /redirect HTTP/1.1"));
    assert!(
        String::from_utf8_lossy(&permanent_requests[0].bytes)
            .starts_with("GET /permanent HTTP/1.1")
    );

    assert!(
        permanent_requests[1]
            .bytes
            .starts_with(b"GET /ambiguous HTTP/1.1")
    );
    assert!(
        permanent_requests[2..]
            .iter()
            .all(|request| request.bytes.starts_with(b"GET /exhausted HTTP/1.1"))
    );

    let retry_after_elapsed = retry_requests[1]
        .received_at
        .duration_since(retry_requests[0].received_at);
    assert!(
        retry_after_elapsed >= Duration::from_millis(800),
        "numeric Retry-After was not observed: {retry_after_elapsed:?}"
    );
    let host_interval_elapsed = permanent_requests[0]
        .received_at
        .duration_since(retry_requests[1].received_at);
    assert!(
        host_interval_elapsed >= Duration::from_millis(500),
        "same-host requests across ports were not rate limited: {host_interval_elapsed:?}"
    );
    let next_host_interval_elapsed = retry_requests[2]
        .received_at
        .duration_since(permanent_requests[0].received_at);
    assert!(
        next_host_interval_elapsed >= Duration::from_millis(500),
        "host rate state was not carried into the next fetch: {next_host_interval_elapsed:?}"
    );
    let local_backoff_elapsed = retry_requests[4]
        .received_at
        .duration_since(retry_requests[3].received_at);
    assert!(
        local_backoff_elapsed >= Duration::from_millis(150),
        "local retry backoff was not observed: {local_backoff_elapsed:?}"
    );

    drop(retry_server);
    drop(permanent_server);
    fs::remove_dir_all(directory).expect("remove crawler test directory");
}
