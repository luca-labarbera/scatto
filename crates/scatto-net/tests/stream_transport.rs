#![cfg(feature = "test-support")]

use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rcgen::{CertifiedKey, generate_simple_self_signed};
use rustls::pki_types::PrivateKeyDer;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use scatto_net::{
    Client, ClientConfig, HttpError, MAX_STREAM_CHUNK_BYTES, RedirectPolicy, RequestOptions,
    body_text,
};

const DEADLINE: Duration = Duration::from_secs(3);
const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(1);
const FIRST_CHUNK: &[u8] = b"abcd";
const SECOND_CHUNK: &[u8] = b"efgh";

struct TestPki {
    cert_der: rustls::pki_types::CertificateDer<'static>,
    key_der: PrivateKeyDer<'static>,
    ca_pem: Vec<u8>,
}

impl TestPki {
    fn generate() -> Self {
        let CertifiedKey { cert, signing_key } =
            generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
        Self {
            cert_der: cert.der().clone(),
            key_der: PrivateKeyDer::Pkcs8(signing_key.serialize_der().into()),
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

    fn client(&self, config: ClientConfig) -> Client {
        Client::test_ca_with_config(&self.ca_pem, config).unwrap()
    }
}

fn options(max_body_bytes: usize) -> RequestOptions {
    RequestOptions {
        timeout_ms: 5_000,
        max_body_bytes,
        ..RequestOptions::default()
    }
}

fn read_request_head(tls: &mut StreamOwned<ServerConnection, TcpStream>) -> io::Result<String> {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 1024];
    loop {
        if request.windows(4).any(|window| window == b"\r\n\r\n") {
            return Ok(String::from_utf8_lossy(&request).into_owned());
        }
        let read = tls.read(&mut buffer)?;
        if read == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        request.extend_from_slice(&buffer[..read]);
    }
}

fn header<'a>(request: &'a str, name: &str) -> Option<&'a str> {
    request.lines().skip(1).find_map(|line| {
        let (candidate, value) = line.split_once(':')?;
        candidate.eq_ignore_ascii_case(name).then_some(value.trim())
    })
}

fn write_chunk(tls: &mut StreamOwned<ServerConnection, TcpStream>, chunk: &[u8]) -> io::Result<()> {
    write!(tls, "{:X}\r\n", chunk.len())?;
    tls.write_all(chunk)?;
    tls.write_all(b"\r\n")?;
    tls.flush()
}

struct SingleServer {
    url: String,
    origin: String,
    captured: Receiver<String>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl SingleServer {
    fn start(pki: &TestPki, reply: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server_config = pki.server_config();
        let (captured_tx, captured_rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(DEADLINE)).unwrap();
            stream.set_write_timeout(Some(DEADLINE)).unwrap();
            let mut tls = StreamOwned::new(ServerConnection::new(server_config).unwrap(), stream);
            let request = read_request_head(&mut tls).unwrap();
            let _ = captured_tx.send(request);
            tls.write_all(&reply).unwrap();
            tls.flush().unwrap();
        });
        Self {
            url: format!("https://localhost:{port}/request"),
            origin: format!("https://localhost:{port}"),
            captured: captured_rx,
            handle: Some(handle),
            port,
        }
    }

    fn finish(&mut self) -> String {
        self.handle
            .take()
            .expect("server already joined")
            .join()
            .unwrap();
        self.captured
            .recv_timeout(DEADLINE)
            .expect("captured request before deadline")
    }
}

impl Drop for SingleServer {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = TcpStream::connect(("127.0.0.1", self.port));
            let _ = handle.join();
        }
    }
}

struct PullServer {
    seed_url: String,
    stream_url: String,
    ca_pem: Vec<u8>,
    release: Option<Sender<()>>,
    captured: Receiver<Vec<String>>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl PullServer {
    fn start() -> Self {
        let pki = TestPki::generate();
        let server_config = pki.server_config();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (release_tx, release_rx) = mpsc::channel();
        let (captured_tx, captured_rx) = mpsc::channel();

        let handle = thread::spawn(move || {
            let mut captured = Vec::new();

            let (seed_stream, _) = listener.accept().unwrap();
            seed_stream.set_read_timeout(Some(DEADLINE)).unwrap();
            seed_stream.set_write_timeout(Some(DEADLINE)).unwrap();
            let mut seed = StreamOwned::new(
                ServerConnection::new(Arc::clone(&server_config)).unwrap(),
                seed_stream,
            );
            captured.push(read_request_head(&mut seed).unwrap());
            seed.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nSet-Cookie: session=shared; Path=/\r\nConnection: close\r\n\r\nseed",
            )
            .unwrap();
            seed.flush().unwrap();

            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(DEADLINE)).unwrap();
            stream.set_write_timeout(Some(DEADLINE)).unwrap();
            let mut tls = StreamOwned::new(ServerConnection::new(server_config).unwrap(), stream);
            captured.push(read_request_head(&mut tls).unwrap());
            tls.write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nX-Stream: yes\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
            write_chunk(&mut tls, FIRST_CHUNK).unwrap();

            if release_rx.recv_timeout(DEADLINE).is_ok() {
                write_chunk(&mut tls, SECOND_CHUNK).unwrap();
                tls.write_all(b"0\r\n\r\n").unwrap();
                tls.flush().unwrap();
            }
            let _ = captured_tx.send(captured);
        });

