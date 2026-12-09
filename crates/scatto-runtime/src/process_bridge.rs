//! Managed-task entry point for the approved local process transport.

mod transport;

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use scatto_abi::process_bridge as abi;
use sha2::{Digest, Sha256};

use crate::task::{
    NativeTaskContext, reactor_generation, scatto_rt_reactor_post, task_new_with_context,
};
use transport::{Failure, MAX_FRAME_BYTES, MAX_TIMEOUT_MS, Request};

const RESULT_ERR: u32 = 0;
const RESULT_OK: u32 = 1;
const MAX_EXECUTABLE_NAME_BYTES: usize = 4096;

struct ApprovedExecutable {
    path: PathBuf,
    scratch_root: PathBuf,
    sha256: &'static str,
}

struct PendingCall {
    executable: ApprovedExecutable,
    request: Request,
}

type Outcome = Result<String, Failure>;

struct Call {
    pending: Option<PendingCall>,
    outcome: Option<Outcome>,
    cancelled: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

static CALLS: Mutex<BTreeMap<u64, Call>> = Mutex::new(BTreeMap::new());
static NEXT_CALL: AtomicU64 = AtomicU64::new(1);
static ALLOWLIST: OnceLock<BTreeMap<String, String>> = OnceLock::new();

fn calls() -> MutexGuard<'static, BTreeMap<u64, Call>> {
    CALLS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn approved_executable(relative: &str) -> Option<ApprovedExecutable> {
    if relative.is_empty()
        || relative.len() > MAX_EXECUTABLE_NAME_BYTES
        || relative.chars().any(char::is_control)
        || relative.contains('\\')
    {
        return None;
    }
    let path = Path::new(relative);
    if !path
        .components()
        .any(|part| matches!(part, Component::Normal(_)))
        || path
            .components()
            .any(|part| !matches!(part, Component::CurDir | Component::Normal(_)))
    {
        return None;
    }
    let approved = ALLOWLIST.get_or_init(|| {
        std::env::var(abi::PROCESS_ALLOWLIST_ENV)
            .ok()
            .filter(|value| value.len() <= abi::MAX_PROCESS_POLICY_BYTES)
            .and_then(|value| serde_json::from_str(&value).ok())
            .unwrap_or_default()
    });
    let sha256 = approved.get(relative)?.as_str();
    if sha256.len() != 64
        || !sha256
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let root = std::env::current_dir().ok()?.canonicalize().ok()?;
    Some(ApprovedExecutable {
        path: root.join(path),
        scratch_root: root.join(".scatto/tmp"),
        sha256,
    })
}

struct StagedExecutable(PathBuf);

impl Drop for StagedExecutable {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stage(
    approved: &ApprovedExecutable,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<StagedExecutable, Failure> {
    #[cfg(unix)]
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

    check_deadline(deadline, cancelled)?;
    if approved.path.canonicalize().map_err(|_| Failure::Denied)? != approved.path {
        return Err(Failure::Denied);
    }
    let mut input_options = OpenOptions::new();
    input_options.read(true);
    #[cfg(unix)]
    input_options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let mut input = input_options
        .open(&approved.path)
        .map_err(|_| Failure::Denied)?;
    let metadata = input.metadata().map_err(|_| Failure::Denied)?;
    if !metadata.is_file() {
        return Err(Failure::Denied);
    }
    #[cfg(unix)]
    if metadata.permissions().mode() & 0o111 == 0 {
        return Err(Failure::Denied);
    }
    if metadata.len() > abi::MAX_PROCESS_EXECUTABLE_BYTES {
        return Err(Failure::Limit);
    }
    let mut magic = [0; 4];
    input.read_exact(&mut magic).map_err(|_| Failure::Denied)?;
    let native = (cfg!(all(target_os = "macos", target_arch = "aarch64"))
        && magic == [0xcf, 0xfa, 0xed, 0xfe])
        || (cfg!(all(target_os = "linux", target_arch = "x86_64")) && magic == *b"\x7fELF");
    if !native {
        return Err(Failure::Denied);
    }
    if approved
        .scratch_root
        .canonicalize()
        .map_err(|_| Failure::Spawn)?
        != approved.scratch_root
    {
        return Err(Failure::Spawn);
    }
    static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);
    let directory = (0..32)
        .find_map(|_| {
            let nonce = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
            let path = approved
                .scratch_root
                .join(format!("process-{}-{nonce}", std::process::id()));
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            builder.mode(0o700);
            match builder.create(&path) {
                Ok(()) => Some(Ok(StagedExecutable(path))),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => None,
                Err(_) => Some(Err(Failure::Spawn)),
            }
        })
        .ok_or(Failure::Spawn)??;
    let mut output_options = OpenOptions::new();
    output_options.write(true).create_new(true);
    #[cfg(unix)]
    output_options.mode(0o700);
    let mut output = output_options
        .open(directory.0.join("worker"))
        .map_err(|_| Failure::Spawn)?;
    let mut hash = Sha256::new();
    hash.update(magic);
    output.write_all(&magic).map_err(|_| Failure::Spawn)?;
    let mut buffer = [0; 64 * 1024];
    let mut copied = magic.len() as u64;
    loop {
        check_deadline(deadline, cancelled)?;
        let count = input.read(&mut buffer).map_err(|_| Failure::Denied)?;
        if count == 0 {
            break;
        }
        copied += count as u64;
        if copied > abi::MAX_PROCESS_EXECUTABLE_BYTES {
            return Err(Failure::Limit);
        }
        hash.update(&buffer[..count]);
        output
            .write_all(&buffer[..count])
            .map_err(|_| Failure::Spawn)?;
    }
    if format!("{:x}", hash.finalize()) != approved.sha256 {
        return Err(Failure::Denied);
    }
    Ok(directory)
}

fn check_deadline(deadline: Instant, cancelled: &AtomicBool) -> Result<(), Failure> {
    if cancelled.load(Ordering::Acquire) {
        return Err(Failure::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(Failure::Timeout);
    }
    Ok(())
}

fn run_pending(pending: PendingCall, deadline: Instant, cancelled: &AtomicBool) -> Outcome {
    let staged = stage(&pending.executable, deadline, cancelled)?;
    check_deadline(deadline, cancelled)?;
    transport::run(
        &staged.0.join("worker"),
        pending.request,
        deadline,
        cancelled,
    )
}

fn publish(context: u64, handle: i64, generation: u32, cancelled: &AtomicBool, outcome: Outcome) {
    {
        let mut calls = calls();
        let Some(call) = calls.get_mut(&context) else {
            return;
        };
        call.outcome = Some(outcome);
    }
    while !cancelled.load(Ordering::Acquire) {
        if scatto_rt_reactor_post(handle, generation, 0) != 1 {
            return;
        }
        thread::sleep(Duration::from_millis(1));
    }
}

pub(crate) fn release(context: u64) {
    let call = { calls().remove(&context) };
    if let Some(call) = call {
        call.cancelled.store(true, Ordering::Release);
        if let Some(worker) = call.worker {
            let _ = worker.join();
        }
    }
}

fn read_text(value: i64) -> Option<&'static str> {
    let value = usize::try_from(value).ok().filter(|value| *value != 0)?;
    std::str::from_utf8(crate::validate_text_object(
        value,
        crate::OBJECT_KIND_STRING,
    ))
    .ok()
}

fn reserve(executable: i64, idl: i64, method: i64, params: i64, timeout: i64) -> Result<u64, u32> {
    let executable = read_text(executable)
        .and_then(approved_executable)
        .ok_or(abi::PROCESS_DENIED)?;
    let idl = read_text(idl)
        .filter(|text| text.len() == 64)
        .ok_or(abi::PROCESS_INVALID_REQUEST)?;
    let method = read_text(method)
        .filter(|text| !text.is_empty() && text.len() <= 64)
        .ok_or(abi::PROCESS_INVALID_REQUEST)?;
    let params = read_text(params).ok_or(abi::PROCESS_INVALID_REQUEST)?;
    if params.len() > MAX_FRAME_BYTES {
        return Err(abi::PROCESS_LIMIT);
    }
    let timeout_ms = u64::try_from(timeout)
        .ok()
        .filter(|value| (1..=MAX_TIMEOUT_MS).contains(value))
        .ok_or(abi::PROCESS_INVALID_REQUEST)?;
    let mut calls = calls();
    if calls.len() >= abi::MAX_PROCESS_CALLS {
        return Err(abi::PROCESS_LIMIT);
    }
    let context = NEXT_CALL.fetch_add(1, Ordering::Relaxed);
    if context == 0 || calls.contains_key(&context) {
        return Err(abi::PROCESS_LIMIT);
    }
    calls.insert(
        context,
        Call {
            pending: Some(PendingCall {
                executable,
                request: Request {
                    interface_sha256: idl.to_owned(),
                    method: method.to_owned(),
                    params: params.to_owned(),
                    timeout_ms,
                },
            }),
            outcome: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            worker: None,
        },
    );
    Ok(context)
}

fn poll_call(context: u64) -> Option<Outcome> {
    let mut calls = calls();
    let Some(call) = calls.get_mut(&context) else {
        return Some(Err(Failure::Protocol));
    };
    if let Some(pending) = call.pending.take() {
        let Some(handle) = crate::worker::current_task() else {
            return Some(Err(Failure::Protocol));
        };
        let Some(generation) = reactor_generation(handle) else {
            return Some(Err(Failure::Protocol));
        };
        let Some(deadline) =
            Instant::now().checked_add(Duration::from_millis(pending.request.timeout_ms))
        else {
            return Some(Err(Failure::InvalidRequest));
        };
        let cancelled = Arc::clone(&call.cancelled);
        let worker = thread::Builder::new()
            .name("scatto-process".to_owned())
            .spawn(move || {
                let outcome = run_pending(pending, deadline, &cancelled);
                publish(context, handle, generation, &cancelled, outcome);
            });
        match worker {
            Ok(worker) => call.worker = Some(worker),
            Err(_) => return Some(Err(Failure::Spawn)),
        }
    }
    call.outcome.take()
}

fn failure_parts(failure: &Failure) -> (u32, i64, &str) {
    match failure {
        Failure::InvalidRequest => (abi::PROCESS_INVALID_REQUEST, 0, ""),
        Failure::Limit => (abi::PROCESS_LIMIT, 0, ""),
        Failure::Timeout => (abi::PROCESS_TIMEOUT, 0, ""),
        Failure::Cancelled => (abi::PROCESS_CANCELLED, 0, ""),
        Failure::Protocol => (abi::PROCESS_PROTOCOL, 0, ""),
        Failure::Spawn => (abi::PROCESS_SPAWN, 0, ""),
        Failure::Denied => (abi::PROCESS_DENIED, 0, ""),
        Failure::Exit(status) => (abi::PROCESS_EXIT, *status, ""),
        Failure::Remote(error) => (abi::PROCESS_REMOTE, 0, error),
    }
}

unsafe fn write_error(payload: *mut u8, code: u32, status: i64, detail: &str) {
    let detail = crate::alloc_text(crate::OBJECT_KIND_STRING, detail.as_bytes()) as u64;
    // SAFETY: the managed poll owns this ABI-validated payload. The detail
    // handle is rooted in the result before the next allocation/safepoint.
    unsafe {
        ptr::write_unaligned(payload.cast::<u32>(), RESULT_ERR);
        ptr::write_unaligned(
            payload
                .add(abi::PROCESS_RESULT_PAYLOAD_OFFSET)
                .cast::<u32>(),
            code,
        );
        ptr::write_unaligned(
            payload.add(abi::PROCESS_ERROR_STATUS_OFFSET).cast::<i64>(),
            status,
        );
        ptr::write_unaligned(
            payload.add(abi::PROCESS_ERROR_DETAIL_OFFSET).cast::<u64>(),
            detail,
        );
    }
}

unsafe extern "C" fn process_call_poll(payload: *mut u8) -> i32 {
    if payload.is_null() {
        return scatto_abi::TASK_STATUS_FAILURE;
    }
    // SAFETY: only scatto_rt_process_call installs this poll function, with
    // exactly PROCESS_TASK_PAYLOAD_SIZE bytes and the matching root descriptor.
    let context =
        unsafe { ptr::read_unaligned(payload.add(abi::PROCESS_TASK_CONTEXT_OFFSET).cast::<u64>()) };
    if context == 0 {
        // SAFETY: the inline failure variant stores this code in the error
        // tuple, with no pending native work or nonzero managed handles.
        unsafe {
            let code = ptr::read_unaligned(
                payload
                    .add(abi::PROCESS_RESULT_PAYLOAD_OFFSET)
                    .cast::<u32>(),
            );
            write_error(payload, code, 0, "");
        }
        return scatto_abi::TASK_STATUS_READY;
    }
    match poll_call(context) {
        None => scatto_abi::TASK_STATUS_PENDING,
        Some(Ok(reply)) => {
            let value = crate::alloc_text(crate::OBJECT_KIND_STRING, reply.as_bytes()) as u64;
            // SAFETY: this poll owns the exact result payload; publication
            // roots the String under the Ok tag without another safepoint.
            unsafe {
                ptr::write_unaligned(payload.cast::<u32>(), RESULT_OK);
                ptr::write_unaligned(
                    payload
                        .add(abi::PROCESS_RESULT_PAYLOAD_OFFSET)
                        .cast::<u64>(),
                    value,
                );
            }
            scatto_abi::TASK_STATUS_READY
        }
        Some(Err(error)) => {
            let (code, status, detail) = failure_parts(&error);
            // SAFETY: the task table preserves the caller's validated
            // payload and tagged-result root descriptor for this poll.
            unsafe { write_error(payload, code, status, detail) };
            scatto_abi::TASK_STATUS_READY
        }
    }
}

/// Creates a lazy call to a process approved by the restricted launcher.
///
/// # Safety
///
/// Nonzero arguments are compiler-checked String handles. The descriptor
/// describes the tagged result and unmanaged context in the task payload.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_process_call(
    executable: i64,
    idl: i64,
    method: i64,
    params: i64,
    timeout: i64,
    root_descriptor: usize,
) -> i64 {
    crate::worker::claim_managed_thread();
    if root_descriptor == 0 {
        return 0;
    }
    let mut payload = [0u8; abi::PROCESS_TASK_PAYLOAD_SIZE];
    let context = match reserve(executable, idl, method, params, timeout) {
        Ok(context) => {
            payload[abi::PROCESS_TASK_CONTEXT_OFFSET..].copy_from_slice(&context.to_le_bytes());
            Some(context)
        }
        Err(code) => {
            payload[..4].copy_from_slice(&RESULT_ERR.to_le_bytes());
            let offset = abi::PROCESS_RESULT_PAYLOAD_OFFSET;
            payload[offset..offset + 4].copy_from_slice(&code.to_le_bytes());
            None
        }
    };
    // SAFETY: the poll and caller descriptor use the same validated frame
    // layout. All native-owned data already lives outside the managed heap.
    let handle = unsafe {
        task_new_with_context(
            process_call_poll as *const () as usize,
            payload.as_ptr(),
            payload.len(),
            8,
            root_descriptor,
            context.map(NativeTaskContext::Process),
            context.is_some(),
        )
    };
    if handle == 0
        && let Some(context) = context
    {
        release(context);
    }
    handle
}
