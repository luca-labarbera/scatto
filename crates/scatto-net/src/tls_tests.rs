use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use cookie_store::{CookieStore, RawCookie};
use rcgen::{CertifiedKey, generate_simple_self_signed};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use url::Url;

use crate::suffix_table::public_suffix_list;
use crate::{
    Client, ClientConfig, CookieJar, HttpError, HttpMethod, MAX_ORIGIN_BYTES, MAX_REDIRECT_ORIGINS,
    MAX_REDIRECTS, MAX_SESSION_COOKIES, Origin, PoolOptions, RedirectPolicy, Request,
    RequestOptions, ScopedCookieStore, body_text, cookie_header_for_request, lock_cookie_jar,
    store_cookie_values,
};

/// One self-signed certificate shared by every test server in a run.
///
/// The certificate is valid for `localhost` only, so the existing
/// wrong-hostname test still exercises real hostname verification against the
/// same trust root.
struct TestPki {
    cert_der: rustls::pki_types::CertificateDer<'static>,
    key_der: rustls::pki_types::PrivateKeyDer<'static>,
    ca_pem: Vec<u8>,
}

impl TestPki {
    fn generate() -> Self {
        let CertifiedKey { cert, signing_key } =
            generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
        Self {
            cert_der: cert.der().clone(),
            key_der: rustls::pki_types::PrivateKeyDer::Pkcs8(signing_key.serialize_der().into()),
            ca_pem: cert.pem().into_bytes(),
        }
    }

    fn server_config(&self) -> Arc<ServerConfig> {
        Arc::new(
            ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![self.cert_der.clone()], self.key_der.clone_key())
                .unwrap(),
        )
    }

    fn client(&self) -> Client {
        Client::test_ca(&self.ca_pem)
    }
}

