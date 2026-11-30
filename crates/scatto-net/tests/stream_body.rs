use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rcgen::{CertifiedKey, generate_simple_self_signed};
use rustls::pki_types::PrivateKeyDer;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use ureq::Agent;
use ureq::tls::{Certificate, RootCerts, TlsConfig};

const FIRST_CHUNK: &[u8] = b"1234";
const SECOND_CHUNK: &[u8] = b"5678";
const DEADLINE: Duration = Duration::from_secs(3);

struct StreamingServer {
    url: String,
    ca_pem: Vec<u8>,
    release: Option<Sender<()>>,
    outcome: Receiver<ServerOutcome>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

#[derive(Debug, PartialEq, Eq)]
enum ServerOutcome {
    PeerClosed,
    PeerStillOpen,
    PeerSentUnexpectedBytes,
    Completed,
}

#[derive(Clone, Copy)]
enum ServerMode {
    RequirePeerClose,
    SendRemainder,
}

impl StreamingServer {
    fn start(mode: ServerMode) -> Self {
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
        let (release_tx, release_rx) = mpsc::channel();
        let (outcome_tx, outcome_rx) = mpsc::channel();

        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(DEADLINE)).unwrap();
            stream.set_write_timeout(Some(DEADLINE)).unwrap();
            let connection = ServerConnection::new(server_config.into()).unwrap();
            let mut tls = StreamOwned::new(connection, stream);

            read_request_head(&mut tls).unwrap();
            write_chunked_prefix(&mut tls, FIRST_CHUNK).unwrap();
            tls.flush().unwrap();

            if release_rx.recv_timeout(DEADLINE).is_err() {
                let _ = outcome_tx.send(ServerOutcome::PeerStillOpen);
                return;
            }

            match mode {
                ServerMode::RequirePeerClose => {
                    // The client signals release only after its owned reader
                    // has been dropped. A blocking EOF observation therefore
                    // distinguishes release from merely reaching a limit.
                    let mut raw = tls.get_ref();
                    let outcome = match raw.read(&mut [0_u8; 1]) {
                        Ok(0) => ServerOutcome::PeerClosed,
                        Ok(_) => ServerOutcome::PeerSentUnexpectedBytes,
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            ServerOutcome::PeerStillOpen
                        }
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::ConnectionAborted
                                    | std::io::ErrorKind::ConnectionReset
                            ) =>
                        {
                            ServerOutcome::PeerClosed
                        }
                        Err(error) => panic!("unexpected peer probe error: {error}"),
                    };
                    if outcome == ServerOutcome::PeerClosed {
                        let _ = write_chunked_remainder(&mut tls, SECOND_CHUNK);
                        let _ = outcome_tx.send(ServerOutcome::Completed);
                    } else {
                        let _ = outcome_tx.send(outcome);
                    }
                }
                ServerMode::SendRemainder => {
                    write_chunked_remainder(&mut tls, SECOND_CHUNK).unwrap();
                    let _ = outcome_tx.send(ServerOutcome::Completed);
                }
            }
        });

        Self {
            url: format!("https://localhost:{port}/stream"),
            ca_pem,
            release: Some(release_tx),
            outcome: outcome_rx,
            handle: Some(handle),
            port,
        }
    }

    fn agent(&self) -> Agent {
        let certificate = Certificate::from_pem(&self.ca_pem).unwrap();
        let roots = RootCerts::new_with_certs(&[certificate]);
        let config = Agent::config_builder()
            .timeout_global(Some(DEADLINE))
            .https_only(true)
            .http_status_as_error(false)
            .tls_config(TlsConfig::builder().root_certs(roots).build())
            .build();
        config.into()
    }

    fn release_remainder(&mut self) {
        if let Some(sender) = self.release.take() {
            sender.send(()).unwrap();
        }
    }

    fn finish(&mut self) -> ServerOutcome {
        self.release_remainder();
        self.handle
            .take()
            .expect("server already joined")
            .join()
            .unwrap();
        self.outcome
            .recv_timeout(DEADLINE)
            .expect("server outcome before deadline")
    }
}

impl Drop for StreamingServer {
    fn drop(&mut self) {
        self.release_remainder();
        if let Some(handle) = self.handle.take() {
            // Also unblock a server still waiting in accept().
            let _ = TcpStream::connect(("127.0.0.1", self.port));
            let _ = handle.join();
        }
    }
}

fn read_request_head(
    tls: &mut StreamOwned<ServerConnection, TcpStream>,
) -> std::io::Result<String> {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 1024];
    loop {
        if request.windows(4).any(|window| window == b"\r\n\r\n") {
            return Ok(String::from_utf8_lossy(&request).into_owned());
        }
        let read = tls.read(&mut buffer)?;
        if read == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
        }
        request.extend_from_slice(&buffer[..read]);
    }
}

fn write_chunked_prefix(
    tls: &mut StreamOwned<ServerConnection, TcpStream>,
    first: &[u8],
) -> std::io::Result<()> {
    tls.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")?;
    write_chunk(tls, first)
}

fn write_chunked_remainder(
    tls: &mut StreamOwned<ServerConnection, TcpStream>,
    second: &[u8],
) -> std::io::Result<()> {
    write_chunk(tls, second)?;
    tls.write_all(b"0\r\n\r\n")?;
    tls.flush()
}

fn write_chunk(
    tls: &mut StreamOwned<ServerConnection, TcpStream>,
    chunk: &[u8],
) -> std::io::Result<()> {
    write!(tls, "{:X}\r\n", chunk.len())?;
    tls.write_all(chunk)?;
    tls.write_all(b"\r\n")?;
    tls.flush()
}

#[test]
fn owned_reader_is_pull_based_and_drop_releases_the_request() {
    let mut server = StreamingServer::start(ServerMode::RequirePeerClose);
    let (_, body) = server.agent().get(&server.url).call().unwrap().into_parts();
    let mut reader = body.into_reader();

    let mut first = [0_u8; FIRST_CHUNK.len()];
    reader.read_exact(&mut first).unwrap();
    assert_eq!(&first, FIRST_CHUNK);

    let (dropped_tx, dropped_rx) = mpsc::channel();
    let drop_thread = thread::spawn(move || {
        drop(reader);
        dropped_tx.send(()).unwrap();
    });
    dropped_rx
        .recv_timeout(DEADLINE)
        .expect("dropping the owned reader must not wait for the server remainder");

    let outcome = server.finish();
    drop_thread.join().unwrap();
    assert_eq!(outcome, ServerOutcome::Completed);
}

#[test]
fn configured_limit_is_enforced_across_incremental_reads() {
    let mut server = StreamingServer::start(ServerMode::SendRemainder);
    let (_, body) = server.agent().get(&server.url).call().unwrap().into_parts();
    let mut reader = body.into_with_config().limit(6).reader();

    let mut two = [0_u8; 2];
    reader.read_exact(&mut two).unwrap();
    assert_eq!(&two, b"12");
    reader.read_exact(&mut two).unwrap();
    assert_eq!(&two, b"34");

    server.release_remainder();
    reader.read_exact(&mut two).unwrap();
    assert_eq!(&two, b"56");

    let error = ureq::Error::from(reader.read(&mut [0_u8; 1]).unwrap_err());
    assert!(matches!(error, ureq::Error::BodyExceedsLimit(6)));
    assert_eq!(server.finish(), ServerOutcome::Completed);
}
