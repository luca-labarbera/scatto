use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rcgen::{CertifiedKey, generate_simple_self_signed};
use rustls::pki_types::PrivateKeyDer;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use ureq::Agent;
use ureq::tls::{Certificate, RootCerts, TlsConfig};

const SERVER_DEADLINE: Duration = Duration::from_secs(3);
const SHUTDOWN_DEADLINE: Duration = Duration::from_millis(1_000);
const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PeerOutcome {
    Closed,
    StillOpen,
    UnexpectedClientBytes,
}

#[derive(Default, Clone)]
struct LiveThreads(Arc<AtomicUsize>);

impl LiveThreads {
    fn enter(&self) -> ThreadLease {
        self.0.fetch_add(1, Ordering::SeqCst);
        ThreadLease(Arc::clone(&self.0))
    }

    fn count(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

struct ThreadLease(Arc<AtomicUsize>);

impl Drop for ThreadLease {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct StalledBodyServer {
    url: String,
    ca_pem: Vec<u8>,
    force_close: Arc<AtomicBool>,
    outcome: Receiver<PeerOutcome>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl StalledBodyServer {
    fn start(live_threads: LiveThreads) -> Self {
        let CertifiedKey { cert, signing_key } =
            generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
        let cert_der = cert.der().clone();
        let key_der = PrivateKeyDer::Pkcs8(signing_key.serialize_der().into());
        let ca_pem = cert.pem().into_bytes();
        let server_config = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert_der], key_der)
            .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let force_close = Arc::new(AtomicBool::new(false));
        let server_force_close = Arc::clone(&force_close);
        let (outcome_tx, outcome_rx) = mpsc::channel();

        let handle = thread::spawn(move || {
            let _lease = live_threads.enter();
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(SERVER_DEADLINE)).unwrap();
            stream.set_write_timeout(Some(SERVER_DEADLINE)).unwrap();
            let connection = ServerConnection::new(server_config.into()).unwrap();
            let mut tls = StreamOwned::new(connection, stream);

            read_request_head(&mut tls).unwrap();
            tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n")
                .unwrap();
            tls.write_all(b"a").unwrap();
            tls.flush().unwrap();

            tls.get_ref().set_nonblocking(true).unwrap();
            let outcome = wait_for_peer_close(&tls, &server_force_close);
            let _ = outcome_tx.send(outcome);
        });

        Self {
            url: format!("https://localhost:{port}/stalled"),
            ca_pem,
            force_close,
            outcome: outcome_rx,
            handle: Some(handle),
            port,
        }
    }

    fn agent(&self) -> Agent {
        let certificate = Certificate::from_pem(&self.ca_pem).unwrap();
        let roots = RootCerts::new_with_certs(&[certificate]);
        Agent::config_builder()
            .timeout_global(Some(CLIENT_TIMEOUT))
            .https_only(true)
            .http_status_as_error(false)
            .tls_config(TlsConfig::builder().root_certs(roots).build())
            .build()
            .into()
    }

    fn finish(&mut self) -> PeerOutcome {
        self.handle
            .take()
            .expect("server already joined")
            .join()
            .unwrap();
        self.outcome
            .recv_timeout(SERVER_DEADLINE)
            .expect("server outcome before deadline")
    }
}

impl Drop for StalledBodyServer {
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
        if force_close.load(Ordering::Acquire) || started.elapsed() >= SERVER_DEADLINE {
            return PeerOutcome::StillOpen;
        }
        match tls.get_ref().read(&mut byte) {
            Ok(0) => return PeerOutcome::Closed,
            Ok(_) => return PeerOutcome::UnexpectedClientBytes,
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

fn read_request_head(tls: &mut StreamOwned<ServerConnection, TcpStream>) -> io::Result<()> {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 1024];
    loop {
        if request.windows(4).any(|window| window == b"\r\n\r\n") {
            return Ok(());
        }
        let read = tls.read(&mut buffer)?;
        if read == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        request.extend_from_slice(&buffer[..read]);
    }
}

struct ProbeResult {
    reader: Result<(), String>,
    elapsed: Duration,
    peer: PeerOutcome,
    live_threads: usize,
}

#[test]
fn shutdown_interrupts_blocking_owned_body_read_and_closes_peer() {
    let live_threads = LiveThreads::default();
    let mut server = StalledBodyServer::start(live_threads.clone());
    let agent = server.agent();
    let request_agent = agent.clone();
    let url = server.url.clone();
    let reader_threads = live_threads.clone();
    let (first_byte_tx, first_byte_rx): (Sender<()>, Receiver<()>) = mpsc::channel();
    let (reader_tx, reader_rx) = mpsc::channel();

    let reader = thread::spawn(move || {
        let _lease = reader_threads.enter();
        let result = (|| {
            let (_, body) = request_agent
                .get(&url)
                .call()
                .map_err(|error| error.to_string())?
                .into_parts();
            let mut reader = body.into_reader();
            let mut first = [0_u8; 1];
            reader
                .read_exact(&mut first)
                .map_err(|error| error.to_string())?;
            first_byte_tx
                .send(())
                .map_err(|_| "first-byte observer disconnected".to_owned())?;
            let mut rest = [0_u8; 1];
            reader
                .read_exact(&mut rest)
                .map_err(|error| error.to_string())
        })();
        let _ = reader_tx.send(result);
    });

    first_byte_rx
        .recv_timeout(SERVER_DEADLINE)
        .expect("server must deliver the first body byte");
    thread::sleep(Duration::from_millis(25));

    let shutdown_started = Instant::now();
    agent.shutdown();
    let reader_result = reader_rx.recv_timeout(SHUTDOWN_DEADLINE);
    let elapsed = shutdown_started.elapsed();

    if reader_result.is_err() {
        // Force the server to drop the connection so a failed cancellation
        // cannot leave the reader thread blocked after the assertion.
        server.force_close.store(true, Ordering::Release);
        let _ = reader_rx.recv_timeout(SERVER_DEADLINE);
    }

    reader.join().unwrap();
    let peer = server.finish();
    let result = ProbeResult {
        reader: reader_result.unwrap_or_else(|_| {
            Err("body read did not return before the shutdown deadline".to_owned())
        }),
        elapsed,
        peer,
        live_threads: live_threads.count(),
    };

    eprintln!(
        "shutdown body-read probe: reader_error={} elapsed_us={} peer={:?} live_threads={}",
        result
            .reader
            .as_ref()
            .err()
            .map_or("<none>", String::as_str),
        result.elapsed.as_micros(),
        result.peer,
        result.live_threads
    );

    assert!(
        result.reader.is_err(),
        "shutdown must interrupt the blocking body read"
    );
    assert!(
        result.elapsed < SHUTDOWN_DEADLINE,
        "body read returned after {:?}, expected less than {:?}",
        result.elapsed,
        SHUTDOWN_DEADLINE
    );
    assert_eq!(
        result.peer,
        PeerOutcome::Closed,
        "shutdown must close the server-observed transport"
    );
    assert_eq!(
        result.live_threads, 0,
        "reader and server threads must both be joined"
    );
}