#[derive(Debug, Clone)]
enum Reply {
    Bytes(&'static [u8]),
    BytesWithHeaders(&'static [u8], &'static [(&'static str, &'static str)]),
    Raw(Vec<u8>),
    Redirect(String),
    RedirectWithHeaders(String, &'static [(&'static str, &'static str)]),
    RedirectWithBody(String, &'static [u8]),
    DuplicateRedirect(String, String),
    StatusWithLocation(u16, String),
    Delay,
    Hold(Arc<AtomicBool>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectionMode {
    CloseAfterReply,
    KeepAlive,
}

#[derive(Debug, Clone, Default)]
struct CapturedRequest {
    request_line: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl CapturedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

struct ServerState {
    stop: Arc<AtomicBool>,
    closed: Arc<AtomicUsize>,
    requests: Arc<AtomicUsize>,
    captured: Arc<Mutex<Vec<CapturedRequest>>>,
}

struct TlsServer {
    url: String,
    wrong_host_url: String,
    ca_pem: Vec<u8>,
    stop: Arc<AtomicBool>,
    connections: Arc<AtomicUsize>,
    closed: Arc<AtomicUsize>,
    requests: Arc<AtomicUsize>,
    captured: Arc<Mutex<Vec<CapturedRequest>>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl TlsServer {
    fn start(replies: Vec<Reply>) -> Self {
        let pki = TestPki::generate();
        Self::start_with_pki(&pki, replies)
    }

    fn start_with_pki(pki: &TestPki, replies: Vec<Reply>) -> Self {
        Self::start_with_mode(pki, replies, ConnectionMode::CloseAfterReply)
    }

    fn start_with_mode(pki: &TestPki, replies: Vec<Reply>, mode: ConnectionMode) -> Self {
        let config = pki.server_config();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let connections = Arc::new(AtomicUsize::new(0));
        let closed = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(AtomicUsize::new(0));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let thread_stop = Arc::clone(&stop);
        let thread_connections = Arc::clone(&connections);
        let state = ServerState {
            stop: Arc::clone(&stop),
            closed: Arc::clone(&closed),
            requests: Arc::clone(&requests),
            captured: Arc::clone(&captured),
        };
        let handle = thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        thread_connections.fetch_add(1, Ordering::Relaxed);
                        let _ = serve_connection(
                            stream,
                            Arc::clone(&config),
                            &replies,
                            port,
                            mode,
                            &state,
                        );
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            url: format!("https://localhost:{port}/ok"),
            wrong_host_url: format!("https://127.0.0.1:{port}/wrong"),
            ca_pem: pki.ca_pem.clone(),
            stop,
            connections,
            closed,
            requests,
            captured,
            handle: Some(handle),
        }
    }

    fn client(&self) -> Client {
        Client::test_ca(&self.ca_pem)
    }

    fn origin(&self) -> String {
        format!(
            "https://{}",
            self.url
                .trim_start_matches("https://")
                .split('/')
                .next()
                .unwrap()
        )
    }

    fn captured(&self) -> Vec<CapturedRequest> {
        self.captured.lock().unwrap().clone()
    }

    fn wait_for_requests(&self, count: usize) {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while self.requests.load(Ordering::Relaxed) < count && std::time::Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait_for_closed(&self, count: usize) {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while self.closed.load(Ordering::Relaxed) < count && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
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

fn serve_connection(
    stream: TcpStream,
    config: Arc<ServerConfig>,
    replies: &[Reply],
    port: u16,
    mode: ConnectionMode,
    state: &ServerState,
) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let connection = ServerConnection::new(config).map_err(std::io::Error::other)?;
    let mut tls = StreamOwned::new(connection, stream);
    loop {
        let head = match read_request_head(&mut tls)? {
            HeadRead::Request(request) => request,
            HeadRead::Closed => {
                state.closed.fetch_add(1, Ordering::Relaxed);
                return Ok(());
            }
            HeadRead::TimedOut => {
                if state.stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                continue;
            }
        };
        let head_only = head.request_line.starts_with("HEAD ");
        state.captured.lock().unwrap().push(head);
        let index = state.requests.fetch_add(1, Ordering::Relaxed);
        let reply = replies[index.min(replies.len() - 1)].clone();
        match reply {
            Reply::Bytes(body) => {
                if head_only {
                    write!(
                        tls,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )?;
                    tls.flush()?;
                    return Ok(());
                }
                write_response(&mut tls, 200, &[], body, mode)?;
            }
            Reply::BytesWithHeaders(body, headers) => {
                write_response(&mut tls, 200, headers, body, mode)?;
            }
            Reply::Raw(bytes) => {
                tls.write_all(&bytes)?;
                tls.flush()?;
            }
            Reply::Redirect(location) => {
                let location = location.replace("{PORT}", &port.to_string());
                write_response(&mut tls, 302, &[("Location", &location)], b"", mode)?;
            }
            Reply::RedirectWithHeaders(location, headers) => {
                let location = location.replace("{PORT}", &port.to_string());
                let mut response_headers = Vec::with_capacity(headers.len() + 1);
                response_headers.push(("Location", location.as_str()));
                response_headers.extend_from_slice(headers);
                write_response(&mut tls, 302, &response_headers, b"", mode)?;
            }
            Reply::RedirectWithBody(location, body) => {
                let location = location.replace("{PORT}", &port.to_string());
                write_response(&mut tls, 302, &[("Location", &location)], body, mode)?;
            }
            Reply::DuplicateRedirect(first, second) => {
                let first = first.replace("{PORT}", &port.to_string());
                let second = second.replace("{PORT}", &port.to_string());
                write_response(
                    &mut tls,
                    302,
                    &[("Location", &first), ("Location", &second)],
                    b"",
                    mode,
                )?;
            }
            Reply::StatusWithLocation(status, location) => {
                let location = location.replace("{PORT}", &port.to_string());
                write_response(&mut tls, status, &[("Location", &location)], b"", mode)?;
            }
            Reply::Delay => {
                thread::sleep(Duration::from_millis(400));
                write_response(&mut tls, 200, &[], b"late", ConnectionMode::CloseAfterReply)?;
                return Ok(());
            }
            Reply::Hold(release) => {
                while !release.load(Ordering::Relaxed) && !state.stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(5));
                }
                if state.stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                write_response(&mut tls, 200, &[], b"held", ConnectionMode::CloseAfterReply)?;
                return Ok(());
            }
        }
        if mode == ConnectionMode::CloseAfterReply {
            return Ok(());
        }
    }
}

enum HeadRead {
    Request(CapturedRequest),
    Closed,
    TimedOut,
}

fn read_request_head(
    tls: &mut StreamOwned<ServerConnection, TcpStream>,
) -> std::io::Result<HeadRead> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let end = end + 4;
            let mut request = parse_request(&String::from_utf8_lossy(&buffer[..end]));
            let length = request
                .header("Content-Length")
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            if length > scatto_abi::HTTP_MAX_UPLOAD_BYTES {
                return Ok(HeadRead::Closed);
            }
            request.body = buffer.split_off(end);
            let received = request.body.len();
            assert!(
                received <= length,
                "fixture only reads one request at a time"
            );
            request.body.resize(length, 0);
            tls.read_exact(&mut request.body[received..])?;
            return Ok(HeadRead::Request(request));
        }
        let max_head =
            scatto_abi::HTTP_MAX_URL_BYTES + scatto_abi::HTTP_MAX_HEADER_TOTAL_BYTES + 1024;
        if buffer.len() > max_head {
            return Ok(HeadRead::Closed);
        }
        match tls.read(&mut chunk) {
            Ok(0) => return Ok(HeadRead::Closed),
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::UnexpectedEof
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::BrokenPipe
                ) =>
            {
                return Ok(HeadRead::Closed);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(HeadRead::TimedOut);
            }
            Err(error) => return Err(error),
        }
    }
}

fn parse_request(head: &str) -> CapturedRequest {
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default().to_owned();
    let headers = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .collect();
    CapturedRequest {
        request_line,
        headers,
        body: Vec::new(),
    }
}

fn write_response(
    stream: &mut StreamOwned<ServerConnection, TcpStream>,
    status: u16,
    headers: &[(&str, &str)],
    body: &[u8],
    mode: ConnectionMode,
) -> std::io::Result<()> {
    let connection = match mode {
        ConnectionMode::CloseAfterReply => "close",
        ConnectionMode::KeepAlive => "keep-alive",
    };
    let mut head = format!(
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: {connection}\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn options() -> RequestOptions {
    RequestOptions {
        timeout_ms: 2_000,
        max_redirects: 3,
        max_body_bytes: 1024,
        headers: Vec::new(),
    }
}

#[test]
fn local_tls_request_is_verified_and_bounded() {
    let server = TlsServer::start(vec![Reply::Bytes(b"hello")]);
    let response = server.client().get(&server.url, options()).unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(body_text(&response).unwrap(), "hello");
}

#[test]
fn direct_tls_accepts_framing_larger_than_the_tcp_read_buffer() {
    let reason = "x".repeat(32 * 1024);
    let body = b"checked";
    let mut reply = format!(
        "HTTP/1.1 200 {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    reply.extend_from_slice(body);
    let server = TlsServer::start(vec![Reply::Raw(reply)]);
    let response = server.client().get(&server.url, options()).unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body, body);
}

#[test]
fn response_retains_repeated_header_values_in_wire_order() {
    let server = TlsServer::start(vec![Reply::BytesWithHeaders(
        b"body",
        &[("X-Multi", "first"), ("X-Multi", "second")],
    )]);
    let response = server.client().get(&server.url, options()).unwrap();
    let values = response
        .headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("x-multi"))
        .map(|(_, value)| value.as_str())
        .collect::<Vec<_>>();
    assert_eq!(values, ["first", "second"]);
}

#[test]
fn session_cookie_jar_caps_count_and_bytes_atomically() {
    let url = Url::parse("https://example.com/").unwrap();
    let jar = Arc::new(Mutex::new(CookieJar {
        cookies: ScopedCookieStore::default(),
        closed: false,
    }));
    let cookies = (0..MAX_SESSION_COOKIES)
        .map(|index| RawCookie::parse(format!("c{index}=v")).unwrap())
        .collect::<Vec<_>>();
    store_cookie_values(&jar, &url, cookies).expect("cookies fit the jar quota");
    assert_eq!(
        lock_cookie_jar(&jar).cookies.iter_any().count(),
        MAX_SESSION_COOKIES
    );

    let overflow = ["c0=must-not-be-published", "overflow=v"]
        .map(|header| RawCookie::parse(header.to_owned()).unwrap())
        .to_vec();
    assert_eq!(
        store_cookie_values(&jar, &url, overflow),
        Err(HttpError::Protocol)
    );
    assert_eq!(
        lock_cookie_jar(&jar).cookies.iter_any().count(),
        MAX_SESSION_COOKIES
    );
    assert_eq!(
        lock_cookie_jar(&jar)
            .cookies
            .get_request_values(&url)
            .find(|(name, _)| *name == "c0"),
        Some(("c0", "v"))
    );

    let byte_jar = Arc::new(Mutex::new(CookieJar {
        cookies: ScopedCookieStore::default(),
        closed: false,
    }));
    let large_value = "x".repeat(4_000);
    let too_large = (0..70)
        .map(|index| RawCookie::parse(format!("large{index}={large_value}")).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        store_cookie_values(&byte_jar, &url, too_large),
        Err(HttpError::Protocol)
    );
    assert!(
        lock_cookie_jar(&byte_jar)
            .cookies
            .iter_any()
            .next()
            .is_none()
    );
}

#[test]
fn session_cookie_request_header_has_a_protocol_bound() {
    let url = Url::parse("https://example.com/").unwrap();
    let jar = Arc::new(Mutex::new(CookieJar {
        cookies: ScopedCookieStore::default(),
        closed: false,
    }));
    let cookies = (0..5)
        .map(|index| RawCookie::parse(format!("c{index}={}", "x".repeat(1_700))).unwrap())
        .collect();
    store_cookie_values(&jar, &url, cookies).expect("cookies fit the jar quota");
    assert_eq!(
        cookie_header_for_request(&Some(jar), url.as_str()),
        Err(HttpError::Protocol)
    );
}

#[test]
fn explicit_and_jar_cookies_share_the_combined_protocol_bound() {
    let server = TlsServer::start(vec![Reply::Bytes(b"ok")]);
    let client = Client::test_ca_with_config(
        &server.ca_pem,
        ClientConfig {
            cookie_jar: true,
            ..ClientConfig::default()
        },
    )
    .unwrap();
    let request_url = Url::parse(&server.url).unwrap();
    let jar = client.cookie_jar.as_ref().expect("cookie jar enabled");
    store_cookie_values(
        jar,
        &request_url,
        vec![
            RawCookie::parse(format!("jar={}", "x".repeat(4_000))).unwrap(),
            RawCookie::parse(format!("jar2={}", "x".repeat(4_000))).unwrap(),
        ],
    )
    .expect("cookie fits the jar limits");

    let exact_boundary = client
        .get(
            &server.url,
            RequestOptions {
                headers: vec![("Cookie".to_owned(), format!("e={}", "x".repeat(177)))],
                ..options()
            },
        )
        .expect("combined Cookie header at 8192 bytes is allowed");
    assert_eq!(body_text(&exact_boundary), Ok("ok".to_owned()));
    server.wait_for_requests(1);
    let captured = server.captured();
    let sent_cookie = captured[0].header("cookie").expect("Cookie header sent");
    assert_eq!(sent_cookie.len(), 8_192);
    assert!(sent_cookie.starts_with("e=x"));
    assert!(sent_cookie.contains("; jar="));

    assert_eq!(
        client.get(
            &server.url,
            RequestOptions {
                headers: vec![("Cookie".to_owned(), format!("e={}", "x".repeat(178)))],
                ..options()
            },
        ),
        Err(HttpError::Protocol),
        "overflow is rejected before dispatch"
    );
    assert_eq!(server.captured().len(), 1);
}

#[test]
fn wrong_hostname_is_rejected_by_the_real_client() {
    let server = TlsServer::start(vec![Reply::Bytes(b"never")]);
    let error = server
        .client()
        .get(&server.wrong_host_url, options())
        .unwrap_err();
    assert_eq!(error, HttpError::Tls);
}

#[test]
fn invalid_utf8_is_distinct_from_transport_errors() {
    let server = TlsServer::start(vec![Reply::Bytes(&[0xff])]);
    let response = server.client().get(&server.url, options()).unwrap();
    assert_eq!(body_text(&response), Err(HttpError::InvalidUtf8));
}

#[test]
fn body_limit_is_enforced() {
    let server = TlsServer::start(vec![Reply::Bytes(&[b'x'; 2048])]);
    let error = server.client().get(&server.url, options()).unwrap_err();
    assert_eq!(error, HttpError::BodyLimit);
}

#[test]
fn streaming_body_limit_is_cumulative_across_pull_boundaries() {
    let server = TlsServer::start(vec![Reply::Bytes(&[b'x'; 2048])]);
    let client = server.client();
    let stream = client
        .stream_client()
        .get(
            &server.url,
            RequestOptions {
                max_body_bytes: 3,
                ..options()
            },
        )
        .expect("open bounded stream");
    let mut body = stream.body;
    assert_eq!(body.next_chunk(2).unwrap().unwrap(), b"xx");
    assert_eq!(body.next_chunk(2).unwrap().unwrap(), b"x");
    assert_eq!(body.next_chunk(2), Err(HttpError::BodyLimit));
    assert_eq!(body.next_chunk(2), Err(HttpError::BodyLimit));
    assert_eq!(body.next_chunk(0), Err(HttpError::Protocol));
}

#[test]
fn stream_pull_sizes_are_bounded_and_eof_is_stable() {
    let server = TlsServer::start(vec![Reply::Bytes(b"abc")]);
    let client = server.client();
    let response = client
        .stream_client()
        .get(&server.url, options())
        .expect("open stream response");
    let mut body = response.body;
    assert_eq!(body.next_chunk(0), Err(HttpError::Protocol));
    assert_eq!(
        body.next_chunk(crate::MAX_STREAM_CHUNK_BYTES + 1),
        Err(HttpError::Protocol)
    );
    assert_eq!(body.next_chunk(2).unwrap().unwrap(), b"ab");
    assert_eq!(body.next_chunk(2).unwrap().unwrap(), b"c");
    assert_eq!(body.next_chunk(2).unwrap(), None);
    assert_eq!(body.next_chunk(2).unwrap(), None);
}

#[test]
fn timeout_is_reported_without_waiting_for_the_full_server_turn() {
    let server = TlsServer::start(vec![Reply::Delay]);
    let error = server
        .client()
        .get(
            &server.url,
            RequestOptions {
                timeout_ms: 50,
                ..options()
            },
        )
        .unwrap_err();
    assert_eq!(error, HttpError::Timeout);
    server.wait_for_requests(1);
}

/// A cross-origin redirect hop carries no caller-supplied header at all: only
/// the transport's own `Accept` default is sent. `docs/17-library-api.md`
/// requires that no credential crosses origins, and a custom header such as
/// `X-API-Key` is a credential too.
#[test]
fn cross_origin_redirect_forwards_no_caller_headers() {
    let pki = TestPki::generate();
    let landing = TlsServer::start_with_pki(&pki, vec![Reply::Bytes(b"landing")]);
    let origin = TlsServer::start_with_pki(&pki, vec![Reply::Redirect(landing.url.clone())]);
    let policy = RedirectPolicy::default()
        .allow_origin(&landing.origin())
        .unwrap();
    let client = Client::test_ca_with_config(
        &pki.ca_pem,
        ClientConfig {
            redirects: policy,
            ..ClientConfig::default()
        },
    )
    .unwrap();

    let response = client
        .get(
            &origin.url,
            RequestOptions {
                headers: vec![
                    ("Authorization".to_owned(), "Bearer spike-secret".to_owned()),
                    ("Cookie".to_owned(), "session=spike".to_owned()),
                    ("X-Api-Key".to_owned(), "spike-key".to_owned()),
                    ("X-Probe".to_owned(), "present".to_owned()),
                ],
                ..options()
            },
        )
        .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(body_text(&response).unwrap(), "landing");

    let origin_requests = origin.captured();
    assert_eq!(origin_requests.len(), 1);
    assert_eq!(
        origin_requests[0].header("authorization"),
        Some("Bearer spike-secret")
    );
    assert_eq!(origin_requests[0].header("cookie"), Some("session=spike"));
    assert_eq!(origin_requests[0].header("x-api-key"), Some("spike-key"));
    assert_eq!(origin_requests[0].header("x-probe"), Some("present"));

    let landing_requests = landing.captured();
    assert_eq!(landing_requests.len(), 1);
    assert!(
        landing_requests[0].request_line.starts_with("GET "),
        "the redirect hop must stay a GET: {:?}",
        landing_requests[0].request_line
    );
    assert_eq!(
        landing_requests[0].header("authorization"),
        None,
        "Authorization must not be forwarded across origins: {:?}",
        landing_requests[0]
    );
    assert_eq!(
        landing_requests[0].header("cookie"),
        None,
        "Cookie must not be forwarded across a redirect: {:?}",
        landing_requests[0]
    );
    assert_eq!(
        landing_requests[0].header("x-probe"),
        None,
        "custom caller headers must not cross origins: {:?}",
        landing_requests[0]
    );
    assert_eq!(
        landing_requests[0].header("x-api-key"),
        None,
        "custom credential headers must not cross origins: {:?}",
        landing_requests[0]
    );
}

/// Characterization: credentials and response cookies are not retained
/// between independent requests issued through the same `Client`.
///
/// The server returns `Set-Cookie` on both replies and records every request
/// head. The second request deliberately sends no `headers`, so seeing no
/// `Cookie`/`Authorization` there proves the default client keeps no cookie jar
/// and no implicit credential store. The crate builds `ureq` without the
/// `cookies` feature and only enables its own jar through `ClientConfig`.
#[test]
fn independent_requests_do_not_retain_authorization_or_cookies() {
    let server = TlsServer::start(vec![
        Reply::BytesWithHeaders(b"first", &[("Set-Cookie", "session=server-set; Path=/")]),
        Reply::BytesWithHeaders(b"second", &[("Set-Cookie", "session=server-set; Path=/")]),
    ]);
    let client = server.client();

    client
        .get(
            &server.url,
            RequestOptions {
                headers: vec![
                    ("Authorization".to_owned(), "Bearer once".to_owned()),
                    ("Cookie".to_owned(), "session=client-sent".to_owned()),
                ],
                ..options()
            },
        )
        .unwrap();
    let second = client.get(&server.url, options()).unwrap();
    assert_eq!(body_text(&second).unwrap(), "second");

    let captured = server.captured();
    assert_eq!(captured.len(), 2);
    assert_eq!(captured[0].header("authorization"), Some("Bearer once"));
    assert_eq!(captured[0].header("cookie"), Some("session=client-sent"));
    assert_eq!(
        captured[1].header("authorization"),
        None,
        "credentials must be per-request, not stored: {:?}",
        captured[1]
    );
    assert_eq!(
        captured[1].header("cookie"),
        None,
        "a response Set-Cookie must not be replayed on a later request: {:?}",
        captured[1]
    );
}

#[test]
fn explicit_cookie_jar_reuses_cookies_within_one_client_only() {
    let server = TlsServer::start(vec![
        Reply::BytesWithHeaders(
            b"first",
            &[
                ("Set-Cookie", "session=abc; Path=/"),
                ("Set-Cookie", "theme=dark; Path=/"),
            ],
        ),
        Reply::Bytes(b"second"),
        Reply::Bytes(b"third"),
    ]);
    let config = ClientConfig {
        cookie_jar: true,
        ..ClientConfig::default()
    };
    let client = Client::test_ca_with_config(&server.ca_pem, config.clone()).unwrap();

    client.get(&server.url, options()).unwrap();
    client.get(&server.url, options()).unwrap();

    let isolated = Client::test_ca_with_config(&server.ca_pem, config).unwrap();
    isolated.get(&server.url, options()).unwrap();
    server.wait_for_requests(3);

    let captured = server.captured();
    assert_eq!(captured[0].header("cookie"), None);
    let mut pairs = captured[1]
        .header("cookie")
        .expect("the second request must carry the stored cookies")
        .split("; ")
        .collect::<Vec<_>>();
    pairs.sort_unstable();
    assert_eq!(pairs, ["session=abc", "theme=dark"]);
    assert_eq!(
        captured[2].header("cookie"),
        None,
        "a separate client must start with an empty jar: {:?}",
        captured[2]
    );
}

#[test]
fn cookie_jar_applies_domain_path_and_secure_rules() {
    let server = TlsServer::start(vec![
        Reply::BytesWithHeaders(
            b"set",
            &[
                ("Set-Cookie", "root=1; Path=/"),
                ("Set-Cookie", "scoped=2; Path=/private"),
                ("Set-Cookie", "secure=3; Secure; Path=/"),
                ("Set-Cookie", "foreign=4; Domain=example.com; Path=/"),
            ],
        ),
        Reply::Bytes(b"ok"),
        Reply::Bytes(b"nested"),
    ]);
    let client = Client::test_ca_with_config(
        &server.ca_pem,
        ClientConfig {
            cookie_jar: true,
            ..ClientConfig::default()
        },
    )
    .unwrap();
    let origin = server.origin();

    client.get(&format!("{origin}/ok"), options()).unwrap();
    client.get(&format!("{origin}/ok"), options()).unwrap();
    client
        .get(&format!("{origin}/private/child"), options())
        .unwrap();
    server.wait_for_requests(3);

    let captured = server.captured();
    let root_headers = captured[1].header("cookie").unwrap_or_default();
    assert!(root_headers.split("; ").any(|pair| pair == "root=1"));
    assert!(root_headers.split("; ").any(|pair| pair == "secure=3"));
    assert!(!root_headers.split("; ").any(|pair| pair == "scoped=2"));
    assert!(!root_headers.split("; ").any(|pair| pair == "foreign=4"));

    let private_headers = captured[2].header("cookie").unwrap_or_default();
    assert!(private_headers.split("; ").any(|pair| pair == "root=1"));
    assert!(private_headers.split("; ").any(|pair| pair == "secure=3"));
    assert!(private_headers.split("; ").any(|pair| pair == "scoped=2"));
    assert!(!private_headers.split("; ").any(|pair| pair == "foreign=4"));
}

#[test]
fn shared_suffix_list_preserves_upstream_cookie_scoping() {
    use cookie_store::{Cookie, CookieError, StoreAction};

    let mut reference = CookieStore::new_with_public_suffix(Some(public_suffix_list().clone()));
    let cases = [
        (
            "https://shop.example.com/",
            "com",
            "https://shop.example.com/",
            false,
            false,
        ),
        (
            "https://shop.example.com/",
            "example.com",
            "https://api.example.com/",
            true,
            true,
        ),
        (
            "https://shop.example.com/",
            "example.org",
            "https://shop.example.com/",
            false,
            false,
        ),
        (
            "https://shop.example.co.uk/",
            "co.uk",
            "https://shop.example.co.uk/",
            false,
            false,
        ),
        (
            "https://user.github.io/",
            "github.io",
            "https://user.github.io/",
            false,
            false,
        ),
        (
            "https://github.io/",
            "github.io",
            "https://user.github.io/",
            true,
            false,
        ),
        (
            "https://github.io/",
            "github.io",
            "https://github.io/",
            true,
            true,
        ),
        (
            "https://node.example.ck/",
            "example.ck",
            "https://node.example.ck/",
            false,
            false,
        ),
        (
            "https://www.ck/",
            "www.ck",
            "https://node.www.ck/",
            true,
            true,
        ),
    ];
    for (response_url, domain, next_url, accepted, sent) in cases {
        reference.clear();
        let response_url = Url::parse(response_url).unwrap();
        let next_url = Url::parse(next_url).unwrap();
        let header = format!("candidate=v; Domain={domain}; Path=/; Secure; HttpOnly");
        let mut store = ScopedCookieStore::default();
        let insert = Cookie::parse(header.clone(), &response_url)
            .and_then(|cookie| store.insert(cookie, &response_url));
        assert_eq!(
            insert,
            reference.parse(&header, &response_url),
            "{header} at {response_url}"
        );
        if accepted {
            assert_eq!(
                insert,
                Ok(StoreAction::Inserted),
                "{header} at {response_url}"
            );
        } else {
            assert!(
                matches!(
                    insert,
                    Err(CookieError::PublicSuffix | CookieError::DomainMismatch)
                ),
                "{header} at {response_url}: {insert:?}"
            );
        }
        let pairs = store.get_request_values(&next_url).collect::<Vec<_>>();
        assert_eq!(
            pairs,
            reference.get_request_values(&next_url).collect::<Vec<_>>()
        );
        assert_eq!(
            pairs,
            if sent {
                vec![("candidate", "v")]
            } else {
                vec![]
            }
        );
    }
}

#[test]
fn cross_origin_redirect_drops_explicit_credentials_but_keeps_scoped_jar_cookies() {
    let pki = TestPki::generate();
    let landing = TlsServer::start_with_pki(&pki, vec![Reply::Bytes(b"landing")]);
    let origin = TlsServer::start_with_pki(
        &pki,
        vec![Reply::RedirectWithHeaders(
            landing.url.clone(),
            &[("Set-Cookie", "jar=session; Path=/")],
        )],
    );
    let policy = RedirectPolicy::default()
        .allow_origin(&landing.origin())
        .unwrap();
    let client = Client::test_ca_with_config(
        &pki.ca_pem,
        ClientConfig {
            redirects: policy,
            cookie_jar: true,
            ..ClientConfig::default()
        },
    )
    .unwrap();

    client
        .get(
            &origin.url,
            RequestOptions {
                headers: vec![
                    ("Authorization".to_owned(), "Bearer secret".to_owned()),
                    ("Cookie".to_owned(), "manual=secret".to_owned()),
                ],
                ..options()
            },
        )
        .unwrap();
    origin.wait_for_requests(1);
    landing.wait_for_requests(1);

    let origin_requests = origin.captured();
    assert_eq!(
        origin_requests[0].header("authorization"),
        Some("Bearer secret")
    );
    assert_eq!(origin_requests[0].header("cookie"), Some("manual=secret"));

    let landing_requests = landing.captured();
    assert_eq!(landing_requests[0].header("authorization"), None);
    let cookies = landing_requests[0].header("cookie").unwrap_or_default();
    assert!(cookies.split("; ").any(|pair| pair == "jar=session"));
    assert!(!cookies.split("; ").any(|pair| pair == "manual=secret"));
}

/// Characterization: the documented hop policy is HTTPS-only plus a bounded
/// redirect count. This slice has no per-origin redirect allowlist; the
/// `https_only` flag refuses a plaintext downgrade and `max_redirects` bounds
/// the chain.
#[test]
fn redirect_policy_rejects_https_downgrade() {
    let server = TlsServer::start(vec![Reply::Redirect(
        "http://localhost:{PORT}/plain".to_owned(),
    )]);
    let error = server.client().get(&server.url, options()).unwrap_err();
    assert_eq!(error, HttpError::Protocol);
    server.wait_for_requests(1);
    assert_eq!(
        server.requests.load(Ordering::Relaxed),
        1,
        "the plaintext target must never receive a request"
    );
}

#[test]
fn redirect_policy_bounds_the_chain_at_max_redirects() {
    let server = TlsServer::start(vec![Reply::Redirect(
        "https://localhost:{PORT}/loop".to_owned(),
    )]);
    let error = server
        .client()
        .get(
            &server.url,
            RequestOptions {
                max_redirects: 1,
                ..options()
            },
        )
        .unwrap_err();
    assert_eq!(error, HttpError::Protocol);
    server.wait_for_requests(2);
    assert_eq!(
        server.requests.load(Ordering::Relaxed),
        2,
        "one followed redirect exactly; the next hop must be refused"
    );
}

/// The client owns one persistent `Agent`, so two sequential requests against a
/// keep-alive server reuse a single pooled TLS connection.
#[test]
fn client_reuses_one_pooled_connection() {
    let server = TlsServer::start_with_mode(
        &TestPki::generate(),
        vec![Reply::Bytes(b"one"), Reply::Bytes(b"two")],
        ConnectionMode::KeepAlive,
    );
    let client = server.client();
    let first = client.get(&server.url, options()).unwrap();
    let second = client.get(&server.url, options()).unwrap();
    assert_eq!(body_text(&first).unwrap(), "one");
    assert_eq!(body_text(&second).unwrap(), "two");
    server.wait_for_requests(2);
    assert_eq!(server.requests.load(Ordering::Relaxed), 2);
    assert_eq!(
        server.connections.load(Ordering::Relaxed),
        1,
        "the persistent agent must reuse the pooled connection"
    );
}

/// An explicit per-host idle limit of zero disables reuse without weakening any
/// other limit: both requests still succeed over fresh connections.
#[test]
fn per_host_idle_limit_zero_disables_reuse() {
    let pki = TestPki::generate();
    let server = TlsServer::start_with_mode(
        &pki,
        vec![Reply::Bytes(b"one"), Reply::Bytes(b"two")],
        ConnectionMode::KeepAlive,
    );
    let client = Client::test_ca_with_pool(
        &pki.ca_pem,
        PoolOptions {
            max_idle_connections_per_host: 0,
            ..PoolOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        body_text(&client.get(&server.url, options()).unwrap()).unwrap(),
        "one"
    );
    assert_eq!(
        body_text(&client.get(&server.url, options()).unwrap()).unwrap(),
        "two"
    );
    server.wait_for_requests(2);
    assert_eq!(
        server.connections.load(Ordering::Relaxed),
        2,
        "zero per-host idle capacity must force a fresh connection"
    );
}

/// `shutdown` interrupts a request blocked on a server that has not replied.
/// The server holds the response until released, and the per-request timeout is
/// five seconds, so only the shutdown can unblock the worker inside the test's
/// two-second receive window.
#[test]
fn shutdown_cancels_an_in_flight_request() {
    let release = Arc::new(AtomicBool::new(false));
    let server = TlsServer::start(vec![Reply::Hold(Arc::clone(&release))]);
    let client = server.client();
    let worker_client = client.clone();
    let url = server.url.clone();
    let (sender, receiver) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        let result = worker_client.get(
            &url,
            RequestOptions {
                timeout_ms: 5_000,
                ..options()
            },
        );
        let _ = sender.send(result);
    });

    server.wait_for_requests(1);
    client.shutdown();
    let result = receiver
        .recv_timeout(Duration::from_secs(2))
        .expect("shutdown must unblock an in-flight request before its timeout");
    assert_eq!(
        result,
        Err(HttpError::Cancelled),
        "an in-flight request interrupted by shutdown is cancellation"
    );
    release.store(true, Ordering::Relaxed);
    let _ = worker.join();
}

#[test]
fn shutdown_cancels_an_in_flight_request_and_clears_the_cookie_jar() {
    let release = Arc::new(AtomicBool::new(false));
    let server = TlsServer::start(vec![
        Reply::BytesWithHeaders(b"set", &[("Set-Cookie", "session=abc; Path=/")]),
        Reply::Hold(Arc::clone(&release)),
    ]);
    let client = Client::test_ca_with_config(
        &server.ca_pem,
        ClientConfig {
            cookie_jar: true,
            ..ClientConfig::default()
        },
    )
    .unwrap();
    client.get(&server.url, options()).unwrap();
    assert_eq!(client.stored_cookie_count(), 1);

    let worker_client = client.clone();
    let url = server.url.clone();
    let (sender, receiver) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        let result = worker_client.get(
            &url,
            RequestOptions {
                timeout_ms: 5_000,
                ..options()
            },
        );
        let _ = sender.send(result);
    });

