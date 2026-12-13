use std::{
    env,
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

use scatto_source::DEFAULT_MAX_FILE_BYTES;
use scatto_syntax::{LexToken, checked_tokens};

#[path = "../src/format/wire.rs"]
mod wire;
use wire::{apply, write_tokens};

fn read_source(path: &Path) -> Result<(String, bool), Box<dyn std::error::Error>> {
    let file = File::open(path)?;
    let limit = DEFAULT_MAX_FILE_BYTES as u64 + 1;
    let capacity = file
        .metadata()
        .map_or(0, |metadata| metadata.len().saturating_add(1).min(limit));
    let mut input = String::with_capacity(capacity as usize);
    file.take(limit).read_to_string(&mut input)?;
    if input.len() > DEFAULT_MAX_FILE_BYTES {
        return Err("source exceeds the 16 MiB file limit".into());
    }
    let crlf = input.contains("\r\n");
    if crlf {
        input = input.replace("\r\n", "\n");
    }
    Ok((input, crlf))
}

fn validate(source: &str) -> Result<Vec<LexToken>, String> {
    checked_tokens(source).map_err(|diagnostics| {
        diagnostics.first().map_or_else(
            || "syntax validation failed".to_owned(),
            ToString::to_string,
        )
    })
}

fn export(source: &str, out: impl Write) -> Result<(), Box<dyn std::error::Error>> {
    Ok(write_tokens(source, validate(source)?, out)?)
}

#[cfg(unix)]
fn open_token_pipe(path: &Path) -> io::Result<File> {
    use std::os::unix::{
        fs::{FileTypeExt, OpenOptionsExt},
        io::AsRawFd,
    };
    use std::time::{Duration, Instant};

    let start = Instant::now();
    // Opening a FIFO for writing must not block if the renderer never opens it.
    loop {
        match File::options()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
        {
            Ok(file) => {
                if !file.metadata()?.file_type().is_fifo() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "expected a token FIFO",
                    ));
                }
                // SAFETY: File keeps the descriptor live and F_SETFL takes a c_int mask.
                // Only O_NONBLOCK was set by the opener. Writes can now block on the reader.
                if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, 0 as libc::c_int) } == -1 {
                    return Err(io::Error::last_os_error());
                }
                return Ok(file);
            }
            Err(error)
                if error.raw_os_error() == Some(libc::ENXIO)
                    && start.elapsed() < Duration::from_secs(30) =>
            {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(unix)]
fn pipeline(
    source_path: &Path,
    fifo: std::path::PathBuf,
    out: impl Write,
    stage_changes: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    use std::{sync::Arc, thread};

    let (source, crlf) = read_source(source_path)?;
    let source = Arc::new(source);
    let checked = validate(&source)?;
    let snapshot = Arc::clone(&source);
    let producer = thread::Builder::new().spawn(move || {
        let result = open_token_pipe(&fifo).and_then(|writer| {
            // Reuse the space previously needed by the frame's stack scratch.
            write_tokens(
                &snapshot,
                checked,
                io::BufWriter::with_capacity(32 * 1024, writer),
            )
        });
        if let Err(error) = result {
            // The editor can still be waiting for this producer. Closing the process
            // also lets the launcher discard any staged bytes and stop the renderer.
            let _ = writeln!(io::stderr().lock(), "cannot export tokens: {error}");
            std::process::exit(1);
        }
    })?;
    apply(&source, io::stdin().lock(), out, stage_changes, crlf, true)?;
    producer.join().map_err(|_| "token exporter panicked")?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let usage = "Usage: fmt_tokens [--apply] SOURCE.sctt or fmt_tokens --pipeline SOURCE.sctt FIFO [CHANGED_OUTPUT]";
    let first = args.next().ok_or(usage)?;
    let out = io::BufWriter::new(io::stdout().lock());
    match (
        first.to_str(),
        args.next(),
        args.next(),
        args.next(),
        args.next(),
    ) {
        #[cfg(unix)]
        (Some("--pipeline"), Some(path), Some(fifo), stage, None) => pipeline(
            Path::new(&path),
            fifo.into(),
            out,
            stage.as_deref().map(Path::new),
        ),
        (Some("--apply"), Some(path), None, None, None) => apply(
            &read_source(Path::new(&path))?.0,
            io::stdin().lock(),
            out,
            None,
            false,
            true,
        ),
        (_, None, None, None, None) if first != "--apply" && first != "--pipeline" => {
            export(&read_source(Path::new(&first))?.0, out)
        }
        _ => Err(usage.into()),
    }
}