        Self {
            seed_url: format!("https://localhost:{port}/seed"),
            stream_url: format!("https://localhost:{port}/stream"),
            ca_pem: pki.ca_pem,
            release: Some(release_tx),
            captured: captured_rx,
            handle: Some(handle),
            port,
        }
    }

    fn client(&self) -> Client {
        Client::test_ca_with_config(
            &self.ca_pem,
            ClientConfig {
                cookie_jar: true,
                ..ClientConfig::default()
            },
        )
        .unwrap()
    }

    fn release_remainder(&mut self) {
        if let Some(sender) = self.release.take() {
            sender.send(()).unwrap();
        }
    }

    fn finish(&mut self) -> Vec<String> {
        self.release_remainder();
        self.handle
            .take()
            .expect("server already joined")
            .join()
            .unwrap();
        self.captured
            .recv_timeout(DEADLINE)
            .expect("captured requests before deadline")
    }
}

impl Drop for PullServer {
    fn drop(&mut self) {
        self.release_remainder();
        if let Some(handle) = self.handle.take() {
            let _ = TcpStream::connect(("127.0.0.1", self.port));
            let _ = handle.join();
        }
    }
}

#[test]
fn stream_pull_is_incremental_and_eof_is_stable() {
    let mut server = PullServer::start();
    let client = server.client();
    assert_eq!(
        body_text(&client.get(&server.seed_url, options(16)).unwrap()).unwrap(),
        "seed"
    );

    let started = Instant::now();
    let mut response = client
        .stream_client()
        .get(&server.stream_url, options(64))
        .unwrap();
    assert!(
        started.elapsed() < DEADLINE,
        "stream request must return after headers, not after the full body"
    );
    assert_eq!(response.status, 200);
    assert!(
        response
            .headers
            .iter()
            .any(|(name, value)| name == "x-stream" && value == "yes")
    );
    assert_eq!(
        response.body.next_chunk(FIRST_CHUNK.len()).unwrap(),
        Some(FIRST_CHUNK.to_vec())
    );

    server.release_remainder();
    assert_eq!(
        response.body.next_chunk(SECOND_CHUNK.len()).unwrap(),
        Some(SECOND_CHUNK.to_vec())
    );
    assert_eq!(response.body.next_chunk(1).unwrap(), None);
    assert_eq!(response.body.next_chunk(1).unwrap(), None);

    let captured = server.finish();
    assert_eq!(captured.len(), 2);
    assert_eq!(
        header(&captured[1], "cookie"),
        Some("session=shared"),
        "the stream client must use the parent session cookie jar"
    );
}

#[test]
fn stream_limit_is_cumulative_and_chunk_size_is_bounded() {
    let pki = TestPki::generate();
    let mut server = SingleServer::start(
        &pki,
        b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\n123456".to_vec(),
    );
    let client = pki.client(ClientConfig::default());
    let mut response = client.stream_client().get(&server.url, options(4)).unwrap();

    assert_eq!(response.body.next_chunk(0), Err(HttpError::Protocol));
    assert_eq!(
        response.body.next_chunk(MAX_STREAM_CHUNK_BYTES + 1),
        Err(HttpError::Protocol)
    );
    assert_eq!(response.body.next_chunk(2).unwrap(), Some(b"12".to_vec()));
    assert_eq!(response.body.next_chunk(2).unwrap(), Some(b"34".to_vec()));
    assert_eq!(response.body.next_chunk(2), Err(HttpError::BodyLimit));
    assert_eq!(response.body.next_chunk(2), Err(HttpError::BodyLimit));
    server.finish();
}

#[test]
fn exact_body_limit_keeps_eof_stable() {
    let pki = TestPki::generate();
    let mut server = SingleServer::start(
        &pki,
        b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n1234".to_vec(),
    );
    let client = pki.client(ClientConfig::default());
    let mut response = client.stream_client().get(&server.url, options(4)).unwrap();

    assert_eq!(response.body.next_chunk(2).unwrap(), Some(b"12".to_vec()));
    assert_eq!(response.body.next_chunk(2).unwrap(), Some(b"34".to_vec()));
    assert_eq!(response.body.next_chunk(2).unwrap(), None);
    assert_eq!(response.body.next_chunk(2).unwrap(), None);
    server.finish();
}

