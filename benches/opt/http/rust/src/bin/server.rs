use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rcgen::{CertificateParams, KeyPair, SanType};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut body_bytes = 1_048_576usize;
    let mut ca_out = PathBuf::from("http-bench-ca.pem");
    let mut args = env::args().skip(1);
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--body-bytes" => {
                body_bytes = args
                    .next()
                    .ok_or("--body-bytes requires a value")?
                    .parse()?;
            }
            "--ca-out" => {
                ca_out = args.next().ok_or("--ca-out requires a value")?.into();
            }
            _ => return Err(format!("unknown argument: {argument}").into()),
        }
    }
    if body_bytes == 0 {
        return Err("body must be non-empty".into());
    }

    let mut params = CertificateParams::new(vec!["localhost".to_owned()])?;
    params
        .subject_alt_names
        .push(SanType::IpAddress("127.0.0.1".parse()?));
    let signing_key = KeyPair::generate()?;
    let cert = params.self_signed(&signing_key)?;
    fs::write(&ca_out, cert.pem())?;

    let config = Arc::new(
        ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(signing_key.serialize_der().into()),
            )?,
    );
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    println!(
        "{}\thttps://127.0.0.1:{port}/benchmark",
        ca_out.canonicalize()?.display()
    );
    std::io::stdout().flush()?;

    let chunk = [b'x'; 16 * 1024];
    for stream in listener.incoming() {
        let stream = stream?;
        if let Err(error) = serve(stream, Arc::clone(&config), &chunk, body_bytes) {
            eprintln!("http-server: {error}");
        }
    }
    Ok(())
}

fn serve(
    stream: TcpStream,
    config: Arc<ServerConfig>,
    chunk: &[u8],
    body_bytes: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let connection = ServerConnection::new(config)?;
    let mut tls = StreamOwned::new(connection, stream);
    let mut request = Vec::with_capacity(4096);
    let mut byte = [0u8; 1];
    while request.len() < 8192 {
        if tls.read(&mut byte)? == 0 {
            break;
        }
        request.push(byte[0]);
        if request.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    if !request.starts_with(b"GET /benchmark HTTP/1.1\r\n") {
        tls.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        return Ok(());
    }
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body_bytes
    );
    tls.write_all(head.as_bytes())?;
    let mut remaining = body_bytes;
    while remaining > 0 {
        let count = remaining.min(chunk.len());
        tls.write_all(&chunk[..count])?;
        remaining -= count;
    }
    tls.flush()?;
    Ok(())
}
