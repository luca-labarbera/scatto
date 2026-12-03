use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use rcgen::{CertificateParams, KeyPair, SanType};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let pages: usize = args.next().ok_or("missing page count")?.parse()?;
    let ca_out: PathBuf = args.next().ok_or("missing CA output path")?.into();
    let profile = args.next().ok_or("missing HTTP profile")?;
    let padding_bytes: usize = args.next().ok_or("missing payload padding")?.parse()?;
    let failure_mode = args.next().unwrap_or_else(|| "none".to_owned());
    let keep_alive = match profile.as_str() {
        "close" => false,
        "keep-alive" => true,
        _ => return Err("HTTP profile must be close or keep-alive".into()),
    };
    if pages == 0 || pages > 10_000 || padding_bytes > 1_048_000 {
        return Err("pages must be 1..=10000 and payload padding at most 1048000".into());
    }
    if !["none", "http-429", "http-503", "malformed-json", "timeout"]
        .contains(&failure_mode.as_str())
    {
        return Err("unsupported failure mode".into());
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
    let accepted_connections = Arc::new(AtomicUsize::new(0));
    println!("https://127.0.0.1:{port}/page/1");
    std::io::stdout().flush()?;
    for stream in listener.incoming() {
        let stream = stream?;
        let config = Arc::clone(&config);
        let accepted_connections = Arc::clone(&accepted_connections);
        let failure_mode = failure_mode.clone();
        accepted_connections.fetch_add(1, Ordering::Relaxed);
        std::thread::spawn(move || {
            if let Err(error) = serve(
                stream,
                config,
                pages,
                port,
                keep_alive,
                padding_bytes,
                failure_mode,
                accepted_connections,
            ) {
                eprintln!("fixture server: {error}");
            }
        });
    }
    Ok(())
}

fn serve(
    stream: TcpStream,
    config: Arc<ServerConfig>,
    pages: usize,
    port: u16,
    keep_alive: bool,
    padding_bytes: usize,
    failure_mode: String,
    accepted_connections: Arc<AtomicUsize>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let connection = ServerConnection::new(config)?;
    let mut reader = BufReader::new(StreamOwned::new(connection, stream));
    loop {
        let mut request_line = String::new();
        if reader.read_line(&mut request_line)? == 0 {
            break;
        }
        let mut request_close = false;
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header)? == 0 || header == "\r\n" {
                break;
            }
            if let Some((name, value)) = header.split_once(':')
                && name.eq_ignore_ascii_case("connection")
                && value.trim().eq_ignore_ascii_case("close")
            {
                request_close = true;
            }
        }
        if !request_line.ends_with("HTTP/1.1\r\n") || !request_line.starts_with("GET ") {
            respond(reader.get_mut(), 404, b"", false)?;
            break;
        }
        let path = request_line.split_whitespace().nth(1).unwrap_or_default();
        if path == "/__stats" {
            let body = accepted_connections.load(Ordering::Relaxed).to_string();
            respond(reader.get_mut(), 200, body.as_bytes(), false)?;
            break;
        }
        let Some(raw_id) = path.strip_prefix("/page/") else {
            respond(reader.get_mut(), 404, b"", keep_alive && !request_close)?;
            if !keep_alive || request_close {
                break;
            }
            continue;
        };
        let Ok(id) = raw_id.parse::<usize>() else {
            respond(reader.get_mut(), 404, b"", keep_alive && !request_close)?;
            if !keep_alive || request_close {
                break;
            }
            continue;
        };
        if !(1..=pages).contains(&id) {
            respond(reader.get_mut(), 404, b"", keep_alive && !request_close)?;
            if !keep_alive || request_close {
                break;
            }
            continue;
        }
        let failure_page = pages.div_ceil(2).max(2);
        if id == failure_page {
            match failure_mode.as_str() {
                "http-429" => {
                    respond(reader.get_mut(), 429, br#"{"error":"rate limited"}"#, false)?;
                    break;
                }
                "http-503" => {
                    respond(reader.get_mut(), 503, br#"{"error":"unavailable"}"#, false)?;
                    break;
                }
                "malformed-json" => {
                    respond(reader.get_mut(), 200, b"{", false)?;
                    break;
                }
                "timeout" => {
                    std::thread::sleep(Duration::from_secs(11));
                }
                "none" => {}
                _ => unreachable!("failure mode validated before serving"),
            }
        }
        let next = if id < pages {
            format!("https://127.0.0.1:{port}/page/{}", id + 1)
        } else {
            String::new()
        };
        let body = serde_json::json!({"id": id, "value": format!("item-{id:06}"), "next": next, "padding": "x".repeat(padding_bytes)})
            .to_string();
        respond(
            reader.get_mut(),
            200,
            body.as_bytes(),
            keep_alive && !request_close,
        )?;
        if !keep_alive || request_close {
            break;
        }
    }
    Ok(())
}

fn respond(
    stream: &mut StreamOwned<ServerConnection, TcpStream>,
    status: u16,
    body: &[u8],
    keep_alive: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let label = match status {
        200 => "OK",
        404 => "Not Found",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let connection = if keep_alive { "keep-alive" } else { "close" };
    write!(
        stream,
        "HTTP/1.1 {status} {label}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: {connection}\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    stream.flush()?;
    Ok(())
}