    server.wait_for_requests(2);
    client.shutdown();
    let result = receiver
        .recv_timeout(Duration::from_secs(2))
        .expect("shutdown must unblock the in-flight request");
    assert_eq!(result, Err(HttpError::Cancelled));
    assert_eq!(client.stored_cookie_count(), 0);
    release.store(true, Ordering::Relaxed);
    let _ = worker.join();
}

/// `shutdown` also closes an idle pooled connection, and a request issued
/// afterwards fails closed instead of silently opening a new connection.
#[test]
fn shutdown_closes_idle_pool_and_refuses_new_requests() {
    let server = TlsServer::start_with_mode(
        &TestPki::generate(),
        vec![Reply::Bytes(b"one"), Reply::Bytes(b"two")],
        ConnectionMode::KeepAlive,
    );
    let client = server.client();
    assert_eq!(
        body_text(&client.get(&server.url, options()).unwrap()).unwrap(),
        "one"
    );
    assert_eq!(server.connections.load(Ordering::Relaxed), 1);

    client.shutdown();
    server.wait_for_closed(1);
    assert_eq!(
        server.closed.load(Ordering::Relaxed),
        1,
        "shutdown must close the idle pooled connection"
    );
    assert_eq!(
        client.get(&server.url, options()),
        Err(HttpError::Connect),
        "a shut-down client must fail closed"
    );
    assert_eq!(
        client.get_session(&server.url, options()),
        Err(HttpError::Cancelled),
        "a session operation accepted before close must resolve as cancelled"
    );
}

