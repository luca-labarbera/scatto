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
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use rcgen::{CertificateParams, KeyPair, SanType};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use scatto_cranelift::{NativeExport, emit_program_object};
use scatto_hir::{ModuleSource, analyze};
use scatto_link::SystemLinker;
use scatto_mir::{lower, verify};
use scatto_types::check;

mod common;

struct TlsServer {
    url: String,
    ca_path: PathBuf,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl TlsServer {
    fn start(directory: &Path, body: &'static [u8]) -> Self {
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
        let handle = thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if let Err(error) = serve(stream, Arc::clone(&config), body) {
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
            handle: Some(handle),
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

fn serve(stream: TcpStream, config: Arc<ServerConfig>, body: &'static [u8]) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let connection = ServerConnection::new(config).map_err(std::io::Error::other)?;
    let mut tls = StreamOwned::new(connection, stream);
    let mut request = [0_u8; 2048];
    let _ = tls.read(&mut request);
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    tls.write_all(head.as_bytes())?;
    tls.write_all(body)?;
    tls.flush()
}

fn work_dir() -> PathBuf {
    let root = env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"));
    root.join(format!("native-http-{}", std::process::id()))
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
    Command::new(executable)
        .env("SCATTO_NET_TEST_CA", ca)
        .output()
        .expect("run HTTP program")
}

#[test]
fn local_tls_program_runs_through_get_and_body_text() {
    let Some(adapter) = adapter_archive() else {
        eprintln!(
            "skipping native HTTP test: build scatto-net-adapter with \
             --features test-support or set SCATTO_NET_ADAPTER_ARCHIVE"
        );
        return;
    };
    let directory = work_dir();
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create HTTP test directory");
    let server = TlsServer::start(&directory, b"hello");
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
    let output = compile_and_run(&source, &directory, &adapter, &server.ca_path);
    assert!(
        output.status.success(),
        "HTTP program failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("hello"),
        "missing response body: stdout={stdout:?} stderr={:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.trim_end().ends_with('0'),
        "unexpected status: {stdout:?}"
    );
    fs::remove_dir_all(directory).expect("remove HTTP test directory");
}
