use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

pub(super) const MAX_FRAME_BYTES: usize = 1_048_576;
pub(super) const MAX_TIMEOUT_MS: u64 = 60_000;

pub(super) struct Request {
    pub interface_sha256: String,
    pub method: String,
    pub params: String,
    pub timeout_ms: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Failure {
    Denied,
    InvalidRequest,
    Limit,
    Timeout,
    Cancelled,
    Protocol,
    Spawn,
    Exit(i64),
    Remote(String),
}

pub(super) fn run(
    executable: &Path,
    request: Request,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<String, Failure> {
    #[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
    {
        native::run(executable, request, deadline, cancelled)
    }
    #[cfg(not(any(target_os = "macos", all(target_os = "linux", target_env = "gnu"))))]
    {
        let _ = (executable, request, deadline, cancelled);
        Err(Failure::Spawn)
    }
}

#[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
mod native {
    use std::ffi::{CStr, CString};
    use std::fmt;
    use std::io::{self, PipeReader, Read, Write};
    use std::mem::MaybeUninit;
    use std::os::fd::{AsFd, AsRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::net::UnixStream;
    use std::path::Path;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use serde::Serialize;
    use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
    use serde_json::map::Entry;
    use serde_json::{Map, Number, Value};

    use super::{Failure, MAX_FRAME_BYTES, MAX_TIMEOUT_MS, Request};

    const HEADER_BYTES: usize = 4;
    const MAX_STDERR_BYTES: usize = 64 * 1024;
    const IO_CHUNK_BYTES: usize = 16 * 1024;
    const POLL_INTERVAL: Duration = Duration::from_millis(10);
    const REQUEST_ID: &str = "1";
    const VERSION: u64 = 1;

    #[derive(Serialize)]
    struct Hello<'a> {
        kind: &'static str,
        version: u64,
        idl_sha256: &'a str,
        methods: [&'a str; 1],
        max_frame: usize,
    }

    #[derive(Serialize)]
    struct Call<'a> {
        kind: &'static str,
        id: &'static str,
        method: &'a str,
        params: Value,
        timeout_ms: u64,
    }

    pub(super) fn run(
        executable: &Path,
        request: Request,
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<String, Failure> {
        let bounds = Bounds {
            deadline,
            cancelled,
        };
        bounds.check()?;
        if !valid_request(&request) {
            return Err(Failure::InvalidRequest);
        }
        if request.params.len() > MAX_FRAME_BYTES {
            return Err(Failure::Limit);
        }

        let hello = encode_frame(&Hello {
            kind: "hello",
            version: VERSION,
            idl_sha256: &request.interface_sha256,
            methods: [&request.method],
            max_frame: MAX_FRAME_BYTES,
        })?;
        let call = encode_frame(&Call {
            kind: "call",
            id: REQUEST_ID,
            method: &request.method,
            params: strict_json(request.params.as_bytes()).map_err(|_| Failure::InvalidRequest)?,
            timeout_ms: request.timeout_ms,
        })?;

        bounds.check()?;
        let mut child = Child::spawn(executable).map_err(|_| Failure::Spawn)?;
        let ack = child.exchange(&hello, MAX_FRAME_BYTES, false, &bounds)?;
        let max_frame = parse_ack(&ack, &request)?;
        drop(ack);
        if call.len() - HEADER_BYTES > max_frame {
            return Err(Failure::Limit);
        }

        let result = child.exchange(&call, max_frame, true, &bounds)?;
        let reply = parse_result(&result)?;
        drop(result);
        let outcome = match reply {
            Reply::Value(value) => Ok(canonical_json(&value)?),
            Reply::Remote(error) => Err(Failure::Remote(canonical_json(&error)?)),
        };
        child.finish(&bounds)?;
        outcome
    }

    fn valid_request(request: &Request) -> bool {
        let hash = request.interface_sha256.as_bytes();
        hash.len() == 64
            && hash
                .iter()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            && valid_token(&request.method)
            && request.method.as_bytes()[0].is_ascii_alphabetic()
            && (1..=MAX_TIMEOUT_MS).contains(&request.timeout_ms)
    }

    fn valid_token(token: &str) -> bool {
        (1..=64).contains(&token.len())
            && token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    }

    fn parse_ack(bytes: &[u8], request: &Request) -> Result<usize, Failure> {
        let Value::Object(object) = strict_json(bytes)? else {
            return Err(Failure::Protocol);
        };
        let methods = object.get("methods").and_then(Value::as_array);
        if object.len() != 5
            || object.get("kind").and_then(Value::as_str) != Some("hello_ack")
            || object.get("version").and_then(Value::as_u64) != Some(VERSION)
            || object.get("idl_sha256").and_then(Value::as_str) != Some(&request.interface_sha256)
            || !methods.is_some_and(|methods| {
                methods.len() == 1 && methods[0].as_str() == Some(&request.method)
            })
        {
            return Err(Failure::Protocol);
        }
        object
            .get("max_frame")
            .and_then(Value::as_u64)
            .and_then(|limit| usize::try_from(limit).ok())
            .filter(|limit| (1..=MAX_FRAME_BYTES).contains(limit))
            .ok_or(Failure::Protocol)
    }

    enum Reply {
        Value(Value),
        Remote(Value),
    }

    fn parse_result(bytes: &[u8]) -> Result<Reply, Failure> {
        let Value::Object(mut object) = strict_json(bytes)? else {
            return Err(Failure::Protocol);
        };
        if object.len() != 4
            || object.get("kind").and_then(Value::as_str) != Some("result")
            || object.get("id").and_then(Value::as_str) != Some(REQUEST_ID)
        {
            return Err(Failure::Protocol);
        }
        match object.get("ok").and_then(Value::as_bool) {
            Some(true) => object
                .remove("value")
                .map(Reply::Value)
                .ok_or(Failure::Protocol),
            Some(false) => {
                let error = object.remove("error").ok_or(Failure::Protocol)?;
                let fields = error.as_object().ok_or(Failure::Protocol)?;
                if fields.len() != 3
                    || !fields
                        .get("code")
                        .and_then(Value::as_str)
                        .is_some_and(valid_token)
                    || !fields
                        .get("message")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.len() <= 1024)
                    || fields.get("retryable").and_then(Value::as_bool).is_none()
                {
                    return Err(Failure::Protocol);
                }
                Ok(Reply::Remote(error))
            }
            None => Err(Failure::Protocol),
        }
    }

    fn encode_frame(value: &impl Serialize) -> Result<Vec<u8>, Failure> {
        let mut bytes = encode_json(value, HEADER_BYTES)?;
        let size = (bytes.len() - HEADER_BYTES) as u32;
        bytes[..HEADER_BYTES].copy_from_slice(&size.to_be_bytes());
        Ok(bytes)
    }

    fn canonical_json(value: &Value) -> Result<String, Failure> {
        String::from_utf8(encode_json(value, 0)?).map_err(|_| Failure::Protocol)
    }

    fn encode_json(value: &impl Serialize, prefix: usize) -> Result<Vec<u8>, Failure> {
        let mut output = LimitedJson {
            bytes: vec![0; prefix],
            limit: MAX_FRAME_BYTES + prefix,
        };
        serde_json::to_writer(&mut output, value).map_err(|error| {
            if error.is_io() {
                Failure::Limit
            } else {
                Failure::Protocol
            }
        })?;
        Ok(output.bytes)
    }

    struct LimitedJson {
        bytes: Vec<u8>,
        limit: usize,
    }

    impl Write for LimitedJson {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if data.len() > self.limit - self.bytes.len() {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            self.bytes.extend_from_slice(data);
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn strict_json(bytes: &[u8]) -> Result<Value, Failure> {
        let input = std::str::from_utf8(bytes).map_err(|_| Failure::Protocol)?;
        let mut parser = serde_json::Deserializer::from_str(input);
        let value = StrictValue
            .deserialize(&mut parser)
            .map_err(|_| Failure::Protocol)?;
        parser.end().map_err(|_| Failure::Protocol)?;
        Ok(value)
    }

    struct StrictValue;

    impl<'de> DeserializeSeed<'de> for StrictValue {
        type Value = Value;

        fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
            deserializer.deserialize_any(self)
        }
    }

    impl<'de> Visitor<'de> for StrictValue {
        type Value = Value;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a JSON value")
        }

        fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
            Ok(Value::Null)
        }

        fn visit_bool<E: de::Error>(self, value: bool) -> Result<Value, E> {
            Ok(Value::Bool(value))
        }

        fn visit_str<E: de::Error>(self, value: &str) -> Result<Value, E> {
            Ok(Value::String(value.to_owned()))
        }

        fn visit_i64<E: de::Error>(self, value: i64) -> Result<Value, E> {
            Ok(Value::Number(value.into()))
        }

        fn visit_u64<E: de::Error>(self, value: u64) -> Result<Value, E> {
            Ok(Value::Number(value.into()))
        }

        fn visit_f64<E: de::Error>(self, value: f64) -> Result<Value, E> {
            Number::from_f64(value)
                .map(Value::Number)
                .ok_or_else(|| E::custom("non-finite JSON number"))
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Value, A::Error> {
            let mut values = Vec::new();
            while let Some(value) = sequence.next_element_seed(StrictValue)? {
                values.push(value);
            }
            Ok(Value::Array(values))
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
            let mut values = Map::new();
            while let Some(key) = map.next_key::<String>()? {
                let Entry::Vacant(entry) = values.entry(key) else {
                    return Err(de::Error::custom("duplicate JSON member"));
                };
                entry.insert(map.next_value_seed(StrictValue)?);
            }
            values.sort_keys();
            Ok(Value::Object(values))
        }
    }

    struct Bounds<'a> {
        deadline: Instant,
        cancelled: &'a AtomicBool,
    }

    impl Bounds<'_> {
        fn check(&self) -> Result<(), Failure> {
            if self.cancelled.load(Ordering::Acquire) {
                return Err(Failure::Cancelled);
            }
            if Instant::now() >= self.deadline {
                return Err(Failure::Timeout);
            }
            Ok(())
        }
    }