/// Per-request redirect and body limits are applied at request scope, so one
/// call cannot permanently change the client's behavior for the next call.
#[test]
fn per_request_limits_do_not_stick_across_calls() {
    let pki = TestPki::generate();
    let landing = TlsServer::start_with_pki(&pki, vec![Reply::Bytes(b"landing")]);
    let origin = TlsServer::start_with_pki(&pki, vec![Reply::Redirect(landing.url.clone())]);
    let policy = RedirectPolicy::default()
        .allow_origin(&landing.origin())
        .unwrap();
    let client = Client::test_ca_with_config(
        &pki.ca_pem,
        ClientConfig {
            redirects: policy,
            ..ClientConfig::default()
        },
    )
    .unwrap();

    let unfollowed = client
        .get(
            &origin.url,
            RequestOptions {
                max_redirects: 0,
                ..options()
            },
        )
        .unwrap();
    assert_eq!(unfollowed.status, 302);
    let followed = client.get(&origin.url, options()).unwrap();
    assert_eq!(followed.status, 200);
    assert_eq!(body_text(&followed).unwrap(), "landing");

    let body_server = TlsServer::start(vec![
        Reply::Bytes(&[b'x'; 2048]),
        Reply::Bytes(&[b'x'; 2048]),
    ]);
    let body_client = body_server.client();
    assert_eq!(
        body_client.get(
            &body_server.url,
            RequestOptions {
                max_body_bytes: 1024,
                ..options()
            }
        ),
        Err(HttpError::BodyLimit)
    );
    assert_eq!(
        body_client
            .get(
                &body_server.url,
                RequestOptions {
                    max_body_bytes: 4096,
                    ..options()
                }
            )
            .unwrap()
            .body
            .len(),
        2048
    );
}

