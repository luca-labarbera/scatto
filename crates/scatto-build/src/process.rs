use std::error::Error;
use std::fmt;
use std::io::{self, Read, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::process::CommandExt;

pub const PROCESS_OUTPUT_LIMIT: usize = 8 * 1024;

#[derive(Debug)]
pub struct ProcessOutcome {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub timed_out: bool,
    pub elapsed: Duration,
}

#[derive(Debug)]
pub enum ProcessError {
    Spawn(io::Error),
    Wait(io::Error),
    Kill(io::Error),
    Reader(io::Error),
    ReaderPanicked,
    Writer(io::Error),
    WriterPanicked,
    MissingPipe(&'static str),
}

impl fmt::Display for ProcessError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(error) => write!(formatter, "cannot start test process: {error}"),
            Self::Wait(error) => write!(formatter, "cannot wait for test process: {error}"),
            Self::Kill(error) => write!(formatter, "cannot kill timed-out test process: {error}"),
            Self::Reader(error) => write!(formatter, "cannot read test process output: {error}"),
            Self::ReaderPanicked => formatter.write_str("test output reader panicked"),
            Self::Writer(error) => write!(formatter, "cannot write process input: {error}"),
            Self::WriterPanicked => formatter.write_str("process input writer panicked"),
            Self::MissingPipe(pipe) => write!(formatter, "test process {pipe} pipe is unavailable"),
        }
    }
}

impl Error for ProcessError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Spawn(error)
            | Self::Wait(error)
            | Self::Kill(error)
            | Self::Reader(error)
            | Self::Writer(error) => Some(error),
            Self::ReaderPanicked | Self::WriterPanicked | Self::MissingPipe(_) => None,
        }
    }
}

pub fn run_with_timeout(
    command: Command,
    timeout: Duration,
) -> Result<ProcessOutcome, ProcessError> {
    capture_process(command, timeout, None, PROCESS_OUTPUT_LIMIT)
}

pub(crate) fn run_with_input(
    command: Command,
    timeout: Duration,
    input: Vec<u8>,
    stdout_limit: usize,
) -> Result<ProcessOutcome, ProcessError> {
    capture_process(command, timeout, Some(input), stdout_limit)
}

pub(crate) fn run_silent_with_timeout(
    mut command: Command,
    timeout: Duration,
) -> Result<(ExitStatus, bool), ProcessError> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    command.process_group(0);

    let started = Instant::now();
    let mut child = command.spawn().map_err(ProcessError::Spawn)?;
    wait_bounded(&mut child, started, timeout)
}

