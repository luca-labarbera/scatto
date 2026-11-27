use std::env;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::process::CommandExt;

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub struct TestWorkspace {
    root: PathBuf,
}

impl TestWorkspace {
    pub fn new(label: &str) -> io::Result<Self> {
        let label: String = label
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                    character
                } else {
                    '_'
                }
            })
            .collect();
        let unique = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root = target_tmp_dir().join(format!(
            "conformance-{label}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("home"))?;
        fs::create_dir_all(root.join("tmp"))?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn write(&self, relative_path: impl AsRef<Path>, contents: &[u8]) -> io::Result<PathBuf> {
        let path = safe_join(&self.root, relative_path.as_ref())?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, contents)?;
        Ok(path)
    }

    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(&self.root)
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("SCATTO_HOME", self.root.join("home"))
            .env("TMPDIR", self.root.join("tmp"))
            .env("TZ", "UTC")
            .env("LC_ALL", "C")
            .env("LANG", "C");
        command
    }
}

impl Drop for TestWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[derive(Debug)]
pub struct CommandOutcome {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub timed_out: bool,
    pub elapsed: Duration,
}

impl CommandOutcome {
    pub fn exit_code(&self) -> Option<i32> {
        self.status.code()
    }
}

#[derive(Debug)]
pub enum ProcessError {
    Spawn(io::Error),
    Wait(io::Error),
    Kill(io::Error),
    Reader(io::Error),
    ReaderPanicked,
    InvalidProcessId(u32),
}

impl fmt::Display for ProcessError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(error) => write!(formatter, "cannot start test process: {error}"),
            Self::Wait(error) => write!(formatter, "cannot wait for test process: {error}"),
            Self::Kill(error) => write!(formatter, "cannot stop timed-out test process: {error}"),
            Self::Reader(error) => write!(formatter, "cannot read test process output: {error}"),
            Self::ReaderPanicked => formatter.write_str("test output reader thread panicked"),
            Self::InvalidProcessId(pid) => {
                write!(
                    formatter,
                    "test process ID {pid} cannot be used as a group ID"
                )
            }
        }
    }
}

impl Error for ProcessError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Spawn(error) | Self::Wait(error) | Self::Kill(error) | Self::Reader(error) => {
                Some(error)
            }
            Self::ReaderPanicked | Self::InvalidProcessId(_) => None,
        }
    }
}

pub fn run_command_with_timeout(
    mut command: Command,
    timeout: Duration,
) -> Result<CommandOutcome, ProcessError> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    command.process_group(0);

    let started = Instant::now();
    let mut child = command.spawn().map_err(ProcessError::Spawn)?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| ProcessError::Spawn(io::Error::other("child stdout pipe is unavailable")))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| ProcessError::Spawn(io::Error::other("child stderr pipe is unavailable")))?;
    let stdout_reader = thread::spawn(move || read_pipe(stdout));
    let stderr_reader = thread::spawn(move || read_pipe(stderr));

    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(ProcessError::Wait)? {
            break status;
        }
        if started.elapsed() >= timeout {
            timed_out = true;
            kill_process_tree(&mut child)?;
            break child.wait().map_err(ProcessError::Wait)?;
        }
        thread::sleep(Duration::from_millis(5));
    };
    let elapsed = started.elapsed();

    let stdout = stdout_reader
        .join()
        .map_err(|_| ProcessError::ReaderPanicked)?
        .map_err(ProcessError::Reader)?;
    let stderr = stderr_reader
        .join()
        .map_err(|_| ProcessError::ReaderPanicked)?
        .map_err(ProcessError::Reader)?;

    Ok(CommandOutcome {
        status,
        stdout,
        stderr,
        timed_out,
        elapsed,
    })
}

fn kill_process_tree(child: &mut Child) -> Result<(), ProcessError> {
    #[cfg(unix)]
    {
        let process_group =
            i32::try_from(child.id()).map_err(|_| ProcessError::InvalidProcessId(child.id()))?;
        // SAFETY: the child was started with `process_group(0)`, so its PID is
        // also the process-group ID created for this isolated test. A negative
        // PID targets only that group.
        let group_killed = unsafe { libc::kill(-process_group, libc::SIGKILL) } == 0;
        if group_killed {
            return Ok(());
        }
    }

    child.kill().map_err(ProcessError::Kill)
}

fn read_pipe(mut pipe: impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    pipe.read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn target_tmp_dir() -> PathBuf {
    env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"))
}

fn safe_join(root: &Path, relative: &Path) -> io::Result<PathBuf> {
    let mut result = root.to_path_buf();
    for component in relative.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(segment) => result.push(segment),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "test path must stay inside the workspace",
                ));
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    #[test]
    fn command_output_is_captured_in_an_isolated_environment() {
        let workspace = TestWorkspace::new("capture").unwrap();
        workspace.write("input.txt", b"input").unwrap();
        let mut command = workspace.command("sh");
        command.args([
            "-c",
            "printf '%s' \"$SCATTO_HOME\"; printf 'err' >&2; test -f input.txt",
        ]);

        let outcome = run_command_with_timeout(command, Duration::from_secs(5)).unwrap();

        assert_eq!(outcome.exit_code(), Some(0));
        assert_eq!(
            outcome.stdout,
            workspace.root().join("home").as_os_str().as_encoded_bytes()
        );
        assert_eq!(outcome.stderr, b"err");
        assert!(!outcome.timed_out);
    }

    #[test]
    fn timeout_kills_the_process_group_and_reports_partial_output() {
        let workspace = TestWorkspace::new("timeout").unwrap();
        let mut command = workspace.command("sh");
        command.args(["-c", "printf started; sleep 2"]);

        let outcome = run_command_with_timeout(command, Duration::from_millis(50)).unwrap();

        assert!(outcome.timed_out);
        assert_eq!(outcome.stdout, b"started");
        assert!(outcome.elapsed < Duration::from_secs(1));
    }

    #[test]
    fn workspace_paths_cannot_escape_root() {
        let workspace = TestWorkspace::new("paths").unwrap();
        assert!(matches!(
            workspace.write("../escape.txt", b"no"),
            Err(error) if error.kind() == io::ErrorKind::InvalidInput
        ));
    }

    #[test]
    fn environment_does_not_inherit_arbitrary_parent_values() {
        let workspace = TestWorkspace::new("environment").unwrap();
        let mut command = workspace.command("sh");
        command.args(["-c", "printf '%s' \"${SCATTO_SECRET_FOR_TEST-unset}\""]);

        let outcome = run_command_with_timeout(command, Duration::from_secs(5)).unwrap();

        assert_eq!(outcome.stdout, b"unset");
    }

    #[test]
    fn raw_arguments_are_preserved_without_shell_interpolation() {
        let workspace = TestWorkspace::new("arguments").unwrap();
        let mut command = workspace.command("sh");
        command.args([
            OsString::from("-c"),
            OsString::from("printf '%s' \"$1\""),
            OsString::from("sh"),
            OsString::from("value with spaces; $dollar"),
        ]);

        let outcome = run_command_with_timeout(command, Duration::from_secs(5)).unwrap();

        assert_eq!(outcome.stdout, b"value with spaces; $dollar");
    }
}