/// Same-origin redirects are implicit (no allowlist entry needed) and relative
/// `Location` values resolve against the current URL. Credentials stay on their
/// own origin.
#[test]
fn same_origin_relative_redirect_keeps_credentials() {
    let server = TlsServer::start(vec![
        Reply::Redirect("/final".to_owned()),
        Reply::Bytes(b"final"),
    ]);
    let client = server.client();
    let response = client
        .get(
            &server.url,
            RequestOptions {
                headers: vec![
                    ("Authorization".to_owned(), "Bearer same-origin".to_owned()),
                    ("Cookie".to_owned(), "session=same-origin".to_owned()),
                    ("X-Api-Key".to_owned(), "same-origin-key".to_owned()),
                    ("X-Probe".to_owned(), "ok".to_owned()),
                ],
                ..options()
            },
        )
        .unwrap_or_else(|error| {
            panic!(
                "same-origin redirect failed: {error:?}; captured={:?}",
                server.captured()
            )
        });
    assert_eq!(response.status, 200);
    assert_eq!(body_text(&response).unwrap(), "final");
    server.wait_for_requests(2);
    let captured = server.captured();
    assert_eq!(captured.len(), 2);
    assert!(
        captured[1].request_line.starts_with("GET /final "),
        "relative Location resolved wrong: {:?}",
        captured[1].request_line
    );
    assert_eq!(
        captured[1].header("authorization"),
        Some("Bearer same-origin")
    );
    assert_eq!(captured[1].header("cookie"), Some("session=same-origin"));
    assert_eq!(captured[1].header("x-api-key"), Some("same-origin-key"));
    assert_eq!(captured[1].header("x-probe"), Some("ok"));
}