fn capture_process(
    mut command: Command,
    timeout: Duration,
    input: Option<Vec<u8>>,
    stdout_limit: usize,
) -> Result<ProcessOutcome, ProcessError> {
    let stdin = if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    command
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    command.process_group(0);

    let started = Instant::now();
    let mut child = command.spawn().map_err(ProcessError::Spawn)?;
    let stdout = child
        .stdout
        .take()
        .ok_or(ProcessError::MissingPipe("stdout"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or(ProcessError::MissingPipe("stderr"))?;
    let stdin_writer = if let Some(input) = input {
        let mut stdin = child
            .stdin
            .take()
            .ok_or(ProcessError::MissingPipe("stdin"))?;
        Some(thread::spawn(move || stdin.write_all(&input)))
    } else {
        None
    };
    let stdout_reader = thread::spawn(move || read_bounded(stdout, stdout_limit));
    let stderr_reader = thread::spawn(move || read_bounded(stderr, PROCESS_OUTPUT_LIMIT));

    let (status, timed_out) = wait_bounded(&mut child, started, timeout)?;
    let elapsed = started.elapsed();

    if let Some(writer) = stdin_writer
        && let Err(error) = writer.join().map_err(|_| ProcessError::WriterPanicked)?
        && (status.success() || error.kind() != io::ErrorKind::BrokenPipe)
    {
        return Err(ProcessError::Writer(error));
    }

    let (stdout, stdout_truncated) = stdout_reader
        .join()
        .map_err(|_| ProcessError::ReaderPanicked)?
        .map_err(ProcessError::Reader)?;
    let (stderr, stderr_truncated) = stderr_reader
        .join()
        .map_err(|_| ProcessError::ReaderPanicked)?
        .map_err(ProcessError::Reader)?;

    Ok(ProcessOutcome {
        status,
        stdout,
        stderr,
        stdout_truncated,
        stderr_truncated,
        timed_out,
        elapsed,
    })
}

pub(crate) fn wait_bounded(
    child: &mut Child,
    started: Instant,
    timeout: Duration,
) -> Result<(ExitStatus, bool), ProcessError> {
    loop {
        if let Some(status) = child.try_wait().map_err(ProcessError::Wait)? {
            return Ok((status, false));
        }
        if started.elapsed() >= timeout {
            kill_process_group(child)?;
            let status = child.wait().map_err(ProcessError::Wait)?;
            return Ok((status, true));
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn read_bounded(mut pipe: impl Read, limit: usize) -> io::Result<(Vec<u8>, bool)> {
    let mut retained = Vec::new();
    let mut truncated = false;
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        let read = pipe.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        let remaining = limit.saturating_sub(retained.len());
        let take = remaining.min(read);
        retained.extend_from_slice(&buffer[..take]);
        if take < read {
            truncated = true;
        }
    }
    Ok((retained, truncated))
}

pub(crate) fn kill_process_group(child: &mut Child) -> Result<(), ProcessError> {
    #[cfg(unix)]
    {
        let process_group = -(child.id() as i32);
        // SAFETY: the child was started with its own process group equal to
        // its PID. Sending SIGKILL to that negative PID targets only this
        // child's group; an already-exited process is harmless.
        let result = unsafe { libc::kill(process_group, libc::SIGKILL) };
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            child.kill().map_err(ProcessError::Kill)?;
        }
        Ok(())
    }

    #[cfg(not(unix))]
    child.kill().map_err(ProcessError::Kill)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_bounded_output_and_exit_status() {
        let mut command = Command::new("sh");
        command.args(["-c", "printf ok; printf err >&2; exit 7"]);

        let outcome = run_with_timeout(command, Duration::from_secs(5)).unwrap();

        assert_eq!(outcome.status.code(), Some(7));
        assert_eq!(outcome.stdout, b"ok");
        assert_eq!(outcome.stderr, b"err");
        assert!(!outcome.timed_out);
    }

    #[test]
    fn oversized_output_is_truncated_without_blocking() {
        let mut command = Command::new("sh");
        command.args(["-c", "yes x | head -c 20000"]);

        let outcome = run_with_timeout(command, Duration::from_secs(5)).unwrap();

        assert_eq!(outcome.stdout.len(), PROCESS_OUTPUT_LIMIT);
        assert!(outcome.stdout_truncated);
    }

    #[test]
    fn input_is_delivered_and_output_is_bounded() {
        let input = vec![b'x'; 64 * 1024];
        let outcome =
            run_with_input(Command::new("cat"), Duration::from_secs(5), input, 10).unwrap();
        assert!(outcome.status.success());
        assert_eq!(outcome.stdout, b"xxxxxxxxxx");
        assert!(outcome.stdout_truncated);
    }

    #[test]
    fn timeout_kills_the_process_group() {
        let mut command = Command::new("sh");
        command.args(["-c", "printf started; sleep 5"]);

        let outcome = run_with_timeout(command, Duration::from_millis(100)).unwrap();

        assert!(outcome.timed_out);
        assert_eq!(outcome.stdout, b"started");
        assert!(outcome.elapsed < Duration::from_secs(1));
    }

    #[test]
    fn silent_probes_enforce_the_process_deadline() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 5"]);
        let (status, timed_out) =
            run_silent_with_timeout(command, Duration::from_millis(100)).unwrap();
        assert!(timed_out);
        assert!(!status.success());
    }
}