    struct Child {
        pid: Option<libc::pid_t>,
        stdin: Option<UnixStream>,
        stdout: Option<PipeReader>,
        stderr: Option<PipeReader>,
        stderr_bytes: usize,
        exited: bool,
        stopped_group: bool,
    }

    impl Child {
        fn spawn(executable: &Path) -> io::Result<Self> {
            if !executable.is_absolute() {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let cwd = executable.parent().ok_or(io::ErrorKind::InvalidInput)?;
            let cwd = CString::new(cwd.as_os_str().as_bytes())?;
            let executable = CString::new(executable.as_os_str().as_bytes())?;

            // UnixStream writes suppress SIGPIPE for this endpoint. The worker
            // still uses blocking stdio, even when the host is polling.
            let (stdin, child_stdin) = UnixStream::pair()?;
            let (stdout, child_stdout) = io::pipe()?;
            let (stderr, child_stderr) = io::pipe()?;
            stdin.set_nonblocking(true)?;
            set_nonblocking(&stdout)?;
            set_nonblocking(&stderr)?;
            let child_stdio = [
                above_stdio(child_stdin.into())?,
                above_stdio(child_stdout.into())?,
                above_stdio(child_stderr.into())?,
            ];
            let actions = SpawnActions::new(&cwd, &child_stdio)?;
            let attributes = SpawnAttributes::new()?;
            let mut pid = 0;
            let argv = [executable.as_ptr().cast_mut(), ptr::null_mut()];
            let envp = [ptr::null_mut()];
            // SAFETY: path, argv and envp are NUL-terminated and live through
            // spawn. The initialized attributes create a group with this child
            // as its leader. Actions refer to live cwd and stdio resources.
            spawn_result(unsafe {
                libc::posix_spawn(
                    &mut pid,
                    executable.as_ptr(),
                    &actions.0,
                    &attributes.0,
                    argv.as_ptr(),
                    envp.as_ptr(),
                )
            })?;
            Ok(Self {
                pid: Some(pid),
                stdin: Some(stdin),
                stdout: Some(stdout),
                stderr: Some(stderr),
                stderr_bytes: 0,
                exited: false,
                stopped_group: false,
            })
        }

        fn exchange(
            &mut self,
            frame: &[u8],
            max_reply: usize,
            close_stdin: bool,
            bounds: &Bounds<'_>,
        ) -> Result<Vec<u8>, Failure> {
            let mut pending = frame;
            let mut reply = FrameReader::default();
            loop {
                bounds.check()?;
                self.drain_stderr()?;
                let exited = self.observe_exit()?;
                if pending.is_empty() {
                    if reply.read(&mut self.stdout, max_reply)? {
                        return Ok(reply.payload);
                    }
                } else {
                    self.require_stdout_idle()?;
                    self.write_stdin(&mut pending)?;
                    if pending.is_empty() && close_stdin {
                        self.stdin = None;
                    }
                }
                if exited
                    && (self.stdout.is_none() || (!pending.is_empty() && self.stdin.is_none()))
                {
                    return Err(Failure::Protocol);
                }
                self.poll(!pending.is_empty(), bounds)?;
            }
        }

        fn write_stdin(&mut self, pending: &mut &[u8]) -> Result<(), Failure> {
            if let Some(stdin) = &mut self.stdin {
                let chunk = &pending[..pending.len().min(IO_CHUNK_BYTES)];
                match stdin.write(chunk) {
                    Ok(0) => self.stdin = None,
                    Ok(size) => *pending = &pending[size..],
                    Err(error) if would_block(&error) => (),
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
                        ) =>
                    {
                        self.stdin = None;
                    }
                    Err(_) => return Err(Failure::Protocol),
                }
            }
            Ok(())
        }