/// A path-relative `Location` with dot segments is merged and normalized before
/// the origin check, so the request goes to the canonical target.
#[test]
fn path_relative_redirect_is_normalized() {
    let server = TlsServer::start(vec![
        Reply::Redirect("../final".to_owned()),
        Reply::Bytes(b"final"),
    ]);
    let response = server.client().get(&server.url, options()).unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(body_text(&response).unwrap(), "final");
    server.wait_for_requests(2);
    let captured = server.captured();
    assert!(
        captured[1].request_line.starts_with("GET /final "),
        "dot segments not normalized: {:?}",
        captured[1].request_line
    );
}

/// A cross-origin target that is not on the allowlist is refused before the
/// second server is contacted: zero connections, zero requests.
#[test]
fn off_list_redirect_is_refused_before_contact() {
    let pki = TestPki::generate();
    let landing = TlsServer::start_with_pki(&pki, vec![Reply::Bytes(b"never")]);
    let origin = TlsServer::start_with_pki(&pki, vec![Reply::Redirect(landing.url.clone())]);
    let client = pki.client();

    let error = client.get(&origin.url, options()).unwrap_err();
    assert_eq!(error, HttpError::Denied);
    origin.wait_for_requests(1);
    assert_eq!(origin.requests.load(Ordering::Relaxed), 1);
    assert_eq!(
        landing.requests.load(Ordering::Relaxed),
        0,
        "off-list target must not receive a request"
    );
    assert_eq!(
        landing.connections.load(Ordering::Relaxed),
        0,
        "off-list target must not even see a TCP connection"
    );
}

