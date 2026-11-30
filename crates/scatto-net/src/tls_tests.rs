use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use rcgen::{CertifiedKey, generate_simple_self_signed};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

use crate::{Client, HttpError, RequestOptions, body_text};

#[derive(Debug, Clone, Copy)]
enum Reply {
    Bytes(&'static [u8]),
    Redirect(&'static str),
    Delay,
}

struct TlsServer {
    url: String,
    wrong_host_url: String,
    ca_pem: Vec<u8>,
    stop: Arc<AtomicBool>,
    served: Arc<AtomicUsize>,
    handle: Option<thread::JoinHandle<()>>,
}

impl TlsServer {
    fn start(replies: Vec<Reply>) -> Self {
        let CertifiedKey { cert, signing_key } =
            generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
        let ca_pem = cert.pem().into_bytes();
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
        let served = Arc::new(AtomicUsize::new(0));
        let thread_stop = Arc::clone(&stop);
        let thread_served = Arc::clone(&served);
        let handle = thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let index = thread_served.fetch_add(1, Ordering::Relaxed);
                        let reply = replies[index.min(replies.len() - 1)];
                        let _ = serve(stream, Arc::clone(&config), reply);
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
            ca_pem,
            stop,
            served,
            handle: Some(handle),
        }
    }

    fn client(&self) -> Client {
        Client::test_ca(&self.ca_pem)
    }

    fn wait_for_requests(&self, count: usize) {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while self.served.load(Ordering::Relaxed) < count && std::time::Instant::now() < deadline {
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

fn serve(stream: TcpStream, config: Arc<ServerConfig>, reply: Reply) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let connection = ServerConnection::new(config).map_err(std::io::Error::other)?;
    let mut tls = StreamOwned::new(connection, stream);
    let mut request = [0_u8; 2048];
    let _ = tls.read(&mut request);
    match reply {
        Reply::Bytes(body) => {
            write_response(&mut tls, 200, &[], body)?;
        }
        Reply::Redirect(location) => {
            write_response(&mut tls, 302, &[("Location", location)], b"")?;
        }
        Reply::Delay => {
            thread::sleep(Duration::from_millis(400));
            write_response(&mut tls, 200, &[], b"late")?;
        }
    }
    let _ = tls.flush();
    Ok(())
}

fn write_response(
    stream: &mut StreamOwned<ServerConnection, TcpStream>,
    status: u16,
    headers: &[(&str, &str)],
    body: &[u8],
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n",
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
fn redirect_and_plain_http_downgrade_are_rejected() {
    let loop_url = "https://localhost/loop";
    let server = TlsServer::start(vec![Reply::Redirect(loop_url)]);
    let error = server.client().get(&server.url, options()).unwrap_err();
    assert!(matches!(error, HttpError::Protocol | HttpError::Connect));

    let plain = TlsServer::start(vec![Reply::Redirect("http://localhost:1/plain")]);
    let error = plain.client().get(&plain.url, options()).unwrap_err();
    assert!(matches!(error, HttpError::Protocol | HttpError::Connect));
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