        fn require_stdout_idle(&mut self) -> Result<(), Failure> {
            if read_pipe(&mut self.stdout, &mut [0])? != 0 {
                return Err(Failure::Protocol);
            }
            Ok(())
        }

        fn drain_stderr(&mut self) -> Result<(), Failure> {
            let mut buffer = [0; 8192];
            loop {
                let size = buffer.len().min(MAX_STDERR_BYTES + 1 - self.stderr_bytes);
                let count = read_pipe(&mut self.stderr, &mut buffer[..size])?;
                if count == 0 {
                    return Ok(());
                }
                self.stderr_bytes += count;
                if self.stderr_bytes > MAX_STDERR_BYTES {
                    return Err(Failure::Limit);
                }
            }
        }

        fn finish(&mut self, bounds: &Bounds<'_>) -> Result<(), Failure> {
            loop {
                bounds.check()?;
                self.drain_stderr()?;
                self.require_stdout_idle()?;
                if self.observe_exit()? && self.stdout.is_none() && self.stderr.is_none() {
                    self.reap()?;
                    return bounds.check();
                }
                self.poll(false, bounds)?;
            }
        }

        fn poll(&self, writing: bool, bounds: &Bounds<'_>) -> Result<(), Failure> {
            let mut fds = [
                poll_fd(self.stdout.as_ref(), libc::POLLIN),
                poll_fd(self.stderr.as_ref(), libc::POLLIN),
                poll_fd(self.stdin.as_ref().filter(|_| writing), libc::POLLOUT),
            ];
            let delay = bounds
                .deadline
                .saturating_duration_since(Instant::now())
                .min(POLL_INTERVAL);
            let millis = delay.as_nanos().div_ceil(1_000_000) as libc::c_int;
            // SAFETY: fds points to three initialized pollfd slots and stays
            // live through the bounded poll. The Child owns all active fds.
            if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, millis) } < 0
                && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
            {
                return Err(Failure::Protocol);
            }
            Ok(())
        }

        fn observe_exit(&mut self) -> Result<bool, Failure> {
            if let Some(status) = self.peek_exit()? {
                self.exited = true;
                self.stop_group()?;
                if status != 0 {
                    return Err(Failure::Exit(status));
                }
            }
            Ok(self.exited)
        }

        fn peek_exit(&mut self) -> Result<Option<i64>, Failure> {
            let Some(pid) = self.pid.filter(|_| !self.exited) else {
                return Ok(None);
            };
            // SAFETY: all-zero is a valid siginfo_t out buffer. Some Unix
            // implementations leave it untouched if the child is still live.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            // SAFETY: info is writable and pid identifies our child. WNOWAIT
            // keeps the child PID reserved until reap.
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if result != 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    return Ok(None);
                }
                if error.raw_os_error() == Some(libc::ECHILD) {
                    self.pid = None;
                }
                return Err(Failure::Spawn);
            }
            // SAFETY: a successful waitid with WEXITED writes child status
            // fields. If nothing was waitable, si_pid is zero.
            if unsafe { info.si_pid() } == 0 {
                return Ok(None);
            }
            // SAFETY: a nonzero si_pid with WEXITED identifies a child exit.
            let status = i64::from(unsafe { info.si_status() });
            match info.si_code {
                libc::CLD_EXITED => Ok(Some(status)),
                libc::CLD_KILLED | libc::CLD_DUMPED => Ok(Some(-status)),
                _ => Err(Failure::Spawn),
            }
        }

        fn stop_group(&mut self) -> Result<(), Failure> {
            if let Some(pid) = self.pid.filter(|_| !self.stopped_group) {
                match kill_owned(-pid) {
                    Ok(()) => (),
                    // Darwin skips zombies when signaling a process group
                    // and reports EPERM when the exited leader is its last member.
                    #[cfg(target_os = "macos")]
                    Err(error) if self.exited && error.raw_os_error() == Some(libc::EPERM) => (),
                    Err(_) => return Err(Failure::Spawn),
                }
                self.stopped_group = true;
            }
            Ok(())
        }

        fn reap(&mut self) -> Result<(), Failure> {
            if let Some(pid) = self.pid {
                loop {
                    // SAFETY: we wait for this specific child after observing
                    // exit or sending SIGKILL. No pipe I/O is needed to exit.
                    if unsafe { libc::waitpid(pid, ptr::null_mut(), 0) } == pid {
                        self.pid = None;
                        return Ok(());
                    }
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::Interrupted {
                        if error.raw_os_error() == Some(libc::ECHILD) {
                            self.pid = None;
                        }
                        return Err(Failure::Spawn);
                    }
                }
            }
            Ok(())
        }
    }

    impl Drop for Child {
        fn drop(&mut self) {
            self.stdin = None;
            self.stdout = None;
            self.stderr = None;
            self.exited |= self.peek_exit().is_ok_and(|status| status.is_some());
            let _ = self.stop_group();
            // The leader may have changed groups. Signal it directly before
            // waiting on abort, even if the original group signal succeeded.
            if self.exited || self.pid.is_some_and(|pid| kill_owned(pid).is_ok()) {
                let _ = self.reap();
            }
        }
    }

    fn kill_owned(pid: libc::pid_t) -> io::Result<()> {
        // SAFETY: callers pass the PID of a child they still own, or negate
        // it to target that child's initial group. The PID remains reserved
        // until they reap it.
        if unsafe { libc::kill(pid, libc::SIGKILL) } != 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(error);
            }
        }
        Ok(())
    }

    #[derive(Default)]
    struct FrameReader {
        header: [u8; HEADER_BYTES],
        payload: Vec<u8>,
        received: usize,
    }

    impl FrameReader {
        fn read(&mut self, pipe: &mut Option<PipeReader>, limit: usize) -> Result<bool, Failure> {
            if self.received < HEADER_BYTES {
                self.received += read_pipe(pipe, &mut self.header[self.received..])?;
                if self.received < HEADER_BYTES {
                    return Ok(false);
                }
                let len = u32::from_be_bytes(self.header) as usize;
                if len == 0 {
                    return Err(Failure::Protocol);
                }
                if len > limit {
                    return Err(Failure::Limit);
                }
                self.payload = vec![0; len];
            }
            let offset = self.received - HEADER_BYTES;
            let end = (offset + IO_CHUNK_BYTES).min(self.payload.len());
            self.received += read_pipe(pipe, &mut self.payload[offset..end])?;
            Ok(self.received == self.payload.len() + HEADER_BYTES)
        }
    }

    fn read_pipe(pipe: &mut Option<PipeReader>, bytes: &mut [u8]) -> Result<usize, Failure> {
        let Some(reader) = pipe else { return Ok(0) };
        match reader.read(bytes) {
            Ok(0) => {
                *pipe = None;
                Ok(0)
            }
            Ok(count) => Ok(count),
            Err(error) if would_block(&error) => Ok(0),
            Err(_) => Err(Failure::Protocol),
        }
    }

    fn would_block(error: &io::Error) -> bool {
        matches!(
            error.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
        )
    }

    fn poll_fd(fd: Option<&impl AsRawFd>, events: libc::c_short) -> libc::pollfd {
        libc::pollfd {
            fd: fd.map_or(-1, AsRawFd::as_raw_fd),
            events,
            revents: 0,
        }
    }

    fn set_nonblocking(fd: &impl AsRawFd) -> io::Result<()> {
        let fd = fd.as_raw_fd();
        // SAFETY: the caller holds a live, owned fd and F_GETFL takes no
        // variadic arguments.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: F_SETFL takes an integer status flag mask for this live fd.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn above_stdio(fd: OwnedFd) -> io::Result<OwnedFd> {
        if fd.as_raw_fd() <= libc::STDERR_FILENO {
            return fd.as_fd().try_clone_to_owned();
        }
        Ok(fd)
    }

    struct SpawnActions(libc::posix_spawn_file_actions_t);

    impl SpawnActions {
        fn new(cwd: &CStr, stdio: &[OwnedFd; 3]) -> io::Result<Self> {
            let mut actions = MaybeUninit::uninit();
            // SAFETY: init writes to the provided storage before it is read.
            let mut actions = unsafe {
                spawn_result(libc::posix_spawn_file_actions_init(actions.as_mut_ptr()))?;
                Self(actions.assume_init())
            };
            // SAFETY: actions is initialized, cwd is NUL-terminated, and
            // addchdir_np is available on the supported macOS and glibc targets.
            spawn_result(unsafe {
                libc::posix_spawn_file_actions_addchdir_np(&mut actions.0, cwd.as_ptr())
            })?;
            for (target, fd) in [libc::STDIN_FILENO, libc::STDOUT_FILENO, libc::STDERR_FILENO]
                .into_iter()
                .zip(stdio)
            {
                // SAFETY: these resources stay live through spawn, and each
                // source fd is above the three stdio destinations.
                spawn_result(unsafe {
                    libc::posix_spawn_file_actions_adddup2(&mut actions.0, fd.as_raw_fd(), target)
                })?;
            }
            #[cfg(target_os = "linux")]
            // SAFETY: actions is initialized. Close all other fds in the child
            // after setting stdio (glibc 2.34+, covered by Ubuntu 24.04).
            spawn_result(unsafe {
                libc::posix_spawn_file_actions_addclosefrom_np(&mut actions.0, 3)
            })?;
            Ok(actions)
        }
    }

    impl Drop for SpawnActions {
        fn drop(&mut self) {
            // SAFETY: this RAII owner holds the initialized file actions.
            unsafe { libc::posix_spawn_file_actions_destroy(&mut self.0) };
        }
    }

    struct SpawnAttributes(libc::posix_spawnattr_t);

    impl SpawnAttributes {
        fn new() -> io::Result<Self> {
            let mut attributes = MaybeUninit::uninit();
            // SAFETY: init writes to the provided storage before it is read.
            let mut attributes = unsafe {
                spawn_result(libc::posix_spawnattr_init(attributes.as_mut_ptr()))?;
                Self(attributes.assume_init())
            };
            let flags = libc::POSIX_SPAWN_SETPGROUP
                | libc::POSIX_SPAWN_SETSIGMASK
                | libc::POSIX_SPAWN_SETSIGDEF;
            #[cfg(target_os = "macos")]
            let flags = flags | libc::POSIX_SPAWN_CLOEXEC_DEFAULT;
            // SAFETY: attributes is initialized. A group of 0 requests the
            // new child's PID as its group ID. Both signal sets are initialized
            // before passing them to the setters.
            unsafe {
                spawn_result(libc::posix_spawnattr_setpgroup(&mut attributes.0, 0))?;
                let mut signals = MaybeUninit::uninit();
                errno_result(libc::sigemptyset(signals.as_mut_ptr()))?;
                spawn_result(libc::posix_spawnattr_setsigmask(
                    &mut attributes.0,
                    signals.as_ptr(),
                ))?;
                errno_result(libc::sigaddset(signals.as_mut_ptr(), libc::SIGPIPE))?;
                spawn_result(libc::posix_spawnattr_setsigdefault(
                    &mut attributes.0,
                    signals.as_ptr(),
                ))?;
                spawn_result(libc::posix_spawnattr_setflags(
                    &mut attributes.0,
                    flags as libc::c_short,
                ))?;
            }
            Ok(attributes)
        }
    }

    impl Drop for SpawnAttributes {
        fn drop(&mut self) {
            // SAFETY: this RAII owner holds the initialized attributes.
            unsafe { libc::posix_spawnattr_destroy(&mut self.0) };
        }
    }

    fn spawn_result(code: libc::c_int) -> io::Result<()> {
        if code == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(code))
        }
    }

    fn errno_result(code: libc::c_int) -> io::Result<()> {
        if code == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn strict_json_rejects_duplicate_nested_members_and_trailing_tokens() {
            assert_eq!(
                strict_json(br#"[{"a":1,"\u0061":2}]"#),
                Err(Failure::Protocol)
            );
            assert_eq!(strict_json(b"true true"), Err(Failure::Protocol));
            assert_eq!(strict_json(&[b'"', 0xff, b'"']), Err(Failure::Protocol));
        }

        #[test]
        fn handshake_limits_are_positive_and_method_specific() {
            let request = Request {
                interface_sha256: "a".repeat(64),
                method: "echo".into(),
                params: "null".into(),
                timeout_ms: 100,
            };
            let ack = |method, limit| {
                serde_json::to_vec(&serde_json::json!({
                    "kind": "hello_ack",
                    "version": 1,
                    "idl_sha256": request.interface_sha256,
                    "methods": [method],
                    "max_frame": limit,
                }))
                .unwrap()
            };
            assert_eq!(parse_ack(&ack("echo", 1024), &request), Ok(1024));
            assert_eq!(parse_ack(&ack("echo", 0), &request), Err(Failure::Protocol));
            assert_eq!(
                parse_ack(&ack("echo", MAX_FRAME_BYTES + 1), &request),
                Err(Failure::Protocol)
            );
            assert_eq!(
                parse_ack(&ack("other", 1024), &request),
                Err(Failure::Protocol)
            );
        }

        #[test]
        fn result_requires_exact_structure_and_id() {
            assert!(matches!(
                parse_result(br#"{"kind":"result","id":"2","ok":true,"value":null}"#),
                Err(Failure::Protocol)
            ));
            assert!(matches!(
                parse_result(br#"{"kind":"result","id":"1","ok":true,"value":null,"error":null}"#),
                Err(Failure::Protocol)
            ));
            assert!(matches!(parse_result(br#"{"kind":"result","id":"1","ok":false,"error":{"code":"no","message":"failed","retryable":0}}"#), Err(Failure::Protocol)));
            let Reply::Remote(error) = parse_result(br#"{"kind":"result","id":"1","ok":false,"error":{"retryable":false,"message":"failed","code":"no"}}"#).unwrap() else { panic!("expected a remote error") };
            assert_eq!(
                canonical_json(&error).unwrap(),
                r#"{"code":"no","message":"failed","retryable":false}"#
            );
        }

        #[test]
        fn rejects_oversized_frames_before_reading_payload() {
            let (reader, mut writer) = io::pipe().unwrap();
            writer.write_all(&1025u32.to_be_bytes()).unwrap();
            let mut frame = FrameReader::default();
            assert_eq!(frame.read(&mut Some(reader), 1024), Err(Failure::Limit));
            assert!(frame.payload.is_empty());
            assert_eq!(
                encode_frame(&"x".repeat(MAX_FRAME_BYTES)),
                Err(Failure::Limit)
            );
        }
    }
}