#[test]
fn redirect_origin_policy_rejects_malformed_or_oversized_origins() {
    for invalid in [
        "",
        "not a url",
        "http://example.com",
        "https://example.com/path",
        "https://example.com?query=1",
        "https://example.com#fragment",
        "https://user:secret@example.com",
        "https://",
    ] {
        assert!(
            RedirectPolicy::default().allow_origin(invalid).is_err(),
            "accepted invalid origin {invalid:?}"
        );
    }

    let oversized = format!("https://{}.example", "a".repeat(MAX_ORIGIN_BYTES));
    assert!(RedirectPolicy::default().allow_origin(&oversized).is_err());

    let mut policy = RedirectPolicy::default();
    for index in 0..MAX_REDIRECT_ORIGINS {
        policy = policy
            .allow_origin(&format!("https://origin{index}.example"))
            .unwrap();
    }
    assert_eq!(policy.len(), MAX_REDIRECT_ORIGINS);
    assert!(
        policy
            .clone()
            .allow_origin("https://one-more.example")
            .is_err()
    );

    let canonical = RedirectPolicy::default()
        .allow_origin("https://EXAMPLE.com:443")
        .unwrap();
    assert_eq!(canonical.origins(), vec!["https://example.com".to_owned()]);
}

#[test]
fn max_redirects_is_hard_capped_at_twenty() {
    let server = TlsServer::start(vec![Reply::Bytes(b"never")]);
    let error = server
        .client()
        .get(
            &server.url,
            RequestOptions {
                max_redirects: MAX_REDIRECTS + 1,
                ..options()
            },
        )
        .unwrap_err();
    assert_eq!(error, HttpError::InvalidUrl);
    assert_eq!(
        server.requests.load(Ordering::Relaxed),
        0,
        "the cap is validated before any socket opens"
    );
}

#[test]
fn redirect_admission_is_initial_same_origin_or_allowlisted() {
    let initial = Origin::parse_config("https://home.example").unwrap();
    let equivalent = Origin::parse_config("https://HOME.example:443").unwrap();
    let middle = Origin::parse_config("https://middle.example").unwrap();
    let other = Origin::parse_config("https://other.example").unwrap();
    let policy = RedirectPolicy::default()
        .allow_origin("https://middle.example")
        .unwrap();
    assert_eq!(initial, equivalent, "default port and host case normalize");
    assert!(
        crate::redirect_target_is_admitted(&policy, &initial, &middle, &initial),
        "the initial origin is implicitly admitted"
    );
    assert!(
        crate::redirect_target_is_admitted(&policy, &initial, &middle, &middle),
        "same-origin hops are implicitly admitted"
    );
    assert!(
        crate::redirect_target_is_admitted(&policy, &initial, &initial, &middle),
        "an allowlisted origin is admitted"
    );
    assert!(
        !crate::redirect_target_is_admitted(&policy, &initial, &middle, &other),
        "an off-list origin is refused"
    );
}

#[test]
fn duplicate_location_headers_are_rejected() {
    let server = TlsServer::start(vec![Reply::DuplicateRedirect(
        "/first".to_owned(),
        "/second".to_owned(),
    )]);
    let error = server.client().get(&server.url, options()).unwrap_err();
    assert_eq!(error, HttpError::Protocol);
    server.wait_for_requests(1);
    assert_eq!(server.requests.load(Ordering::Relaxed), 1);
    assert_eq!(
        server.connections.load(Ordering::Relaxed),
        1,
        "an ambiguous redirect must not open a second connection"
    );
}

/// A failed redirect-body discard (here the body exceeds the per-request body
/// limit) must surface instead of being treated as success and followed.
#[test]
fn redirect_body_errors_are_not_ignored() {
    let server = TlsServer::start(vec![Reply::RedirectWithBody(
        "/next".to_owned(),
        &[b'x'; 2048],
    )]);
    let error = server.client().get(&server.url, options()).unwrap_err();
    assert_eq!(error, HttpError::BodyLimit);
    server.wait_for_requests(1);
    assert_eq!(
        server.requests.load(Ordering::Relaxed),
        1,
        "no next hop after a failed redirect-body discard"
    );
}

#[test]
fn only_standard_redirect_codes_are_followed() {
    let unfollowed = TlsServer::start(vec![Reply::StatusWithLocation(300, "/next".to_owned())]);
    let response = unfollowed.client().get(&unfollowed.url, options()).unwrap();
    assert_eq!(response.status, 300);
    unfollowed.wait_for_requests(1);
    assert_eq!(
        unfollowed.requests.load(Ordering::Relaxed),
        1,
        "300 is returned as a final response"
    );

    let followed = TlsServer::start(vec![
        Reply::StatusWithLocation(308, "/next".to_owned()),
        Reply::Bytes(b"next"),
    ]);
    let response = followed.client().get(&followed.url, options()).unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(body_text(&response).unwrap(), "next");
    followed.wait_for_requests(2);
    assert_eq!(
        followed.requests.load(Ordering::Relaxed),
        2,
        "308 is followed"
    );
}

#[test]
fn application_methods_send_the_intended_bytes() {
    let server = TlsServer::start(vec![Reply::Bytes(b"reply")]);
    let client = server.client();
    let cases: &[(HttpMethod, &str, &[u8])] = &[
        (HttpMethod::Get, "GET", b""),
        (HttpMethod::Head, "HEAD", b""),
        (HttpMethod::Post, "POST", &[0, 0xff, b'\n']),
        (HttpMethod::Post, "POST", b""),
        (HttpMethod::Put, "PUT", b"put"),
        (HttpMethod::Patch, "PATCH", b"patch"),
        (HttpMethod::Delete, "DELETE", b"delete"),
        (HttpMethod::Options, "OPTIONS", b""),
    ];
    for &(method, _, body) in cases {
        let response = client
            .request(
                Request {
                    method,
                    url: &server.url,
                    body,
                },
                options(),
                false,
                &|| true,
            )
            .unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.url, server.url);
        if method == HttpMethod::Head {
            assert!(response.body.is_empty());
            assert!(
                response
                    .headers
                    .contains(&("content-length".into(), "5".into()))
            );
        } else {
            assert_eq!(response.body, b"reply");
        }
    }
    let requests = server.captured.lock().unwrap();
    assert_eq!(requests.len(), cases.len());
    for (request, (method, name, body)) in requests.iter().zip(cases) {
        assert_eq!(request.request_line, format!("{name} /ok HTTP/1.1"));
        assert_eq!(&request.body, body);
        if matches!(method, HttpMethod::Get | HttpMethod::Head) {
            assert!(request.header("Content-Length").is_none());
        } else if *method == HttpMethod::Post && body.is_empty() {
            assert_eq!(request.header("Content-Length"), Some("0"));
        }
    }
}

#[test]
fn transport_output_buffer_preserves_large_requests() {
    let server = TlsServer::start(vec![Reply::Bytes(b"ok")]);
    let origin = server.origin();
    let url = format!(
        "{}/{}",
        origin,
        "p".repeat(scatto_abi::HTTP_MAX_URL_BYTES - origin.len() - 1)
    );
    let body: Vec<_> = (0..scatto_abi::HTTP_MAX_UPLOAD_BYTES)
        .map(|index| (index % 251) as u8)
        .collect();
    let header_limit = scatto_abi::HTTP_MAX_HEADER_VALUE_BYTES;
    let first_cookie = format!("a={}", "x".repeat(header_limit - 2));
    let second_cookie = format!("b={}", "y".repeat(header_limit - 4));
    let large_header = "z".repeat(header_limit);
    let response = server
        .client()
        .request(
            Request {
                method: HttpMethod::Post,
                url: &url,
                body: &body,
            },
            RequestOptions {
                headers: vec![
                    ("Cookie".to_owned(), first_cookie.clone()),
                    ("Cookie".to_owned(), second_cookie.clone()),
                    ("X-Large".to_owned(), large_header.clone()),
                ],
                ..options()
            },
            false,
            &|| true,
        )
        .unwrap();
    assert_eq!(response.body, b"ok");
    let captured = server.captured();
    let request = &captured[0];
    let cookies = format!("{first_cookie}; {second_cookie}");
    assert_eq!(
        cookies.len(),
        scatto_abi::HTTP_MAX_SESSION_COOKIE_HEADER_BYTES
    );
    assert_eq!(
        request.request_line,
        format!("POST {} HTTP/1.1", &url[origin.len()..])
    );
    assert_eq!(request.header("Cookie"), Some(cookies.as_str()));
    assert_eq!(request.header("X-Large"), Some(large_header.as_str()));
    assert_eq!(request.body, body);
}