#[test]
fn stream_redirect_policy_is_shared_with_the_parent() {
    let pki = TestPki::generate();
    let mut landing = SingleServer::start(
        &pki,
        b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nlanded".to_vec(),
    );
    let mut origin = {
        let reply = format!(
            "HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            landing.url
        );
        SingleServer::start(&pki, reply.into_bytes())
    };
    let client = pki.client(ClientConfig {
        redirects: RedirectPolicy::default()
            .allow_origin(&landing.origin)
            .unwrap(),
        ..ClientConfig::default()
    });

    let mut response = client
        .stream_client()
        .get(&origin.url, options(32))
        .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(
        response.body.next_chunk(16).unwrap(),
        Some(b"landed".to_vec())
    );
    assert_eq!(response.body.next_chunk(1).unwrap(), None);
    origin.finish();
    landing.finish();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PeerOutcome {
    Closed,
    StillOpen,
    UnexpectedBytes,
}

struct ShutdownServer {
    url: String,
    ca_pem: Vec<u8>,
    force_close: Arc<AtomicBool>,
    captured: Receiver<Vec<String>>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl ShutdownServer {
    fn start() -> Self {
        let pki = TestPki::generate();
        let server_config = pki.server_config();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let force_close = Arc::new(AtomicBool::new(false));
        let server_force_close = Arc::clone(&force_close);
        let (captured_tx, captured_rx) = mpsc::channel();

        let handle = thread::spawn(move || {
            let mut captured = Vec::new();

            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(DEADLINE)).unwrap();
            stream.set_write_timeout(Some(DEADLINE)).unwrap();
            let mut stalled = StreamOwned::new(
                ServerConnection::new(Arc::clone(&server_config)).unwrap(),
                stream,
            );
            captured.push(read_request_head(&mut stalled).unwrap());
            stalled
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
            write_chunk(&mut stalled, b"a").unwrap();
            stalled.get_ref().set_nonblocking(true).unwrap();
            let _ = wait_for_peer_close(&stalled, &server_force_close);
            drop(stalled);

            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(DEADLINE)).unwrap();
            stream.set_write_timeout(Some(DEADLINE)).unwrap();
            let mut parent =
                StreamOwned::new(ServerConnection::new(server_config).unwrap(), stream);
            captured.push(read_request_head(&mut parent).unwrap());
            parent
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nparent-ok",
                )
                .unwrap();
            parent.flush().unwrap();
            let _ = captured_tx.send(captured);
        });

        Self {
            url: format!("https://localhost:{port}/stream"),
            ca_pem: pki.ca_pem,
            force_close,
            captured: captured_rx,
            handle: Some(handle),
            port,
        }
    }

    fn client(&self) -> Client {
        Client::test_ca_with_config(&self.ca_pem, ClientConfig::default()).unwrap()
    }

    fn finish(&mut self) -> Vec<String> {
        self.handle
            .take()
            .expect("server already joined")
            .join()
            .unwrap();
        self.captured
            .recv_timeout(DEADLINE)
            .expect("captured requests before deadline")
    }
}

impl Drop for ShutdownServer {
    fn drop(&mut self) {
        self.force_close.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = TcpStream::connect(("127.0.0.1", self.port));
            let _ = handle.join();
        }
    }
}

fn wait_for_peer_close(
    tls: &StreamOwned<ServerConnection, TcpStream>,
    force_close: &AtomicBool,
) -> PeerOutcome {
    let started = Instant::now();
    let mut byte = [0_u8; 1];
    loop {
        if force_close.load(Ordering::Acquire) || started.elapsed() >= DEADLINE {
            return PeerOutcome::StillOpen;
        }
        match tls.get_ref().read(&mut byte) {
            Ok(0) => return PeerOutcome::Closed,
            Ok(_) => return PeerOutcome::UnexpectedBytes,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::BrokenPipe
                ) =>
            {
                return PeerOutcome::Closed;
            }
            Err(error) => panic!("unexpected peer-close probe error: {error}"),
        }
    }
}

#[test]
fn stream_shutdown_interrupts_blocked_read_and_parent_stays_usable() {
    let mut server = ShutdownServer::start();
    let parent = server.client();
    let stream = parent.stream_client();
    let mut response = stream.get(&server.url, options(16)).unwrap();
    assert_eq!(response.body.next_chunk(1).unwrap(), Some(b"a".to_vec()));

    let mut body = response.body;
    let (result_tx, result_rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        let _ = result_tx.send(body.next_chunk(1));
    });
    thread::sleep(Duration::from_millis(25));

    let started = Instant::now();
    stream.shutdown();
    let read_result = result_rx
        .recv_timeout(SHUTDOWN_DEADLINE)
        .expect("shutdown must interrupt the blocked stream read");
    assert!(
        started.elapsed() < SHUTDOWN_DEADLINE,
        "stream shutdown exceeded its deadline"
    );
    assert_eq!(read_result, Err(HttpError::Cancelled));
    reader.join().unwrap();

    let parent_response = parent.get(&server.url, options(16)).unwrap();
    assert_eq!(body_text(&parent_response).unwrap(), "parent-ok");
    let captured = server.finish();
    assert_eq!(captured.len(), 2);
}
