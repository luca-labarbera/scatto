//! One renderer per invocation. Both sides use the same normalized VFS snapshots.
use std::{
    borrow::Cow,
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write},
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use nix::{
    fcntl::{FcntlArg, OFlag, fcntl},
    sys::stat::Mode,
    unistd::mkfifo,
};
use scatto_diagnostics::Diagnostic;
use scatto_source::{SourceFile, Vfs};
use scatto_syntax::checked_tokens;

use super::{add_diagnostics, wire};
use crate::{BuildError, process::wait_bounded, project::create_private_directory};

struct Pipe(PathBuf);

impl Pipe {
    fn new() -> io::Result<Self> {
        let parent = std::env::temp_dir().canonicalize()?;
        for attempt in 0..100 {
            let path = parent.join(format!("scatto-fmt-{}-{attempt}", std::process::id()));
            match create_private_directory(&path) {
                Ok(()) => {
                    let pipe = Self(path.join("tokens"));
                    mkfifo(&pipe.0, Mode::S_IRUSR | Mode::S_IWUSR)?;
                    return Ok(pipe);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other(
            "could not reserve a private formatter directory",
        ))
    }

    fn connect(&self, child: &mut Child) -> io::Result<File> {
        let start = Instant::now();
        loop {
            match File::options()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&self.0)
            {
                Ok(file) => {
                    fcntl(&file, FcntlArg::F_SETFL(OFlag::empty()))?;
                    return Ok(file);
                }
                Err(error) if error.raw_os_error() == Some(libc::ENXIO) => {
                    if child.try_wait()?.is_some() || start.elapsed() >= Duration::from_secs(10) {
                        return Err(io::Error::other("renderer failed to open the token stream"));
                    }
                    thread::sleep(Duration::from_millis(1));
                }
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        if let Some(parent) = self.0.parent() {
            let _ = fs::remove_dir(parent);
        }
    }
}

// The VFS has already collapsed CRLF once. Match scatto_fmt::format's
// normalization pass when that exposed another CRLF (for example CR CR LF).
fn layout_text(source: &SourceFile) -> Cow<'_, str> {
    let text = source.text();
    if text.len() != source.original_text().len() && text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

fn send(file: File, vfs: &Vfs) -> io::Result<Vec<Diagnostic>> {
    let mut output = BufWriter::with_capacity(32 * 1024, file);
    let mut diagnostics = Vec::new();
    write!(output, "{:>8}", vfs.len())?;
    for source in vfs.files() {
        let text = layout_text(source);
        match checked_tokens(&text) {
            Ok(tokens) if diagnostics.is_empty() => wire::write_tokens(&text, tokens, &mut output)?,
            Ok(_) => {}
            Err(errors) => add_diagnostics(&mut diagnostics, source, &errors),
        }
    }
    output.flush()?;
    Ok(diagnostics)
}

pub(super) enum Outcome {
    Complete(Vec<Diagnostic>),
    OutputLimit,
}

pub(super) fn render(
    path: &Path,
    vfs: &Vfs,
    collect: &mut (impl FnMut(&SourceFile, String) -> Result<(), BuildError> + Send),
) -> Result<Outcome, BuildError> {
    let failure = |source| BuildError::Io {
        operation: "run Scatto formatter",
        path: path.to_owned(),
        source,
    };
    let pipe = Pipe::new().map_err(failure)?;
    let mut child = Command::new(path)
        .arg(&pipe.0)
        .arg("--project")
        .current_dir(pipe.0.parent().expect("private directory"))
        .env_clear()
        .env("SCATTO_ENV_ARGS_ALLOWED", "1")
        .env("SCATTO_FS_READ_ROOT_COUNT", "1")
        .env("SCATTO_FS_READ_ROOT_0", &pipe.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(failure)?;
    let writer = pipe.connect(&mut child).map_err(|error| {
        let _ = child.kill();
        let _ = child.wait();
        failure(error)
    })?;
    let mut reader = BufReader::new(child.stdout.take().expect("piped renderer output"));
    thread::scope(|scope| {
        let producer = scope.spawn(move || send(writer, vfs));
        let (finished, completion) = std::sync::mpsc::channel::<()>();
        let started = Instant::now();
        let timeout = Duration::from_secs(120);
        let consumer = scope.spawn(move || {
            // Closing the channel wakes the supervisor on EOF or any read failure.
            let _finished = finished;
            for source in vfs.files() {
                let text = layout_text(source);
                let mut bytes = Vec::with_capacity(text.len());
                if let Err(error) = wire::apply(&text, &mut reader, &mut bytes, None, false, false)
                {
                    if error.is::<wire::OutputLimit>() {
                        return Ok(Outcome::OutputLimit);
                    }
                    return Err(failure(io::Error::other(format!(
                        "{}: {error}",
                        source.path()
                    ))));
                }
                let text =
                    String::from_utf8(bytes).map_err(|error| failure(io::Error::other(error)))?;
                collect(source, text)?;
            }
            let mut end = Vec::new();
            reader.take(6).read_to_end(&mut end).map_err(failure)?;
            if end != b"done\n" {
                return Err(failure(io::Error::other("invalid project terminator")));
            }
            Ok(Outcome::Complete(Vec::new()))
        });
        let _ = completion.recv_timeout(timeout);
        let (status, timed_out) = wait_bounded(&mut child, started, timeout).map_err(|error| {
            let _ = child.kill();
            let _ = child.wait();
            BuildError::Process(error)
        })?;
        let diagnostics = producer
            .join()
            .map_err(|_| failure(io::Error::other("token producer failed")))?;
        let result = consumer
            .join()
            .map_err(|_| failure(io::Error::other("edit reader failed")))?;
        if timed_out {
            return Err(failure(io::Error::other("renderer timed out")));
        }
        // A bounded applier can close stdout early. The producer may then see
        // a broken pipe. Discard its partial plan before replaying the VFS.
        if matches!(result, Ok(Outcome::OutputLimit)) {
            return Ok(Outcome::OutputLimit);
        }
        let diagnostics = diagnostics.map_err(failure)?;
        if diagnostics.is_empty() {
            result?;
            if !status.success() {
                return Err(failure(io::Error::other(format!(
                    "renderer exited with {status}"
                ))));
            }
        }
        Ok(Outcome::Complete(diagnostics))
    })
}