#[test]
fn gzip_is_decoded_with_the_same_limit_for_buffered_and_streamed_responses() {
    const GZIP: &[u8] = &[
        31, 139, 8, 0, 0, 0, 0, 0, 2, 255, 171, 170, 26, 5, 163, 96, 20, 140, 130, 81, 48, 10, 70,
        193, 72, 3, 0, 22, 64, 39, 13, 0, 8, 0, 0,
    ];
    let server = TlsServer::start(vec![Reply::BytesWithHeaders(
        GZIP,
        &[("Content-Encoding", "gzip")],
    )]);
    let client = server.client();
    assert_eq!(
        client.get(&server.url, options()),
        Err(HttpError::BodyLimit)
    );
    let mut stream = client
        .stream_client()
        .get(&server.url, options())
        .unwrap()
        .body;
    let first = stream.next_chunk(1024).unwrap().unwrap();
    assert_eq!(first, vec![b'z'; 1024]);
    assert_eq!(stream.next_chunk(1024), Err(HttpError::BodyLimit));
    let mut request_options = options();
    request_options.max_body_bytes = 2048;
    let response = client.get(&server.url, request_options).unwrap();
    assert_eq!(response.body, vec![b'z'; 2048]);
    assert_eq!(server.captured()[0].header("accept-encoding"), Some("gzip"));
}

#[test]
fn cookie_snapshot_rejects_bad_input_without_replacing_live_state() {
    let source = Client::with_config(ClientConfig {
        cookie_jar: true,
        ..ClientConfig::default()
    })
    .unwrap();
    let target = Client::with_config(ClientConfig {
        cookie_jar: true,
        ..ClientConfig::default()
    })
    .unwrap();
    let url = Url::parse("https://example.com/private/feed").unwrap();
    let source_jar = source.cookie_jar.as_ref().unwrap();
    store_cookie_values(
        source_jar,
        &url,
        vec![RawCookie::parse("session=fixture; Path=/private; Secure; HttpOnly").unwrap()],
    )
    .unwrap();
    let snapshot = source.cookie_snapshot().unwrap();
    source.shutdown();
    target.restore_cookies(&snapshot).unwrap();
    let malformed = std::str::from_utf8(&snapshot)
        .unwrap()
        .replace("HostOnly", "Suffix")
        .replace("example.com", "com");
    assert_eq!(
        target.restore_cookies(malformed.as_bytes()),
        Err(HttpError::Protocol)
    );
    assert_eq!(
        cookie_header_for_request(&target.cookie_jar, url.as_str())
            .unwrap()
            .as_deref(),
        Some("session=fixture")
    );
    for wrong_scope in [
        "https://sub.example.com/private/feed",
        "https://example.com/public",
    ] {
        assert_eq!(
            cookie_header_for_request(&target.cookie_jar, wrong_scope),
            Ok(None)
        );
    }
}

#[test]
fn upload_limit_and_no_body_methods_fail_before_dispatch() {
    let server = TlsServer::start(vec![Reply::Bytes(b"unused")]);
    let client = server.client();
    let oversized = vec![0; scatto_abi::HTTP_MAX_UPLOAD_BYTES + 1];
    let request = |method, body| Request {
        method,
        url: &server.url,
        body,
    };
    assert_eq!(
        client.request(
            request(HttpMethod::Post, &oversized),
            options(),
            false,
            &|| true
        ),
        Err(HttpError::BodyLimit)
    );
    for method in [HttpMethod::Get, HttpMethod::Head] {
        assert_eq!(
            client.request(request(method, b"data"), options(), false, &|| true),
            Err(HttpError::Protocol)
        );
    }
    assert!(server.captured.lock().unwrap().is_empty());
}

#[test]
fn post_redirects_change_or_preserve_method_and_body() {
    for status in [301, 302, 303, 307, 308] {
        let server = TlsServer::start(vec![
            Reply::StatusWithLocation(status, "new/../next?x=1#fragment".into()),
            Reply::Bytes(b"final"),
        ]);
        let request = Request {
            method: HttpMethod::Post,
            url: &server.url,
            body: b"q=one",
        };
        let mut options = options();
        options.headers.push((
            "Content-Type".into(),
            "application/x-www-form-urlencoded".into(),
        ));
        let response = server
            .client()
            .request(request, options, false, &|| true)
            .unwrap();
        assert!(response.url.ends_with("/next?x=1"));
        let requests = server.captured.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].body, b"q=one");
        let rewritten = status <= 303;
        assert_eq!(
            requests[1].request_line,
            if rewritten {
                "GET /next?x=1 HTTP/1.1"
            } else {
                "POST /next?x=1 HTTP/1.1"
            }
        );
        if rewritten {
            assert!(requests[1].body.is_empty());
            assert!(requests[1].header("Content-Type").is_none());
        } else {
            assert_eq!(requests[1].body, b"q=one");
            assert!(requests[1].header("Content-Type").is_some());
        }
    }
}

#[test]
fn allowlisted_origin_cannot_receive_an_implicitly_replayed_upload() {
    let pki = TestPki::generate();
    let target = TlsServer::start_with_pki(&pki, vec![Reply::Bytes(b"target")]);
    let origin = target.url.strip_suffix("/ok").unwrap();
    let redirect = TlsServer::start_with_pki(
        &pki,
        vec![
            Reply::StatusWithLocation(307, target.url.clone()),
            Reply::StatusWithLocation(303, target.url.clone()),
        ],
    );
    let client = Client::test_ca_with_config(
        &pki.ca_pem,
        ClientConfig {
            redirects: RedirectPolicy::new().allow_origin(origin).unwrap(),
            ..ClientConfig::default()
        },
    )
    .unwrap();
    let request = Request {
        method: HttpMethod::Post,
        url: &redirect.url,
        body: b"opaque",
    };
    let mut options = options();
    options
        .headers
        .push(("Authorization".into(), "Bearer synthetic".into()));
    assert_eq!(
        client.request(request, options.clone(), false, &|| true),
        Err(HttpError::Denied)
    );
    assert!(target.captured.lock().unwrap().is_empty());
    assert_eq!(
        client
            .request(request, options, false, &|| true)
            .unwrap()
            .status,
        200
    );
    let requests = target.captured.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].request_line, "GET /ok HTTP/1.1");
    assert!(requests[0].body.is_empty());
    assert!(requests[0].header("Authorization").is_none());
}
