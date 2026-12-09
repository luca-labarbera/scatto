use std::alloc::{Layout, alloc, dealloc};
use std::cell::Cell;
use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process;
use std::ptr;
use std::slice;
use std::str;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

mod html;
mod http;
mod http_server;
mod scheduler;
mod task;
mod worker;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

mod ascii_count;
mod charset;
mod compress;
mod json;
mod path;
mod process_bridge;
pub mod reactor;
mod regex_ascii_words;
mod regex_runtime;
mod sqlite;
mod sqlite_value;
mod toml_core;
mod toml_runtime;

// These values are mirrored in `scatto-abi`; native trap fixtures verify the
// stable symbol and code contract end to end.
const TRAP_EXIT_CODE: i32 = 70;
const TRAP_INTEGER_OVERFLOW: u32 = 1;
const TRAP_DIVIDE_BY_ZERO: u32 = 2;
const TRAP_MIN_DIV_NEG_ONE: u32 = 3;
const TEST_FAILURE_EXIT_CODE: i32 = 1;

const FS_RESULT_TAG_OFFSET: usize = 0;
const FS_RESULT_PAYLOAD_OFFSET: usize = 8;
const FS_RESULT_ERROR_TAG_OFFSET: usize = FS_RESULT_PAYLOAD_OFFSET;
const FS_RESULT_OK: u32 = 1;
const FS_RESULT_ERR: u32 = 0;
const FS_UNIT_RESULT_TAG_OFFSET: usize = 0;
const FS_UNIT_RESULT_ERROR_OFFSET: usize = 4;
const FS_MAX_HANDLES: usize = 4_096;

const FS_ERROR_NOT_FOUND: u32 = 0;
const FS_ERROR_DENIED: u32 = 1;
const FS_ERROR_LIMIT: u32 = 2;
const FS_ERROR_INVALID_PATH: u32 = 3;
const FS_ERROR_IO: u32 = 4;
const ENV_ERROR_DENIED: u32 = 0;
const ENV_RESULT_SIZE: usize = 24;
const ENV_RESULT_TAG_OFFSET: usize = 0;
const ENV_RESULT_PAYLOAD_OFFSET: usize = 8;
const ENV_OPTION_TAG_OFFSET: usize = ENV_RESULT_PAYLOAD_OFFSET;
const ENV_OPTION_PAYLOAD_OFFSET: usize = 16;
const ENV_RESULT_OK: u32 = 1;
const RANDOM_RESULT_SIZE: usize = 16;
const RANDOM_RESULT_TAG_OFFSET: usize = 0;
const RANDOM_RESULT_PAYLOAD_OFFSET: usize = 8;
const RANDOM_RESULT_OK: u32 = 1;
const RANDOM_RESULT_ERR: u32 = 0;
const RANDOM_ERROR_LIMIT: u32 = 0;
const RANDOM_ERROR_UNAVAILABLE: u32 = 1;
const ENV_RESULT_ERR: u32 = 0;
const ENV_OPTION_NONE: u32 = 0;
const ENV_OPTION_SOME: u32 = 1;

// Mirrored from `scatto-abi`; the runtime staticlib deliberately has no crate
// dependency on the compiler-side ABI crate.
const FS_READ_ROOT_COUNT_ENV: &str = "SCATTO_FS_READ_ROOT_COUNT";
const FS_READ_ROOT_ENV_PREFIX: &str = "SCATTO_FS_READ_ROOT_";
const FS_MAX_READ_ROOTS: usize = 64;
#[cfg(test)]
static FS_READ_TEST_STAGE: AtomicUsize = AtomicUsize::new(0);
const FS_WRITE_ROOT_COUNT_ENV: &str = "SCATTO_FS_WRITE_ROOT_COUNT";
const FS_WRITE_ROOT_ENV_PREFIX: &str = "SCATTO_FS_WRITE_ROOT_";
const FS_MAX_WRITE_ROOTS: usize = 64;
const ENV_ACCESS_COUNT_ENV: &str = "SCATTO_ENV_ACCESS_COUNT";
const ENV_ACCESS_NAME_ENV_PREFIX: &str = "SCATTO_ENV_ACCESS_NAME_";
const ENV_ACCESS_VALUE_ENV_PREFIX: &str = "SCATTO_ENV_ACCESS_VALUE_";
const ENV_MAX_ACCESS_ENTRIES: usize = 64;
const ENV_MAX_NAME_BYTES: usize = 128;
const ENV_ARGS_ALLOWED_ENV: &str = "SCATTO_ENV_ARGS_ALLOWED";
const ENV_MAX_ARGUMENTS: usize = 4_096;
const ENV_MAX_ARGS_BYTES: usize = GC_MAX_ALLOCATION;

fn format_i64_line(value: i64) -> String {
    format!("{value}\n")
}

fn print_i64(value: i64) -> io::Result<()> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    output.write_all(format_i64_line(value).as_bytes())
}

static MONOTONIC_ORIGIN: OnceLock<Instant> = OnceLock::new();

/// Returns milliseconds elapsed since runtime initialization.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_time_monotonic_ms() -> i64 {
    let elapsed = MONOTONIC_ORIGIN
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis();
    i64::try_from(elapsed)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: monotonic clock exceeds Int range\n"))
}

/// Returns milliseconds since the Unix epoch, including pre-epoch values.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_time_unix_ms() -> i64 {
    let now = SystemTime::now();
    let milliseconds = match now.duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_millis(),
        Err(error) => error.duration().as_millis(),
    };
    let value = i64::try_from(milliseconds)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: wall clock exceeds Int range\n"));
    if now < UNIX_EPOCH { -value } else { value }
}

/// Looks up one environment variable through the runner-provided allowlist.
///
/// # Safety
///
/// `name` must reference a live managed `String`; `output` must point to at
/// least 24 writable bytes for `Result<Option<String>, EnvError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_env_get(name: *const u8, output: *mut u8) {
    if output.is_null() {
        runtime_failure("scatto runtime: null environment result storage\n");
    }
    if name.is_null() {
        runtime_failure("scatto runtime: null environment name\n");
    }
    let name = validate_text_object(name as usize, OBJECT_KIND_STRING);
    let policy = load_env_access_policy_from(|key| {
        std::env::var_os(key).and_then(|value| value.into_string().ok())
    });
    let result = lookup_env_value(name, policy.as_deref(), |key| {
        std::env::var_os(key).map(|value| {
            value.into_string().unwrap_or_else(|_| {
                runtime_failure("scatto runtime: authorized environment value is not valid UTF-8\n")
            })
        })
    });
    write_env_lookup_result(output, result);
}

/// Builds the managed `Array<String>` for `std.env.args`.
///
/// # Safety
///
/// `descriptor` must point to a valid Array object descriptor for a
/// `String` element type.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_env_args(descriptor: *const ObjectDescriptor) -> *mut u8 {
    let allowed = std::env::var_os(ENV_ARGS_ALLOWED_ENV).is_some_and(|value| value == "1");
    if !allowed {
        runtime_failure("scatto runtime: environment arguments access denied\n");
    }
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    env_args_with(descriptor, args)
}

fn env_args_with(
    descriptor: *const ObjectDescriptor,
    args: impl IntoIterator<Item = OsString>,
) -> *mut u8 {
    if descriptor.is_null() {
        runtime_failure("scatto runtime: null environment arguments descriptor\n");
    }
    let args = args.into_iter().collect::<Vec<_>>();
    if args.len() > ENV_MAX_ARGUMENTS {
        runtime_failure("scatto runtime: too many process arguments\n");
    }
    let mut texts = Vec::with_capacity(args.len());
    let mut total_bytes = 0usize;
    for arg in args {
        let text = arg
            .into_string()
            .unwrap_or_else(|_| runtime_failure("scatto runtime: process argument is not UTF-8\n"));
        total_bytes = total_bytes.checked_add(text.len()).unwrap_or_else(|| {
            runtime_failure("scatto runtime: process argument bytes overflow\n")
        });
        if total_bytes > ENV_MAX_ARGS_BYTES {
            runtime_failure("scatto runtime: process arguments exceed the byte limit\n");
        }
        texts.push(text);
    }

    let descriptor = unsafe { &*descriptor };
    let (data_offset, element_size, _, stride) = array_layout(descriptor);
    if element_size != std::mem::size_of::<usize>() || stride < element_size {
        runtime_failure("scatto runtime: process argument array layout is invalid\n");
    }
    let array = allocate_array(descriptor, texts.len());
    let mut array_root = array;
    let mut entry = RootEntry {
        address: &mut array_root as *mut usize as usize,
        descriptor: &POINTER_ROOT_DESCRIPTOR as *const PointerRootDescriptor as usize,
    };
    unsafe {
        scatto_rt_roots_push(&mut entry, 1);
    }
    for (index, text) in texts.iter().enumerate() {
        let string = alloc_text(OBJECT_KIND_STRING, text.as_bytes());
        let offset = data_offset
            .checked_add(index.checked_mul(stride).unwrap_or_else(|| {
                runtime_failure("scatto runtime: process argument offset overflow\n")
            }))
            .unwrap_or_else(|| {
                runtime_failure("scatto runtime: process argument offset overflow\n")
            });
        unsafe {
            ptr::write_unaligned(
                array.checked_add(offset).unwrap_or_else(|| {
                    runtime_failure("scatto runtime: process argument address overflow\n")
                }) as *mut usize,
                string,
            );
        }
    }
    scatto_rt_roots_pop();
    array as *mut u8
}

fn load_env_access_policy_from(
    mut read: impl FnMut(&str) -> Option<String>,
) -> Option<Vec<String>> {
    let count = read(ENV_ACCESS_COUNT_ENV)?.parse::<usize>().ok()?;
    if count > ENV_MAX_ACCESS_ENTRIES {
        return None;
    }
    let mut names = Vec::with_capacity(count);
    for index in 0..count {
        let key = format!("{ENV_ACCESS_NAME_ENV_PREFIX}{index}");
        let name = read(&key)?;
        if !valid_env_name(&name) || names.iter().any(|candidate| candidate == &name) {
            return None;
        }
        names.push(name);
    }
    Some(names)
}

fn valid_env_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= ENV_MAX_NAME_BYTES
        && !bytes[0].is_ascii_digit()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || *byte == b'_')
}

fn lookup_env_value(
    name: &[u8],
    policy: Option<&[String]>,
    mut read_value: impl FnMut(&str) -> Option<String>,
) -> Result<Option<String>, u32> {
    let Some(policy) = policy else {
        return Err(ENV_ERROR_DENIED);
    };
    let Some(index) = policy
        .iter()
        .position(|candidate| candidate.as_bytes() == name)
    else {
        return Err(ENV_ERROR_DENIED);
    };
    let key = format!("{ENV_ACCESS_VALUE_ENV_PREFIX}{index}");
    Ok(read_value(&key))
}

fn write_env_lookup_result(output: *mut u8, result: Result<Option<String>, u32>) {
    if output.is_null() {
        runtime_failure("scatto runtime: null environment result storage\n");
    }
    unsafe {
        ptr::write_bytes(output, 0, ENV_RESULT_SIZE);
        match result {
            Ok(value) => {
                ptr::write_unaligned(output.add(ENV_RESULT_TAG_OFFSET) as *mut u32, ENV_RESULT_OK);
                match value {
                    Some(value) => {
                        let value = alloc_text(OBJECT_KIND_STRING, value.as_bytes());
                        ptr::write_unaligned(
                            output.add(ENV_OPTION_TAG_OFFSET) as *mut u32,
                            ENV_OPTION_SOME,
                        );
                        ptr::write_unaligned(
                            output.add(ENV_OPTION_PAYLOAD_OFFSET) as *mut usize,
                            value,
                        );
                    }
                    None => {
                        ptr::write_unaligned(
                            output.add(ENV_OPTION_TAG_OFFSET) as *mut u32,
                            ENV_OPTION_NONE,
                        );
                    }
                }
            }
            Err(error) => {
                ptr::write_unaligned(
                    output.add(ENV_RESULT_TAG_OFFSET) as *mut u32,
                    ENV_RESULT_ERR,
                );
                ptr::write_unaligned(output.add(ENV_RESULT_PAYLOAD_OFFSET) as *mut u32, error);
            }
        }
    }
}

/// Writes one decimal integer and a newline using the bootstrap runtime ABI.
///
/// Panics never unwind into generated code. Console failures are fatal traps
/// until the staged fallible writer API exists.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_console_print_i64(value: i64) {
    let result = panic::catch_unwind(AssertUnwindSafe(|| print_i64(value)));
    match result {
        Ok(Ok(())) => {}
        Ok(Err(_)) | Err(_) => std::process::abort(),
    }
}

fn assert_eq_i64(expected: i64, actual: i64) {
    if expected != actual {
        let message =
            format!("scatto test assertion failed: expected {expected}, found {actual}\n");
        let _ = io::stderr().write_all(message.as_bytes());
        process::exit(TEST_FAILURE_EXIT_CODE);
    }
}

fn assert_bool(value: bool) {
    if !value {
        let _ = io::stderr().write_all(b"scatto test assertion failed: condition is false\n");
        process::exit(TEST_FAILURE_EXIT_CODE);
    }
}

/// Fails the current isolated test process when two integers differ.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_test_assert_eq_i64(expected: i64, actual: i64) {
    let result = panic::catch_unwind(AssertUnwindSafe(|| assert_eq_i64(expected, actual)));
    if result.is_err() {
        std::process::abort();
    }
}

/// Fails the current isolated test process when a boolean condition is false.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_test_assert_bool(value: u8) {
    let result = panic::catch_unwind(AssertUnwindSafe(|| assert_bool(value != 0)));
    if result.is_err() {
        std::process::abort();
    }
}

fn trap_message(code: u32) -> &'static str {
    match code {
        TRAP_INTEGER_OVERFLOW | TRAP_MIN_DIV_NEG_ONE => "scatto trap: integer overflow\n",
        TRAP_DIVIDE_BY_ZERO => "scatto trap: integer division by zero\n",
        _ => "scatto trap: internal runtime failure\n",
    }
}

fn trap(code: u32) -> ! {
    let message = trap_message(code);
    let _ = io::stderr().write_all(message.as_bytes());
    process::exit(TRAP_EXIT_CODE);
}

/// Terminates the process with the stable M1 trap code contract.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_trap(code: u32) -> ! {
    trap(code)
}

/// Checked signed integer addition for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_add(left: i64, right: i64) -> i64 {
    left.checked_add(right)
        .unwrap_or_else(|| trap(TRAP_INTEGER_OVERFLOW))
}

/// Checked signed integer subtraction for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_sub(left: i64, right: i64) -> i64 {
    left.checked_sub(right)
        .unwrap_or_else(|| trap(TRAP_INTEGER_OVERFLOW))
}

/// Checked signed integer multiplication for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_mul(left: i64, right: i64) -> i64 {
    left.checked_mul(right)
        .unwrap_or_else(|| trap(TRAP_INTEGER_OVERFLOW))
}

/// Checked signed integer division for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_div(left: i64, right: i64) -> i64 {
    if right == 0 {
        trap(TRAP_DIVIDE_BY_ZERO);
    }
    if left == i64::MIN && right == -1 {
        trap(TRAP_MIN_DIV_NEG_ONE);
    }
    left / right
}

/// Checked signed integer remainder for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_rem(left: i64, right: i64) -> i64 {
    if right == 0 {
        trap(TRAP_DIVIDE_BY_ZERO);
    }
    if left == i64::MIN && right == -1 {
        trap(TRAP_MIN_DIV_NEG_ONE);
    }
    left % right
}

/// Checked signed integer negation for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_neg(value: i64) -> i64 {
    value
        .checked_neg()
        .unwrap_or_else(|| trap(TRAP_INTEGER_OVERFLOW))
}

/// Copies one complete aggregate value between non-overlapping stack objects.
///
/// # Safety
///
/// `destination` must be writable for `length` bytes, `source` must be readable
/// for the same length, and the two ranges must not overlap. Generated code
/// upholds this with distinct frame slots and caller-provided result storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_copy_bytes(
    destination: *mut u8,
    source: *const u8,
    length: usize,
) {
    if length == 0 {
        return;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(source, destination, length);
    }
}

/// Opens a read-only file and writes `Result<ReadFile, FsError>` to `output`.
///
/// # Safety
///
/// `path` must reference a live managed `String`. `output` must be writable
/// for the 16-byte `Result` layout described by `scatto-abi`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_fs_open(path: *const u8, output: *mut u8) {
    if output.is_null() {
        runtime_failure("scatto runtime: null filesystem result storage\n");
    }
    let path = match unsafe { managed_path_text(path) } {
        Ok(path) => path,
        Err(error) => {
            write_fs_result_tag(output, FS_RESULT_ERR);
            write_fs_error(output, error);
            return;
        }
    };
    let opened = {
        let _native = worker::NativeBoundary::enter();
        resolve_read_path(&path)
            .and_then(|canonical| File::open(canonical).map_err(|error| fs_error_from_io(&error)))
    };
    match opened {
        Ok(file) => match with_read_files(|table| table.insert(file)) {
            Ok(handle) => {
                write_fs_result_tag(output, FS_RESULT_OK);
                unsafe {
                    ptr::write_unaligned(output.add(FS_RESULT_PAYLOAD_OFFSET) as *mut i64, handle);
                }
            }
            Err(error) => {
                write_fs_result_tag(output, FS_RESULT_ERR);
                write_fs_error(output, error);
            }
        },
        Err(error) => {
            write_fs_result_tag(output, FS_RESULT_ERR);
            write_fs_error(output, error);
        }
    }
}

/// Reads at most `max_bytes` from a permitted path into a managed `Bytes`.
///
/// # Safety
///
/// `path` must reference a live managed `String`. `output` must be writable
/// for the 16-byte `Result` layout described by `scatto-abi`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_fs_read(path: *const u8, max_bytes: i64, output: *mut u8) {
    if output.is_null() {
        runtime_failure("scatto runtime: null filesystem result storage\n");
    }
    let limit = match checked_fs_read_limit(max_bytes) {
        Ok(limit) => limit,
        Err(error) => {
            write_fs_result_tag(output, FS_RESULT_ERR);
            write_fs_error(output, error);
            return;
        }
    };
    let path = match unsafe { managed_path_text(path) } {
        Ok(path) => path,
        Err(error) => {
            write_fs_result_tag(output, FS_RESULT_ERR);
            write_fs_error(output, error);
            return;
        }
    };
    let bytes = {
        let _native = worker::NativeBoundary::enter();
        resolve_read_path(&path)
            .and_then(|canonical| {
                let opened = File::open(canonical).map_err(|error| fs_error_from_io(&error));
                #[cfg(test)]
                if opened.is_ok() {
                    FS_READ_TEST_STAGE.store(3, Ordering::SeqCst);
                }
                opened
            })
            .and_then(|mut file| {
                let mut buffer = Vec::with_capacity(limit.min(8 * 1024));
                let mut limited = std::io::Read::take(&mut file, limit as u64);
                limited
                    .read_to_end(&mut buffer)
                    .map_err(|error| fs_error_from_io(&error))?;
                Ok(buffer)
            })
    };
    match bytes {
        Ok(bytes) => {
            let payload = alloc_text(OBJECT_KIND_BYTES, &bytes) as *mut u8;
            write_fs_result_tag(output, FS_RESULT_OK);
            unsafe {
                ptr::write_unaligned(
                    output.add(FS_RESULT_PAYLOAD_OFFSET) as *mut usize,
                    payload as usize,
                );
            }
        }
        Err(error) => {
            write_fs_result_tag(output, FS_RESULT_ERR);
            write_fs_error(output, error);
        }
    }
}

/// Reads at most `max_bytes` from a read-only file into a managed `Bytes`.
///
/// # Safety
///
/// `output` must be writable for the 16-byte `Result` layout described by
/// `scatto-abi`. `file` must be a live handle or a safely invalid handle; no
/// pointer is dereferenced from it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_fs_read_chunk(file: i64, max_bytes: i64, output: *mut u8) {
    if output.is_null() {
        runtime_failure("scatto runtime: null filesystem result storage\n");
    }
    let limit = match checked_fs_read_limit(max_bytes) {
        Ok(limit) => limit,
        Err(error) => {
            write_fs_result_tag(output, FS_RESULT_ERR);
            write_fs_error(output, error);
            return;
        }
    };
    let bytes = {
        let _native = worker::NativeBoundary::enter();
        with_read_files(|table| {
            let Some(file) = table.file_mut(file) else {
                return Err(FS_ERROR_IO);
            };
            let mut buffer = Vec::with_capacity(limit.min(8 * 1024));
            let mut limited = std::io::Read::take(&mut *file, limit as u64);
            limited
                .read_to_end(&mut buffer)
                .map_err(|error| fs_error_from_io(&error))?;
            Ok(buffer)
        })
    };
    match bytes {
        Ok(bytes) => {
            let payload = alloc_text(OBJECT_KIND_BYTES, &bytes) as *mut u8;
            write_fs_result_tag(output, FS_RESULT_OK);
            unsafe {
                ptr::write_unaligned(
                    output.add(FS_RESULT_PAYLOAD_OFFSET) as *mut usize,
                    payload as usize,
                );
            }
        }
        Err(error) => {
            write_fs_result_tag(output, FS_RESULT_ERR);
            write_fs_error(output, error);
        }
    }
}

/// Closes a read-only resource with generation-safe, best-effort semantics.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_fs_close_read(file: i64) {
    with_read_files(|table| table.close(file));
}

/// Atomically replaces a permitted file with the supplied managed bytes.
///
/// # Safety
///
/// `path` must reference a live managed `String`; `data` must reference a live
/// managed `Bytes` object. `output` must be writable for the 8-byte
/// `Result<Unit, FsError>` layout described by `scatto-abi`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_fs_write_atomic(
    path: *const u8,
    data: *const u8,
    output: *mut u8,
) {
    if output.is_null() {
        runtime_failure("scatto runtime: null filesystem result storage\n");
    }
    let result = unsafe { write_atomic_impl(path, data) };
    write_unit_fs_result(output, result);
}

/// Fills a new managed `Bytes` value with operating-system secure random data.
///
/// # Safety
///
/// `output` must be writable for the 16-byte `Result<Bytes, RandomError>`
/// layout described by `scatto-abi`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_random_secure_bytes(length: i64, output: *mut u8) {
    if output.is_null() {
        runtime_failure("scatto runtime: null random result storage\n");
    }
    unsafe {
        ptr::write_bytes(output, 0, RANDOM_RESULT_SIZE);
    }
    let result = secure_random_bytes_with(length, |bytes| getrandom::fill(bytes).map_err(|_| ()));
    match result {
        Ok(bytes) => {
            let payload = alloc_text(OBJECT_KIND_BYTES, &bytes) as *mut u8;
            write_random_result_tag(output, RANDOM_RESULT_OK);
            unsafe {
                ptr::write_unaligned(
                    output.add(RANDOM_RESULT_PAYLOAD_OFFSET) as *mut usize,
                    payload as usize,
                );
            }
        }
        Err(error) => {
            write_random_result_tag(output, RANDOM_RESULT_ERR);
            unsafe {
                ptr::write_unaligned(
                    output.add(RANDOM_RESULT_PAYLOAD_OFFSET) as *mut u32,
                    error.to_le(),
                );
            }
        }
    }
}

fn secure_random_bytes_with(
    length: i64,
    fill: impl FnOnce(&mut [u8]) -> Result<(), ()>,
) -> Result<Vec<u8>, u32> {
    let length = match usize::try_from(length) {
        Ok(length) if length <= GC_MAX_ALLOCATION => length,
        _ => return Err(RANDOM_ERROR_LIMIT),
    };
    if length == 0 {
        return Ok(Vec::new());
    }
    let mut bytes = vec![0_u8; length];
    let filled = {
        let _native = worker::NativeBoundary::enter();
        fill(&mut bytes)
    };
    filled.map_err(|_| RANDOM_ERROR_UNAVAILABLE)?;
    Ok(bytes)
}

fn write_random_result_tag(output: *mut u8, tag: u32) {
    unsafe {
        ptr::write_unaligned(
            output.add(RANDOM_RESULT_TAG_OFFSET) as *mut u32,
            tag.to_le(),
        );
    }
}

const ROOT_DESCRIPTOR_MAGIC: u32 = 0x5343_5452;
const ROOT_DESCRIPTOR_VERSION: u16 = 1;
const ROOT_HEADER_SIZE: usize = 48;
const ROOT_FIELD_RECORD_SIZE: usize = 16;
const ROOT_VARIANT_RECORD_SIZE: usize = 16;
const ROOT_DESCRIPTOR_MAX_DEPTH: usize = 128;
const ROOT_DESCRIPTOR_MAX_SIZE: usize = 1_048_576;

const ROOT_KIND_POINTER: u16 = 1;
const ROOT_KIND_STRUCT: u16 = 2;
const ROOT_KIND_ENUM: u16 = 3;

const OBJECT_DESCRIPTOR_MAGIC: u32 = 0x5343_4f42;
const OBJECT_DESCRIPTOR_VERSION: u16 = 1;
const OBJECT_KIND_STRING: u16 = 1;
const OBJECT_KIND_BYTES: u16 = 2;
const OBJECT_KIND_ARRAY: u16 = 3;
const OBJECT_KIND_MAP: u16 = 4;
const OBJECT_KIND_JSON: u16 = 5;
const OBJECT_KIND_HTML_DOCUMENT: u16 = 6;
const OBJECT_KIND_HTML_NODE: u16 = 7;
const OBJECT_KIND_TOML: u16 = scatto_abi::OBJECT_KIND_TOML;

const ROOT_KIND_SCALAR: u16 = 4;
const ROOT_KIND_ARRAY: u16 = 5;
const ROOT_KIND_MAP: u16 = 6;

#[repr(C)]
struct PointerRootDescriptor {
    magic: u32,
    version: u16,
    kind: u16,
    size: u32,
    align: u32,
    tag_offset: u32,
    field_count: u32,
    fields_offset: u32,
    variant_count: u32,
    variants_offset: u32,
    blob_size: u32,
    reserved: [u8; 8],
}

const POINTER_ROOT_DESCRIPTOR: PointerRootDescriptor = PointerRootDescriptor {
    magic: ROOT_DESCRIPTOR_MAGIC,
    version: ROOT_DESCRIPTOR_VERSION,
    kind: ROOT_KIND_POINTER,
    size: std::mem::size_of::<usize>() as u32,
    align: std::mem::align_of::<usize>() as u32,
    tag_offset: 0,
    field_count: 0,
    fields_offset: 0,
    variant_count: 0,
    variants_offset: 0,
    blob_size: ROOT_HEADER_SIZE as u32,
    reserved: [0; 8],
};

const ARRAY_HEADER_SIZE: usize = 16;
const MAP_HEADER_SIZE: usize = 48;
const MAP_ENTRY_HEADER_SIZE: usize = 24;
const MAP_INDEX_EMPTY: u32 = u32::MAX;

const KEY_KIND_BOOL: u32 = 1;
const KEY_KIND_I8: u32 = 2;
const KEY_KIND_I16: u32 = 3;
const KEY_KIND_I32: u32 = 4;
const KEY_KIND_I64: u32 = 5;
const KEY_KIND_U8: u32 = 6;
const KEY_KIND_U16: u32 = 7;
const KEY_KIND_U32: u32 = 8;
const KEY_KIND_U64: u32 = 9;
const KEY_KIND_STRING: u32 = 10;
const KEY_KIND_BYTES: u32 = 11;

const GC_DEFAULT_THRESHOLD: usize = 4 * 1024 * 1024;
const GC_IDLE_GROWTH_BYTES: usize = 512 * 1024;
const GC_MAX_ALLOCATION: usize = 64 * 1024 * 1024;
const OBJECT_MAGIC: u64 = 0x5343_4154_544f_424a;
const RUNTIME_FAILURE_EXIT_CODE: i32 = 70;

#[repr(C)]
pub struct ObjectDescriptor {
    magic: u32,
    version: u16,
    kind: u16,
    align: u32,
    payload_align: u32,
    root_blob: usize,
    root_offset: u32,
    reserved: u32,
}

const STRING_DESCRIPTOR: ObjectDescriptor = ObjectDescriptor {
    magic: OBJECT_DESCRIPTOR_MAGIC,
    version: OBJECT_DESCRIPTOR_VERSION,
    kind: OBJECT_KIND_STRING,
    align: 8,
    payload_align: 8,
    root_blob: 0,
    root_offset: 0,
    reserved: 0,
};

const BYTES_DESCRIPTOR: ObjectDescriptor = ObjectDescriptor {
    magic: OBJECT_DESCRIPTOR_MAGIC,
    version: OBJECT_DESCRIPTOR_VERSION,
    kind: OBJECT_KIND_BYTES,
    align: 8,
    payload_align: 8,
    root_blob: 0,
    root_offset: 0,
    reserved: 0,
};

#[repr(C)]
struct ObjectHeader {
    magic: u64,
    descriptor: usize,
    total_size: usize,
    next: usize,
    mark: u32,
    kind: u16,
    reserved: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ArrayHeader {
    length: usize,
    // ABI-compatible with pre-capacity arrays: zero means `capacity == length`.
    capacity: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MapHeader {
    length: usize,
    table_capacity: usize,
    table_offset: usize,
    seed: u64,
    entry_stride: usize,
    entries_offset: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RootEntry {
    pub address: usize,
    pub descriptor: usize,
}

struct HeapState {
    head: usize,
    objects: HashMap<usize, usize>,
    bytes: usize,
    live_bytes: usize,
    threshold: usize,
    stress: bool,
    collections: u64,
}

impl HeapState {
    fn new() -> Self {
        let stress = std::env::var_os("SCATTO_GC_STRESS").is_some_and(|value| value == "1");
        HEAP_BYTES.store(0, Ordering::Relaxed);
        GC_THRESHOLD.store(GC_DEFAULT_THRESHOLD, Ordering::Relaxed);
        GC_STRESS_ENABLED.store(stress, Ordering::Relaxed);
        Self {
            head: 0,
            objects: HashMap::new(),
            bytes: 0,
            live_bytes: 0,
            threshold: GC_DEFAULT_THRESHOLD,
            stress,
            collections: 0,
        }
    }
}

static HEAP: Mutex<Option<HeapState>> = Mutex::new(None);
static HEAP_BYTES: AtomicUsize = AtomicUsize::new(0);
static GC_THRESHOLD: AtomicUsize = AtomicUsize::new(GC_DEFAULT_THRESHOLD);
static GC_STRESS_ENABLED: AtomicBool = AtomicBool::new(false);

fn with_heap<T>(operation: impl FnOnce(&mut HeapState) -> T) -> T {
    worker::claim_managed_thread();
    worker::safepoint();
    with_heap_locked(operation)
}

fn with_heap_locked<T>(operation: impl FnOnce(&mut HeapState) -> T) -> T {
    let mut guard: MutexGuard<'static, Option<HeapState>> =
        HEAP.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    operation(guard.get_or_insert_with(HeapState::new))
}

struct ReadFileSlot {
    generation: u32,
    file: Option<File>,
}

struct ReadFileTable {
    slots: Vec<ReadFileSlot>,
    live: usize,
}

impl ReadFileTable {
    fn new() -> Self {
        Self {
            slots: Vec::new(),
            live: 0,
        }
    }

    fn insert(&mut self, file: File) -> Result<i64, u32> {
        if self.live >= FS_MAX_HANDLES {
            return Err(FS_ERROR_LIMIT);
        }
        let (index, generation) = if let Some((index, slot)) = self
            .slots
            .iter_mut()
            .enumerate()
            .find(|(_, slot)| slot.file.is_none())
        {
            if slot.generation == 0 {
                slot.generation = 1;
            }
            slot.file = Some(file);
            (index, slot.generation)
        } else if self.slots.len() < FS_MAX_HANDLES {
            self.slots.push(ReadFileSlot {
                generation: 1,
                file: Some(file),
            });
            (self.slots.len() - 1, 1)
        } else {
            return Err(FS_ERROR_LIMIT);
        };
        self.live += 1;
        Ok(encode_read_file_handle(index, generation))
    }

    fn file_mut(&mut self, handle: i64) -> Option<&mut File> {
        let (index, generation) = decode_read_file_handle(handle)?;
        let slot = self.slots.get_mut(index)?;
        (slot.generation == generation)
            .then_some(slot.file.as_mut())
            .flatten()
    }

    fn close(&mut self, handle: i64) {
        let Some((index, generation)) = decode_read_file_handle(handle) else {
            return;
        };
        let Some(slot) = self.slots.get_mut(index) else {
            return;
        };
        if slot.generation != generation || slot.file.is_none() {
            return;
        }
        slot.file.take();
        slot.generation = slot.generation.wrapping_add(1).max(1);
        self.live = self.live.saturating_sub(1);
    }
}

static READ_FILES: Mutex<Option<ReadFileTable>> = Mutex::new(None);

fn with_read_files<T>(operation: impl FnOnce(&mut ReadFileTable) -> T) -> T {
    let mut guard: MutexGuard<'static, Option<ReadFileTable>> = READ_FILES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    operation(guard.get_or_insert_with(ReadFileTable::new))
}

fn encode_read_file_handle(index: usize, generation: u32) -> i64 {
    ((u64::from(generation) << 32) | u64::try_from(index + 1).unwrap_or(u64::MAX)) as i64
}

fn decode_read_file_handle(handle: i64) -> Option<(usize, u32)> {
    let raw = u64::try_from(handle).ok()?;
    let index = u32::try_from(raw & u64::from(u32::MAX)).ok()?;
    let generation = u32::try_from(raw >> 32).ok()?;
    if index == 0 || generation == 0 {
        return None;
    }
    Some(((index - 1) as usize, generation))
}

fn checked_fs_read_limit(max_bytes: i64) -> Result<usize, u32> {
    match usize::try_from(max_bytes) {
        Ok(limit) if limit <= GC_MAX_ALLOCATION => Ok(limit),
        _ => Err(FS_ERROR_LIMIT),
    }
}

/// Resolves a managed path through the runner-configured read-root policy.
///
/// # Safety
///
/// `path` must be null or reference a live managed `String` object.
unsafe fn managed_path_text(path: *const u8) -> Result<String, u32> {
    if path.is_null() {
        return Err(FS_ERROR_INVALID_PATH);
    }
    let bytes = validate_text_object(path as usize, OBJECT_KIND_STRING);
    let path_text = str::from_utf8(bytes).map_err(|_| FS_ERROR_INVALID_PATH)?;
    Ok(path_text.to_owned())
}

fn configured_read_roots() -> Result<Vec<PathBuf>, u32> {
    let Some(raw_count) = std::env::var_os(FS_READ_ROOT_COUNT_ENV) else {
        return Ok(Vec::new());
    };
    let Some(raw_count) = raw_count.to_str() else {
        return Err(FS_ERROR_DENIED);
    };
    let count = raw_count.parse::<usize>().map_err(|_| FS_ERROR_DENIED)?;
    if count > FS_MAX_READ_ROOTS {
        return Err(FS_ERROR_DENIED);
    }
    let mut roots = Vec::with_capacity(count);
    for index in 0..count {
        let name = format!("{FS_READ_ROOT_ENV_PREFIX}{index}");
        let Some(raw_root) = std::env::var_os(name) else {
            return Err(FS_ERROR_DENIED);
        };
        let path = PathBuf::from(raw_root);
        let canonical = path.canonicalize().map_err(|_| FS_ERROR_DENIED)?;
        roots.push(canonical);
    }
    Ok(roots)
}

fn resolve_read_path(path_text: &str) -> Result<PathBuf, u32> {
    if path_text.is_empty() {
        return Err(FS_ERROR_INVALID_PATH);
    }
    let roots = configured_read_roots()?;
    if roots.is_empty() {
        return Err(FS_ERROR_DENIED);
    }
    let requested = Path::new(path_text);
    match requested.canonicalize() {
        Ok(canonical) => {
            if path_is_within_roots(&canonical, &roots) {
                Ok(canonical)
            } else {
                Err(FS_ERROR_DENIED)
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let Some(candidate) = missing_path_candidate(requested) else {
                return Err(FS_ERROR_DENIED);
            };
            if path_is_within_roots(&candidate, &roots) {
                Err(FS_ERROR_NOT_FOUND)
            } else {
                Err(FS_ERROR_DENIED)
            }
        }
        Err(error) => Err(fs_error_from_io(&error)),
    }
}

fn missing_path_candidate(requested: &Path) -> Option<PathBuf> {
    let absolute = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(requested)
    };
    let name = absolute.file_name()?;
    if name == "." || name == ".." {
        return None;
    }
    let parent = absolute.parent()?.canonicalize().ok()?;
    Some(parent.join(name))
}

fn path_is_within_roots(canonical: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| {
        if root.is_dir() {
            canonical.starts_with(root)
        } else {
            canonical == root
        }
    })
}

static WRITE_TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);
/// Monotonic collection generation observed by cooperative checkpoints.
///
/// N=1 has no concurrent collector. This counter is the generation boundary
/// that P2/P3 rendezvous can extend without redefining the checkpoint ABI.
static GC_EPOCH: AtomicU64 = AtomicU64::new(1);

struct PendingWrite {
    path: PathBuf,
    active: bool,
}

impl Drop for PendingWrite {
    fn drop(&mut self) {
        if self.active {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Resolves a managed path through the directory-only write-root policy.
///
/// # Safety
///
/// `path` must be null or reference a live managed `String` object.
fn configured_write_roots() -> Result<Vec<PathBuf>, u32> {
    let Some(raw_count) = std::env::var_os(FS_WRITE_ROOT_COUNT_ENV) else {
        return Ok(Vec::new());
    };
    let Some(raw_count) = raw_count.to_str() else {
        return Err(FS_ERROR_DENIED);
    };
    let count = raw_count.parse::<usize>().map_err(|_| FS_ERROR_DENIED)?;
    if count > FS_MAX_WRITE_ROOTS {
        return Err(FS_ERROR_DENIED);
    }
    let mut roots = Vec::with_capacity(count);
    for index in 0..count {
        let name = format!("{FS_WRITE_ROOT_ENV_PREFIX}{index}");
        let Some(raw_root) = std::env::var_os(name) else {
            return Err(FS_ERROR_DENIED);
        };
        let path = PathBuf::from(raw_root);
        let canonical = path.canonicalize().map_err(|_| FS_ERROR_DENIED)?;
        if !canonical.is_dir() {
            return Err(FS_ERROR_DENIED);
        }
        roots.push(canonical);
    }
    Ok(roots)
}

fn resolve_write_path(path_text: &str) -> Result<PathBuf, u32> {
    if path_text.is_empty() {
        return Err(FS_ERROR_INVALID_PATH);
    }
    let roots = configured_write_roots()?;
    if roots.is_empty() {
        return Err(FS_ERROR_DENIED);
    }
    let requested = Path::new(path_text);
    let absolute = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| fs_error_from_io(&error))?
            .join(requested)
    };
    let name = absolute
        .file_name()
        .filter(|name| *name != "." && *name != "..")
        .ok_or(FS_ERROR_INVALID_PATH)?;
    let parent = absolute.parent().ok_or(FS_ERROR_INVALID_PATH)?;
    let canonical_parent = parent
        .canonicalize()
        .map_err(|error| fs_error_from_io(&error))?;
    if !roots.iter().any(|root| canonical_parent.starts_with(root)) {
        return Err(FS_ERROR_DENIED);
    }
    let destination = canonical_parent.join(name);
    match std::fs::symlink_metadata(&destination) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(FS_ERROR_DENIED),
        Ok(metadata) if !metadata.is_file() => Err(FS_ERROR_INVALID_PATH),
        Ok(_) => Ok(destination),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(destination),
        Err(error) => Err(fs_error_from_io(&error)),
    }
}

fn create_atomic_temp(directory: &Path) -> io::Result<(File, PendingWrite)> {
    for _ in 0..64 {
        let counter = WRITE_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = directory.join(format!(
            ".scatto-write-{}-{timestamp}-{counter}",
            process::id()
        ));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => {
                return Ok((file, PendingWrite { path, active: true }));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate an atomic-write temporary file",
    ))
}

fn atomic_replace(destination: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = destination
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "destination has no parent"))?;
    let existing_permissions = match std::fs::symlink_metadata(destination) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "destination is a symbolic link",
            ));
        }
        Ok(metadata) if metadata.is_file() => Some(metadata.permissions()),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "destination is not a regular file",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let (mut temporary, mut pending) = create_atomic_temp(directory)?;
    temporary.write_all(bytes)?;
    if let Some(permissions) = existing_permissions {
        temporary.set_permissions(permissions)?;
    }
    temporary.flush()?;
    drop(temporary);
    std::fs::rename(&pending.path, destination)?;
    pending.active = false;
    Ok(())
}

/// # Safety
///
/// `path` must reference a live managed `String`; `data` must reference a live
/// managed `Bytes` object.
unsafe fn write_atomic_impl(path: *const u8, data: *const u8) -> Result<(), u32> {
    let path = unsafe { managed_path_text(path) }?;
    if data.is_null() {
        runtime_failure("scatto runtime: null managed Bytes for atomic write\n");
    }
    let bytes = validate_text_object(data as usize, OBJECT_KIND_BYTES);
    let bytes = bytes.to_vec();
    let _native = worker::NativeBoundary::enter();
    let destination = resolve_write_path(&path)?;
    atomic_replace(&destination, &bytes).map_err(|error| fs_error_from_io(&error))
}

fn write_unit_fs_result(output: *mut u8, result: Result<(), u32>) {
    if output.is_null() {
        runtime_failure("scatto runtime: null filesystem result storage\n");
    }
    let tag = match result {
        Ok(()) => FS_RESULT_OK,
        Err(error) => {
            unsafe {
                ptr::write_unaligned(
                    output.add(FS_UNIT_RESULT_ERROR_OFFSET) as *mut u32,
                    error.to_le(),
                );
            }
            FS_RESULT_ERR
        }
    };
    unsafe {
        ptr::write_unaligned(
            output.add(FS_UNIT_RESULT_TAG_OFFSET) as *mut u32,
            tag.to_le(),
        );
    }
}

fn fs_error_from_io(error: &io::Error) -> u32 {
    match error.kind() {
        io::ErrorKind::NotFound => FS_ERROR_NOT_FOUND,
        io::ErrorKind::PermissionDenied => FS_ERROR_DENIED,
        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => FS_ERROR_INVALID_PATH,
        _ => FS_ERROR_IO,
    }
}

fn write_fs_result_tag(output: *mut u8, tag: u32) {
    if output.is_null() {
        runtime_failure("scatto runtime: null filesystem result storage\n");
    }
    unsafe {
        ptr::write_unaligned(output.add(FS_RESULT_TAG_OFFSET) as *mut u32, tag.to_le());
    }
}

fn write_fs_error(output: *mut u8, error: u32) {
    if output.is_null() {
        runtime_failure("scatto runtime: null filesystem result storage\n");
    }
    unsafe {
        ptr::write_unaligned(
            output.add(FS_RESULT_ERROR_TAG_OFFSET) as *mut u32,
            error.to_le(),
        );
    }
}

fn runtime_failure(message: &str) -> ! {
    let _ = io::stderr().write_all(message.as_bytes());
    process::exit(RUNTIME_FAILURE_EXIT_CODE)
}

fn validate_object_descriptor(descriptor: usize) -> &'static ObjectDescriptor {
    if descriptor == 0 || !descriptor.is_multiple_of(std::mem::align_of::<ObjectDescriptor>()) {
        runtime_failure("scatto runtime: invalid object descriptor alignment\n");
    }
    let descriptor = unsafe { &*(descriptor as *const ObjectDescriptor) };
    if descriptor.magic != OBJECT_DESCRIPTOR_MAGIC
        || descriptor.version != OBJECT_DESCRIPTOR_VERSION
    {
        runtime_failure("scatto runtime: invalid object descriptor\n");
    }
    if !matches!(
        descriptor.kind,
        OBJECT_KIND_STRING
            | OBJECT_KIND_BYTES
            | OBJECT_KIND_ARRAY
            | OBJECT_KIND_MAP
            | OBJECT_KIND_JSON
            | OBJECT_KIND_HTML_DOCUMENT
            | OBJECT_KIND_HTML_NODE
            | OBJECT_KIND_TOML
    ) {
        runtime_failure("scatto runtime: invalid object kind\n");
    }
    if !descriptor.align.is_power_of_two()
        || !descriptor.payload_align.is_power_of_two()
        || descriptor.align < 8
        || descriptor.payload_align < 8
        || descriptor.payload_align > descriptor.align
    {
        runtime_failure("scatto runtime: invalid object alignment\n");
    }
    if matches!(descriptor.kind, OBJECT_KIND_ARRAY | OBJECT_KIND_MAP) {
        if descriptor.root_blob == 0
            || !descriptor
                .root_blob
                .is_multiple_of(std::mem::align_of::<u64>())
        {
            runtime_failure("scatto runtime: invalid container root descriptor\n");
        }
        if descriptor.root_offset != 0 {
            runtime_failure("scatto runtime: invalid container root offset\n");
        }
    }
    descriptor
}

fn align_up(value: usize, align: usize) -> Option<usize> {
    value
        .checked_add(align.checked_sub(1)?)
        .map(|value| value & !(align - 1))
}

fn object_payload_offset(descriptor: &ObjectDescriptor) -> usize {
    align_up(
        std::mem::size_of::<ObjectHeader>(),
        descriptor.payload_align as usize,
    )
    .unwrap_or_else(|| runtime_failure("scatto runtime: object payload offset overflow\n"))
}

fn object_header(payload: usize) -> (usize, &'static ObjectHeader) {
    let header_address =
        with_heap(|heap| heap.objects.get(&payload).copied()).unwrap_or_else(|| {
            runtime_failure("scatto runtime: managed pointer is not a live object\n")
        });
    let header = unsafe { &*(header_address as *const ObjectHeader) };
    if header.magic != OBJECT_MAGIC {
        runtime_failure("scatto runtime: invalid managed object\n");
    }
    (header_address, header)
}

fn object_payload_size(payload: usize) -> usize {
    let (header_address, header) = object_header(payload);
    let descriptor = validate_object_descriptor(header.descriptor);
    let payload_offset = object_payload_offset(descriptor);
    let expected_payload = header_address
        .checked_add(payload_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: managed payload overflow\n"));
    if expected_payload != payload {
        runtime_failure("scatto runtime: invalid managed payload address\n");
    }
    header
        .total_size
        .checked_sub(payload_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: invalid managed size\n"))
}

/// Resolves a live managed payload to its header and descriptor under a single
/// heap lock.
///
/// Equivalent in validation to calling `object_header` followed by
/// `object_payload_size`, but pays the global heap lock once. Hot runtime
/// entrypoints that need both the descriptor and the payload size should use
/// this to avoid repeated locking and reverse-map lookups.
#[derive(Clone, Copy)]
struct ObjectView {
    payload_size: usize,
    descriptor: &'static ObjectDescriptor,
}

#[derive(Clone, Copy)]
struct CachedObjectView {
    payload: usize,
    gc_epoch: u64,
    view: ObjectView,
}

thread_local! {
    static OBJECT_VIEW_CACHE: Cell<Option<CachedObjectView>> = const { Cell::new(None) };
}

/// Validates a managed payload from an already-resolved header address.
///
/// Does not touch the heap lock; callers own their own single locked lookup of
/// `header_address` in `heap.objects`.
fn resolve_object_view(header_address: usize, payload: usize) -> ObjectView {
    let header = unsafe { &*(header_address as *const ObjectHeader) };
    if header.magic != OBJECT_MAGIC {
        runtime_failure("scatto runtime: invalid managed object\n");
    }
    let descriptor = validate_object_descriptor(header.descriptor);
    let payload_offset = object_payload_offset(descriptor);
    let expected_payload = header_address
        .checked_add(payload_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: managed payload overflow\n"));
    if expected_payload != payload {
        runtime_failure("scatto runtime: invalid managed payload address\n");
    }
    let payload_size = header
        .total_size
        .checked_sub(payload_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: invalid managed size\n"));
    if payload_size > GC_MAX_ALLOCATION {
        runtime_failure("scatto runtime: managed object exceeds allocation limit\n");
    }
    ObjectView {
        payload_size,
        descriptor,
    }
}

fn cached_object_view(payload: usize, gc_epoch: u64) -> Option<ObjectView> {
    OBJECT_VIEW_CACHE.with(|cache| {
        cache
            .get()
            .filter(|entry| entry.payload == payload && entry.gc_epoch == gc_epoch)
            .map(|entry| entry.view)
    })
}

/// Resolves compiler-rooted managed payload metadata without the reverse map.
///
/// # Safety
///
/// `payload` must be the readable base payload address of a live managed
/// allocation whose object header and full descriptor-derived header span are
/// readable for this call. `descriptor` must point to a readable, valid
/// `ObjectDescriptor` that is the exact descriptor for that allocation.
/// The payload must remain live in a compiler-generated root for the whole
/// call, and the caller must be executing on the current managed thread.
unsafe fn trusted_object_view(payload: usize, descriptor: *const ObjectDescriptor) -> ObjectView {
    worker::claim_managed_thread();
    if payload == 0 || descriptor.is_null() {
        runtime_failure("scatto runtime: invalid trusted managed object\n");
    }
    let descriptor_address = descriptor as usize;
    let descriptor = validate_object_descriptor(descriptor_address);
    let payload_offset = object_payload_offset(descriptor);
    let header_address = payload
        .checked_sub(payload_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: invalid managed payload address\n"));
    // SAFETY: this private helper is called only with a live allocation base
    // held in a compiler-generated root; the descriptor determines the exact
    // payload offset and the caller contract excludes interior/foreign pointers.
    let header = unsafe { ptr::read_unaligned(header_address as *const ObjectHeader) };
    if header.magic != OBJECT_MAGIC {
        runtime_failure("scatto runtime: invalid managed object\n");
    }
    if header.descriptor != descriptor_address {
        runtime_failure("scatto runtime: managed descriptor mismatch\n");
    }
    if header.kind != descriptor.kind {
        runtime_failure("scatto runtime: managed object kind mismatch\n");
    }
    let expected_payload = header_address
        .checked_add(payload_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: managed payload overflow\n"));
    if expected_payload != payload {
        runtime_failure("scatto runtime: invalid managed payload address\n");
    }
    let payload_size = header
        .total_size
        .checked_sub(payload_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: invalid managed size\n"));
    if payload_size > GC_MAX_ALLOCATION {
        runtime_failure("scatto runtime: managed object exceeds allocation limit\n");
    }
    ObjectView {
        payload_size,
        descriptor,
    }
}

fn object_view(payload: usize) -> ObjectView {
    worker::claim_managed_thread();
    worker::safepoint();
    let gc_epoch = GC_EPOCH.load(Ordering::Acquire);
    if let Some(view) = cached_object_view(payload, gc_epoch) {
        return view;
    }
    let header_address = with_heap_locked(|heap| heap.objects.get(&payload).copied())
        .unwrap_or_else(|| {
            runtime_failure("scatto runtime: managed pointer is not a live object\n")
        });
    let view = resolve_object_view(header_address, payload);
    OBJECT_VIEW_CACHE.with(|cache| {
        cache.set(Some(CachedObjectView {
            payload,
            gc_epoch,
            view,
        }));
    });
    view
}

/// Resolves operands rooted by the caller at one safepoint under one heap lock.
/// Each header still goes through the normal descriptor and bounds checks.
fn object_views<const N: usize>(payloads: [usize; N]) -> [ObjectView; N] {
    let headers = with_heap(|heap| payloads.map(|payload| heap.objects.get(&payload).copied()));
    std::array::from_fn(|index| {
        let header = headers[index].unwrap_or_else(|| {
            runtime_failure("scatto runtime: managed pointer is not a live object\n")
        });
        resolve_object_view(header, payloads[index])
    })
}

fn object_view_pair(left: usize, right: usize) -> (ObjectView, ObjectView) {
    let [left, right] = object_views([left, right]);
    (left, right)
}

fn text_bytes_slice(payload: usize, payload_size: usize, kind: u16) -> &'static [u8] {
    if kind != OBJECT_KIND_STRING && kind != OBJECT_KIND_BYTES {
        runtime_failure("scatto runtime: text operation on a non-text object\n");
    }
    if payload_size < std::mem::size_of::<usize>() {
        runtime_failure("scatto runtime: truncated managed text\n");
    }
    let length = unsafe { ptr::read_unaligned(payload as *const usize) };
    let data_start = payload
        .checked_add(std::mem::size_of::<usize>())
        .unwrap_or_else(|| runtime_failure("scatto runtime: managed text overflow\n"));
    let data_end = data_start
        .checked_add(length)
        .unwrap_or_else(|| runtime_failure("scatto runtime: managed text overflow\n"));
    let payload_end = payload
        .checked_add(payload_size)
        .unwrap_or_else(|| runtime_failure("scatto runtime: managed text overflow\n"));
    if data_end > payload_end {
        runtime_failure("scatto runtime: managed text length exceeds object size\n");
    }
    unsafe { slice::from_raw_parts(data_start as *const u8, length) }
}

fn object_bytes(payload: usize) -> &'static [u8] {
    let view = object_view(payload);
    text_bytes_slice(payload, view.payload_size, view.descriptor.kind)
}

fn validate_root_descriptor_header(blob: usize, expected_kind: u16) -> (usize, usize, usize) {
    let blob_size = read_descriptor_u32(blob, 36) as usize;
    if !(ROOT_HEADER_SIZE..=ROOT_DESCRIPTOR_MAX_SIZE).contains(&blob_size) {
        runtime_failure("scatto runtime: invalid container descriptor size\n");
    }
    if read_descriptor_u32(blob, 0) != ROOT_DESCRIPTOR_MAGIC
        || read_descriptor_u16(blob, 4) != ROOT_DESCRIPTOR_VERSION
        || read_descriptor_u16(blob, 6) != expected_kind
    {
        runtime_failure("scatto runtime: invalid container descriptor\n");
    }
    let size = read_descriptor_u32(blob, 8) as usize;
    let align = read_descriptor_u32(blob, 12) as usize;
    let child_offset = read_descriptor_u32(blob, 24) as usize;
    if align == 0 || !align.is_power_of_two() {
        runtime_failure("scatto runtime: invalid container element alignment\n");
    }
    if child_offset < ROOT_HEADER_SIZE
        || child_offset > blob_size
        || ROOT_HEADER_SIZE > blob_size - child_offset
    {
        runtime_failure("scatto runtime: invalid nested container descriptor\n");
    }
    (size, align, child_offset)
}

fn container_child(blob: usize, child_offset: usize) -> (usize, usize) {
    let child = blob
        .checked_add(child_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: container child overflow\n"));
    if read_descriptor_u32(child, 0) != ROOT_DESCRIPTOR_MAGIC
        || read_descriptor_u16(child, 4) != ROOT_DESCRIPTOR_VERSION
    {
        runtime_failure("scatto runtime: invalid container child descriptor\n");
    }
    let size = read_descriptor_u32(child, 8) as usize;
    let align = read_descriptor_u32(child, 12) as usize;
    if align == 0 || !align.is_power_of_two() {
        runtime_failure("scatto runtime: invalid container child alignment\n");
    }
    (size, align)
}

fn array_layout(descriptor: &ObjectDescriptor) -> (usize, usize, usize, usize) {
    if descriptor.kind != OBJECT_KIND_ARRAY {
        runtime_failure("scatto runtime: array descriptor kind mismatch\n");
    }
    let blob = descriptor.root_blob;
    let (_, _, child_offset) = validate_root_descriptor_header(blob, ROOT_KIND_ARRAY);
    let (element_size, element_align) = container_child(blob, child_offset);
    let data_offset = align_up(ARRAY_HEADER_SIZE, element_align)
        .unwrap_or_else(|| runtime_failure("scatto runtime: array data offset overflow\n"));
    let stride = align_up(element_size, element_align)
        .unwrap_or_else(|| runtime_failure("scatto runtime: array stride overflow\n"));
    (data_offset, element_size, element_align, stride)
}

fn map_layout(descriptor: &ObjectDescriptor) -> MapLayout {
    if descriptor.kind != OBJECT_KIND_MAP {
        runtime_failure("scatto runtime: map descriptor kind mismatch\n");
    }
    let blob = descriptor.root_blob;
    let (_, _, child_offset) = validate_root_descriptor_header(blob, ROOT_KIND_MAP);
    let key_kind = read_descriptor_u32(blob, 16);
    if !matches!(
        key_kind,
        KEY_KIND_BOOL
            | KEY_KIND_I8
            | KEY_KIND_I16
            | KEY_KIND_I32
            | KEY_KIND_I64
            | KEY_KIND_U8
            | KEY_KIND_U16
            | KEY_KIND_U32
            | KEY_KIND_U64
            | KEY_KIND_STRING
            | KEY_KIND_BYTES
    ) {
        runtime_failure("scatto runtime: invalid map key kind\n");
    }
    let (value_size, value_align) = container_child(blob, child_offset);
    let value_offset = align_up(MAP_ENTRY_HEADER_SIZE, value_align)
        .unwrap_or_else(|| runtime_failure("scatto runtime: map value offset overflow\n"));
    let entry_align = value_align.max(8);
    let entry_stride = align_up(value_offset.saturating_add(value_size), entry_align)
        .unwrap_or_else(|| runtime_failure("scatto runtime: map entry stride overflow\n"));
    let entries_offset = align_up(MAP_HEADER_SIZE, entry_align)
        .unwrap_or_else(|| runtime_failure("scatto runtime: map entries offset overflow\n"));
    (
        entries_offset,
        value_offset,
        entry_stride,
        key_kind,
        value_size,
    )
}

fn managed_text_bytes(payload: usize, expected_kind: u16) -> &'static [u8] {
    text_bytes_from_view(payload, object_view(payload), expected_kind)
}

fn text_bytes_from_view(payload: usize, view: ObjectView, expected_kind: u16) -> &'static [u8] {
    if view.descriptor.kind != expected_kind {
        runtime_failure("scatto runtime: managed text kind mismatch\n");
    }
    text_bytes_slice(payload, view.payload_size, expected_kind)
}

fn checked_utf8(bytes: &[u8]) -> &str {
    simdutf8::compat::from_utf8(bytes)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: corrupted managed String\n"))
}

fn validate_text_object(payload: usize, expected_kind: u16) -> &'static [u8] {
    let bytes = managed_text_bytes(payload, expected_kind);
    if expected_kind == OBJECT_KIND_STRING && str::from_utf8(bytes).is_err() {
        runtime_failure("scatto runtime: corrupted managed String\n");
    }
    bytes
}

/// Compares two text key payloads under a single heap lock.
fn text_key_equal(left: usize, right: usize, expected_kind: u16) -> bool {
    let (left_view, right_view) = object_view_pair(left, right);
    if left_view.descriptor.kind != expected_kind || right_view.descriptor.kind != expected_kind {
        runtime_failure("scatto runtime: managed text kind mismatch\n");
    }
    let left_bytes = text_bytes_slice(left, left_view.payload_size, expected_kind);
    let right_bytes = text_bytes_slice(right, right_view.payload_size, expected_kind);
    if expected_kind == OBJECT_KIND_STRING
        && (str::from_utf8(left_bytes).is_err() || str::from_utf8(right_bytes).is_err())
    {
        runtime_failure("scatto runtime: corrupted managed String\n");
    }
    left_bytes == right_bytes
}

fn collect_with_roots(heap: &mut HeapState, roots: &[RootEntry]) {
    for &header in heap.objects.values() {
        unsafe {
            (*(header as *mut ObjectHeader)).mark = 0;
        }
    }

    let mut worklist = Vec::new();
    for entry in roots {
        if entry.address != 0 && entry.descriptor != 0 {
            if !validate_worker_root_entry(entry) {
                runtime_failure("scatto runtime: invalid root descriptor\n");
            }
            scan_root(
                entry.address,
                entry.descriptor,
                0,
                0,
                &heap.objects,
                &mut worklist,
            );
        }
    }

    while let Some(payload) = worklist.pop() {
        let Some(&header) = heap.objects.get(&payload) else {
            continue;
        };
        scan_object(header, &heap.objects, &mut worklist);
    }

    let mut previous = 0usize;
    let mut current = heap.head;
    let mut live_bytes = 0usize;
    while current != 0 {
        let header = unsafe { &mut *(current as *mut ObjectHeader) };
        let next_header = header.next;
        if header.mark != 0 {
            live_bytes = live_bytes.saturating_add(header.total_size);
            previous = current;
            current = next_header;
        } else {
            let descriptor = validate_object_descriptor(header.descriptor);
            let payload = current
                .checked_add(object_payload_offset(descriptor))
                .unwrap_or_else(|| runtime_failure("scatto runtime: invalid object address\n"));
            let align = usize::try_from(descriptor.align)
                .unwrap_or_else(|_| runtime_failure("scatto runtime: invalid object alignment\n"));
            heap.objects.remove(&payload);
            heap.bytes = heap.bytes.saturating_sub(header.total_size);
            if previous == 0 {
                heap.head = next_header;
            } else {
                unsafe {
                    (*(previous as *mut ObjectHeader)).next = next_header;
                }
            }
            unsafe {
                dealloc(
                    current as *mut u8,
                    Layout::from_size_align(header.total_size, align)
                        .unwrap_or_else(|_| runtime_failure("scatto runtime: invalid layout\n")),
                );
            }
            current = next_header;
        }
    }
    heap.live_bytes = live_bytes;
    heap.threshold = GC_DEFAULT_THRESHOLD.max(live_bytes.saturating_mul(2));
    heap.collections = heap.collections.saturating_add(1);
    HEAP_BYTES.store(heap.bytes, Ordering::Release);
    GC_THRESHOLD.store(heap.threshold, Ordering::Release);
}

fn validate_worker_root_entry(entry: &RootEntry) -> bool {
    let Some(size) = read_root_u32(entry.descriptor, 8) else {
        return false;
    };
    let Some(align) = read_root_u32(entry.descriptor, 12) else {
        return false;
    };
    let size = size as usize;
    let align = align as usize;
    if size == 0 || align == 0 || !align.is_power_of_two() {
        return false;
    }
    validate_root_descriptor_node(entry.descriptor, entry.descriptor, 0, size, size).is_some()
}

pub(crate) fn current_gc_epoch() -> u64 {
    GC_EPOCH.load(Ordering::Acquire)
}

pub(crate) fn collect_garbage_with_timeout(
    timeout: std::time::Duration,
) -> Result<(), worker::StwError> {
    let epoch_before = current_gc_epoch();
    let snapshot = match worker::begin_gc(timeout) {
        Ok(snapshot) => snapshot,
        Err(worker::StwError::Coalesced) => {
            return coalesced_collection_result(epoch_before);
        }
        Err(error) => return Err(error),
    };
    debug_assert!(snapshot.epoch > 0);
    GC_EPOCH.fetch_add(1, Ordering::AcqRel);
    with_heap(|heap| collect_with_roots(heap, &snapshot.roots));
    worker::finish_gc(snapshot);
    Ok(())
}

fn coalesced_collection_result(epoch_before: u64) -> Result<(), worker::StwError> {
    if current_gc_epoch() == epoch_before {
        Err(worker::StwError::CoalescedWithoutProgress)
    } else {
        Ok(())
    }
}

fn collect_garbage() -> Result<(), worker::StwError> {
    collect_garbage_with_timeout(worker::gc_watchdog())
}

fn collect_idle_heap() -> bool {
    let grew = HEAP_BYTES.load(Ordering::Relaxed) >= GC_IDLE_GROWTH_BYTES
        && with_heap(|heap| heap.bytes.saturating_sub(heap.live_bytes) >= GC_IDLE_GROWTH_BYTES);
    if grew {
        scatto_rt_gc_collect();
        // The worker has left all synchronous regex calls at this idle point.
        // Keep its most recent engines and release the cold search caches.
        regex_runtime::trim_idle_cache();
    }
    grew
}

fn allocation_needs_collection(requested: usize) -> bool {
    GC_STRESS_ENABLED.load(Ordering::Relaxed)
        || HEAP_BYTES.load(Ordering::Relaxed).saturating_add(requested)
            >= GC_THRESHOLD.load(Ordering::Relaxed)
}

fn scan_object(header_address: usize, objects: &HashMap<usize, usize>, worklist: &mut Vec<usize>) {
    let header = unsafe { &*(header_address as *const ObjectHeader) };
    if header.magic != OBJECT_MAGIC {
        runtime_failure("scatto runtime: corrupt object header during collection\n");
    }
    let descriptor = validate_object_descriptor(header.descriptor);
    let payload_offset = object_payload_offset(descriptor);
    let payload = header_address
        .checked_add(payload_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: object address overflow\n"));
    let payload_size = header
        .total_size
        .checked_sub(payload_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: invalid object payload size\n"));
    match descriptor.kind {
        OBJECT_KIND_STRING | OBJECT_KIND_BYTES => {
            if descriptor.root_blob != 0 {
                scan_root(
                    payload,
                    descriptor.root_blob,
                    descriptor.root_offset as usize,
                    0,
                    objects,
                    worklist,
                );
            }
        }
        OBJECT_KIND_ARRAY => {
            scan_array_object(payload, payload_size, descriptor, objects, worklist)
        }
        OBJECT_KIND_MAP => scan_map_object(payload, payload_size, descriptor, objects, worklist),
        OBJECT_KIND_JSON | OBJECT_KIND_HTML_DOCUMENT | OBJECT_KIND_TOML => {}
        OBJECT_KIND_HTML_NODE => {
            if !html::is_html_node_descriptor(descriptor) {
                runtime_failure("scatto runtime: HTML node descriptor mismatch\n");
            }
            if payload_size != html::HTML_NODE_SIZE {
                runtime_failure("scatto runtime: invalid HTML node handle size\n");
            }
            // SAFETY: the marked allocation has the fixed HTML node layout.
            // The allocator initializes the document word and the runtime sets
            // it before publishing the node, without an intervening safepoint.
            let document = unsafe { ptr::read_unaligned(payload as *const usize) };
            mark_pointer(document, objects, worklist);
        }
        _ => runtime_failure("scatto runtime: unknown object kind during collection\n"),
    }
}

fn scan_array_object(
    payload: usize,
    payload_size: usize,
    descriptor: &ObjectDescriptor,
    objects: &HashMap<usize, usize>,
    worklist: &mut Vec<usize>,
) {
    let (data_offset, element_size, _, stride) = array_layout(descriptor);
    if payload_size < data_offset {
        runtime_failure("scatto runtime: truncated array object\n");
    }
    let length = unsafe { ptr::read_unaligned(payload as *const usize) };
    let element_bytes = length
        .checked_mul(stride)
        .unwrap_or_else(|| runtime_failure("scatto runtime: array element bytes overflow\n"));
    let end = data_offset
        .checked_add(element_bytes)
        .unwrap_or_else(|| runtime_failure("scatto runtime: array object size overflow\n"));
    if end > payload_size {
        runtime_failure("scatto runtime: array length exceeds object size\n");
    }
    let child_offset = read_descriptor_u32(descriptor.root_blob, 24) as usize;
    for index in 0..length {
        let address = payload
            .checked_add(data_offset)
            .and_then(|base| base.checked_add(index.checked_mul(stride)?))
            .unwrap_or_else(|| runtime_failure("scatto runtime: array element address overflow\n"));
        scan_descriptor(
            address,
            element_size,
            descriptor.root_blob,
            child_offset,
            0,
            objects,
            worklist,
        );
    }
}

fn scan_map_object(
    payload: usize,
    payload_size: usize,
    descriptor: &ObjectDescriptor,
    objects: &HashMap<usize, usize>,
    worklist: &mut Vec<usize>,
) {
    if payload_size < MAP_HEADER_SIZE {
        runtime_failure("scatto runtime: truncated map object\n");
    }
    let layout = map_layout(descriptor);
    let header = map_geometry_with_layout(payload, payload_size, layout);
    let (_, value_offset, _, key_kind, value_size) = layout;
    let child_offset = read_descriptor_u32(descriptor.root_blob, 24) as usize;
    let entries_end = header
        .length
        .checked_mul(header.entry_stride)
        .and_then(|bytes| bytes.checked_add(header.entries_offset))
        .unwrap_or_else(|| runtime_failure("scatto runtime: map entries overflow\n"));
    if entries_end > payload_size {
        runtime_failure("scatto runtime: map length exceeds object size\n");
    }
    for index in 0..header.length {
        let entry =
            header
                .entries_offset
                .checked_add(index.checked_mul(header.entry_stride).unwrap_or_else(|| {
                    runtime_failure("scatto runtime: map entry stride overflow\n")
                }))
                .and_then(|offset| payload.checked_add(offset))
                .unwrap_or_else(|| runtime_failure("scatto runtime: map entry address overflow\n"));
        if matches!(key_kind, KEY_KIND_STRING | KEY_KIND_BYTES) {
            mark_pointer(
                unsafe { ptr::read_unaligned(entry as *const usize) },
                objects,
                worklist,
            );
        }
        let value = entry
            .checked_add(value_offset)
            .unwrap_or_else(|| runtime_failure("scatto runtime: map value address overflow\n"));
        scan_descriptor(
            value,
            value_size,
            descriptor.root_blob,
            child_offset,
            0,
            objects,
            worklist,
        );
    }
}

fn scan_root(
    address: usize,
    descriptor: usize,
    descriptor_offset: usize,
    depth: usize,
    objects: &HashMap<usize, usize>,
    worklist: &mut Vec<usize>,
) {
    let blob_size = read_descriptor_u32(descriptor, 36) as usize;
    if blob_size == 0 || blob_size > ROOT_DESCRIPTOR_MAX_SIZE {
        runtime_failure("scatto runtime: invalid root descriptor size\n");
    }
    scan_descriptor(
        address,
        usize::MAX,
        descriptor,
        descriptor_offset,
        depth,
        objects,
        worklist,
    );
}

pub(crate) fn validate_task_root_descriptor(
    descriptor: usize,
    storage_size: usize,
    storage_align: usize,
) -> bool {
    if descriptor == 0
        || storage_size == 0
        || !storage_align.is_power_of_two()
        || storage_align == 0
    {
        return false;
    }
    let Some((size, align)) =
        validate_root_descriptor_node(descriptor, descriptor, 0, storage_size, storage_size)
    else {
        return false;
    };
    size == storage_size && align == storage_align
}

/// Checks that a frame offset/size pair names one exact field in a validated
/// frame descriptor, rather than an arbitrary slice of the task payload.
pub(crate) fn validate_frame_destination(
    descriptor: usize,
    frame_size: usize,
    frame_align: usize,
    destination_offset: usize,
    destination_size: usize,
) -> bool {
    if descriptor == 0
        || frame_align == 0
        || !frame_align.is_power_of_two()
        || destination_offset > frame_size
        || destination_size > frame_size.saturating_sub(destination_offset)
    {
        return false;
    }
    let Some((validated_size, validated_align)) =
        validate_root_descriptor_node(descriptor, descriptor, 0, frame_size, frame_size)
    else {
        return false;
    };
    if validated_size != frame_size
        || validated_align != frame_align
        || read_root_u16(descriptor, 6) != Some(ROOT_KIND_STRUCT)
    {
        return false;
    }
    let Some(field_count) = read_root_u32(descriptor, 20) else {
        return false;
    };
    let Some(fields_offset) = read_root_u32(descriptor, 24) else {
        return false;
    };
    let Some(fields_start) = descriptor.checked_add(fields_offset as usize) else {
        return false;
    };
    for index in 0..field_count as usize {
        let Some(field) = fields_start.checked_add(index.saturating_mul(ROOT_FIELD_RECORD_SIZE))
        else {
            return false;
        };
        if read_root_u32(field, 0) != Some(destination_offset as u32) {
            continue;
        }
        let Some(nested_offset) = read_root_u32(field, 8) else {
            continue;
        };
        let Some(nested) = descriptor.checked_add(nested_offset as usize) else {
            continue;
        };
        let Some((nested_size, nested_align)) =
            validate_root_descriptor_node(descriptor, nested, 1, frame_size, frame_size)
        else {
            continue;
        };
        if nested_size == destination_size
            && (destination_size == 0 || destination_offset.is_multiple_of(nested_align))
        {
            return true;
        }
    }
    false
}

fn validate_root_descriptor_node(
    blob: usize,
    node: usize,
    depth: usize,
    storage_size: usize,
    root_storage_size: usize,
) -> Option<(usize, usize)> {
    if depth >= ROOT_DESCRIPTOR_MAX_DEPTH {
        return None;
    }
    let blob_size = read_root_u32(blob, 36)? as usize;
    if !(ROOT_HEADER_SIZE..=ROOT_DESCRIPTOR_MAX_SIZE).contains(&blob_size) {
        return None;
    }
    let offset = node.checked_sub(blob)?;
    if offset > blob_size || ROOT_HEADER_SIZE > blob_size - offset {
        return None;
    }
    if read_root_u32(node, 0)? != ROOT_DESCRIPTOR_MAGIC
        || read_root_u16(node, 4)? != ROOT_DESCRIPTOR_VERSION
    {
        return None;
    }
    let kind = read_root_u16(node, 6)?;
    let size = read_root_u32(node, 8)? as usize;
    let align = read_root_u32(node, 12)? as usize;
    if size > storage_size || align == 0 || !align.is_power_of_two() {
        return None;
    }
    let field_count = read_root_u32(node, 20)? as usize;
    let fields_offset = read_root_u32(node, 24)? as usize;
    let variant_count = read_root_u32(node, 28)? as usize;
    let variants_offset = read_root_u32(node, 32)? as usize;

    match kind {
        ROOT_KIND_POINTER => {
            if size < std::mem::size_of::<usize>() || field_count != 0 || variant_count != 0 {
                return None;
            }
        }
        ROOT_KIND_STRUCT => {
            if variant_count != 0 {
                return None;
            }
            validate_root_fields(
                blob,
                blob_size,
                fields_offset,
                field_count,
                storage_size,
                depth,
            )?;
        }
        ROOT_KIND_ENUM => {
            if field_count != 0 {
                return None;
            }
            let tag_offset = read_root_u32(node, 16)? as usize;
            if tag_offset.checked_add(4)? > size {
                return None;
            }
            if variants_offset > blob_size
                || variant_count.saturating_mul(ROOT_VARIANT_RECORD_SIZE)
                    > blob_size.saturating_sub(variants_offset)
            {
                return None;
            }
            let variants_start = blob.checked_add(variants_offset)?;
            for index in 0..variant_count {
                let variant = variants_start.checked_add(index * ROOT_VARIANT_RECORD_SIZE)?;
                let variant_field_count = read_root_u32(variant, 4)? as usize;
                let variant_fields_offset = read_root_u32(variant, 8)? as usize;
                validate_root_fields(
                    blob,
                    blob_size,
                    variant_fields_offset,
                    variant_field_count,
                    storage_size,
                    depth,
                )?;
            }
        }
        ROOT_KIND_SCALAR => {
            if field_count != 0 || variant_count != 0 {
                return None;
            }
        }
        _ => return None,
    }
    if size > root_storage_size {
        return None;
    }
    Some((size, align))
}

fn validate_root_fields(
    blob: usize,
    blob_size: usize,
    fields_offset: usize,
    field_count: usize,
    storage_size: usize,
    depth: usize,
) -> Option<()> {
    if field_count == 0 {
        return Some(());
    }
    if fields_offset > blob_size
        || field_count.saturating_mul(ROOT_FIELD_RECORD_SIZE)
            > blob_size.saturating_sub(fields_offset)
    {
        return None;
    }
    let fields_start = blob.checked_add(fields_offset)?;
    for index in 0..field_count {
        let field = fields_start.checked_add(index * ROOT_FIELD_RECORD_SIZE)?;
        let offset = read_root_u32(field, 0)? as usize;
        let nested_offset = read_root_u32(field, 8)? as usize;
        let nested = blob.checked_add(nested_offset)?;
        if nested_offset.checked_add(ROOT_HEADER_SIZE)? > blob_size {
            return None;
        }
        let (nested_size, _) =
            validate_root_descriptor_node(blob, nested, depth + 1, storage_size, storage_size)?;
        if offset.checked_add(nested_size)? > storage_size {
            return None;
        }
    }
    Some(())
}

fn read_root_u16(blob: usize, offset: usize) -> Option<u16> {
    let address = blob.checked_add(offset)?;
    Some(unsafe { ptr::read_unaligned(address as *const u16) })
}

fn read_root_u32(blob: usize, offset: usize) -> Option<u32> {
    let address = blob.checked_add(offset)?;
    Some(unsafe { ptr::read_unaligned(address as *const u32) })
}

fn scan_descriptor(
    address: usize,
    storage_size: usize,
    blob: usize,
    descriptor_offset: usize,
    depth: usize,
    objects: &HashMap<usize, usize>,
    worklist: &mut Vec<usize>,
) {
    if depth >= ROOT_DESCRIPTOR_MAX_DEPTH {
        runtime_failure("scatto runtime: root descriptor depth exceeded\n");
    }
    let blob_size = read_descriptor_u32(blob, 36) as usize;
    if descriptor_offset > blob_size || ROOT_HEADER_SIZE > blob_size - descriptor_offset {
        runtime_failure("scatto runtime: root descriptor offset outside blob\n");
    }
    let base = blob
        .checked_add(descriptor_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: root descriptor overflow\n"));
    if read_descriptor_u32(base, 0) != ROOT_DESCRIPTOR_MAGIC {
        runtime_failure("scatto runtime: invalid root descriptor magic\n");
    }
    if read_descriptor_u16(base, 4) != ROOT_DESCRIPTOR_VERSION {
        runtime_failure("scatto runtime: unsupported root descriptor version\n");
    }
    let kind = read_descriptor_u16(base, 6);
    let size = read_descriptor_u32(base, 8) as usize;
    let align = read_descriptor_u32(base, 12) as usize;
    if (storage_size != usize::MAX && size > storage_size) || !align.is_power_of_two() || align == 0
    {
        runtime_failure("scatto runtime: root descriptor exceeds stack storage\n");
    }
    let field_count = read_descriptor_u32(base, 20) as usize;
    let fields_offset = read_descriptor_u32(base, 24) as usize;
    let variant_count = read_descriptor_u32(base, 28) as usize;
    let variants_offset = read_descriptor_u32(base, 32) as usize;

    match kind {
        ROOT_KIND_POINTER => {
            if size < std::mem::size_of::<usize>() {
                runtime_failure("scatto runtime: pointer descriptor is too small\n");
            }
            if field_count != 0 || variant_count != 0 {
                runtime_failure("scatto runtime: pointer descriptor has field tables\n");
            }
            let pointer = read_descriptor_usize(address, 0);
            mark_pointer(pointer, objects, worklist);
        }
        ROOT_KIND_STRUCT => {
            scan_fields(
                address,
                size,
                blob,
                blob_size,
                fields_offset,
                field_count,
                depth,
                objects,
                worklist,
            );
            if variant_count != 0 {
                runtime_failure("scatto runtime: struct descriptor has variants\n");
            }
        }
        ROOT_KIND_ENUM => {
            if field_count != 0 {
                runtime_failure("scatto runtime: enum descriptor has direct fields\n");
            }
            let tag_offset = read_descriptor_u32(base, 16) as usize;
            if tag_offset + 4 > size {
                runtime_failure("scatto runtime: enum tag is outside the value\n");
            }
            let tag = read_descriptor_u32(address, tag_offset);
            let variants_start = blob
                .checked_add(variants_offset)
                .unwrap_or_else(|| runtime_failure("scatto runtime: variant offset overflow\n"));
            if variants_offset > blob_size
                || variant_count.saturating_mul(ROOT_VARIANT_RECORD_SIZE)
                    > blob_size.saturating_sub(variants_offset)
            {
                runtime_failure("scatto runtime: variant table outside descriptor blob\n");
            }
            let mut found = None;
            for index in 0..variant_count {
                let variant = variants_start + index * ROOT_VARIANT_RECORD_SIZE;
                if read_descriptor_u32(variant, 0) == tag {
                    found = Some(variant);
                    break;
                }
            }
            let Some(variant) = found else {
                runtime_failure("scatto runtime: invalid tag in managed value\n");
            };
            let variant_count = read_descriptor_u32(variant, 4) as usize;
            let fields_offset = read_descriptor_u32(variant, 8) as usize;
            scan_fields(
                address,
                size,
                blob,
                blob_size,
                fields_offset,
                variant_count,
                depth,
                objects,
                worklist,
            );
        }
        ROOT_KIND_SCALAR => {
            if field_count != 0 || variant_count != 0 {
                runtime_failure("scatto runtime: scalar descriptor has field tables\n");
            }
            if size > storage_size {
                runtime_failure("scatto runtime: scalar descriptor exceeds storage\n");
            }
        }
        _ => runtime_failure("scatto runtime: unknown root descriptor kind\n"),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "descriptor walking keeps validated ABI fields explicit"
)]
fn scan_fields(
    address: usize,
    storage_size: usize,
    blob: usize,
    blob_size: usize,
    fields_offset: usize,
    field_count: usize,
    depth: usize,
    objects: &HashMap<usize, usize>,
    worklist: &mut Vec<usize>,
) {
    if field_count == 0 {
        return;
    }
    if fields_offset > blob_size
        || field_count.saturating_mul(ROOT_FIELD_RECORD_SIZE)
            > blob_size.saturating_sub(fields_offset)
    {
        runtime_failure("scatto runtime: field table outside descriptor blob\n");
    }
    let fields_start = blob
        .checked_add(fields_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: field table overflow\n"));
    for index in 0..field_count {
        let field = fields_start + index * ROOT_FIELD_RECORD_SIZE;
        let offset = read_descriptor_u32(field, 0) as usize;
        let nested_offset = read_descriptor_u32(field, 8) as usize;
        let nested_base = blob
            .checked_add(nested_offset)
            .unwrap_or_else(|| runtime_failure("scatto runtime: nested descriptor overflow\n"));
        if nested_offset + ROOT_HEADER_SIZE > blob_size {
            runtime_failure("scatto runtime: nested descriptor outside blob\n");
        }
        let nested_size = read_descriptor_u32(nested_base, 8) as usize;
        if offset
            .checked_add(nested_size)
            .is_none_or(|end| end > storage_size)
        {
            runtime_failure("scatto runtime: nested field outside storage\n");
        }
        let field_address = address
            .checked_add(offset)
            .unwrap_or_else(|| runtime_failure("scatto runtime: nested field address overflow\n"));
        scan_descriptor(
            field_address,
            storage_size - offset,
            blob,
            nested_offset,
            depth + 1,
            objects,
            worklist,
        );
    }
}

fn mark_pointer(pointer: usize, objects: &HashMap<usize, usize>, worklist: &mut Vec<usize>) {
    if pointer == 0 {
        return;
    }
    let Some(&header) = objects.get(&pointer) else {
        runtime_failure("scatto runtime: root contains a non-object pointer\n");
    };
    let object = unsafe { &mut *(header as *mut ObjectHeader) };
    if object.mark == 0 {
        object.mark = 1;
        worklist.push(pointer);
    }
}

fn read_descriptor_u16(base: usize, offset: usize) -> u16 {
    unsafe { ptr::read_unaligned((base + offset) as *const u16) }
}

fn read_descriptor_u32(base: usize, offset: usize) -> u32 {
    unsafe { ptr::read_unaligned((base + offset) as *const u32) }
}

fn read_descriptor_usize(base: usize, offset: usize) -> usize {
    unsafe { ptr::read_unaligned((base + offset) as *const usize) }
}

fn alloc_raw(descriptor: usize, payload_size: usize) -> usize {
    let descriptor = validate_object_descriptor(descriptor);
    if payload_size > GC_MAX_ALLOCATION {
        runtime_failure("scatto runtime: allocation exceeds the limit\n");
    }
    let payload_offset = object_payload_offset(descriptor);
    let total_size = payload_offset
        .checked_add(payload_size)
        .unwrap_or_else(|| runtime_failure("scatto runtime: allocation size overflow\n"));
    let align = usize::try_from(descriptor.align)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: invalid object alignment\n"));
    let layout = Layout::from_size_align(total_size, align)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: invalid allocation layout\n"));
    if allocation_needs_collection(total_size) {
        collect_garbage().unwrap_or_else(|error| {
            runtime_failure(match error {
                worker::StwError::NotManaged => {
                    "scatto runtime: collection requested outside a managed worker\n"
                }
                worker::StwError::Coalesced => {
                    "scatto runtime: coalesced collection escaped the entry point\n"
                }
                worker::StwError::CoalescedWithoutProgress => {
                    "scatto runtime: coalesced GC request made no progress\n"
                }
                worker::StwError::Watchdog { .. } => {
                    "scatto runtime: GC rendezvous watchdog expired\n"
                }
            })
        });
    }
    with_heap(|heap| {
        let raw = unsafe { alloc(layout) };
        if raw.is_null() {
            runtime_failure("scatto runtime: allocation failed\n");
        }
        let header = raw as *mut ObjectHeader;
        unsafe {
            ptr::write(
                header,
                ObjectHeader {
                    magic: OBJECT_MAGIC,
                    descriptor: descriptor as *const ObjectDescriptor as usize,
                    total_size,
                    next: heap.head,
                    mark: 0,
                    kind: descriptor.kind,
                    reserved: 0,
                },
            );
        }
        let payload = unsafe { raw.add(payload_offset) } as usize;
        heap.head = raw as usize;
        heap.objects.insert(payload, raw as usize);
        heap.bytes = heap.bytes.saturating_add(total_size);
        HEAP_BYTES.store(heap.bytes, Ordering::Release);
        payload
    })
}

fn alloc_text(kind: u16, bytes: &[u8]) -> usize {
    match kind {
        OBJECT_KIND_STRING => {
            let text = str::from_utf8(bytes).unwrap_or_else(|_| {
                runtime_failure("scatto runtime: String source is not valid UTF-8\n")
            });
            alloc_string(text)
        }
        OBJECT_KIND_BYTES => alloc_text_payload(&BYTES_DESCRIPTOR, bytes),
        _ => runtime_failure("scatto runtime: invalid text kind\n"),
    }
}

fn alloc_string(text: &str) -> usize {
    alloc_text_payload(&STRING_DESCRIPTOR, text.as_bytes())
}

fn alloc_text_payload(descriptor: &ObjectDescriptor, bytes: &[u8]) -> usize {
    let payload_size = std::mem::size_of::<usize>()
        .checked_add(bytes.len())
        .unwrap_or_else(|| runtime_failure("scatto runtime: text size overflow\n"));
    let payload = alloc_raw(descriptor as *const ObjectDescriptor as usize, payload_size);
    unsafe {
        ptr::write_unaligned(payload as *mut usize, bytes.len());
        if !bytes.is_empty() {
            ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                (payload + std::mem::size_of::<usize>()) as *mut u8,
                bytes.len(),
            );
        }
    }
    payload
}

fn write_text_result(output: usize, value: Option<usize>, error: Option<u32>) {
    if output == 0 {
        runtime_failure("scatto runtime: missing text result storage\n");
    }
    unsafe {
        if let Some(error) = error {
            ptr::write_unaligned(output as *mut u32, 0);
            ptr::write_unaligned((output + 8) as *mut u32, error);
        } else {
            ptr::write_unaligned(output as *mut u32, 1);
            ptr::write_unaligned(
                (output + 8) as *mut usize,
                value.unwrap_or_else(|| runtime_failure("scatto runtime: missing text result\n")),
            );
        }
    }
}

#[unsafe(no_mangle)]
/// Allocates a managed object from a runtime-validated descriptor.
///
/// # Safety
///
/// `descriptor` must point to a readable descriptor for the duration of the call.
pub unsafe extern "C" fn scatto_rt_alloc(
    descriptor: *const ObjectDescriptor,
    payload_size: usize,
) -> *mut u8 {
    alloc_raw(descriptor as usize, payload_size) as *mut u8
}

#[unsafe(no_mangle)]
/// Registers a compiler-owned root frame with the runtime.
///
/// # Safety
///
/// `entries` must point to `count` initialized, writable root entries that stay
/// alive until the matching pop.
pub unsafe extern "C" fn scatto_rt_roots_push(entries: *mut RootEntry, count: usize) {
    worker::claim_managed_thread();
    if count == 0 {
        return;
    }
    if entries.is_null() {
        runtime_failure("scatto runtime: null root frame\n");
    }
    worker::push_root_frame(entries as usize, count);
}

#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_roots_pop() {
    worker::claim_managed_thread();
    if !worker::pop_root_frame() {
        runtime_failure("scatto runtime: root frame underflow\n");
    }
}

#[unsafe(no_mangle)]
/// Copies UTF-8 bytes into a new managed String.
///
/// # Safety
///
/// For a non-zero `length`, `data` must point to that many readable bytes.
pub unsafe extern "C" fn scatto_rt_string_new(data: *const u8, length: usize) -> *mut u8 {
    let bytes = if length == 0 {
        &[]
    } else {
        if data.is_null() {
            runtime_failure("scatto runtime: null string source\n");
        }
        unsafe { slice::from_raw_parts(data, length) }
    };
    alloc_text(OBJECT_KIND_STRING, bytes) as *mut u8
}

#[unsafe(no_mangle)]
/// Copies bytes into a new managed Bytes value.
///
/// # Safety
///
/// For a non-zero `length`, `data` must point to that many readable bytes.
pub unsafe extern "C" fn scatto_rt_bytes_new(data: *const u8, length: usize) -> *mut u8 {
    let bytes = if length == 0 {
        &[]
    } else {
        if data.is_null() {
            runtime_failure("scatto runtime: null bytes source\n");
        }
        unsafe { slice::from_raw_parts(data, length) }
    };
    alloc_text(OBJECT_KIND_BYTES, bytes) as *mut u8
}

#[unsafe(no_mangle)]
/// Returns the byte length of a managed String.
///
/// # Safety
///
/// `value` must be a live managed String pointer.
pub unsafe extern "C" fn scatto_rt_string_len(value: *const u8) -> usize {
    validate_text_object(value as usize, OBJECT_KIND_STRING).len()
}

#[unsafe(no_mangle)]
/// Compares two managed text values by content.
///
/// # Safety
///
/// `left` and `right` must be live managed text pointers with matching kinds.
pub unsafe extern "C" fn scatto_rt_text_equal(left: *const u8, right: *const u8) -> u8 {
    let left = object_bytes(left as usize);
    let right = object_bytes(right as usize);
    u8::from(left == right)
}

#[unsafe(no_mangle)]
/// Counts Unicode scalar values in a managed String.
///
/// # Safety
///
/// `value` must be a live managed String pointer.
pub unsafe extern "C" fn scatto_rt_text_char_count(value: *const u8) -> i64 {
    let bytes = managed_text_bytes(value as usize, OBJECT_KIND_STRING);
    // ASCII is valid UTF-8 and every byte is one scalar value.
    let count = if ascii_count::is_ascii(bytes) {
        bytes.len()
    } else {
        checked_utf8(bytes).chars().count()
    };
    i64::try_from(count)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: character count overflow\n"))
}

#[unsafe(no_mangle)]
/// Converts managed Bytes to managed String storage.
///
/// # Safety
///
/// `value` must be live managed Bytes and `output` must point to two aligned
/// result words.
pub unsafe extern "C" fn scatto_rt_text_from_utf8(value: *const u8, output: *mut u8) {
    let bytes = validate_text_object(value as usize, OBJECT_KIND_BYTES);
    match str::from_utf8(bytes) {
        Ok(text) => {
            let string = alloc_text(OBJECT_KIND_STRING, text.as_bytes());
            write_text_result(output as usize, Some(string), None);
        }
        Err(_) => write_text_result(output as usize, None, Some(0)),
    }
}

#[unsafe(no_mangle)]
/// Copies a managed String into managed Bytes.
///
/// # Safety
///
/// `value` must be a live managed String pointer.
pub unsafe extern "C" fn scatto_rt_text_to_utf8(value: *const u8) -> *mut u8 {
    let bytes = validate_text_object(value as usize, OBJECT_KIND_STRING);
    alloc_text(OBJECT_KIND_BYTES, bytes) as *mut u8
}

#[unsafe(no_mangle)]
/// Slices a managed String on validated UTF-8 byte boundaries.
///
/// # Safety
///
/// `value` must be a live managed String and `output` must point to two aligned
/// result words.
pub unsafe extern "C" fn scatto_rt_text_slice(
    value: *const u8,
    start: i64,
    end: i64,
    output: *mut u8,
) {
    let bytes = validate_text_object(value as usize, OBJECT_KIND_STRING);
    let text = str::from_utf8(bytes)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: corrupted managed String\n"));
    let Ok(start) = usize::try_from(start) else {
        write_text_result(output as usize, None, Some(2));
        return;
    };
    let Ok(end) = usize::try_from(end) else {
        write_text_result(output as usize, None, Some(2));
        return;
    };
    if start > end || end > bytes.len() {
        write_text_result(output as usize, None, Some(2));
        return;
    }
    if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        write_text_result(output as usize, None, Some(1));
        return;
    }
    let string = alloc_text(OBJECT_KIND_STRING, &bytes[start..end]);
    write_text_result(output as usize, Some(string), None);
}

#[unsafe(no_mangle)]
/// Writes a managed String followed by a newline.
///
/// # Safety
///
/// `value` must be a live managed String pointer.
pub unsafe extern "C" fn scatto_rt_console_print_string(value: *const u8) {
    let bytes = validate_text_object(value as usize, OBJECT_KIND_STRING);
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        let stdout = io::stdout();
        let mut output = stdout.lock();
        output.write_all(bytes)?;
        output.write_all(b"\n")
    }));
    match result {
        Ok(Ok(())) => {}
        Ok(Err(_)) | Err(_) => std::process::abort(),
    }
}

fn normalize_key_word(kind: u32, word: usize) -> usize {
    match kind {
        KEY_KIND_BOOL => word & 1,
        KEY_KIND_I8 | KEY_KIND_U8 => word & 0xff,
        KEY_KIND_I16 | KEY_KIND_U16 => word & 0xffff,
        KEY_KIND_I32 | KEY_KIND_U32 => word & 0xffff_ffff,
        KEY_KIND_I64 | KEY_KIND_U64 => word,
        KEY_KIND_STRING | KEY_KIND_BYTES => word,
        _ => runtime_failure("scatto runtime: invalid map key kind\n"),
    }
}

fn map_key_storage_layout(kind: u32) -> (usize, usize) {
    match kind {
        KEY_KIND_BOOL | KEY_KIND_I8 | KEY_KIND_U8 => (1, 1),
        KEY_KIND_I16 | KEY_KIND_U16 => (2, 2),
        KEY_KIND_I32 | KEY_KIND_U32 => (4, 4),
        KEY_KIND_I64 | KEY_KIND_U64 | KEY_KIND_STRING | KEY_KIND_BYTES => (8, 8),
        _ => runtime_failure("scatto runtime: invalid map key kind\n"),
    }
}

fn mix64(mut value: u64) -> u64 {
    value ^= value >> 30;
    value = value.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value ^= value >> 27;
    value = value.wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

fn hash_bytes(seed: u64, bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325 ^ seed;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    mix64(hash)
}

fn hash_key(kind: u32, word: usize, seed: u64) -> u64 {
    match kind {
        KEY_KIND_STRING => hash_bytes(seed, validate_text_object(word, OBJECT_KIND_STRING)),
        KEY_KIND_BYTES => hash_bytes(seed, validate_text_object(word, OBJECT_KIND_BYTES)),
        _ => mix64((normalize_key_word(kind, word) as u64) ^ seed),
    }
}

fn key_equal(kind: u32, left: usize, right: usize) -> bool {
    match kind {
        KEY_KIND_STRING => text_key_equal(left, right, OBJECT_KIND_STRING),
        KEY_KIND_BYTES => text_key_equal(left, right, OBJECT_KIND_BYTES),
        _ => normalize_key_word(kind, left) == normalize_key_word(kind, right),
    }
}

fn random_map_seed() -> u64 {
    RandomState::new().build_hasher().finish()
}

fn table_capacity_for(length: usize) -> usize {
    checked_table_capacity(length)
        .unwrap_or_else(|| runtime_failure("scatto runtime: map table capacity exceeds u32\n"))
}

fn checked_table_capacity(length: usize) -> Option<usize> {
    let capacity = length.checked_mul(2)?.max(4).checked_next_power_of_two()?;
    (capacity <= u32::MAX as usize).then_some(capacity)
}

fn map_storage(
    entries_offset: usize,
    stride: usize,
    entry_capacity: usize,
) -> Option<(usize, usize, usize)> {
    let capacity = checked_table_capacity(entry_capacity)?;
    let entries_end = entry_capacity
        .checked_mul(stride)?
        .checked_add(entries_offset)?;
    let table_offset = align_up(entries_end, 4)?;
    let payload_size =
        table_offset.checked_add(capacity.checked_mul(std::mem::size_of::<u32>())?)?;
    Some((capacity, table_offset, payload_size))
}

fn map_payload_size(entries_offset: usize, stride: usize, entry_capacity: usize) -> Option<usize> {
    map_storage(entries_offset, stride, entry_capacity).map(|(_, _, payload_size)| payload_size)
}

type MapLayout = (usize, usize, usize, u32, usize);

fn map_geometry_with_layout(payload: usize, payload_size: usize, layout: MapLayout) -> MapHeader {
    if payload_size < MAP_HEADER_SIZE {
        runtime_failure("scatto runtime: truncated map object\n");
    }
    let header = unsafe { ptr::read_unaligned(payload as *const MapHeader) };
    let (entries_offset, _, stride, _, _) = layout;
    if header.entries_offset != entries_offset || header.entry_stride != stride {
        runtime_failure("scatto runtime: map layout does not match its descriptor\n");
    }
    header
}

#[cfg(test)]
fn map_geometry(payload: usize, payload_size: usize, descriptor: &ObjectDescriptor) -> MapHeader {
    map_geometry_with_layout(payload, payload_size, map_layout(descriptor))
}

fn map_entry_offset(header: &MapHeader, index: usize) -> usize {
    header
        .entries_offset
        .checked_add(
            index
                .checked_mul(header.entry_stride)
                .unwrap_or_else(|| runtime_failure("scatto runtime: map entry overflow\n")),
        )
        .unwrap_or_else(|| runtime_failure("scatto runtime: map entry offset overflow\n"))
}

fn checked_map_entries(payload: usize, payload_size: usize, layout: MapLayout) -> MapHeader {
    let header = map_geometry_with_layout(payload, payload_size, layout);
    let _ = map_table_bounds(payload, payload_size, &header);
    let entry_capacity = map_entry_capacity(&header);
    if header.length > entry_capacity || header.table_capacity != table_capacity_for(entry_capacity)
    {
        runtime_failure("scatto runtime: invalid map geometry\n");
    }
    header
}

fn array_header(
    payload: usize,
    descriptor: &ObjectDescriptor,
) -> (ArrayHeader, usize, usize, usize) {
    array_header_with_size(payload, object_payload_size(payload), descriptor)
}

fn array_header_with_size(
    payload: usize,
    available: usize,
    descriptor: &ObjectDescriptor,
) -> (ArrayHeader, usize, usize, usize) {
    let (data_offset, element_size, _, stride) = array_layout(descriptor);
    if payload == 0 {
        runtime_failure("scatto runtime: null array pointer\n");
    }
    if available < std::mem::size_of::<ArrayHeader>() {
        runtime_failure("scatto runtime: truncated array object\n");
    }
    // SAFETY: `payload` is a validated live object pointer with room for its
    // array header; the unaligned read matches the payload ABI.
    let header = unsafe { ptr::read_unaligned(payload as *const ArrayHeader) };
    let capacity = array_capacity(&header);
    if capacity < header.length {
        runtime_failure("scatto runtime: array capacity is smaller than length\n");
    }
    let bytes = capacity
        .checked_mul(stride)
        .unwrap_or_else(|| runtime_failure("scatto runtime: array element bytes overflow\n"));
    let end = data_offset
        .checked_add(bytes)
        .unwrap_or_else(|| runtime_failure("scatto runtime: array size overflow\n"));
    if end > available {
        runtime_failure("scatto runtime: array header exceeds object size\n");
    }
    (header, data_offset, element_size, stride)
}

fn array_capacity(header: &ArrayHeader) -> usize {
    if header.capacity == 0 {
        header.length
    } else {
        header.capacity
    }
}

fn allocate_array(descriptor: &ObjectDescriptor, length: usize) -> usize {
    allocate_array_with_capacity(descriptor, length, length)
}

fn allocate_array_with_capacity(
    descriptor: &ObjectDescriptor,
    length: usize,
    capacity: usize,
) -> usize {
    let capacity = capacity.max(length);
    let (data_offset, _, _, stride) = array_layout(descriptor);
    let bytes = capacity
        .checked_mul(stride)
        .unwrap_or_else(|| runtime_failure("scatto runtime: array allocation size overflow\n"));
    let payload_size = data_offset
        .checked_add(bytes)
        .unwrap_or_else(|| runtime_failure("scatto runtime: array allocation size overflow\n"));
    let payload = alloc_raw(descriptor as *const ObjectDescriptor as usize, payload_size);
    // SAFETY: `alloc_raw` returned a payload with `payload_size` bytes; the
    // header fits in the fixed array prefix and `bytes` fits after the offset.
    unsafe {
        ptr::write_unaligned(
            payload as *mut ArrayHeader,
            ArrayHeader { length, capacity },
        );
        if bytes != 0 {
            let data = payload.checked_add(data_offset).unwrap_or_else(|| {
                runtime_failure("scatto runtime: array data address overflow\n")
            });
            ptr::write_bytes(data as *mut u8, 0, bytes);
        }
    }
    payload
}

fn array_payload_size(data_offset: usize, capacity: usize, stride: usize) -> Option<usize> {
    capacity
        .checked_mul(stride)
        .and_then(|bytes| data_offset.checked_add(bytes))
}

fn push_capacity(data_offset: usize, stride: usize, current: usize, new_length: usize) -> usize {
    let exact_fits = array_payload_size(data_offset, new_length, stride)
        .is_some_and(|size| size <= GC_MAX_ALLOCATION);
    if !exact_fits {
        runtime_failure("scatto runtime: allocation exceeds the limit\n");
    }
    let doubled = if current == 0 {
        Some(8)
    } else {
        current.checked_mul(2)
    };
    match doubled {
        Some(capacity)
            if array_payload_size(data_offset, capacity.max(new_length), stride)
                .is_some_and(|size| size <= GC_MAX_ALLOCATION) =>
        {
            capacity.max(new_length)
        }
        // Preserve immutable-push behavior at the allocation ceiling: if an
        // exact append fits, geometric slack must not make it fail early.
        _ => new_length,
    }
}

fn copy_array_data(
    destination: usize,
    source: usize,
    length: usize,
    data_offset: usize,
    stride: usize,
) {
    if length == 0 || stride == 0 {
        return;
    }
    let bytes = length
        .checked_mul(stride)
        .unwrap_or_else(|| runtime_failure("scatto runtime: array copy size overflow\n"));
    let source = source
        .checked_add(data_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: array copy source overflow\n"));
    let destination = destination
        .checked_add(data_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: array copy destination overflow\n"));
    // SAFETY: checked multiplication and address addition establish readable
    // and writable ranges of `bytes`; callers pass distinct managed objects.
    unsafe {
        ptr::copy_nonoverlapping(source as *const u8, destination as *mut u8, bytes);
    }
}

#[unsafe(no_mangle)]
/// Copies the half-open interval of a managed array, or returns null for invalid bounds.
///
/// # Safety
/// `value` must be a live Array payload rooted through this call.
pub unsafe extern "C" fn scatto_rt_array_slice(value: *const u8, start: i64, end: i64) -> *mut u8 {
    let source = value as usize;
    let view = object_view(source);
    let (header, data_offset, _, stride) =
        array_header_with_size(source, view.payload_size, view.descriptor);
    let (Ok(start), Ok(end)) = (usize::try_from(start), usize::try_from(end)) else {
        return ptr::null_mut();
    };
    if start > end || end > header.length {
        return ptr::null_mut();
    }

    let length = end - start;
    let destination = allocate_array(view.descriptor, length);
    if length != 0 {
        let source = start
            .checked_mul(stride)
            .and_then(|offset| source.checked_add(offset))
            .unwrap_or_else(|| runtime_failure("scatto runtime: array slice offset overflow\n"));
        // The source header bounds the entire interval, and the fresh array
        // has the same descriptor and room for exactly length elements.
        copy_array_data(destination, source, length, data_offset, stride);
    }
    destination as *mut u8
}

#[unsafe(no_mangle)]
/// Reverses a managed array while preserving the original value.
///
/// # Safety
/// `value` must be a live Array payload rooted through this call.
pub unsafe extern "C" fn scatto_rt_array_reverse(value: *const u8) -> *mut u8 {
    let source = value as usize;
    let view = object_view(source);
    let (header, data_offset, element_size, stride) =
        array_header_with_size(source, view.payload_size, view.descriptor);
    if header.length <= 1 || element_size == 0 {
        return source as *mut u8;
    }

    let destination = allocate_array(view.descriptor, header.length);
    // SAFETY: the validated source geometry and fresh allocation of the same
    // layout bound every element. The rooted source and fresh destination
    // are distinct, and the raw byte copies preserve any padding and roots.
    unsafe {
        let input = (source as *const u8).add(data_offset);
        let output = (destination as *mut u8).add(data_offset);
        for (index, reversed) in (0..header.length).rev().enumerate() {
            ptr::copy_nonoverlapping(
                input.add(reversed * stride),
                output.add(index * stride),
                element_size,
            );
        }
    }
    destination as *mut u8
}

#[unsafe(no_mangle)]
/// Joins two immutable arrays and returns null if the result exceeds the limit.
///
/// # Safety
/// Both operands must be live, rooted Array payloads with the same compiler
/// descriptor. The caller must keep both roots live through allocation.
pub unsafe extern "C" fn scatto_rt_array_concat(left: *const u8, right: *const u8) -> *mut u8 {
    let (left, right) = (left as usize, right as usize);
    let (left_view, right_view) = object_view_pair(left, right);
    if !ptr::eq(left_view.descriptor, right_view.descriptor) {
        runtime_failure("scatto runtime: array concat descriptor mismatch\n");
    }
    let descriptor = left_view.descriptor;
    let (left_header, data_offset, _, stride) =
        array_header_with_size(left, left_view.payload_size, descriptor);
    let (right_header, _, _, _) =
        array_header_with_size(right, right_view.payload_size, descriptor);
    let Some(length) = left_header.length.checked_add(right_header.length) else {
        return ptr::null_mut();
    };
    // Charge at least one byte per element so zero-sized arrays also have
    // bounded logical length and traversal work.
    if array_payload_size(data_offset, length, stride.max(1))
        .is_none_or(|size| size > GC_MAX_ALLOCATION)
    {
        return ptr::null_mut();
    }
    if right_header.length == 0 {
        return left as *mut u8;
    }
    if left_header.length == 0 {
        return right as *mut u8;
    }

    let destination = allocate_array(descriptor, length);
    let right_destination = destination
        .checked_add(left_header.length * stride)
        .unwrap_or_else(|| runtime_failure("scatto runtime: array concat address overflow\n"));
    // Both source ranges were validated above. The allocated destination holds
    // both ranges in adjacent slots and does not overlap either source.
    copy_array_data(destination, left, left_header.length, data_offset, stride);
    copy_array_data(
        right_destination,
        right,
        right_header.length,
        data_offset,
        stride,
    );
    destination as *mut u8
}

#[unsafe(no_mangle)]
/// Allocates an empty managed array using a compiler-provided descriptor.
///
/// # Safety
///
/// `descriptor` must point to a valid Array object descriptor for the lifetime
/// of the allocation.
pub unsafe extern "C" fn scatto_rt_array_empty(descriptor: *const ObjectDescriptor) -> *mut u8 {
    if descriptor.is_null() {
        runtime_failure("scatto runtime: null array descriptor\n");
    }
    allocate_array(unsafe { &*descriptor }, 0) as *mut u8
}

#[unsafe(no_mangle)]
/// Returns the immutable length of a managed array.
///
/// # Safety
///
/// `value` must be a live managed array pointer.
pub unsafe extern "C" fn scatto_rt_array_len(value: *const u8) -> i64 {
    let payload = value as usize;
    let descriptor = validate_object_descriptor(object_header(payload).1.descriptor);
    let (header, _, _, _) = array_header(payload, descriptor);
    i64::try_from(header.length)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: array length exceeds i64\n"))
}

#[unsafe(no_mangle)]
/// Reads the length from a rooted, statically typed managed array.
///
/// # Safety
///
/// `value` must be the base payload pointer of a live managed array held in a
/// compiler-generated GC root for this call. `descriptor` must be the exact
/// static descriptor for that array. The caller must be the managed thread;
/// this entry point is not for async frames or external/native callers.
pub unsafe extern "C" fn scatto_rt_array_len_trusted(
    value: *const u8,
    descriptor: *const ObjectDescriptor,
) -> i64 {
    let payload = value as usize;
    // SAFETY: this FFI contract requires a live rooted Array base and its exact
    // readable static descriptor; `trusted_object_view` enforces thread affinity.
    let view = unsafe { trusted_object_view(payload, descriptor) };
    if view.descriptor.kind != OBJECT_KIND_ARRAY {
        runtime_failure("scatto runtime: trusted array descriptor is not Array\n");
    }
    let (header, _, _, _) = array_header_with_size(payload, view.payload_size, view.descriptor);
    i64::try_from(header.length)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: array length exceeds i64\n"))
}

#[unsafe(no_mangle)]
/// Returns a pointer to an element, or null when the index is out of bounds.
///
/// # Safety
///
/// `value` must be a live managed array pointer.
pub unsafe extern "C" fn scatto_rt_array_get(value: *const u8, index: i64) -> *mut u8 {
    let payload = value as usize;
    let descriptor = validate_object_descriptor(object_header(payload).1.descriptor);
    let (header, data_offset, _, stride) = array_header(payload, descriptor);
    let Ok(index) = usize::try_from(index) else {
        return ptr::null_mut();
    };
    if index >= header.length {
        return ptr::null_mut();
    }
    payload
        .checked_add(data_offset)
        .and_then(|base| base.checked_add(index.checked_mul(stride)?))
        .map_or(ptr::null_mut(), |address| address as *mut u8)
}

#[unsafe(no_mangle)]
/// Reads a rooted array element, returning null when out of bounds.
///
/// # Safety
///
/// `value` must be the base payload pointer of a live managed array held in a
/// compiler-generated GC root for this call. `descriptor` must be the exact
/// static descriptor for that array. The caller must be the managed thread;
/// this entry point is not for async frames or external/native callers.
pub unsafe extern "C" fn scatto_rt_array_get_trusted(
    value: *const u8,
    index: i64,
    descriptor: *const ObjectDescriptor,
) -> *mut u8 {
    let payload = value as usize;
    // SAFETY: this FFI contract requires a live rooted Array base and its exact
    // readable static descriptor; `trusted_object_view` enforces thread affinity.
    let view = unsafe { trusted_object_view(payload, descriptor) };
    if view.descriptor.kind != OBJECT_KIND_ARRAY {
        runtime_failure("scatto runtime: trusted array descriptor is not Array\n");
    }
    let (header, data_offset, _, stride) =
        array_header_with_size(payload, view.payload_size, view.descriptor);
    let Ok(index) = usize::try_from(index) else {
        return ptr::null_mut();
    };
    if index >= header.length {
        return ptr::null_mut();
    }
    payload
        .checked_add(data_offset)
        .and_then(|base| base.checked_add(index.checked_mul(stride)?))
        .map_or(ptr::null_mut(), |address| address as *mut u8)
}

#[unsafe(no_mangle)]
/// Returns a new array with one value appended.
///
/// # Safety
///
/// `value` must be a live managed array, `descriptor` must match its object
/// descriptor, and `element` must point to a readable element value.
pub unsafe extern "C" fn scatto_rt_array_push(
    value: *const u8,
    descriptor: *const ObjectDescriptor,
    element: *const u8,
) -> *mut u8 {
    if descriptor.is_null() {
        runtime_failure("scatto runtime: null array descriptor\n");
    }
    let descriptor = unsafe { &*descriptor };
    let source = value as usize;
    let header = object_header(source).1;
    if header.descriptor != descriptor as *const ObjectDescriptor as usize {
        runtime_failure("scatto runtime: array descriptor mismatch\n");
    }
    let (old_header, data_offset, element_size, stride) = array_header(source, descriptor);
    let new_length = old_header
        .length
        .checked_add(1)
        .unwrap_or_else(|| runtime_failure("scatto runtime: array length overflow\n"));
    let destination = allocate_array(descriptor, new_length);
    copy_array_data(destination, source, old_header.length, data_offset, stride);
    if element_size != 0 && element.is_null() {
        runtime_failure("scatto runtime: null array element\n");
    }
    let element_offset =
        data_offset
            .checked_add(old_header.length.checked_mul(stride).unwrap_or_else(|| {
                runtime_failure("scatto runtime: array element offset overflow\n")
            }))
            .unwrap_or_else(|| runtime_failure("scatto runtime: array element offset overflow\n"));
    if element_size != 0 {
        unsafe {
            ptr::copy_nonoverlapping(
                element,
                destination.checked_add(element_offset).unwrap_or_else(|| {
                    runtime_failure("scatto runtime: array element address overflow\n")
                }) as *mut u8,
                element_size,
            );
        }
    }
    destination as *mut u8
}

#[unsafe(no_mangle)]
/// Appends a copyable element to a compiler-proven uniquely owned array.
/// Managed elements are copied into the next unpublished slot before the
/// length is advanced. Capacity grows geometrically; when growth allocates,
/// the source array stays unchanged and the returned pointer owns the new array.
///
/// # Safety
///
/// `value` must be a live managed array with no other observable alias,
/// `descriptor` must be its exact descriptor for a copyable, non-affine
/// element type, and `element` must point to a readable value with that exact
/// layout. The source must not overlap the destination slot. The caller must
/// keep the array and the element value, including any managed references it
/// contains, live in compiler roots across any allocation-triggered collection.
/// The caller must also run on the managed thread.
pub unsafe extern "C" fn scatto_rt_array_push_unique(
    value: *const u8,
    descriptor: *const ObjectDescriptor,
    element: *const u8,
) -> *mut u8 {
    if descriptor.is_null() {
        runtime_failure("scatto runtime: null array descriptor\n");
    }
    // SAFETY: the ABI contract requires a live descriptor for this call.
    let descriptor = unsafe { &*descriptor };
    let source = value as usize;
    let source_view = object_view(source);
    if !std::ptr::eq(source_view.descriptor, descriptor) {
        runtime_failure("scatto runtime: array descriptor mismatch\n");
    }
    let (header, data_offset, element_size, stride) = array_header(source, descriptor);
    if element_size != 0 && element.is_null() {
        runtime_failure("scatto runtime: null array element\n");
    }
    let capacity = array_capacity(&header);
    let new_length = header
        .length
        .checked_add(1)
        .unwrap_or_else(|| runtime_failure("scatto runtime: array length overflow\n"));

    if header.length < capacity {
        let element_offset = data_offset
            .checked_add(header.length.checked_mul(stride).unwrap_or_else(|| {
                runtime_failure("scatto runtime: array element offset overflow\n")
            }))
            .unwrap_or_else(|| runtime_failure("scatto runtime: array element offset overflow\n"));
        if element_size != 0 {
            // SAFETY: MIR proves unique ownership; the checked offset and
            // validated capacity bound a non-overlapping element slot. The
            // caller roots managed source references, and the length is not
            // published until after the full element copy.
            unsafe {
                ptr::copy_nonoverlapping(
                    element,
                    source.checked_add(element_offset).unwrap_or_else(|| {
                        runtime_failure("scatto runtime: array element address overflow\n")
                    }) as *mut u8,
                    element_size,
                );
            }
        }
        // SAFETY: `source` is a live array payload and its header was validated.
        unsafe {
            ptr::write_unaligned(
                source as *mut ArrayHeader,
                ArrayHeader {
                    length: new_length,
                    capacity,
                },
            );
        }
        return source as *mut u8;
    }

    let new_capacity = push_capacity(data_offset, stride, capacity, new_length);
    let destination = allocate_array_with_capacity(descriptor, header.length, new_capacity);
    copy_array_data(destination, source, header.length, data_offset, stride);
    let element_offset =
        data_offset
            .checked_add(header.length.checked_mul(stride).unwrap_or_else(|| {
                runtime_failure("scatto runtime: array element offset overflow\n")
            }))
            .unwrap_or_else(|| runtime_failure("scatto runtime: array element offset overflow\n"));
    if element_size != 0 {
        // SAFETY: the caller roots the element, including managed references,
        // across allocation. The checked offset names a new destination slot;
        // no collection occurs between the copy and publishing the new length.
        unsafe {
            ptr::copy_nonoverlapping(
                element,
                destination.checked_add(element_offset).unwrap_or_else(|| {
                    runtime_failure("scatto runtime: array element address overflow\n")
                }) as *mut u8,
                element_size,
            );
        }
    }
    // SAFETY: `destination` is a live array payload with a valid header.
    unsafe {
        ptr::write_unaligned(
            destination as *mut ArrayHeader,
            ArrayHeader {
                length: new_length,
                capacity: new_capacity,
            },
        );
    }
    destination as *mut u8
}

#[unsafe(no_mangle)]
/// Returns a new array with one element replaced, or null when the index is
/// out of bounds.
///
/// # Safety
///
/// `value` must be a live managed array, `descriptor` must match its object
/// descriptor, and `element` must point to a readable element value.
pub unsafe extern "C" fn scatto_rt_array_set(
    value: *const u8,
    index: i64,
    descriptor: *const ObjectDescriptor,
    element: *const u8,
) -> *mut u8 {
    if descriptor.is_null() {
        runtime_failure("scatto runtime: null array descriptor\n");
    }
    let descriptor = unsafe { &*descriptor };
    let source = value as usize;
    let header = object_header(source).1;
    if header.descriptor != descriptor as *const ObjectDescriptor as usize {
        runtime_failure("scatto runtime: array descriptor mismatch\n");
    }
    let (old_header, data_offset, element_size, stride) = array_header(source, descriptor);
    let Ok(index) = usize::try_from(index) else {
        return ptr::null_mut();
    };
    if index >= old_header.length {
        return ptr::null_mut();
    }
    let destination = allocate_array(descriptor, old_header.length);
    copy_array_data(destination, source, old_header.length, data_offset, stride);
    if element_size != 0 && element.is_null() {
        runtime_failure("scatto runtime: null array element\n");
    }
    let element_offset =
        data_offset
            .checked_add(index.checked_mul(stride).unwrap_or_else(|| {
                runtime_failure("scatto runtime: array element offset overflow\n")
            }))
            .unwrap_or_else(|| runtime_failure("scatto runtime: array element offset overflow\n"));
    if element_size != 0 {
        unsafe {
            ptr::copy_nonoverlapping(
                element,
                destination.checked_add(element_offset).unwrap_or_else(|| {
                    runtime_failure("scatto runtime: array element address overflow\n")
                }) as *mut u8,
                element_size,
            );
        }
    }
    destination as *mut u8
}

#[unsafe(no_mangle)]
/// Replaces one element of a compiler-proven uniquely owned array in place.
/// Returns the same array, or null when the index is out of bounds.
///
/// # Safety
///
/// `value` must be non-null and point to a live, writable managed array whose
/// scalar elements contain no managed references. The caller must ensure the
/// array has no other observable alias. `descriptor` must be non-null, aligned,
/// live for this call, and match the array object. When the element size is
/// nonzero, `element` must be non-null, point to that many readable bytes, and
/// not overlap the destination element. Generated code calls this only after
/// the MIR uniqueness proof; scalar elements do not require a GC write barrier.
pub unsafe extern "C" fn scatto_rt_array_set_unique(
    value: *const u8,
    index: i64,
    descriptor: *const ObjectDescriptor,
    element: *const u8,
) -> *mut u8 {
    if descriptor.is_null() {
        runtime_failure("scatto runtime: null array descriptor\n");
    }
    let descriptor = unsafe { &*descriptor };
    let source = value as usize;
    let object = object_header(source).1;
    if object.descriptor != descriptor as *const ObjectDescriptor as usize {
        runtime_failure("scatto runtime: array descriptor mismatch\n");
    }
    let (header, data_offset, element_size, stride) = array_header(source, descriptor);
    let Ok(index) = usize::try_from(index) else {
        return ptr::null_mut();
    };
    if index >= header.length {
        return ptr::null_mut();
    }
    if element_size != 0 && element.is_null() {
        runtime_failure("scatto runtime: null array element\n");
    }
    let element_offset =
        data_offset
            .checked_add(index.checked_mul(stride).unwrap_or_else(|| {
                runtime_failure("scatto runtime: array element offset overflow\n")
            }))
            .unwrap_or_else(|| runtime_failure("scatto runtime: array element offset overflow\n"));
    if element_size != 0 {
        // SAFETY: the caller guarantees readable, non-overlapping scalar bytes;
        // `array_header` and the checked index establish the destination range
        // inside the live array allocation.
        unsafe {
            ptr::copy_nonoverlapping(
                element,
                source.checked_add(element_offset).unwrap_or_else(|| {
                    runtime_failure("scatto runtime: array element address overflow\n")
                }) as *mut u8,
                element_size,
            );
        }
    }
    source as *mut u8
}

fn allocate_map_with_capacity(
    descriptor: &ObjectDescriptor,
    length: usize,
    entry_capacity: usize,
) -> usize {
    let (entries_offset, _, stride, _, _) = map_layout(descriptor);
    let entry_capacity = entry_capacity.max(length);
    let (capacity, table_offset, payload_size) =
        map_storage(entries_offset, stride, entry_capacity)
            .unwrap_or_else(|| runtime_failure("scatto runtime: map allocation size overflow\n"));
    let payload = alloc_raw(descriptor as *const ObjectDescriptor as usize, payload_size);
    let header = MapHeader {
        length,
        table_capacity: capacity,
        table_offset,
        seed: random_map_seed(),
        entry_stride: stride,
        entries_offset,
    };
    let table = payload
        .checked_add(table_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: map table address overflow\n"));
    unsafe {
        ptr::write_unaligned(payload as *mut MapHeader, header);
        if table_offset > entries_offset {
            let entries = payload.checked_add(entries_offset).unwrap_or_else(|| {
                runtime_failure("scatto runtime: map entries address overflow\n")
            });
            ptr::write_bytes(entries as *mut u8, 0, table_offset - entries_offset);
        }
        for index in 0..capacity {
            ptr::write_unaligned(
                (table + index * std::mem::size_of::<u32>()) as *mut u32,
                MAP_INDEX_EMPTY,
            );
        }
    }
    payload
}

fn allocate_map(descriptor: &ObjectDescriptor, length: usize) -> usize {
    allocate_map_with_capacity(descriptor, length, length)
}

/// Recovers the number of entry slots an existing map was allocated with.
///
/// The table offset is the only stored value that distinguishes a tightly
/// packed map (`table_offset == entries_offset + length * stride`) from one
/// allocated with spare entry slots. The span between the entries region and
/// the table is always a whole number of entry strides because every stride is
/// a multiple of eight and `entries_offset` is eight-aligned.
fn map_entry_capacity(header: &MapHeader) -> usize {
    if header.entry_stride == 0 {
        runtime_failure("scatto runtime: map entry stride is zero\n");
    }
    let span = header
        .table_offset
        .checked_sub(header.entries_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: map table precedes entries\n"));
    if header.entry_stride.is_power_of_two() {
        if span & (header.entry_stride - 1) != 0 {
            runtime_failure("scatto runtime: map entry region is not stride-aligned\n");
        }
        span >> header.entry_stride.trailing_zeros()
    } else {
        if !span.is_multiple_of(header.entry_stride) {
            runtime_failure("scatto runtime: map entry region is not stride-aligned\n");
        }
        span / header.entry_stride
    }
}

/// Next entry capacity when a uniquely-owned map must grow.
///
/// Doubling keeps insertion amortized O(1) while leaving at most 2x slack; the
/// initial jump to eight avoids a burst of tiny reallocations for maps that
/// start empty.
fn next_map_capacity(current: usize) -> usize {
    if current == 0 {
        8
    } else {
        current
            .checked_mul(2)
            .unwrap_or_else(|| runtime_failure("scatto runtime: map capacity overflow\n"))
    }
}

fn map_table_bounds(payload: usize, payload_size: usize, header: &MapHeader) -> (usize, usize) {
    if header.table_capacity == 0
        || !header.table_capacity.is_power_of_two()
        || header.table_capacity > u32::MAX as usize
        || header.table_offset < MAP_HEADER_SIZE
    {
        runtime_failure("scatto runtime: invalid map table header\n");
    }
    let table_bytes = header
        .table_capacity
        .checked_mul(std::mem::size_of::<u32>())
        .unwrap_or_else(|| runtime_failure("scatto runtime: map table size overflow\n"));
    let table_end = header
        .table_offset
        .checked_add(table_bytes)
        .unwrap_or_else(|| runtime_failure("scatto runtime: map table bounds overflow\n"));
    if table_end > payload_size {
        runtime_failure("scatto runtime: map table exceeds object\n");
    }
    let start = payload
        .checked_add(header.table_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: map table address overflow\n"));
    (start, table_end)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MapProbe {
    Found(usize),
    Vacant(usize),
}

fn map_probe_slot(
    payload: usize,
    payload_size: usize,
    header: &MapHeader,
    hash: u64,
    key_kind: u32,
    key_word: usize,
) -> MapProbe {
    let (table, _) = map_table_bounds(payload, payload_size, header);
    let mask = header.table_capacity - 1;
    let mut slot = (hash as usize) & mask;
    for _ in 0..header.table_capacity {
        let entry_index = unsafe {
            ptr::read_unaligned((table + slot * std::mem::size_of::<u32>()) as *const u32)
        };
        if entry_index == MAP_INDEX_EMPTY {
            return MapProbe::Vacant(slot);
        }
        let index = entry_index as usize;
        if index >= header.length {
            runtime_failure("scatto runtime: map table index exceeds map length\n");
        }
        let entry = payload
            .checked_add(map_entry_offset(header, index))
            .unwrap_or_else(|| runtime_failure("scatto runtime: map entry address overflow\n"));
        let stored_key = unsafe { ptr::read_unaligned(entry as *const usize) };
        if key_equal(key_kind, stored_key, key_word) {
            return MapProbe::Found(index);
        }
        slot = (slot + 1) & mask;
    }
    runtime_failure("scatto runtime: map table has no empty slot\n")
}

fn map_find_slot(
    payload: usize,
    payload_size: usize,
    header: &MapHeader,
    hash: u64,
    key_kind: u32,
    key_word: usize,
) -> Option<usize> {
    match map_probe_slot(payload, payload_size, header, hash, key_kind, key_word) {
        MapProbe::Found(index) => Some(index),
        MapProbe::Vacant(_) => None,
    }
}

fn map_rebuild_table(payload: usize, payload_size: usize, layout: MapLayout, header: MapHeader) {
    let (_, _, stride, key_kind, _) = layout;
    if header.entry_stride != stride {
        runtime_failure("scatto runtime: map entry stride mismatch\n");
    }
    if header.length > map_entry_capacity(&header) {
        runtime_failure("scatto runtime: map length exceeds entry capacity\n");
    }
    let (table, _) = map_table_bounds(payload, payload_size, &header);
    for index in 0..header.table_capacity {
        unsafe {
            ptr::write_unaligned(
                (table + index * std::mem::size_of::<u32>()) as *mut u32,
                MAP_INDEX_EMPTY,
            );
        }
    }
    let mask = header.table_capacity - 1;
    for index in 0..header.length {
        if index >= u32::MAX as usize {
            runtime_failure("scatto runtime: map index exceeds u32\n");
        }
        let entry = payload
            .checked_add(map_entry_offset(&header, index))
            .unwrap_or_else(|| runtime_failure("scatto runtime: map entry address overflow\n"));
        let key_word = unsafe { ptr::read_unaligned(entry as *const usize) };
        let hash = hash_key(key_kind, key_word, header.seed);
        let mut slot = (hash as usize) & mask;
        loop {
            let current = unsafe {
                ptr::read_unaligned((table + slot * std::mem::size_of::<u32>()) as *const u32)
            };
            if current == MAP_INDEX_EMPTY {
                unsafe {
                    ptr::write_unaligned(
                        (table + slot * std::mem::size_of::<u32>()) as *mut u32,
                        index as u32,
                    );
                }
                break;
            }
            slot = (slot + 1) & mask;
        }
    }
}

/// Appends one entry to a uniquely-owned map that still has spare capacity.
///
/// The caller must have already proven the map is not observed through any
/// other live value, so mutating the object in place is sound. The map must
/// have at least one free entry slot and its table must have at least one empty
/// slot, which holds because the table is sized for at least twice the entry
/// capacity.
#[allow(clippy::too_many_arguments)]
fn append_map_entry_in_place(
    source: usize,
    payload_size: usize,
    header: &MapHeader,
    key: usize,
    element: *const u8,
    value_offset: usize,
    value_size: usize,
    table_slot: Option<usize>,
) {
    let index = header.length;
    if index >= u32::MAX as usize {
        runtime_failure("scatto runtime: map index exceeds u32\n");
    }
    let entry = source
        .checked_add(map_entry_offset(header, index))
        .unwrap_or_else(|| runtime_failure("scatto runtime: map entry overflow\n"));
    unsafe {
        ptr::write_unaligned(entry as *mut usize, key);
        ptr::copy_nonoverlapping(
            element,
            entry
                .checked_add(value_offset)
                .unwrap_or_else(|| runtime_failure("scatto runtime: map value overflow\n"))
                as *mut u8,
            value_size,
        );
    }
    if let Some(slot) = table_slot {
        if slot >= header.table_capacity {
            runtime_failure("scatto runtime: map insertion slot exceeds table capacity\n");
        }
        let (table, _) = map_table_bounds(source, payload_size, header);
        let table_entry = table
            .checked_add(
                slot.checked_mul(std::mem::size_of::<u32>())
                    .unwrap_or_else(|| runtime_failure("scatto runtime: map slot overflow\n")),
            )
            .unwrap_or_else(|| runtime_failure("scatto runtime: map slot address overflow\n"));
        let current = unsafe { ptr::read_unaligned(table_entry as *const u32) };
        if current != MAP_INDEX_EMPTY {
            runtime_failure("scatto runtime: map insertion slot is occupied\n");
        }
        unsafe {
            ptr::write_unaligned(table_entry as *mut u32, index as u32);
        }
    }
    let mut updated = *header;
    updated.length = header.length + 1;
    unsafe {
        ptr::write_unaligned(source as *mut MapHeader, updated);
    }
}

/// Grows a uniquely-owned map into a freshly allocated object with spare
/// capacity, copies the existing entries, appends the new key and rebuilds the
/// table once. Returns the new map payload.
#[allow(clippy::too_many_arguments)]
fn grow_unique_map(
    source: usize,
    descriptor: &ObjectDescriptor,
    layout: MapLayout,
    header: &MapHeader,
    entry_capacity: usize,
    key: usize,
    element: *const u8,
    value_offset: usize,
    value_size: usize,
) -> *mut u8 {
    if header.length > entry_capacity {
        runtime_failure("scatto runtime: map length exceeds entry capacity before growth\n");
    }
    let copy_bytes = header
        .length
        .checked_mul(header.entry_stride)
        .unwrap_or_else(|| runtime_failure("scatto runtime: map copy size overflow\n"));
    let source_entries_end = header
        .entries_offset
        .checked_add(copy_bytes)
        .unwrap_or_else(|| runtime_failure("scatto runtime: source map entries overflow\n"));
    if source_entries_end > header.table_offset {
        runtime_failure("scatto runtime: source map entries exceed the table boundary\n");
    }
    let destination =
        allocate_map_with_capacity(descriptor, header.length, next_map_capacity(entry_capacity));
    let destination_view = object_view(destination);
    let new_header = map_geometry_with_layout(destination, destination_view.payload_size, layout);
    let destination_entries_end = new_header
        .entries_offset
        .checked_add(copy_bytes)
        .unwrap_or_else(|| runtime_failure("scatto runtime: destination map entries overflow\n"));
    if new_header.entries_offset != header.entries_offset
        || new_header.entry_stride != header.entry_stride
        || destination_entries_end > new_header.table_offset
        || destination_entries_end > destination_view.payload_size
    {
        runtime_failure("scatto runtime: grown map entry region is invalid\n");
    }
    if copy_bytes != 0 {
        let source_entries = source
            .checked_add(header.entries_offset)
            .unwrap_or_else(|| {
                runtime_failure("scatto runtime: source map entries address overflow\n")
            });
        let destination_entries = destination
            .checked_add(new_header.entries_offset)
            .unwrap_or_else(|| {
                runtime_failure("scatto runtime: destination map entries address overflow\n")
            });
        // SAFETY: the source remains rooted by the caller across allocation,
        // the collector is non-moving, and both ranges are validated live Map
        // entry regions from distinct allocations. The byte copy preserves
        // entry padding and managed handles for the descriptor-guided scanner.
        unsafe {
            ptr::copy_nonoverlapping(
                source_entries as *const u8,
                destination_entries as *mut u8,
                copy_bytes,
            );
        }
    }
    append_map_entry_in_place(
        destination,
        destination_view.payload_size,
        &new_header,
        key,
        element,
        value_offset,
        value_size,
        None,
    );
    let rebuilt = map_geometry_with_layout(destination, destination_view.payload_size, layout);
    map_rebuild_table(destination, destination_view.payload_size, layout, rebuilt);
    destination as *mut u8
}

#[unsafe(no_mangle)]
/// Allocates an empty managed map using a compiler-provided descriptor.
///
/// # Safety
///
/// `descriptor` must point to a valid Map object descriptor for the lifetime
/// of the allocation.
pub unsafe extern "C" fn scatto_rt_map_empty(descriptor: *const ObjectDescriptor) -> *mut u8 {
    if descriptor.is_null() {
        runtime_failure("scatto runtime: null map descriptor\n");
    }
    allocate_map(unsafe { &*descriptor }, 0) as *mut u8
}

#[unsafe(no_mangle)]
/// Returns the logical number of distinct entries in a managed map.
///
/// # Safety
///
/// `value` must be a live managed map pointer. Generated code must keep the
/// map reachable for the duration of this call.
pub unsafe extern "C" fn scatto_rt_map_len(value: *const u8) -> i64 {
    let payload = value as usize;
    let view = object_view(payload);
    let header = checked_map_entries(payload, view.payload_size, map_layout(view.descriptor));
    i64::try_from(header.length)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: map length exceeds i64\n"))
}

#[unsafe(no_mangle)]
/// Copies a managed Map's keys into a new managed Array in insertion order.
///
/// # Safety
///
/// `value` must be a live rooted Map described by `map_descriptor`, and
/// `array_descriptor` must describe an Array whose element representation
/// matches the Map key kind. Generated code supplies exact static descriptors.
pub unsafe extern "C" fn scatto_rt_map_keys(
    value: *const u8,
    map_descriptor: *const ObjectDescriptor,
    array_descriptor: *const ObjectDescriptor,
) -> *mut u8 {
    if map_descriptor.is_null() || array_descriptor.is_null() {
        runtime_failure("scatto runtime: null map.keys descriptor\n");
    }
    // SAFETY: both descriptor pointers are required by the ABI contract to
    // reference live compiler-emitted descriptors for this synchronous call.
    let map_descriptor = unsafe { &*map_descriptor };
    // SAFETY: same descriptor lifetime and validity contract as above.
    let array_descriptor = unsafe { &*array_descriptor };
    let source = value as usize;
    let source_view = object_view(source);
    if !std::ptr::eq(source_view.descriptor, map_descriptor) {
        runtime_failure("scatto runtime: map.keys descriptor mismatch\n");
    }
    let layout = map_layout(map_descriptor);
    let (_, _, _, key_kind, _) = layout;
    let (expected_key_size, expected_key_align) = map_key_storage_layout(key_kind);
    let (data_offset, key_size, key_align, key_stride) = array_layout(array_descriptor);
    if key_size != expected_key_size || key_align != expected_key_align {
        runtime_failure("scatto runtime: map.keys array element layout mismatch\n");
    }

    let header = checked_map_entries(source, source_view.payload_size, layout);

    // Validate managed key objects before publishing a copied Array. The source
    // Map remains rooted by the generated caller during the allocation below.
    if matches!(key_kind, KEY_KIND_STRING | KEY_KIND_BYTES) {
        let expected_kind = if key_kind == KEY_KIND_STRING {
            OBJECT_KIND_STRING
        } else {
            OBJECT_KIND_BYTES
        };
        for index in 0..header.length {
            let entry = source
                .checked_add(map_entry_offset(&header, index))
                .unwrap_or_else(|| {
                    runtime_failure("scatto runtime: map.keys entry address overflow\n")
                });
            // SAFETY: validated Map geometry places an initialized key word
            // at the start of every fixed-stride entry.
            let key = unsafe { ptr::read_unaligned(entry as *const usize) };
            let _ = validate_text_object(key, expected_kind);
        }
    }

    // This is the only managed allocation in the function. `source` is rooted
    // by the compiler's live Map operand, and managed keys remain reachable
    // through the validated source Map descriptor during collection.
    let destination = allocate_array(array_descriptor, header.length);
    let (destination_header, destination_data_offset, destination_key_size, destination_stride) =
        array_header(destination, array_descriptor);
    if destination_header.length != header.length
        || destination_data_offset != data_offset
        || destination_key_size != key_size
        || destination_stride != key_stride
    {
        runtime_failure("scatto runtime: map.keys output Array geometry mismatch\n");
    }

    for index in 0..header.length {
        let source_entry = source
            .checked_add(map_entry_offset(&header, index))
            .unwrap_or_else(|| {
                runtime_failure("scatto runtime: map.keys source address overflow\n")
            });
        // SAFETY: validated Map geometry places an initialized key word at
        // the start of every source entry.
        let key = unsafe { ptr::read_unaligned(source_entry as *const usize) };
        let key_bytes = key.to_ne_bytes();
        let key_byte_offset = if cfg!(target_endian = "little") {
            0
        } else {
            key_bytes.len().checked_sub(key_size).unwrap_or_else(|| {
                runtime_failure("scatto runtime: map key is wider than its storage word\n")
            })
        };
        let key_storage = key_bytes
            .get(key_byte_offset..key_byte_offset + key_size)
            .unwrap_or_else(|| runtime_failure("scatto runtime: map key storage is invalid\n"));
        let destination_offset = destination
            .checked_add(destination_data_offset)
            .and_then(|base| {
                index
                    .checked_mul(destination_stride)
                    .and_then(|offset| base.checked_add(offset))
            })
            .unwrap_or_else(|| {
                runtime_failure("scatto runtime: map.keys output offset overflow\n")
            });
        // SAFETY: the source key word is initialized, and the destination slot
        // lies within the zero-initialized Array allocation returned above.
        // Copy only the key's concrete layout size so element padding remains
        // initialized and no adjacent slot is overwritten.
        unsafe {
            ptr::copy_nonoverlapping(
                key_storage.as_ptr(),
                destination_offset as *mut u8,
                key_size,
            );
        }
    }
    destination as *mut u8
}

#[unsafe(no_mangle)]
/// Copies the live values of a Map into an Array in insertion order.
///
/// # Safety
/// `value` must be a live Map payload rooted throughout the call.
/// `array_descriptor` must be the exact static Array descriptor for the Map's
/// value type, including its GC root layout.
pub unsafe extern "C" fn scatto_rt_map_values(
    value: *const u8,
    array_descriptor: *const ObjectDescriptor,
) -> *mut u8 {
    let source = value as usize;
    let view = object_view(source);
    let layout = map_layout(view.descriptor);
    let header = checked_map_entries(source, view.payload_size, layout);
    let (entries_offset, value_offset, entry_stride, _, value_size) = layout;
    let map_blob = view.descriptor.root_blob;
    let (_, _, child_offset) = validate_root_descriptor_header(map_blob, ROOT_KIND_MAP);
    let (_, value_align) = container_child(map_blob, child_offset);
    let array_descriptor = validate_object_descriptor(array_descriptor as usize);
    let (data_offset, element_size, element_align, stride) = array_layout(array_descriptor);
    if value_size != element_size || value_align != element_align {
        runtime_failure("scatto runtime: map.values array element layout mismatch\n");
    }

    let destination = allocate_array(array_descriptor, header.length);
    if header.length != 0 && value_size != 0 {
        // SAFETY: verified Map geometry bounds the live entries and the value
        // range in each entry. The destination is a fresh Array of the exact
        // value type, and the rooted Map keeps its references alive throughout.
        unsafe {
            let input = value.add(entries_offset + value_offset);
            let output = (destination as *mut u8).add(data_offset);
            for index in 0..header.length {
                ptr::copy_nonoverlapping(
                    input.add(index * entry_stride),
                    output.add(index * stride),
                    value_size,
                );
            }
        }
    }
    destination as *mut u8
}

struct MapPairLayout {
    key_size: usize,
    source_value_offset: usize,
    value_size: usize,
    value_offset: usize,
    size: usize,
    align: usize,
}

impl MapPairLayout {
    fn new(descriptor: &ObjectDescriptor, layout: MapLayout) -> Self {
        let (_, source_value_offset, _, key_kind, value_size) = layout;
        let blob = descriptor.root_blob;
        let (_, _, child_offset) = validate_root_descriptor_header(blob, ROOT_KIND_MAP);
        let (_, value_align) = container_child(blob, child_offset);
        let (key_size, key_align) = map_key_storage_layout(key_kind);
        let align = key_align.max(value_align);
        let value_offset = align_up(key_size, value_align)
            .unwrap_or_else(|| runtime_failure("scatto runtime: Map pair value offset overflow\n"));
        let size = value_offset
            .checked_add(value_size)
            .and_then(|end| align_up(end, align))
            .unwrap_or_else(|| runtime_failure("scatto runtime: Map pair size overflow\n"));
        Self {
            key_size,
            source_value_offset,
            value_size,
            value_offset,
            size,
            align,
        }
    }

    /// # Safety
    /// The entry must be live with this Map layout. The output must be a
    /// distinct writable tuple slot of this layout.
    unsafe fn copy(&self, entry: *const u8, pair: *mut u8) {
        // SAFETY: the source entry contains an initialized key word and its
        // typed value slot. The non-overlapping tuple has space for both.
        unsafe {
            let key = ptr::read_unaligned(entry.cast::<usize>()).to_ne_bytes();
            let key_start = if cfg!(target_endian = "little") {
                0
            } else {
                key.len() - self.key_size
            };
            ptr::copy_nonoverlapping(key.as_ptr().add(key_start), pair, self.key_size);
            if self.value_size != 0 {
                ptr::copy_nonoverlapping(
                    entry.add(self.source_value_offset),
                    pair.add(self.value_offset),
                    self.value_size,
                );
            }
        }
    }
}

#[unsafe(no_mangle)]
/// Copies the live entries of a Map into an Array of (key, value) pairs.
///
/// # Safety
/// `value` must be a live Map payload rooted throughout the call.
/// `array_descriptor` must be the exact static Array descriptor for the Map's
/// key/value tuple, including its GC root layout.
pub unsafe extern "C" fn scatto_rt_map_entries(
    value: *const u8,
    array_descriptor: *const ObjectDescriptor,
) -> *mut u8 {
    let source = value as usize;
    let view = object_view(source);
    let layout = map_layout(view.descriptor);
    let header = checked_map_entries(source, view.payload_size, layout);
    let pair = MapPairLayout::new(view.descriptor, layout);
    let array_descriptor = validate_object_descriptor(array_descriptor as usize);
    let (data_offset, element_size, element_align, stride) = array_layout(array_descriptor);
    if pair.size != element_size || pair.align != element_align {
        runtime_failure("scatto runtime: map.entries array element layout mismatch\n");
    }

    let destination = allocate_array(array_descriptor, header.length);
    // SAFETY: checked_map_entries bounds every live entry. The rooted Map
    // remains live across allocation, and the fresh Array bounds every
    // output tuple and starts with its padding zeroed.
    unsafe {
        let input = value.add(header.entries_offset);
        let output = (destination as *mut u8).add(data_offset);
        for index in 0..header.length {
            pair.copy(
                input.add(index * header.entry_stride),
                output.add(index * stride),
            );
        }
    }
    destination as *mut u8
}

#[unsafe(no_mangle)]
/// Copies one live Map entry by insertion index into caller-owned storage.
///
/// # Safety
/// `value` must be a live, rooted Map payload. `output` must be a separate,
/// writable stack slot for the exact corresponding (key, value) tuple.
/// The caller must root the initialized output before its next safepoint.
pub unsafe extern "C" fn scatto_rt_map_entry_at(value: *const u8, index: i64, output: *mut u8) {
    let source = value as usize;
    let view = object_view(source);
    let layout = map_layout(view.descriptor);
    let header = checked_map_entries(source, view.payload_size, layout);
    let index = usize::try_from(index)
        .ok()
        .filter(|&index| index < header.length)
        .unwrap_or_else(|| runtime_failure("scatto runtime: Map iteration index out of bounds\n"));
    let pair = MapPairLayout::new(view.descriptor, layout);
    if output.is_null() || !(output as usize).is_multiple_of(pair.align) {
        runtime_failure("scatto runtime: invalid Map iteration output alignment\n");
    }
    // SAFETY: the validated index and Map geometry bound the source entry.
    // The verified caller supplies a distinct tuple slot of this layout.
    // Initialize tuple padding before copying fields, with no intervening GC.
    unsafe {
        ptr::write_bytes(output, 0, pair.size);
        pair.copy(value.add(map_entry_offset(&header, index)), output);
    }
}

#[unsafe(no_mangle)]
/// Looks up a Map key and returns a pointer to its value, or null when absent.
///
/// # Safety
///
/// `value` must be a live managed map and `key_word` must be valid for the
/// descriptor's key kind.
pub unsafe extern "C" fn scatto_rt_map_get(
    value: *const u8,
    key_kind: u32,
    key_word: usize,
) -> *mut u8 {
    let payload = value as usize;
    let view = object_view(payload);
    let descriptor = view.descriptor;
    let layout = map_layout(descriptor);
    let header = map_geometry_with_layout(payload, view.payload_size, layout);
    let (_, value_offset, _, descriptor_kind, _) = layout;
    if key_kind != descriptor_kind {
        runtime_failure("scatto runtime: map key kind mismatch\n");
    }
    let hash = hash_key(key_kind, key_word, header.seed);
    let Some(index) = map_find_slot(
        payload,
        view.payload_size,
        &header,
        hash,
        key_kind,
        key_word,
    ) else {
        return ptr::null_mut();
    };
    let entry = payload
        .checked_add(map_entry_offset(&header, index))
        .unwrap_or_else(|| runtime_failure("scatto runtime: map entry address overflow\n"));
    entry
        .checked_add(value_offset)
        .map_or(ptr::null_mut(), |address| address as *mut u8)
}

#[unsafe(no_mangle)]
/// Reads a rooted map using trusted metadata and an unmanaged scalar key.
///
/// # Safety
///
/// `value` must be the base payload pointer of a live managed map held in a
/// compiler-generated GC root for this call. `descriptor` must be its exact
/// static descriptor. `key_word` must encode a valid non-managed key of the
/// descriptor's key kind. The caller must be the managed thread; this entry
/// point is not for async frames or external/native callers.
pub unsafe extern "C" fn scatto_rt_map_get_trusted(
    value: *const u8,
    descriptor: *const ObjectDescriptor,
    key_word: usize,
) -> *mut u8 {
    let payload = value as usize;
    // SAFETY: this FFI contract requires a live rooted Map base and its exact
    // readable static descriptor; `trusted_object_view` enforces thread affinity.
    let view = unsafe { trusted_object_view(payload, descriptor) };
    if view.descriptor.kind != OBJECT_KIND_MAP {
        runtime_failure("scatto runtime: trusted map descriptor is not Map\n");
    }
    let layout = map_layout(view.descriptor);
    let (_, value_offset, stride, key_kind, _) = layout;
    if matches!(key_kind, KEY_KIND_STRING | KEY_KIND_BYTES) {
        runtime_failure("scatto runtime: trusted map access requires an unmanaged key\n");
    }
    let header = map_geometry_with_layout(payload, view.payload_size, layout);
    if header.length > map_entry_capacity(&header) {
        runtime_failure("scatto runtime: map length exceeds entry capacity\n");
    }
    let entries_end = header
        .length
        .checked_mul(stride)
        .and_then(|bytes| bytes.checked_add(header.entries_offset))
        .unwrap_or_else(|| runtime_failure("scatto runtime: map entries overflow\n"));
    if entries_end > view.payload_size {
        runtime_failure("scatto runtime: map entries exceed object size\n");
    }
    let hash = hash_key(key_kind, key_word, header.seed);
    let Some(index) = map_find_slot(
        payload,
        view.payload_size,
        &header,
        hash,
        key_kind,
        key_word,
    ) else {
        return ptr::null_mut();
    };
    let entry = payload
        .checked_add(map_entry_offset(&header, index))
        .unwrap_or_else(|| runtime_failure("scatto runtime: map entry address overflow\n"));
    entry
        .checked_add(value_offset)
        .map_or(ptr::null_mut(), |address| address as *mut u8)
}

#[unsafe(no_mangle)]
/// Returns a new Map with one key inserted or one value replaced.
///
/// # Safety
///
/// `value` must be a live managed map, `descriptor` must match its descriptor,
/// `key_word` must be valid for the descriptor's key kind, and `element` must
/// point to a readable map value.
pub unsafe extern "C" fn scatto_rt_map_insert(
    value: *const u8,
    descriptor: *const ObjectDescriptor,
    key_kind: u32,
    key_word: usize,
    element: *const u8,
) -> *mut u8 {
    if descriptor.is_null() {
        runtime_failure("scatto runtime: null map descriptor\n");
    }
    let descriptor = unsafe { &*descriptor };
    let source = value as usize;
    let source_view = object_view(source);
    if !std::ptr::eq(source_view.descriptor, descriptor) {
        runtime_failure("scatto runtime: map descriptor mismatch\n");
    }
    let payload_size = source_view.payload_size;
    let layout = map_layout(descriptor);
    let old_header = map_geometry_with_layout(source, payload_size, layout);
    let (_, value_offset, _, descriptor_kind, value_size) = layout;
    if key_kind != descriptor_kind {
        runtime_failure("scatto runtime: map key kind mismatch\n");
    }
    if value_size != 0 && element.is_null() {
        runtime_failure("scatto runtime: null map value\n");
    }
    let normalized_key = normalize_key_word(key_kind, key_word);
    let hash = hash_key(key_kind, normalized_key, old_header.seed);
    let position = map_find_slot(
        source,
        payload_size,
        &old_header,
        hash,
        key_kind,
        normalized_key,
    );
    let new_length = old_header
        .length
        .checked_add(usize::from(position.is_none()))
        .unwrap_or_else(|| runtime_failure("scatto runtime: map length overflow\n"));
    let destination = allocate_map(descriptor, new_length);
    let destination_view = object_view(destination);
    let new_header = map_geometry_with_layout(destination, destination_view.payload_size, layout);
    for index in 0..old_header.length {
        let old_entry = source
            .checked_add(map_entry_offset(&old_header, index))
            .unwrap_or_else(|| runtime_failure("scatto runtime: old map entry overflow\n"));
        let new_entry = destination
            .checked_add(map_entry_offset(&new_header, index))
            .unwrap_or_else(|| runtime_failure("scatto runtime: new map entry overflow\n"));
        let old_key = unsafe { ptr::read_unaligned(old_entry as *const usize) };
        unsafe {
            ptr::write_unaligned(new_entry as *mut usize, old_key);
        }
        let value_source = if position == Some(index) {
            element
        } else {
            old_entry
                .checked_add(value_offset)
                .unwrap_or_else(|| runtime_failure("scatto runtime: old map value overflow\n"))
                as *const u8
        };
        if value_size != 0 {
            unsafe {
                ptr::copy_nonoverlapping(
                    value_source,
                    new_entry.checked_add(value_offset).unwrap_or_else(|| {
                        runtime_failure("scatto runtime: new map value overflow\n")
                    }) as *mut u8,
                    value_size,
                );
            }
        }
    }
    if position.is_none() {
        let index = old_header.length;
        let new_entry = destination
            .checked_add(map_entry_offset(&new_header, index))
            .unwrap_or_else(|| runtime_failure("scatto runtime: new map entry overflow\n"));
        unsafe {
            ptr::write_unaligned(new_entry as *mut usize, normalized_key);
            if value_size != 0 {
                ptr::copy_nonoverlapping(
                    element,
                    new_entry.checked_add(value_offset).unwrap_or_else(|| {
                        runtime_failure("scatto runtime: new map value overflow\n")
                    }) as *mut u8,
                    value_size,
                );
            }
        }
    }
    map_rebuild_table(
        destination,
        destination_view.payload_size,
        layout,
        new_header,
    );
    destination as *mut u8
}

#[unsafe(no_mangle)]
/// Removes one key from a managed Map, preserving the remaining entry order.
///
/// An absent key returns the original map without allocation. A present key
/// produces a new managed map and leaves the source value unchanged.
///
/// # Safety
///
/// `value` must be a live, rooted Map pointer. `descriptor` must be the exact
/// descriptor used to allocate it, and `key_word` must be valid for
/// `key_kind`. Generated callers keep the source map and managed key rooted
/// for the call.
pub unsafe extern "C" fn scatto_rt_map_remove(
    value: *const u8,
    descriptor: *const ObjectDescriptor,
    key_kind: u32,
    key_word: usize,
) -> *mut u8 {
    if descriptor.is_null() {
        runtime_failure("scatto runtime: null map descriptor\n");
    }
    // SAFETY: the FFI contract requires a live, readable static Map descriptor.
    let descriptor = unsafe { &*descriptor };
    let source = value as usize;
    let source_view = object_view(source);
    if !std::ptr::eq(source_view.descriptor, descriptor) {
        runtime_failure("scatto runtime: map descriptor mismatch\n");
    }

    let layout = map_layout(descriptor);
    let (_, value_offset, value_stride, descriptor_kind, value_size) = layout;
    if key_kind != descriptor_kind {
        runtime_failure("scatto runtime: map key kind mismatch\n");
    }
    if value_offset > value_stride || value_size > value_stride - value_offset {
        runtime_failure("scatto runtime: invalid map value layout\n");
    }
    let source_header = map_geometry_with_layout(source, source_view.payload_size, layout);
    let _ = map_table_bounds(source, source_view.payload_size, &source_header);
    let entry_capacity = map_entry_capacity(&source_header);
    if source_header.length > entry_capacity
        || source_header.table_capacity != table_capacity_for(entry_capacity)
    {
        runtime_failure("scatto runtime: invalid map geometry\n");
    }

    let normalized_key = normalize_key_word(key_kind, key_word);
    let hash = hash_key(key_kind, normalized_key, source_header.seed);
    let Some(removed_index) = map_find_slot(
        source,
        source_view.payload_size,
        &source_header,
        hash,
        key_kind,
        normalized_key,
    ) else {
        return value as *mut u8;
    };

    let new_length = source_header
        .length
        .checked_sub(1)
        .unwrap_or_else(|| runtime_failure("scatto runtime: invalid removed map index\n"));
    let destination = allocate_map(descriptor, new_length);
    let destination_view = object_view(destination);
    let destination_header =
        map_geometry_with_layout(destination, destination_view.payload_size, layout);
    let mut destination_index = 0usize;
    for source_index in 0..source_header.length {
        if source_index == removed_index {
            continue;
        }
        if destination_index >= new_length {
            runtime_failure("scatto runtime: map remove copied too many entries\n");
        }
        let source_entry = source
            .checked_add(map_entry_offset(&source_header, source_index))
            .unwrap_or_else(|| runtime_failure("scatto runtime: source map entry overflow\n"));
        let destination_entry = destination
            .checked_add(map_entry_offset(&destination_header, destination_index))
            .unwrap_or_else(|| runtime_failure("scatto runtime: destination map entry overflow\n"));
        // SAFETY: `map_entry_offset` and validated geometry bound both entries;
        // the source map is rooted across allocation, and the destination is a
        // distinct fresh Map with the same validated descriptor/layout.
        unsafe {
            let stored_key = ptr::read_unaligned(source_entry as *const usize);
            ptr::write_unaligned(destination_entry as *mut usize, stored_key);
            if value_size != 0 {
                ptr::copy_nonoverlapping(
                    source_entry.checked_add(value_offset).unwrap_or_else(|| {
                        runtime_failure("scatto runtime: source map value overflow\n")
                    }) as *const u8,
                    destination_entry
                        .checked_add(value_offset)
                        .unwrap_or_else(|| {
                            runtime_failure("scatto runtime: destination map value overflow\n")
                        }) as *mut u8,
                    value_size,
                );
            }
        }
        destination_index += 1;
    }
    if destination_index != new_length {
        runtime_failure("scatto runtime: invalid map entry layout during removal\n");
    }

    map_rebuild_table(
        destination,
        destination_view.payload_size,
        layout,
        destination_header,
    );
    destination as *mut u8
}

/// Replaces an existing scalar value in a proven-unique local Map.
///
/// The compiler emits this only after proving that the source local has no
/// observable alias. If the key is absent, the call falls back to the
/// immutable insert path and returns the newly allocated map.
///
/// # Safety
///
/// Same invariants as `scatto_rt_map_insert`. The caller must ensure the
/// source map is not observed through another live value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_map_insert_unique(
    value: *const u8,
    descriptor: *const ObjectDescriptor,
    key_kind: u32,
    key_word: usize,
    element: *const u8,
) -> *mut u8 {
    if descriptor.is_null() {
        runtime_failure("scatto runtime: null map descriptor\n");
    }
    let descriptor = unsafe { &*descriptor };
    let source = value as usize;
    let source_view = object_view(source);
    if !std::ptr::eq(source_view.descriptor, descriptor) {
        runtime_failure("scatto runtime: map descriptor mismatch\n");
    }
    let payload_size = source_view.payload_size;
    let layout = map_layout(descriptor);
    let header = map_geometry_with_layout(source, payload_size, layout);
    let (_, value_offset, _, descriptor_kind, value_size) = layout;
    if key_kind != descriptor_kind {
        runtime_failure("scatto runtime: map key kind mismatch\n");
    }
    if value_size == 0 || element.is_null() {
        runtime_failure("scatto runtime: invalid unique map value\n");
    }
    let normalized_key = normalize_key_word(key_kind, key_word);
    let hash = hash_key(key_kind, normalized_key, header.seed);
    match map_probe_slot(
        source,
        payload_size,
        &header,
        hash,
        key_kind,
        normalized_key,
    ) {
        MapProbe::Found(index) => {
            let entry = source
                .checked_add(map_entry_offset(&header, index))
                .unwrap_or_else(|| runtime_failure("scatto runtime: map entry overflow\n"));
            let destination = entry
                .checked_add(value_offset)
                .unwrap_or_else(|| runtime_failure("scatto runtime: map value overflow\n"));
            unsafe {
                ptr::copy_nonoverlapping(element, destination as *mut u8, value_size);
            }
            source as *mut u8
        }
        MapProbe::Vacant(table_slot) => {
            let entry_capacity = map_entry_capacity(&header);
            if header.length >= entry_capacity {
                grow_unique_map(
                    source,
                    descriptor,
                    layout,
                    &header,
                    entry_capacity,
                    normalized_key,
                    element,
                    value_offset,
                    value_size,
                )
            } else {
                append_map_entry_in_place(
                    source,
                    payload_size,
                    &header,
                    normalized_key,
                    element,
                    value_offset,
                    value_size,
                    Some(table_slot),
                );
                source as *mut u8
            }
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_gc_collect() {
    collect_garbage().unwrap_or_else(|error| {
        runtime_failure(match error {
            worker::StwError::NotManaged => {
                "scatto runtime: collection requested outside a managed worker\n"
            }
            worker::StwError::Coalesced => {
                "scatto runtime: coalesced collection escaped the entry point\n"
            }
            worker::StwError::CoalescedWithoutProgress => {
                "scatto runtime: coalesced GC request made no progress\n"
            }
            worker::StwError::Watchdog { .. } => "scatto runtime: GC rendezvous watchdog expired\n",
        })
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_gc_stress(enabled: u8) {
    GC_STRESS_ENABLED.store(enabled != 0, Ordering::Release);
    with_heap(|heap| heap.stress = enabled != 0);
}

#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_gc_live_bytes() -> u64 {
    with_heap(|heap| u64::try_from(heap.live_bytes).unwrap_or(u64::MAX))
}

#[cfg(test)]
fn test_heap_metrics() -> (usize, usize, u64) {
    with_heap(|heap| (heap.bytes, heap.threshold, heap.collections))
}

#[cfg(test)]
fn test_root_depth() -> usize {
    worker::root_depth()
}

#[cfg(test)]
fn test_live_read_files() -> usize {
    with_read_files(|table| table.live)
}

#[cfg(test)]
fn test_reset_read_files() {
    with_read_files(|table| {
        table.slots.clear();
        table.live = 0;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::{
        scatto_rt_json_as_int, scatto_rt_json_as_string, scatto_rt_json_field,
        scatto_rt_json_object_len, scatto_rt_json_parse, scatto_rt_json_stringify,
    };
    use std::path::PathBuf;

    pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

    pub(crate) struct TestGuard {
        _guard: MutexGuard<'static, ()>,
    }

    impl Drop for TestGuard {
        fn drop(&mut self) {
            worker::end_test_managed_scope();
        }
    }

    pub(crate) fn test_lock() -> TestGuard {
        let guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        worker::begin_test_managed_scope();
        TestGuard { _guard: guard }
    }

    #[test]
    fn object_view_cache_invalidates_after_collection_on_another_worker() {
        let _guard = test_lock();
        worker::claim_managed_thread();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        let mut payload = managed_string(b"cached map object") as usize;
        let mut root = RootEntry {
            address: &mut payload as *mut usize as usize,
            descriptor: &POINTER_ROOT_DESCRIPTOR as *const PointerRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut root, 1) };

        let (cached_tx, cached_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        let cached_payload = payload;
        let worker = std::thread::spawn(move || {
            let _worker_guard = worker::begin_test_worker_thread().expect("second worker");
            let mut worker_payload = cached_payload;
            let mut worker_root = RootEntry {
                address: &mut worker_payload as *mut usize as usize,
                descriptor: &POINTER_ROOT_DESCRIPTOR as *const PointerRootDescriptor as usize,
            };
            unsafe { scatto_rt_roots_push(&mut worker_root, 1) };
            assert_eq!(
                object_view(worker_payload).descriptor.kind,
                OBJECT_KIND_STRING
            );
            let cached_epoch = current_gc_epoch();
            worker::enter_test_idle_quiescent();
            cached_tx.send(cached_epoch).unwrap();
            resume_rx.recv().unwrap();
            worker::exit_test_idle_quiescent();

            let current_epoch = current_gc_epoch();
            assert!(current_epoch > cached_epoch);
            assert!(cached_object_view(worker_payload, current_epoch).is_none());
            assert_eq!(
                object_view(worker_payload).descriptor.kind,
                OBJECT_KIND_STRING
            );
            scatto_rt_roots_pop();
        });

        let cached_epoch = cached_rx.recv().unwrap();
        let result = collect_garbage_with_timeout(std::time::Duration::from_millis(500));
        assert!(result.is_ok(), "collection failed: {result:?}");
        assert!(current_gc_epoch() > cached_epoch);
        resume_tx.send(()).unwrap();
        worker.join().unwrap();

        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn p2_worker_registry_registers_two_test_workers_and_rejects_a_third() {
        let _guard = test_lock();
        worker::claim_managed_thread();
        assert_eq!(worker::registered_worker_count(), 1);

        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (exit_tx, exit_rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let worker_guard = worker::begin_test_worker_thread().expect("second worker");
            ready_tx.send(worker_guard.id()).unwrap();
            exit_rx.recv().unwrap();
        });

        let worker_id = ready_rx.recv().unwrap();
        assert_ne!(worker_id, 0);
        assert_eq!(worker::registered_worker_count(), 2);
        assert_eq!(
            worker::registered_worker_state(worker_id),
            Some(worker::WorkerState::Managed)
        );

        let third = std::thread::spawn(|| worker::begin_test_worker_thread().is_err());
        assert!(third.join().unwrap());

        exit_tx.send(()).unwrap();
        handle.join().unwrap();
        assert_eq!(worker::registered_worker_count(), 1);
    }

    #[test]
    fn p2_native_quiescent_worker_is_stopped_for_the_rendezvous() {
        let _guard = test_lock();
        worker::claim_managed_thread();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (exit_tx, exit_rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let worker_guard = worker::begin_test_worker_thread().expect("second worker");
            let _native = worker::NativeBoundary::enter();
            ready_tx.send(worker_guard.id()).unwrap();
            exit_rx.recv().unwrap();
        });

        let worker_id = ready_rx.recv().unwrap();
        assert_eq!(
            worker::registered_worker_state(worker_id),
            Some(worker::WorkerState::NativeQuiescent)
        );
        collect_garbage_with_timeout(std::time::Duration::from_millis(500))
            .expect("native-quiescent worker must count as stopped");

        exit_tx.send(()).unwrap();
        handle.join().unwrap();
        assert_eq!(worker::registered_worker_count(), 1);
    }

    #[cfg(unix)]
    struct NativeReadFifo {
        _reader_anchor: std::fs::File,
        writer: Option<std::fs::File>,
    }

    #[cfg(unix)]
    impl NativeReadFifo {
        fn new(path: &std::path::Path) -> std::io::Result<Self> {
            use std::os::fd::FromRawFd;
            use std::os::unix::ffi::OsStrExt;

            let path = std::ffi::CString::new(path.as_os_str().as_bytes())
                .expect("temporary FIFO path has no NUL bytes");
            // SAFETY: mkfifo reads a live NUL-terminated path owned by TempDir.
            if unsafe { libc::mkfifo(path.as_ptr(), 0o600) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: open reads the same live path and returns a fresh fd;
            // nonblocking read mode permits opening an anchor before a writer.
            let reader_fd = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK) };
            if reader_fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: reader_fd is fresh and transferred to one File owner.
            let reader_anchor = unsafe { std::fs::File::from_raw_fd(reader_fd) };
            // SAFETY: open returns a fresh fd; the anchor guarantees this
            // nonblocking writer open succeeds before the adapter opens its fd.
            let writer_fd = unsafe { libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK) };
            if writer_fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: writer_fd is fresh and transferred to one File owner.
            let writer = unsafe { std::fs::File::from_raw_fd(writer_fd) };
            Ok(Self {
                _reader_anchor: reader_anchor,
                writer: Some(writer),
            })
        }

        fn release(&mut self, bytes: &[u8]) -> std::io::Result<()> {
            let result = self.write_payload(bytes);
            self.close_writer();
            result
        }

        fn write_payload(&mut self, bytes: &[u8]) -> std::io::Result<()> {
            use std::io::Write;

            self.writer
                .as_mut()
                .expect("FIFO writer remains open")
                .write_all(bytes)
        }

        fn close_writer(&mut self) {
            drop(self.writer.take());
        }
    }

    #[cfg(unix)]
    fn p2_native_file_read_chunk_participates_in_gc_rendezvous_body() {
        const PAYLOAD: &[u8] = b"gc-rendezvous";
        let _guard = test_lock();
        worker::claim_managed_thread();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();
        test_reset_read_files();

        let directory = TempDir::new("native-gc-fifo");
        let fifo_path = directory.0.join("input.fifo");
        let mut fifo = NativeReadFifo::new(&fifo_path).expect("create anchored FIFO");
        let _roots = ReadRootEnv::new(&[&directory.0]);
        let managed_path = managed_string(fifo_path.to_string_lossy().as_bytes()) as usize;
        let (opened_tx, opened_rx) = std::sync::mpsc::channel();
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        let helper = std::thread::spawn(move || {
            let worker_guard = worker::begin_test_worker_thread().expect("second worker");
            let opened = open_result(managed_path as *const u8);
            let open_tag = fs_result_tag(&opened);
            let file = fs_result_payload(&opened) as i64;
            opened_tx
                .send((worker_guard.id(), open_tag, file))
                .expect("report opened adapter descriptor");
            let (read_tag, bytes) = if open_tag == FS_RESULT_OK {
                let result = read_chunk_result(file, PAYLOAD.len() as i64);
                let tag = fs_result_tag(&result);
                let bytes = (tag == FS_RESULT_OK)
                    .then(|| object_bytes(fs_result_payload(&result) as usize).to_vec());
                scatto_rt_fs_close_read(file);
                (tag, bytes)
            } else {
                (open_tag, None)
            };
            result_tx
                .send((worker_guard.id(), read_tag, bytes))
                .expect("report native adapter result");
        });

        let (worker_id, open_tag, file) = opened_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("filesystem adapter opens its reader descriptor");
        assert_eq!(open_tag, FS_RESULT_OK);
        assert_ne!(file, 0);
        let native_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut native_quiescent = false;
        while std::time::Instant::now() < native_deadline {
            if worker::registered_worker_state(worker_id)
                == Some(worker::WorkerState::NativeQuiescent)
            {
                native_quiescent = true;
                break;
            }
            std::thread::yield_now();
        }

        // The returned adapter handle identifies its reader fd. The separate
        // anchor never reads; the held writer keeps this read pending until the
        // test releases exactly the number of bytes requested.
        let collection = native_quiescent
            .then(|| collect_garbage_with_timeout(std::time::Duration::from_millis(500)));
        fifo.release(PAYLOAD).expect("release blocked native read");
        let (reported_worker, read_tag, bytes) = result_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("filesystem adapter returns after FIFO release");
        helper.join().expect("adapter worker exits cleanly");

        assert!(native_quiescent, "adapter never entered native quiescence");
        assert!(
            matches!(collection, Some(Ok(()))),
            "GC during native read: {collection:?}"
        );
        assert_eq!(reported_worker, worker_id);
        assert_eq!(read_tag, FS_RESULT_OK);
        assert_eq!(bytes.as_deref(), Some(PAYLOAD));
        assert_eq!(worker::registered_worker_state(worker_id), None);
        assert_eq!(worker::registered_worker_count(), 1);
        test_reset_read_files();
    }

    #[cfg(unix)]
    #[test]
    fn p2_native_file_read_chunk_participates_in_gc_rendezvous() {
        const CHILD_ENV: &str = "SCATTO_P05_NATIVE_FS_CHILD";
        if std::env::var_os(CHILD_ENV).is_some() {
            p2_native_file_read_chunk_participates_in_gc_rendezvous_body();
            return;
        }

        let mut child = std::process::Command::new(
            std::env::current_exe().expect("runtime test executable path"),
        )
        .args([
            "--exact",
            "tests::p2_native_file_read_chunk_participates_in_gc_rendezvous",
            "--nocapture",
        ])
        .env(CHILD_ENV, "1")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn hard-deadline child");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        loop {
            if let Some(status) = child.try_wait().expect("poll child test") {
                let output = child.wait_with_output().expect("collect child test output");
                let stdout = String::from_utf8_lossy(&output.stdout);
                assert!(
                    stdout.contains("p2_native_file_read_chunk_participates_in_gc_rendezvous"),
                    "child did not run the selected test: {stdout}"
                );
                assert!(
                    status.success(),
                    "T-P05 child failed: stdout={} stderr={}",
                    stdout,
                    String::from_utf8_lossy(&output.stderr)
                );
                return;
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("T-P05 child exceeded its 8s hard deadline");
            }
            std::thread::yield_now();
        }
    }

    #[cfg(unix)]
    fn p05_fs_read_fifo_gc_body() {
        const PAYLOAD: &[u8] = b"gc-rendezvous";
        let _guard = test_lock();
        worker::claim_managed_thread();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();
        FS_READ_TEST_STAGE.store(0, Ordering::SeqCst);

        let directory = TempDir::new("fs-read-native-gc");
        let fifo_path = directory.0.join("input.fifo");
        let mut fifo = NativeReadFifo::new(&fifo_path).expect("create anchored FIFO");
        let _roots = ReadRootEnv::new(&[&directory.0]);
        let managed_path = managed_string(fifo_path.to_string_lossy().as_bytes()) as usize;
        let (worker_id_tx, worker_id_rx) = std::sync::mpsc::channel();
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        let helper = std::thread::spawn(move || {
            let worker_guard = worker::begin_test_worker_thread().expect("second worker");
            worker_id_tx
                .send(worker_guard.id())
                .expect("report fs_read worker");
            let result = read_result(managed_path as *const u8, PAYLOAD.len() as i64);
            let tag = fs_result_tag(&result);
            let bytes = (tag == FS_RESULT_OK)
                .then(|| object_bytes(fs_result_payload(&result) as usize).to_vec());
            result_tx
                .send((worker_guard.id(), tag, bytes))
                .expect("report fs_read outcome");
        });

        let worker_id = worker_id_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("fs_read worker registration");
        // NativeQuiescent is published at NativeBoundary entry, before path
        // resolution and File::open; stage 3 synchronizes on the real open.
        let open_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while FS_READ_TEST_STAGE.load(Ordering::SeqCst) != 3
            && std::time::Instant::now() < open_deadline
        {
            if let Ok((reported_worker, tag, _)) = result_rx.try_recv() {
                helper.join().expect("failed fs_read helper exits");
                panic!(
                    "fs_read returned before post-open rendezvous: worker={reported_worker}, tag={tag}"
                );
            }
            std::thread::yield_now();
        }
        assert_eq!(
            FS_READ_TEST_STAGE.load(Ordering::SeqCst),
            3,
            "File::open did not complete before its deadline"
        );
        assert_eq!(
            worker::registered_worker_state(worker_id),
            Some(worker::WorkerState::NativeQuiescent),
            "the adapter must remain in its native read after opening the FIFO"
        );

        let collection = collect_garbage_with_timeout(std::time::Duration::from_millis(500));
        fifo.write_payload(PAYLOAD)
            .expect("write payload while keeping FIFO writer open");
        let (reported_worker, tag, bytes) = result_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap_or_else(|error| {
                panic!(
                    "fs_read did not finish its exact limit: {error:?}; stage={}, state={:?}, stop={}",
                    FS_READ_TEST_STAGE.load(Ordering::SeqCst),
                    worker::registered_worker_state(worker_id),
                    worker::stop_requested()
                )
            });
        helper
            .join()
            .expect("fs_read helper exits after exact limit");
        fifo.close_writer();

        assert!(
            collection.is_ok(),
            "GC during native fs_read: {collection:?}"
        );
        assert_eq!(reported_worker, worker_id);
        assert_eq!(tag, FS_RESULT_OK);
        assert_eq!(bytes.as_deref(), Some(PAYLOAD));
        assert_eq!(FS_READ_TEST_STAGE.load(Ordering::SeqCst), 3);
        assert_eq!(worker::registered_worker_state(worker_id), None);
        assert_eq!(worker::registered_worker_count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn p2_native_fs_read_completes_gc_while_reading_fifo() {
        const CHILD_ENV: &str = "SCATTO_P05_FS_READ_CHILD";
        if std::env::var_os(CHILD_ENV).is_some() {
            p05_fs_read_fifo_gc_body();
            return;
        }

        let mut child = std::process::Command::new(
            std::env::current_exe().expect("runtime test executable path"),
        )
        .args([
            "--exact",
            "tests::p2_native_fs_read_completes_gc_while_reading_fifo",
            "--nocapture",
        ])
        .env(CHILD_ENV, "1")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn hard-deadline child");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        loop {
            if let Some(status) = child.try_wait().expect("poll child test") {
                let output = child.wait_with_output().expect("collect child test output");
                let stdout = String::from_utf8_lossy(&output.stdout);
                assert!(
                    stdout.contains("p2_native_fs_read_completes_gc_while_reading_fifo"),
                    "child did not run the selected test: {stdout}"
                );
                assert!(
                    status.success(),
                    "native fs_read child failed: stdout={} stderr={}",
                    stdout,
                    String::from_utf8_lossy(&output.stderr)
                );
                return;
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("native fs_read child exceeded its 8s hard deadline");
            }
            std::thread::yield_now();
        }
    }

    #[test]
    fn p2_idle_quiescent_worker_is_stopped_and_can_reenter() {
        let _guard = test_lock();
        worker::claim_managed_thread();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (exit_tx, exit_rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let worker_guard = worker::begin_test_worker_thread().expect("second worker");
            worker::enter_test_idle_quiescent();
            ready_tx.send(worker_guard.id()).unwrap();
            exit_rx.recv().unwrap();
            worker::exit_test_idle_quiescent();
        });

        let worker_id = ready_rx.recv().unwrap();
        assert_eq!(
            worker::registered_worker_state(worker_id),
            Some(worker::WorkerState::IdleQuiescent)
        );
        collect_garbage_with_timeout(std::time::Duration::from_millis(500))
            .expect("idle-quiescent worker must count as stopped");

        exit_tx.send(()).unwrap();
        handle.join().unwrap();
        assert_eq!(worker::registered_worker_count(), 1);
    }

    #[test]
    fn p2_stw_preserves_a_root_published_by_a_second_worker() {
        let _guard = test_lock();
        worker::claim_managed_thread();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (parked_tx, parked_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let _worker_guard = worker::begin_test_worker_thread().expect("second worker");
            let mut text = managed_string(b"worker-root") as usize;
            let mut entry = RootEntry {
                address: &mut text as *mut usize as usize,
                descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
            };
            unsafe { scatto_rt_roots_push(&mut entry, 1) };
            ready_tx.send(()).unwrap();
            while !worker::stop_requested() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            worker::test_safepoint();
            parked_tx.send(()).unwrap();
            resume_rx.recv().unwrap();
            scatto_rt_roots_pop();
        });

        ready_rx.recv().unwrap();
        collect_garbage_with_timeout(std::time::Duration::from_millis(500))
            .expect("second worker must join the rendezvous");
        parked_rx.recv().unwrap();
        assert!(
            scatto_rt_gc_live_bytes() > 0,
            "the second worker root was not preserved"
        );

        resume_tx.send(()).unwrap();
        handle.join().unwrap();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn p2_stw_preserves_nested_string_arrays_from_a_second_worker() {
        const CHILD_ENV: &str = "SCATTO_P06_NESTED_ROOT_CHILD";
        if std::env::var_os(CHILD_ENV).is_some() {
            p2_nested_string_array_root_gc_body();
            return;
        }

        let mut child = std::process::Command::new(
            std::env::current_exe().expect("runtime test executable path"),
        )
        .args([
            "--exact",
            "tests::p2_stw_preserves_nested_string_arrays_from_a_second_worker",
            "--nocapture",
        ])
        .env(CHILD_ENV, "1")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn hard-deadline child");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        loop {
            if let Some(status) = child.try_wait().expect("poll child test") {
                let output = child.wait_with_output().expect("collect child test output");
                let stdout = String::from_utf8_lossy(&output.stdout);
                assert!(
                    stdout.contains("p2_stw_preserves_nested_string_arrays_from_a_second_worker"),
                    "child did not run the selected test: {stdout}"
                );
                assert!(
                    status.success(),
                    "nested-root child failed: stdout={} stderr={}",
                    stdout,
                    String::from_utf8_lossy(&output.stderr)
                );
                return;
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("nested-root child exceeded its 8s hard deadline");
            }
            std::thread::yield_now();
        }
    }

    #[expect(
        unused_assignments,
        reason = "the collector observes root updates through the published RootEntry"
    )]
    fn p2_nested_string_array_root_gc_body() {
        let _guard = test_lock();
        worker::claim_managed_thread();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        // Each Array object uses its own Array -> Pointer descriptor. The outer
        // Array keeps the inner Array handle alive; the inner descriptor then
        // traces its String elements.
        let inner_descriptor = shared_string_array_object_descriptor();
        let outer_descriptor = inner_descriptor;

        scatto_rt_gc_stress(1);
        worker::enter_test_idle_quiescent();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        let (value_tx, value_rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let _worker_guard = worker::begin_test_worker_thread().expect("second worker");
            let mut string_root = 0usize;
            let mut inner_root = 0usize;
            let mut outer_root = 0usize;
            let mut entries = [
                RootEntry {
                    address: &mut string_root as *mut usize as usize,
                    descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
                },
                RootEntry {
                    address: &mut inner_root as *mut usize as usize,
                    descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
                },
                RootEntry {
                    address: &mut outer_root as *mut usize as usize,
                    descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
                },
            ];
            // SAFETY: all entries point to live stack slots and use the static pointer descriptor.
            unsafe { scatto_rt_roots_push(entries.as_mut_ptr(), entries.len()) };

            string_root = managed_string(b"nested-worker-root") as usize;
            // SAFETY: both descriptors point into the static Array -> Pointer root blob.
            inner_root = unsafe {
                scatto_rt_array_empty(
                    inner_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                )
            } as usize;
            // SAFETY: the inner array and String are rooted and match their descriptors.
            inner_root = unsafe {
                scatto_rt_array_push(
                    inner_root as *const u8,
                    inner_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                    &string_root as *const usize as *const u8,
                )
            } as usize;
            string_root = 0;

            // SAFETY: the outer descriptor points to the static Array -> Pointer root blob.
            outer_root = unsafe {
                scatto_rt_array_empty(
                    outer_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                )
            } as usize;
            // SAFETY: both arrays are rooted; the outer element is one managed Array pointer.
            outer_root = unsafe {
                scatto_rt_array_push(
                    outer_root as *const u8,
                    outer_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                    &inner_root as *const usize as *const u8,
                )
            } as usize;
            inner_root = 0;
            scatto_rt_gc_stress(0);
            worker::enter_test_idle_quiescent();
            ready_tx.send(()).expect("publish nested root");
            resume_rx.recv().expect("wait for collection");
            worker::exit_test_idle_quiescent();

            // SAFETY: the live outer root traces through both Array descriptors to the String.
            let nested = unsafe { scatto_rt_array_get(outer_root as *const u8, 0) };
            // SAFETY: the outer array has exactly one pointer element.
            let inner = unsafe { ptr::read_unaligned(nested.cast::<usize>()) };
            // SAFETY: the inner Array remains reachable through the rooted outer Array.
            let nested_text = unsafe { scatto_rt_array_get(inner as *const u8, 0) };
            // SAFETY: the inner array has exactly one pointer element.
            let text = unsafe { ptr::read_unaligned(nested_text.cast::<usize>()) };
            let value = object_bytes(text).to_vec();
            scatto_rt_roots_pop();
            value_tx.send(value).expect("return nested managed value");
        });

        ready_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("worker builds and publishes the nested root");
        worker::exit_test_idle_quiescent();
        scatto_rt_gc_stress(0);
        collect_garbage_with_timeout(std::time::Duration::from_millis(500))
            .expect("nested worker root must survive the collection rendezvous");

        resume_tx.send(()).expect("resume nested root owner");
        let value = value_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("read nested value after collection");
        assert_eq!(value.as_slice(), b"nested-worker-root");
        handle.join().expect("nested-root worker exits cleanly");
        scatto_rt_gc_collect();
        assert_eq!(worker::registered_worker_count(), 1);
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn p2_stw_watchdog_aborts_without_sweeping() {
        let _guard = test_lock();
        worker::claim_managed_thread();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        let unrooted = managed_string(b"watchdog") as usize;
        let bytes_before = object_bytes(unrooted).to_vec();
        assert!(!bytes_before.is_empty());

        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (exit_tx, exit_rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let worker_guard = worker::begin_test_worker_thread().expect("second worker");
            ready_tx.send(worker_guard.id()).unwrap();
            exit_rx.recv().unwrap();
        });

        let worker_id = ready_rx.recv().unwrap();
        assert_eq!(
            worker::registered_worker_state(worker_id),
            Some(worker::WorkerState::Managed)
        );
        let error = collect_garbage_with_timeout(std::time::Duration::from_millis(30))
            .expect_err("stuck worker must trip the watchdog");
        assert!(matches!(error, worker::StwError::Watchdog { .. }));
        assert_eq!(object_bytes(unrooted), bytes_before);
        assert!(!worker::stop_requested());

        exit_tx.send(()).unwrap();
        handle.join().unwrap();
        collect_garbage_with_timeout(std::time::Duration::from_millis(100))
            .expect("watchdog abort must clear the stop request");
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn p2_two_workers_serialize_concurrent_collection_requests() {
        let _guard = test_lock();
        worker::claim_managed_thread();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        let mut main_text = managed_string(b"main-root") as usize;
        let mut main_entry = RootEntry {
            address: &mut main_text as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut main_entry, 1) };

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let worker_barrier = barrier.clone();
        let handle = std::thread::spawn(move || {
            let _worker_guard = worker::begin_test_worker_thread().expect("second worker");
            let mut text = managed_string(b"second-root") as usize;
            let mut entry = RootEntry {
                address: &mut text as *mut usize as usize,
                descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
            };
            unsafe { scatto_rt_roots_push(&mut entry, 1) };
            worker_barrier.wait();
            let result = collect_garbage_with_timeout(std::time::Duration::from_millis(500));
            scatto_rt_roots_pop();
            result
        });

        barrier.wait();
        let main_result = collect_garbage_with_timeout(std::time::Duration::from_millis(500));
        assert!(
            main_result.is_ok(),
            "main collection failed: {main_result:?}"
        );

        let worker_result = handle.join().unwrap();
        assert!(
            worker_result.is_ok(),
            "worker collection failed: {worker_result:?}"
        );

        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn p2_two_workers_allocate_under_gc_stress_without_deadlock() {
        const SLOTS: usize = 16;

        let _guard = test_lock();
        worker::claim_managed_thread();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let worker_barrier = barrier.clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let handle = std::thread::spawn(move || {
            let _worker_guard = worker::begin_test_worker_thread().expect("second worker");
            let mut roots = [0usize; SLOTS];
            let mut entries = [RootEntry {
                address: 0,
                descriptor: 0,
            }; SLOTS];
            for (entry, root) in entries.iter_mut().zip(&mut roots) {
                *entry = RootEntry {
                    address: root as *mut usize as usize,
                    descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
                };
            }
            unsafe { scatto_rt_roots_push(entries.as_mut_ptr(), entries.len()) };
            worker_barrier.wait();
            for (index, root) in roots.iter_mut().enumerate() {
                let text = format!("worker-{index}");
                *root = managed_string(text.as_bytes()) as usize;
            }
            scatto_rt_roots_pop();
            worker::enter_test_idle_quiescent();
            done_tx.send(()).unwrap();
        });

        let mut roots = [0usize; SLOTS];
        let mut entries = [RootEntry {
            address: 0,
            descriptor: 0,
        }; SLOTS];
        for (entry, root) in entries.iter_mut().zip(&mut roots) {
            *entry = RootEntry {
                address: root as *mut usize as usize,
                descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
            };
        }
        unsafe { scatto_rt_roots_push(entries.as_mut_ptr(), entries.len()) };
        scatto_rt_gc_stress(1);
        barrier.wait();
        for (index, root) in roots.iter_mut().enumerate() {
            let text = format!("main-{index}");
            *root = managed_string(text.as_bytes()) as usize;
        }
        worker::enter_test_idle_quiescent();
        done_rx.recv().unwrap();
        scatto_rt_gc_stress(0);
        worker::exit_test_idle_quiescent();
        scatto_rt_roots_pop();
        handle.join().unwrap();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn p2_coalesced_collection_requires_epoch_progress() {
        let _guard = test_lock();
        worker::claim_managed_thread();
        scatto_rt_gc_stress(0);

        let epoch_before = current_gc_epoch();
        assert_eq!(
            coalesced_collection_result(epoch_before),
            Err(worker::StwError::CoalescedWithoutProgress)
        );

        scatto_rt_gc_collect();
        assert_eq!(coalesced_collection_result(epoch_before), Ok(()));
    }

    #[test]
    fn p2_coalesced_request_succeeds_after_worker_collection() {
        let _guard = test_lock();
        worker::claim_managed_thread();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();
        let epoch_before = current_gc_epoch();

        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let _worker_guard = worker::begin_test_worker_thread().expect("second worker");
            ready_tx.send(()).unwrap();
            done_tx
                .send(collect_garbage_with_timeout(
                    std::time::Duration::from_millis(500),
                ))
                .unwrap();
        });

        ready_rx.recv().unwrap();
        while !worker::stop_requested() {
            std::thread::yield_now();
        }
        let result = collect_garbage_with_timeout(std::time::Duration::from_millis(500));
        assert_eq!(result, Ok(()));
        assert!(current_gc_epoch() > epoch_before);
        assert_eq!(done_rx.recv().unwrap(), Ok(()));
        handle.join().unwrap();
    }

    #[repr(C)]
    struct TestRootDescriptor {
        magic: u32,
        version: u16,
        kind: u16,
        size: u32,
        align: u32,
        tag_offset: u32,
        field_count: u32,
        fields_offset: u32,
        variant_count: u32,
        variants_offset: u32,
        blob_size: u32,
        reserved: [u8; 8],
    }

    #[repr(C)]
    struct TestFieldRecord {
        offset: u32,
        reserved: u32,
        nested_offset: u32,
        reserved2: u32,
    }

    #[repr(C)]
    struct CycleDescriptorBlob {
        header: TestRootDescriptor,
        field: TestFieldRecord,
        child: TestRootDescriptor,
    }

    #[repr(C)]
    struct TestObjectDescriptor {
        magic: u32,
        version: u16,
        kind: u16,
        align: u32,
        payload_align: u32,
        root_blob: usize,
        root_offset: u32,
        reserved: u32,
    }

    static POINTER_DESCRIPTOR: TestRootDescriptor = TestRootDescriptor {
        magic: ROOT_DESCRIPTOR_MAGIC,
        version: ROOT_DESCRIPTOR_VERSION,
        kind: ROOT_KIND_POINTER,
        size: 8,
        align: 8,
        tag_offset: 0,
        field_count: 0,
        fields_offset: 0,
        variant_count: 0,
        variants_offset: 0,
        blob_size: ROOT_HEADER_SIZE as u32,
        reserved: [0; 8],
    };

    #[repr(C)]
    struct JsonValueDescriptorBlob {
        header: TestRootDescriptor,
        field: TestFieldRecord,
        child: TestRootDescriptor,
    }

    static JSON_VALUE_DESCRIPTOR: JsonValueDescriptorBlob = JsonValueDescriptorBlob {
        header: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_STRUCT,
            size: 16,
            align: 8,
            tag_offset: 0,
            field_count: 1,
            fields_offset: 48,
            variant_count: 0,
            variants_offset: 0,
            blob_size: 112,
            reserved: [0; 8],
        },
        field: TestFieldRecord {
            offset: 0,
            reserved: 0,
            nested_offset: 64,
            reserved2: 0,
        },
        child: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_POINTER,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 0,
            fields_offset: 0,
            variant_count: 0,
            variants_offset: 0,
            blob_size: 112,
            reserved: [0; 8],
        },
    };

    static CYCLE_DESCRIPTOR: CycleDescriptorBlob = CycleDescriptorBlob {
        header: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_STRUCT,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 1,
            fields_offset: 48,
            variant_count: 0,
            variants_offset: 0,
            blob_size: 112,
            reserved: [0; 8],
        },
        field: TestFieldRecord {
            offset: 0,
            reserved: 0,
            nested_offset: 64,
            reserved2: 0,
        },
        child: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_POINTER,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 0,
            fields_offset: 0,
            variant_count: 0,
            variants_offset: 0,
            blob_size: 112,
            reserved: [0; 8],
        },
    };

    #[repr(C, align(8))]
    struct ContainerBlob {
        wrapper: TestRootDescriptor,
        child: TestRootDescriptor,
    }

    const INT_ARRAY_BLOB: ContainerBlob = ContainerBlob {
        wrapper: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_ARRAY,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 1,
            fields_offset: ROOT_HEADER_SIZE as u32,
            variant_count: 0,
            variants_offset: 0,
            blob_size: (ROOT_HEADER_SIZE * 2) as u32,
            reserved: [0; 8],
        },
        child: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_SCALAR,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 0,
            fields_offset: 0,
            variant_count: 0,
            variants_offset: 0,
            blob_size: (ROOT_HEADER_SIZE * 2) as u32,
            reserved: [0; 8],
        },
    };

    const BOOL_ARRAY_BLOB: ContainerBlob = ContainerBlob {
        wrapper: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_ARRAY,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 1,
            fields_offset: ROOT_HEADER_SIZE as u32,
            variant_count: 0,
            variants_offset: 0,
            blob_size: (ROOT_HEADER_SIZE * 2) as u32,
            reserved: [0; 8],
        },
        child: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_SCALAR,
            size: 1,
            align: 1,
            tag_offset: 0,
            field_count: 0,
            fields_offset: 0,
            variant_count: 0,
            variants_offset: 0,
            blob_size: (ROOT_HEADER_SIZE * 2) as u32,
            reserved: [0; 8],
        },
    };

    const STRING_ARRAY_BLOB: ContainerBlob = ContainerBlob {
        wrapper: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_ARRAY,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 1,
            fields_offset: ROOT_HEADER_SIZE as u32,
            variant_count: 0,
            variants_offset: 0,
            blob_size: (ROOT_HEADER_SIZE * 2) as u32,
            reserved: [0; 8],
        },
        child: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_POINTER,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 0,
            fields_offset: 0,
            variant_count: 0,
            variants_offset: 0,
            blob_size: (ROOT_HEADER_SIZE * 2) as u32,
            reserved: [0; 8],
        },
    };

    const INT_MAP_BLOB: ContainerBlob = ContainerBlob {
        wrapper: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_MAP,
            size: 8,
            align: 8,
            tag_offset: KEY_KIND_I64,
            field_count: 1,
            fields_offset: ROOT_HEADER_SIZE as u32,
            variant_count: 0,
            variants_offset: 0,
            blob_size: (ROOT_HEADER_SIZE * 2) as u32,
            reserved: [0; 8],
        },
        child: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_SCALAR,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 0,
            fields_offset: 0,
            variant_count: 0,
            variants_offset: 0,
            blob_size: (ROOT_HEADER_SIZE * 2) as u32,
            reserved: [0; 8],
        },
    };

    const BOOL_MAP_BLOB: ContainerBlob = ContainerBlob {
        wrapper: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_MAP,
            size: 8,
            align: 8,
            tag_offset: KEY_KIND_BOOL,
            field_count: 1,
            fields_offset: ROOT_HEADER_SIZE as u32,
            variant_count: 0,
            variants_offset: 0,
            blob_size: (ROOT_HEADER_SIZE * 2) as u32,
            reserved: [0; 8],
        },
        child: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_SCALAR,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 0,
            fields_offset: 0,
            variant_count: 0,
            variants_offset: 0,
            blob_size: (ROOT_HEADER_SIZE * 2) as u32,
            reserved: [0; 8],
        },
    };

    const STRING_MAP_BLOB: ContainerBlob = ContainerBlob {
        wrapper: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_MAP,
            size: 8,
            align: 8,
            tag_offset: KEY_KIND_STRING,
            field_count: 1,
            fields_offset: ROOT_HEADER_SIZE as u32,
            variant_count: 0,
            variants_offset: 0,
            blob_size: (ROOT_HEADER_SIZE * 2) as u32,
            reserved: [0; 8],
        },
        child: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_SCALAR,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 0,
            fields_offset: 0,
            variant_count: 0,
            variants_offset: 0,
            blob_size: (ROOT_HEADER_SIZE * 2) as u32,
            reserved: [0; 8],
        },
    };

    const STRING_STRING_MAP_BLOB: ContainerBlob = ContainerBlob {
        wrapper: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_MAP,
            size: 8,
            align: 8,
            tag_offset: KEY_KIND_STRING,
            field_count: 1,
            fields_offset: ROOT_HEADER_SIZE as u32,
            variant_count: 0,
            variants_offset: 0,
            blob_size: (ROOT_HEADER_SIZE * 2) as u32,
            reserved: [0; 8],
        },
        child: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_POINTER,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 0,
            fields_offset: 0,
            variant_count: 0,
            variants_offset: 0,
            blob_size: (ROOT_HEADER_SIZE * 2) as u32,
            reserved: [0; 8],
        },
    };

    #[test]
    fn integer_line_has_decimal_text_and_one_newline() {
        assert_eq!(format_i64_line(0), "0\n");
        assert_eq!(format_i64_line(-42), "-42\n");
        assert_eq!(format_i64_line(i64::MIN), "-9223372036854775808\n");
        assert_eq!(format_i64_line(i64::MAX), "9223372036854775807\n");
    }

    #[test]
    fn clock_helpers_are_monotonic_and_epoch_based() {
        let first = scatto_rt_time_monotonic_ms();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let second = scatto_rt_time_monotonic_ms();
        assert!(first >= 0);
        assert!(second >= first);
        assert!(scatto_rt_time_unix_ms() > 0);
    }

    #[test]
    fn secure_random_bytes_are_bounded_managed_and_fail_closed() {
        let _guard = test_lock();
        let native_before = worker::native_enter_count();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        let empty = random_result(0);
        assert_eq!(fs_result_tag(&empty), RANDOM_RESULT_OK);
        assert!(object_bytes(empty[1] as usize).is_empty());

        scatto_rt_gc_stress(1);
        let filled = random_result(32);
        scatto_rt_gc_stress(0);
        assert_eq!(fs_result_tag(&filled), RANDOM_RESULT_OK);
        assert_eq!(filled[0] >> 32, 0);
        let pointer = filled[1] as usize;
        let mut root = pointer;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        scatto_rt_gc_collect();
        let bytes = object_bytes(root);
        assert_eq!(bytes.len(), 32);
        assert!(bytes.iter().any(|byte| *byte != 0));
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();

        for length in [-1, (GC_MAX_ALLOCATION as i64) + 1] {
            let rejected = random_result(length);
            assert_eq!(fs_result_tag(&rejected), RANDOM_RESULT_ERR);
            assert_eq!(fs_result_error(&rejected), RANDOM_ERROR_LIMIT);
            assert_eq!(rejected[1] >> 32, 0);
        }

        assert_eq!(
            secure_random_bytes_with(8, |_| Err(())),
            Err(RANDOM_ERROR_UNAVAILABLE)
        );
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
        assert!(
            worker::native_enter_count() >= native_before + 2,
            "blocking random adapter did not enter native quiescence"
        );
    }

    #[test]
    fn json_parse_access_and_serialize_survive_gc_stress() {
        let _guard = test_lock();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        let source: &[u8] =
            br#"{"name":"Ada\nLovelace","count":42,"items":[true,null,2.5],"nested":{"a/b~c":"x"}}"#;
        let mut input = managed_string(source) as usize;
        let mut input_entry = RootEntry {
            address: &mut input as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut input_entry, 1) };

        scatto_rt_gc_stress(1);
        let parsed = parse_json(input as *const u8);
        scatto_rt_gc_stress(0);
        assert_eq!(
            json_result_tag(&parsed),
            1,
            "parse failed: {:?}",
            json_error_path(&parsed)
        );
        let mut value = json_value(json_result_document(&parsed), 0);
        let mut value_entry = RootEntry {
            address: &mut value as *mut [u64; 2] as usize,
            descriptor: &JSON_VALUE_DESCRIPTOR as *const JsonValueDescriptorBlob as usize,
        };
        unsafe { scatto_rt_roots_push(&mut value_entry, 1) };
        scatto_rt_gc_collect();

        let object_length = json_object_len_result(&value);
        assert_eq!(json_result_tag(&object_length), 1);
        assert_eq!(object_length[1] as i64, 4);

        let mut name = managed_string(b"name") as usize;
        let mut name_entry = RootEntry {
            address: &mut name as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut name_entry, 1) };

        let field = json_field_result(&value, name as *const u8);
        assert_eq!(json_result_tag(&field), 1);
        let field_value = json_value(json_result_document(&field), json_result_index(&field));
        let string = json_string_result(1, &field_value);
        assert_eq!(json_result_tag(&string), 1);
        assert_eq!(object_bytes(string[1] as usize), b"Ada\nLovelace");

        let serialized = json_string_result(0, &value);
        assert_eq!(json_result_tag(&serialized), 1);
        assert_eq!(object_bytes(serialized[1] as usize), source);

        let nested_name = managed_string(b"nested");
        let nested = json_field_result(&value, nested_name);
        assert_eq!(json_result_tag(&nested), 1);
        let nested_value = json_value(json_result_document(&nested), json_result_index(&nested));
        let nested_length = json_object_len_result(&nested_value);
        assert_eq!(json_result_tag(&nested_length), 1);
        assert_eq!(nested_length[1] as i64, 1);
        let escaped_key = managed_string(b"a/b~c");
        let escaped = json_field_result(&nested_value, escaped_key);
        assert_eq!(json_result_tag(&escaped), 1);
        let escaped_value = json_value(json_result_document(&escaped), json_result_index(&escaped));
        let escaped_string = json_string_result(1, &escaped_value);
        assert_eq!(object_bytes(escaped_string[1] as usize), b"x");

        let wrong_type = json_string_result(2, &field_value);
        assert_eq!(json_result_tag(&wrong_type), 0);
        assert_eq!(json_error_kind(&wrong_type), 2);
        assert_eq!(json_error_path(&wrong_type), b"/name");
        let wrong_object_type = json_object_len_result(&field_value);
        assert_eq!(json_result_tag(&wrong_object_type), 0);
        assert_eq!(json_error_kind(&wrong_object_type), 2);
        assert_eq!(json_error_path(&wrong_object_type), b"/name");

        let missing_name = managed_string(b"missing");
        let missing = json_field_result(&value, missing_name);
        assert_eq!(json_result_tag(&missing), 0);
        assert_eq!(json_error_kind(&missing), 1);
        assert_eq!(json_error_path(&missing), b"/missing");

        scatto_rt_roots_pop();
        scatto_rt_roots_pop();
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn json_parser_preserves_lexemes_and_reports_bounded_errors() {
        let _guard = test_lock();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        let source = br#"{"n":1e3,"u":"\uD83D\uDE00","neg":-0,"a/b~c":"ok"}"#;
        let input = managed_string(source);
        let parsed = parse_json(input);
        assert_eq!(json_result_tag(&parsed), 1);
        let mut value = json_value(json_result_document(&parsed), 0);
        let mut value_entry = RootEntry {
            address: &mut value as *mut [u64; 2] as usize,
            descriptor: &JSON_VALUE_DESCRIPTOR as *const JsonValueDescriptorBlob as usize,
        };
        unsafe { scatto_rt_roots_push(&mut value_entry, 1) };

        let serialized = json_string_result(0, &value);
        assert_eq!(json_result_tag(&serialized), 1);
        assert_eq!(
            object_bytes(serialized[1] as usize),
            b"{\"n\":1e3,\"u\":\"\xF0\x9F\x98\x80\",\"neg\":-0,\"a/b~c\":\"ok\"}"
        );

        let n = managed_string(b"n");
        let n_value = json_field_result(&value, n);
        let n_value = json_value(json_result_document(&n_value), json_result_index(&n_value));
        let n_int = json_string_result(2, &n_value);
        assert_eq!(json_result_tag(&n_int), 0);
        assert_eq!(json_error_kind(&n_int), 3);
        assert_eq!(json_error_path(&n_int), b"/n");

        let neg = managed_string(b"neg");
        let neg_value = json_field_result(&value, neg);
        let neg_value = json_value(
            json_result_document(&neg_value),
            json_result_index(&neg_value),
        );
        let neg_int = json_string_result(2, &neg_value);
        assert_eq!(json_result_tag(&neg_int), 1);
        assert_eq!(neg_int[1] as i64, 0);

        scatto_rt_roots_pop();
        scatto_rt_gc_collect();

        let duplicate = managed_string(br#"{"x":1,"x":2}"#);
        let duplicate = parse_json(duplicate);
        assert_eq!(json_result_tag(&duplicate), 0);
        assert_eq!(json_error_kind(&duplicate), 5);
        assert_eq!(json_error_path(&duplicate), b"/x");

        let syntax = managed_string(br#"{"a":}"#);
        let syntax = parse_json(syntax);
        assert_eq!(json_result_tag(&syntax), 0);
        assert_eq!(json_error_kind(&syntax), 0);
        assert_eq!(json_error_path(&syntax), b"/a");

        let range = managed_string(br#"{"n":9223372036854775808}"#);
        let range = parse_json(range);
        assert_eq!(json_result_tag(&range), 1);
        let mut range_value = json_value(json_result_document(&range), 0);
        let mut range_entry = RootEntry {
            address: &mut range_value as *mut [u64; 2] as usize,
            descriptor: &JSON_VALUE_DESCRIPTOR as *const JsonValueDescriptorBlob as usize,
        };
        unsafe { scatto_rt_roots_push(&mut range_entry, 1) };
        let n = managed_string(b"n");
        let n_value = json_field_result(&range_value, n);
        let n_value = json_value(json_result_document(&n_value), json_result_index(&n_value));
        let out_of_range = json_string_result(2, &n_value);
        assert_eq!(json_result_tag(&out_of_range), 0);
        assert_eq!(json_error_kind(&out_of_range), 3);
        assert_eq!(json_error_path(&out_of_range), b"/n");
        scatto_rt_roots_pop();

        let mut deep = vec![b'['; 129];
        deep.push(b'0');
        deep.extend(std::iter::repeat_n(b']', 129));
        let deep = managed_string(&deep);
        let deep = parse_json(deep);
        assert_eq!(json_result_tag(&deep), 0);
        assert_eq!(json_error_kind(&deep), 4);

        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn json_serializer_escapes_controls_and_preserves_insertion_order() {
        let _guard = test_lock();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        let source = br#"{"z":"\"\\\b\f\n\r\t\u0001","a":"first"}"#;
        let input = managed_string(source);
        let parsed = parse_json(input);
        assert_eq!(json_result_tag(&parsed), 1);
        let mut value = json_value(json_result_document(&parsed), 0);
        let mut value_entry = RootEntry {
            address: &mut value as *mut [u64; 2] as usize,
            descriptor: &JSON_VALUE_DESCRIPTOR as *const JsonValueDescriptorBlob as usize,
        };
        unsafe { scatto_rt_roots_push(&mut value_entry, 1) };
        scatto_rt_gc_stress(1);

        let serialized = json_string_result(0, &value);
        assert_eq!(json_result_tag(&serialized), 1);
        assert_eq!(object_bytes(serialized[1] as usize), source);

        scatto_rt_gc_stress(0);
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn json_error_paths_above_the_limit_return_a_bounded_limit_error() {
        let _guard = test_lock();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        let key = "k".repeat(9_000);
        let mut source = String::new();
        for _ in 0..128 {
            source.push_str("{\"");
            source.push_str(&key);
            source.push_str("\":");
        }
        source.push('}');
        let input = managed_string(source.as_bytes());
        let failure = parse_json(input);
        assert_eq!(json_result_tag(&failure), 0);
        assert_eq!(json_error_kind(&failure), 4);
        assert!(json_error_path(&failure).is_empty());

        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn environment_policy_is_exact_bounded_and_fail_closed() {
        let valid = std::collections::BTreeMap::from([
            (ENV_ACCESS_COUNT_ENV, "2"),
            ("SCATTO_ENV_ACCESS_NAME_0", "APP_MODE"),
            ("SCATTO_ENV_ACCESS_NAME_1", "MISSING_VALUE"),
        ]);
        assert_eq!(
            load_env_access_policy_from(|key| { valid.get(key).map(|value| (*value).to_owned()) }),
            Some(vec!["APP_MODE".to_owned(), "MISSING_VALUE".to_owned()])
        );

        let invalid_name = std::collections::BTreeMap::from([
            (ENV_ACCESS_COUNT_ENV, "1"),
            ("SCATTO_ENV_ACCESS_NAME_0", "app_mode"),
        ]);
        assert_eq!(
            load_env_access_policy_from(|key| {
                invalid_name.get(key).map(|value| (*value).to_owned())
            }),
            None
        );

        let duplicate = std::collections::BTreeMap::from([
            (ENV_ACCESS_COUNT_ENV, "2"),
            ("SCATTO_ENV_ACCESS_NAME_0", "APP_MODE"),
            ("SCATTO_ENV_ACCESS_NAME_1", "APP_MODE"),
        ]);
        assert_eq!(
            load_env_access_policy_from(|key| {
                duplicate.get(key).map(|value| (*value).to_owned())
            }),
            None
        );

        let oversized = std::collections::BTreeMap::from([(
            ENV_ACCESS_COUNT_ENV,
            (ENV_MAX_ACCESS_ENTRIES + 1).to_string(),
        )]);
        assert_eq!(
            load_env_access_policy_from(|key| oversized.get(key).cloned()),
            None
        );
    }

    #[test]
    fn environment_lookup_distinguishes_missing_empty_and_denied() {
        let policy = vec!["APP_MODE".to_owned(), "MISSING_VALUE".to_owned()];
        assert_eq!(
            lookup_env_value(b"APP_MODE", Some(&policy), |key| {
                (key == "SCATTO_ENV_ACCESS_VALUE_0").then(|| "production".to_owned())
            }),
            Ok(Some("production".to_owned()))
        );
        assert_eq!(
            lookup_env_value(b"APP_MODE", Some(&policy), |key| {
                (key == "SCATTO_ENV_ACCESS_VALUE_0").then(String::new)
            }),
            Ok(Some(String::new()))
        );
        assert_eq!(
            lookup_env_value(b"MISSING_VALUE", Some(&policy), |_| None),
            Ok(None)
        );
        assert_eq!(
            lookup_env_value(b"SECRET", Some(&policy), |_| {
                Some("must not be read".to_owned())
            }),
            Err(ENV_ERROR_DENIED)
        );
        assert_eq!(
            lookup_env_value(b"APP_MODE", None, |_| Some("ignored".to_owned())),
            Err(ENV_ERROR_DENIED)
        );
    }

    #[test]
    fn environment_result_layout_and_managed_string_survive_stress() {
        let _guard = test_lock();
        let mut missing = [0xff_u8; ENV_RESULT_SIZE];
        write_env_lookup_result(missing.as_mut_ptr(), Ok(None));
        assert_eq!(
            u32::from_ne_bytes(missing[ENV_RESULT_TAG_OFFSET..][..4].try_into().unwrap()),
            ENV_RESULT_OK
        );
        assert_eq!(
            u32::from_ne_bytes(missing[ENV_OPTION_TAG_OFFSET..][..4].try_into().unwrap()),
            ENV_OPTION_NONE
        );

        let mut denied = [0xff_u8; ENV_RESULT_SIZE];
        write_env_lookup_result(denied.as_mut_ptr(), Err(ENV_ERROR_DENIED));
        assert_eq!(
            u32::from_ne_bytes(denied[ENV_RESULT_TAG_OFFSET..][..4].try_into().unwrap()),
            ENV_RESULT_ERR
        );
        assert_eq!(
            u32::from_ne_bytes(denied[ENV_RESULT_PAYLOAD_OFFSET..][..4].try_into().unwrap()),
            ENV_ERROR_DENIED
        );

        scatto_rt_gc_stress(1);
        scatto_rt_gc_collect();
        let mut present = [0xff_u8; ENV_RESULT_SIZE];
        write_env_lookup_result(present.as_mut_ptr(), Ok(Some("héllo".to_owned())));
        let text = unsafe {
            ptr::read_unaligned(
                present
                    .as_ptr()
                    .add(ENV_OPTION_PAYLOAD_OFFSET)
                    .cast::<usize>(),
            )
        };
        let mut root = text;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        scatto_rt_gc_collect();
        assert_eq!(unsafe { scatto_rt_text_char_count(text as *const u8) }, 5);
        scatto_rt_roots_pop();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();
    }

    #[test]
    fn environment_args_create_persistent_managed_strings() {
        let _guard = test_lock();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();
        let descriptor = container_descriptor(OBJECT_KIND_ARRAY, &STRING_ARRAY_BLOB);
        scatto_rt_gc_stress(1);
        let array = env_args_with(
            &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
            [
                OsString::from("alpha"),
                OsString::from("héllo"),
                OsString::from(""),
            ],
        );
        let mut root = array as usize;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        scatto_rt_gc_collect();

        assert_eq!(unsafe { scatto_rt_array_len(array) }, 3);
        for (index, expected) in ["alpha", "héllo", ""].iter().enumerate() {
            let element = unsafe { scatto_rt_array_get(array, index as i64) };
            let value = unsafe { ptr::read_unaligned(element.cast::<usize>()) };
            assert_eq!(
                validate_text_object(value, OBJECT_KIND_STRING),
                expected.as_bytes()
            );
        }

        scatto_rt_roots_pop();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn checked_helpers_return_valid_values() {
        assert_eq!(scatto_rt_int_add(20, 22), 42);
        assert_eq!(scatto_rt_int_sub(20, 22), -2);
        assert_eq!(scatto_rt_int_mul(-6, 7), -42);
        assert_eq!(scatto_rt_int_div(-7, 2), -3);
        assert_eq!(scatto_rt_int_rem(-7, 2), -1);
        assert_eq!(scatto_rt_int_neg(41), -41);
        assert_eq!(scatto_rt_int_add(i64::MAX - 1, 1), i64::MAX);
        assert_eq!(scatto_rt_int_sub(i64::MIN + 1, 1), i64::MIN);
    }

    #[test]
    fn passing_test_assertions_return_normally() {
        scatto_rt_test_assert_eq_i64(42, 42);
        scatto_rt_test_assert_bool(1);
    }

    #[test]
    fn aggregate_copy_preserves_all_bytes() {
        let source = [0_u8, 1, 2, 3, 4, 5, 6, 7];
        let mut destination = [0xff_u8; 8];
        unsafe {
            scatto_rt_copy_bytes(destination.as_mut_ptr(), source.as_ptr(), source.len());
        }
        assert_eq!(destination, source);
    }

    #[test]
    fn zero_sized_text_and_bytes_need_no_source_pointer() {
        let _guard = test_lock();
        let text = unsafe { scatto_rt_string_new(ptr::null(), 0) };
        let bytes = unsafe { scatto_rt_bytes_new(ptr::null(), 0) };

        assert_eq!(unsafe { scatto_rt_string_len(text) }, 0);
        assert_eq!(unsafe { scatto_rt_text_char_count(text) }, 0);
        assert_eq!(unsafe { scatto_rt_text_equal(text, text) }, 1);
        assert!(object_bytes(bytes as usize).is_empty());
    }

    #[test]
    fn stress_mode_collects_before_each_allocation() {
        let _guard = test_lock();
        scatto_rt_gc_stress(1);
        let before = test_heap_metrics().2;
        let text = unsafe { scatto_rt_string_new(b"stress".as_ptr(), 6) };
        assert!(!text.is_null());
        assert!(test_heap_metrics().2 > before);

        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn idle_collection_reclaims_growth_and_preserves_roots() {
        let _guard = test_lock();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();
        let mut live = alloc_string("keep");
        let mut root = RootEntry {
            address: &mut live as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        // SAFETY: the initialized slot, descriptor and root entry all live
        // until the root frame is popped below.
        unsafe { scatto_rt_roots_push(&mut root, 1) };
        assert!(!collect_idle_heap());

        let discarded = alloc_text(OBJECT_KIND_BYTES, &vec![0; GC_IDLE_GROWTH_BYTES]);
        assert!(collect_idle_heap());
        assert!(!with_heap(|heap| heap.objects.contains_key(&discarded)));
        assert_eq!(validate_text_object(live, OBJECT_KIND_STRING), b"keep");
        assert_eq!(test_heap_metrics().1, GC_DEFAULT_THRESHOLD);
        assert!(!collect_idle_heap());

        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
    }

    #[test]
    fn live_set_grows_the_collection_threshold_and_reset_restores_it() {
        let _guard = test_lock();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();
        let source = vec![b'a'; 3 * 1024 * 1024];
        let text = unsafe { scatto_rt_string_new(source.as_ptr(), source.len()) };
        let mut root_value = text as usize;
        let mut entry = RootEntry {
            address: &mut root_value as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };

        scatto_rt_gc_collect();
        let live = scatto_rt_gc_live_bytes();
        let threshold = test_heap_metrics().1;
        assert!(live >= source.len() as u64);
        assert!(threshold > GC_DEFAULT_THRESHOLD);
        assert!(threshold >= (live as usize).saturating_mul(2));

        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
        assert_eq!(test_heap_metrics().1, GC_DEFAULT_THRESHOLD);
    }

    #[test]
    fn root_frame_push_and_pop_are_balanced() {
        let _guard = test_lock();
        let before = test_root_depth();
        let mut root_value = 0usize;
        let mut entry = RootEntry {
            address: &mut root_value as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };

        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        assert_eq!(test_root_depth(), before + 1);
        scatto_rt_roots_pop();
        assert_eq!(test_root_depth(), before);
    }

    #[test]
    fn object_payload_alignment_and_deallocation_follow_the_descriptor() {
        let _guard = test_lock();
        let descriptor = TestObjectDescriptor {
            magic: OBJECT_DESCRIPTOR_MAGIC,
            version: OBJECT_DESCRIPTOR_VERSION,
            kind: OBJECT_KIND_STRING,
            align: 16,
            payload_align: 16,
            root_blob: 0,
            root_offset: 0,
            reserved: 0,
        };
        scatto_rt_gc_collect();
        let payload = unsafe {
            scatto_rt_alloc(
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                8,
            )
        };

        assert_eq!(payload as usize % 16, 0);
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn checked_text_count_preserves_ascii_and_unicode_scalars() {
        let _guard = test_lock();
        let ascii = "a".repeat(256);
        let unicode = format!("{ascii}é界🦀");
        for (text, expected) in [(ascii.as_str(), 256), (unicode.as_str(), 259)] {
            let value = managed_string(text.as_bytes());
            // SAFETY: this new managed String remains live until a safepoint;
            // char_count takes a checked view before doing any work.
            assert_eq!(unsafe { scatto_rt_text_char_count(value) }, expected);
        }
    }

    #[test]
    fn checked_text_count_rejects_malformed_utf8_in_the_tail() {
        let output = run_fatal_child("tests::checked_text_count_malformed_tail_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(String::from_utf8_lossy(&output.stderr).contains("corrupted managed String"));
    }

    #[test]
    #[ignore = "spawned by the checked character count regression"]
    fn checked_text_count_malformed_tail_child() {
        let _guard = test_lock();
        let value = managed_string(&[b'a'; 257]);
        // SAFETY: the last byte belongs to the live String's allocation.
        // This deliberate corruption exercises the raw ABI's UTF-8 check.
        unsafe {
            value.cast_mut().add(size_of::<usize>() + 256).write(0x80);
            scatto_rt_text_char_count(value);
        }
    }

    #[test]
    fn regex_batch_checks_third_operand_even_without_a_match() {
        let output = run_fatal_child("tests::regex_invalid_replacement_kind_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(String::from_utf8_lossy(&output.stderr).contains("managed text kind mismatch"));
    }

    #[test]
    #[ignore = "spawned by the batched regex operand regression"]
    fn regex_invalid_replacement_kind_child() {
        let _guard = test_lock();
        let pattern = managed_string(b"a+");
        let input = managed_string(b"z");
        let replacement = managed_bytes(b"b");
        let mut output = [0u64; 2];
        // SAFETY: these are live managed allocations and the result slot is
        // writable. The deliberately mismatched operand exercises kind checks.
        unsafe {
            regex_runtime::scatto_rt_regex_replace_all(
                pattern,
                input,
                replacement,
                output.as_mut_ptr().cast(),
            );
        }
    }

    #[test]
    fn regex_utf8_checks_reject_corrupted_input_and_a_mutated_cached_pattern() {
        for child in [
            "tests::regex_invalid_haystack_child",
            "tests::regex_mutated_pattern_child",
        ] {
            let output = run_fatal_child(child);
            assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
            assert!(String::from_utf8_lossy(&output.stderr).contains("corrupted managed String"));
        }
    }

    #[test]
    #[ignore = "spawned by the regex UTF-8 regression"]
    fn regex_invalid_haystack_child() {
        let _guard = test_lock();
        let pattern = managed_string(b"absent");
        let input = managed_string("λ".repeat(256).as_bytes());
        let mut predicate = [0u32; 2];
        let mut output = [0u64; 3];
        // SAFETY: both result slots have their documented ABI sizes. The
        // operands stay live through the searches and offset 96 is readable
        // within the input. The mutation simulates invalid raw FFI data.
        unsafe {
            for _ in 0..2 {
                regex_runtime::scatto_rt_regex_is_match(
                    pattern,
                    input,
                    predicate.as_mut_ptr().cast(),
                );
                assert_eq!(predicate, [1, 0]);
            }
            input.cast_mut().add(size_of::<usize>() + 96).write(0xff);
            regex_runtime::scatto_rt_regex_find(pattern, input, output.as_mut_ptr().cast());
        }
    }

    #[test]
    #[ignore = "spawned by the regex UTF-8 regression"]
    fn regex_mutated_pattern_child() {
        let _guard = test_lock();
        let pattern = managed_string(&[b'a'; 128]);
        let mut output = [0u64; 2];
        // SAFETY: the managed String stays live through the native-only
        // compile calls and the result slot has the ABI's 16 writable bytes.
        unsafe {
            regex_runtime::scatto_rt_regex_compile(pattern, output.as_mut_ptr().cast());
            assert_eq!(output[0], 1);
            // Corrupt a UTF-8 byte in place without changing the address.
            pattern.cast_mut().add(size_of::<usize>() + 96).write(0xff);
            regex_runtime::scatto_rt_regex_compile(pattern, output.as_mut_ptr().cast());
        }
    }

    #[test]
    fn text_operations_validate_utf8_boundaries_and_ranges() {
        let _guard = test_lock();
        let source = b"h\xc3\xa9llo";
        let text = unsafe { scatto_rt_string_new(source.as_ptr(), source.len()) };
        assert!(!text.is_null());
        assert_eq!(unsafe { scatto_rt_string_len(text) }, 6);
        assert_eq!(unsafe { scatto_rt_text_char_count(text) }, 5);

        let bytes = unsafe { scatto_rt_text_to_utf8(text) };
        assert_eq!(object_bytes(bytes as usize), source);
        assert_eq!(unsafe { scatto_rt_text_equal(text, text) }, 1);

        let mut result = [0u64; 2];
        let result_ptr = result.as_mut_ptr() as *mut u8;
        unsafe { scatto_rt_text_slice(text, 0, 1, result_ptr) };
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) },
            1
        );
        let slice = unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const usize) };
        assert_eq!(object_bytes(slice), b"h");

        unsafe { scatto_rt_text_slice(text, 0, 2, result_ptr) };
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) },
            0
        );
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const u32) },
            1
        );

        unsafe { scatto_rt_text_slice(text, -1, 1, result_ptr) };
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) },
            0
        );
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const u32) },
            2
        );

        unsafe { scatto_rt_text_from_utf8(bytes, result_ptr) };
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) },
            1
        );
        let converted = unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const usize) };
        assert_eq!(object_bytes(converted), source);

        let invalid_bytes = unsafe { scatto_rt_bytes_new([0xff, 0xfe].as_ptr(), 2) };
        unsafe { scatto_rt_text_from_utf8(invalid_bytes, result_ptr) };
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) },
            0
        );
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const u32) },
            0
        );
    }

    struct TempFile(PathBuf);

    impl TempFile {
        fn new(label: &str, contents: &[u8]) -> Self {
            Self::new_in(&std::env::temp_dir(), label, contents)
        }

        fn new_in(directory: &Path, label: &str, contents: &[u8]) -> Self {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock after the Unix epoch")
                .as_nanos();
            let path = directory.join(format!(
                "scatto-runtime-{label}-{}-{unique}",
                std::process::id()
            ));
            std::fs::write(&path, contents).expect("temporary fixture");
            Self(path)
        }
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock after the Unix epoch")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "scatto-runtime-{label}-dir-{}-{unique}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).expect("temporary directory");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct ReadRootEnv {
        count: usize,
    }

    impl ReadRootEnv {
        fn new(roots: &[&Path]) -> Self {
            for index in 0..FS_MAX_READ_ROOTS {
                unsafe {
                    std::env::remove_var(format!("{FS_READ_ROOT_ENV_PREFIX}{index}"));
                }
            }
            for (index, root) in roots.iter().enumerate() {
                unsafe {
                    std::env::set_var(format!("{FS_READ_ROOT_ENV_PREFIX}{index}"), root);
                }
            }
            unsafe {
                std::env::set_var(FS_READ_ROOT_COUNT_ENV, roots.len().to_string());
            }
            Self { count: roots.len() }
        }
    }

    impl Drop for ReadRootEnv {
        fn drop(&mut self) {
            for index in 0..self.count {
                unsafe {
                    std::env::remove_var(format!("{FS_READ_ROOT_ENV_PREFIX}{index}"));
                }
            }
            unsafe {
                std::env::remove_var(FS_READ_ROOT_COUNT_ENV);
            }
        }
    }

    struct WriteRootEnv {
        count: usize,
    }

    impl WriteRootEnv {
        fn new(roots: &[&Path]) -> Self {
            for index in 0..FS_MAX_WRITE_ROOTS {
                unsafe {
                    std::env::remove_var(format!("{FS_WRITE_ROOT_ENV_PREFIX}{index}"));
                }
            }
            for (index, root) in roots.iter().enumerate() {
                unsafe {
                    std::env::set_var(format!("{FS_WRITE_ROOT_ENV_PREFIX}{index}"), root);
                }
            }
            unsafe {
                std::env::set_var(FS_WRITE_ROOT_COUNT_ENV, roots.len().to_string());
            }
            Self { count: roots.len() }
        }
    }

    impl Drop for WriteRootEnv {
        fn drop(&mut self) {
            for index in 0..self.count {
                unsafe {
                    std::env::remove_var(format!("{FS_WRITE_ROOT_ENV_PREFIX}{index}"));
                }
            }
            unsafe {
                std::env::remove_var(FS_WRITE_ROOT_COUNT_ENV);
            }
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn managed_string(bytes: &[u8]) -> *const u8 {
        unsafe { scatto_rt_string_new(bytes.as_ptr(), bytes.len()) }
    }

    fn managed_bytes(bytes: &[u8]) -> *const u8 {
        unsafe { scatto_rt_bytes_new(bytes.as_ptr(), bytes.len()) }
    }

    fn json_result_tag(result: &[u64; 3]) -> u32 {
        unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) }
    }

    fn json_result_document(result: &[u64; 3]) -> usize {
        result[1] as usize
    }

    fn json_result_index(result: &[u64; 3]) -> u32 {
        unsafe { ptr::read_unaligned((result.as_ptr() as *const u8).add(16) as *const u32) }
    }

    fn json_error_kind(result: &[u64; 3]) -> u32 {
        unsafe { ptr::read_unaligned((result.as_ptr() as *const u8).add(8) as *const u32) }
    }

    fn json_error_path(result: &[u64; 3]) -> &'static [u8] {
        let path =
            unsafe { ptr::read_unaligned((result.as_ptr() as *const u8).add(16) as *const usize) };
        object_bytes(path)
    }

    fn parse_json(input: *const u8) -> [u64; 3] {
        let mut result = [u64::MAX; 3];
        unsafe { scatto_rt_json_parse(input, result.as_mut_ptr() as *mut u8) };
        result
    }

    fn json_value(document: usize, index: u32) -> [u64; 2] {
        [document as u64, u64::from(index)]
    }

    fn json_field_result(value: &[u64; 2], name: *const u8) -> [u64; 3] {
        let mut result = [u64::MAX; 3];
        unsafe {
            scatto_rt_json_field(
                value.as_ptr() as *const u8,
                name,
                result.as_mut_ptr() as *mut u8,
            );
        }
        result
    }

    fn json_object_len_result(value: &[u64; 2]) -> [u64; 3] {
        let mut result = [u64::MAX; 3];
        unsafe {
            scatto_rt_json_object_len(value.as_ptr() as *const u8, result.as_mut_ptr() as *mut u8);
        }
        result
    }

    fn json_string_result(kind: u8, value: &[u64; 2]) -> [u64; 3] {
        let mut result = [u64::MAX; 3];
        unsafe {
            match kind {
                0 => scatto_rt_json_stringify(
                    value.as_ptr() as *const u8,
                    result.as_mut_ptr() as *mut u8,
                ),
                1 => scatto_rt_json_as_string(
                    value.as_ptr() as *const u8,
                    result.as_mut_ptr() as *mut u8,
                ),
                2 => scatto_rt_json_as_int(
                    value.as_ptr() as *const u8,
                    result.as_mut_ptr() as *mut u8,
                ),
                _ => unreachable!("invalid JSON test operation"),
            }
        }
        result
    }

    fn fs_result_tag(result: &[u64; 2]) -> u32 {
        unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) }
    }

    fn fs_result_error(result: &[u64; 2]) -> u32 {
        unsafe {
            ptr::read_unaligned(
                (result.as_ptr() as *const u8).add(FS_RESULT_ERROR_TAG_OFFSET) as *const u32,
            )
        }
    }

    fn fs_result_payload(result: &[u64; 2]) -> u64 {
        result[1]
    }

    fn fs_unit_result_error(result: &[u64; 2]) -> u32 {
        unsafe {
            ptr::read_unaligned(
                (result.as_ptr() as *const u8).add(FS_UNIT_RESULT_ERROR_OFFSET) as *const u32,
            )
        }
    }

    fn open_result(path: *const u8) -> [u64; 2] {
        let mut result = [0_u64; 2];
        unsafe { scatto_rt_fs_open(path, result.as_mut_ptr() as *mut u8) };
        result
    }

    fn read_result(path: *const u8, max_bytes: i64) -> [u64; 2] {
        let mut result = [0_u64; 2];
        unsafe {
            scatto_rt_fs_read(path, max_bytes, result.as_mut_ptr() as *mut u8);
        }
        result
    }

    fn read_chunk_result(file: i64, max_bytes: i64) -> [u64; 2] {
        let mut result = [0_u64; 2];
        unsafe {
            scatto_rt_fs_read_chunk(file, max_bytes, result.as_mut_ptr() as *mut u8);
        }
        result
    }

    fn random_result(length: i64) -> [u64; 2] {
        let mut result = [u64::MAX; 2];
        unsafe {
            scatto_rt_random_secure_bytes(length, result.as_mut_ptr() as *mut u8);
        }
        result
    }

    fn write_atomic_result(path: *const u8, data: *const u8) -> [u64; 2] {
        let mut result = [0_u64; 2];
        unsafe {
            scatto_rt_fs_write_atomic(path, data, result.as_mut_ptr() as *mut u8);
        }
        result
    }

    #[test]
    fn filesystem_adapter_reads_to_eof_and_rejects_stale_handles() {
        let _guard = test_lock();
        let native_before = worker::native_enter_count();
        test_reset_read_files();
        let file = TempFile::new("read", b"abcdef");
        let _roots = ReadRootEnv::new(&[&file.0]);
        let path = file.0.to_string_lossy().into_owned();
        let path = managed_string(path.as_bytes());

        let opened = open_result(path);
        assert_eq!(fs_result_tag(&opened), FS_RESULT_OK);
        let handle = fs_result_payload(&opened) as i64;
        assert_ne!(handle, 0);
        assert_eq!(test_live_read_files(), 1);

        let first = read_chunk_result(handle, 4);
        assert_eq!(fs_result_tag(&first), FS_RESULT_OK);
        assert_eq!(object_bytes(fs_result_payload(&first) as usize), b"abcd");
        let second = read_chunk_result(handle, 4);
        assert_eq!(fs_result_tag(&second), FS_RESULT_OK);
        assert_eq!(object_bytes(fs_result_payload(&second) as usize), b"ef");
        let eof = read_chunk_result(handle, 4);
        assert_eq!(fs_result_tag(&eof), FS_RESULT_OK);
        assert!(object_bytes(fs_result_payload(&eof) as usize).is_empty());

        scatto_rt_fs_close_read(handle);
        assert_eq!(test_live_read_files(), 0);
        scatto_rt_fs_close_read(handle);

        let reopened = open_result(path);
        assert_eq!(fs_result_tag(&reopened), FS_RESULT_OK);
        let replacement = fs_result_payload(&reopened) as i64;
        assert_ne!(replacement, handle);
        let stale = read_chunk_result(handle, 1);
        assert_eq!(fs_result_tag(&stale), FS_RESULT_ERR);
        assert_eq!(fs_result_error(&stale), FS_ERROR_IO);
        assert_eq!(
            object_bytes(fs_result_payload(&read_chunk_result(replacement, 1)) as usize),
            b"a"
        );

        scatto_rt_fs_close_read(replacement);
        test_reset_read_files();
        assert!(
            worker::native_enter_count() >= native_before + 4,
            "blocking read adapters did not enter native quiescence"
        );
    }

    #[test]
    fn filesystem_adapter_maps_path_and_limit_errors() {
        let _guard = test_lock();
        test_reset_read_files();
        let directory = TempDir::new("limit");
        let _roots = ReadRootEnv::new(&[&directory.0]);

        let missing = directory.0.join(format!(
            "scatto-runtime-missing-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let missing = missing.to_string_lossy().into_owned();
        let missing = managed_string(missing.as_bytes());
        let not_found = open_result(missing);
        assert_eq!(fs_result_tag(&not_found), FS_RESULT_ERR);
        assert_eq!(fs_result_error(&not_found), FS_ERROR_NOT_FOUND);

        let invalid = managed_string(b"invalid\0path");
        let invalid = open_result(invalid);
        assert_eq!(fs_result_tag(&invalid), FS_RESULT_ERR);
        assert_eq!(fs_result_error(&invalid), FS_ERROR_INVALID_PATH);

        let file = TempFile::new_in(&directory.0, "limit", b"x");
        let path = file.0.to_string_lossy().into_owned();
        let opened = open_result(managed_string(path.as_bytes()));
        assert_eq!(fs_result_tag(&opened), FS_RESULT_OK);
        let handle = fs_result_payload(&opened) as i64;

        let negative = read_chunk_result(handle, -1);
        assert_eq!(fs_result_tag(&negative), FS_RESULT_ERR);
        assert_eq!(fs_result_error(&negative), FS_ERROR_LIMIT);
        let oversized = read_chunk_result(handle, GC_MAX_ALLOCATION as i64 + 1);
        assert_eq!(fs_result_tag(&oversized), FS_RESULT_ERR);
        assert_eq!(fs_result_error(&oversized), FS_ERROR_LIMIT);

        scatto_rt_fs_close_read(handle);
        assert_eq!(test_live_read_files(), 0);
        test_reset_read_files();
    }

    #[test]
    fn filesystem_path_policy_rejects_outside_and_symlink_escape() {
        let _guard = test_lock();
        test_reset_read_files();
        let allowed = TempDir::new("allowed");
        let outside = TempDir::new("outside");
        let inside = TempFile::new_in(&allowed.0, "inside", b"ok");
        let outside_file = TempFile::new_in(&outside.0, "outside", b"no");
        let roots = ReadRootEnv::new(&[&allowed.0]);

        let inside_path = inside.0.to_string_lossy().into_owned();
        let opened = open_result(managed_string(inside_path.as_bytes()));
        assert_eq!(fs_result_tag(&opened), FS_RESULT_OK);
        scatto_rt_fs_close_read(fs_result_payload(&opened) as i64);

        let outside_path = outside_file.0.to_string_lossy().into_owned();
        let denied = open_result(managed_string(outside_path.as_bytes()));
        assert_eq!(fs_result_tag(&denied), FS_RESULT_ERR);
        assert_eq!(fs_result_error(&denied), FS_ERROR_DENIED);

        let relative_escape = format!(
            "{}/../{}/{}",
            allowed.0.display(),
            outside
                .0
                .file_name()
                .expect("temporary directory name")
                .to_string_lossy(),
            outside_file
                .0
                .file_name()
                .expect("temporary file name")
                .to_string_lossy()
        );
        let escaped = open_result(managed_string(relative_escape.as_bytes()));
        assert_eq!(fs_result_tag(&escaped), FS_RESULT_ERR);
        assert_eq!(fs_result_error(&escaped), FS_ERROR_DENIED);

        let link = allowed.0.join("outside-link");
        std::os::unix::fs::symlink(&outside_file.0, &link).expect("symlink fixture");
        let linked = open_result(managed_string(link.to_string_lossy().as_bytes()));
        assert_eq!(fs_result_tag(&linked), FS_RESULT_ERR);
        assert_eq!(fs_result_error(&linked), FS_ERROR_DENIED);

        let missing = allowed.0.join("missing-file");
        let missing = open_result(managed_string(missing.to_string_lossy().as_bytes()));
        assert_eq!(fs_result_tag(&missing), FS_RESULT_ERR);
        assert_eq!(fs_result_error(&missing), FS_ERROR_NOT_FOUND);

        drop(roots);
        let _empty = ReadRootEnv::new(&[]);
        let no_policy = open_result(managed_string(inside.0.to_string_lossy().as_bytes()));
        assert_eq!(fs_result_tag(&no_policy), FS_RESULT_ERR);
        assert_eq!(fs_result_error(&no_policy), FS_ERROR_DENIED);

        assert_eq!(test_live_read_files(), 0);
        test_reset_read_files();
    }

    #[test]
    fn filesystem_read_returns_bounded_managed_bytes_under_path_policy() {
        let _guard = test_lock();
        let native_before = worker::native_enter_count();
        test_reset_read_files();
        let allowed = TempDir::new("whole-read");
        let outside = TempDir::new("whole-read-outside");
        let file = TempFile::new_in(&allowed.0, "input", b"abcdef");
        let outside_file = TempFile::new_in(&outside.0, "outside", b"no");
        let roots = ReadRootEnv::new(&[&allowed.0]);
        let path = managed_string(file.0.to_string_lossy().as_bytes());

        let limited = read_result(path, 4);
        assert_eq!(fs_result_tag(&limited), FS_RESULT_OK);
        assert_eq!(object_bytes(fs_result_payload(&limited) as usize), b"abcd");

        let empty = read_result(path, 0);
        assert_eq!(fs_result_tag(&empty), FS_RESULT_OK);
        assert!(object_bytes(fs_result_payload(&empty) as usize).is_empty());

        let negative = read_result(path, -1);
        assert_eq!(fs_result_tag(&negative), FS_RESULT_ERR);
        assert_eq!(fs_result_error(&negative), FS_ERROR_LIMIT);

        let oversized = read_result(path, GC_MAX_ALLOCATION as i64 + 1);
        assert_eq!(fs_result_tag(&oversized), FS_RESULT_ERR);
        assert_eq!(fs_result_error(&oversized), FS_ERROR_LIMIT);

        let denied = read_result(
            managed_string(outside_file.0.to_string_lossy().as_bytes()),
            4,
        );
        assert_eq!(fs_result_tag(&denied), FS_RESULT_ERR);
        assert_eq!(fs_result_error(&denied), FS_ERROR_DENIED);

        let missing = allowed.0.join("missing");
        let missing = read_result(managed_string(missing.to_string_lossy().as_bytes()), 4);
        assert_eq!(fs_result_tag(&missing), FS_RESULT_ERR);
        assert_eq!(fs_result_error(&missing), FS_ERROR_NOT_FOUND);

        drop(roots);
        let _empty = ReadRootEnv::new(&[]);
        let no_policy = read_result(path, 4);
        assert_eq!(fs_result_tag(&no_policy), FS_RESULT_ERR);
        assert_eq!(fs_result_error(&no_policy), FS_ERROR_DENIED);

        assert_eq!(test_live_read_files(), 0);
        test_reset_read_files();
        assert!(
            worker::native_enter_count() >= native_before + 4,
            "whole-file reads did not enter native quiescence"
        );
    }

    #[test]
    fn filesystem_atomic_write_replaces_files_and_enforces_write_roots() {
        let _guard = test_lock();
        let native_before = worker::native_enter_count();
        test_reset_read_files();
        scatto_rt_gc_stress(0);
        let allowed = TempDir::new("atomic-write");
        let outside = TempDir::new("atomic-write-outside");
        let roots = WriteRootEnv::new(&[&allowed.0]);
        let path = allowed.0.join("output.txt");

        let written = write_atomic_result(
            managed_string(path.to_string_lossy().as_bytes()),
            managed_bytes(b"first"),
        );
        assert_eq!(fs_result_tag(&written), FS_RESULT_OK);
        assert_eq!(std::fs::read(&path).unwrap(), b"first");

        let replaced = write_atomic_result(
            managed_string(path.to_string_lossy().as_bytes()),
            managed_bytes(b"replacement"),
        );
        assert_eq!(fs_result_tag(&replaced), FS_RESULT_OK);
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");

        let empty = write_atomic_result(
            managed_string(path.to_string_lossy().as_bytes()),
            managed_bytes(b""),
        );
        assert_eq!(fs_result_tag(&empty), FS_RESULT_OK);
        assert!(std::fs::read(&path).unwrap().is_empty());
        assert_eq!(std::fs::read_dir(&allowed.0).unwrap().count(), 1);

        let denied = write_atomic_result(
            managed_string(outside.0.join("output.txt").to_string_lossy().as_bytes()),
            managed_bytes(b"outside"),
        );
        assert_eq!(fs_result_tag(&denied), FS_RESULT_ERR);
        assert_eq!(fs_unit_result_error(&denied), FS_ERROR_DENIED);

        let outside_file = outside.0.join("target.txt");
        std::fs::write(&outside_file, b"unchanged").unwrap();
        let link = allowed.0.join("link.txt");
        std::os::unix::fs::symlink(&outside_file, &link).unwrap();
        let linked = write_atomic_result(
            managed_string(link.to_string_lossy().as_bytes()),
            managed_bytes(b"changed"),
        );
        assert_eq!(fs_result_tag(&linked), FS_RESULT_ERR);
        assert_eq!(fs_unit_result_error(&linked), FS_ERROR_DENIED);
        assert_eq!(std::fs::read(&outside_file).unwrap(), b"unchanged");

        let missing = write_atomic_result(
            managed_string(
                allowed
                    .0
                    .join("missing/output.txt")
                    .to_string_lossy()
                    .as_bytes(),
            ),
            managed_bytes(b"missing"),
        );
        assert_eq!(fs_result_tag(&missing), FS_RESULT_ERR);
        assert_eq!(fs_unit_result_error(&missing), FS_ERROR_NOT_FOUND);

        let directory = allowed.0.join("directory");
        std::fs::create_dir(&directory).unwrap();
        let invalid = write_atomic_result(
            managed_string(directory.to_string_lossy().as_bytes()),
            managed_bytes(b"directory"),
        );
        assert_eq!(fs_result_tag(&invalid), FS_RESULT_ERR);
        assert_eq!(fs_unit_result_error(&invalid), FS_ERROR_INVALID_PATH);

        let empty_path = write_atomic_result(managed_string(b""), managed_bytes(b"empty"));
        assert_eq!(fs_result_tag(&empty_path), FS_RESULT_ERR);
        assert_eq!(fs_unit_result_error(&empty_path), FS_ERROR_INVALID_PATH);

        drop(roots);
        let _empty_policy = WriteRootEnv::new(&[]);
        let no_policy = write_atomic_result(
            managed_string(path.to_string_lossy().as_bytes()),
            managed_bytes(b"denied"),
        );
        assert_eq!(fs_result_tag(&no_policy), FS_RESULT_ERR);
        assert_eq!(fs_unit_result_error(&no_policy), FS_ERROR_DENIED);

        assert_eq!(std::fs::read(&path).unwrap(), b"");
        assert_eq!(test_live_read_files(), 0);
        test_reset_read_files();
        assert!(
            worker::native_enter_count() >= native_before + 6,
            "atomic writes did not enter native quiescence"
        );
    }

    #[test]
    fn precise_roots_keep_text_alive_during_stress_collection() {
        let _guard = test_lock();
        let source = b"rooted";
        let text = unsafe { scatto_rt_string_new(source.as_ptr(), source.len()) };
        let mut root_value = text as usize;
        let mut entry = RootEntry {
            address: &mut root_value as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        scatto_rt_gc_stress(1);
        let other = unsafe { scatto_rt_string_new(b"other".as_ptr(), 5) };
        assert_eq!(object_bytes(text as usize), source);
        assert_eq!(object_bytes(other as usize), b"other");
        scatto_rt_gc_stress(0);
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn heap_cycles_are_marked_through_descriptors_and_reclaimed() {
        let _guard = test_lock();
        let descriptor = TestObjectDescriptor {
            magic: OBJECT_DESCRIPTOR_MAGIC,
            version: OBJECT_DESCRIPTOR_VERSION,
            kind: OBJECT_KIND_STRING,
            align: 8,
            payload_align: 8,
            root_blob: &CYCLE_DESCRIPTOR.header as *const TestRootDescriptor as usize,
            root_offset: 0,
            reserved: 0,
        };
        scatto_rt_gc_stress(1);
        let first = unsafe {
            scatto_rt_alloc(
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                8,
            )
        };
        unsafe { ptr::write_bytes(first, 0, 8) };
        let mut root = first as usize;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        let second = unsafe {
            scatto_rt_alloc(
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                8,
            )
        };
        unsafe {
            ptr::write_unaligned(first as *mut usize, second as usize);
            ptr::write_unaligned(second as *mut usize, first as usize);
        }
        scatto_rt_gc_collect();
        assert!(scatto_rt_gc_live_bytes() >= 2 * std::mem::size_of::<ObjectHeader>() as u64);
        scatto_rt_gc_stress(0);
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    fn run_fatal_child(test: &str) -> std::process::Output {
        let executable = std::env::current_exe().expect("test executable path");
        std::process::Command::new(executable)
            .args(["--exact", test, "--ignored", "--nocapture"])
            .output()
            .expect("fatal child process")
    }

    fn run_fatal_child_without_env(test: &str) -> std::process::Output {
        let executable = std::env::current_exe().expect("test executable path");
        std::process::Command::new(executable)
            .args(["--exact", test, "--ignored", "--nocapture"])
            .env_remove(ENV_ARGS_ALLOWED_ENV)
            .output()
            .expect("fatal child process")
    }

    #[test]
    fn malformed_root_descriptor_fails_with_exit_70() {
        let output = run_fatal_child("tests::malformed_root_descriptor_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: invalid root descriptor")
        );
    }

    #[test]
    fn malformed_object_descriptor_fails_with_exit_70() {
        let output = run_fatal_child("tests::malformed_object_descriptor_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: invalid object descriptor")
        );
    }

    #[test]
    fn map_len_rejects_a_logical_length_past_entry_capacity() {
        let output = run_fatal_child("tests::map_len_malformed_length_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: invalid map geometry")
        );
    }

    #[test]
    fn map_keys_rejects_a_logical_length_past_entry_capacity() {
        let output = run_fatal_child("tests::map_keys_malformed_length_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: invalid map geometry")
        );
    }

    #[test]
    fn map_keys_rejects_a_non_array_output_descriptor() {
        let output = run_fatal_child("tests::map_keys_wrong_output_descriptor_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: array descriptor kind mismatch")
        );
    }

    #[test]
    fn malformed_utf8_fails_with_exit_70() {
        let output = run_fatal_child("tests::malformed_utf8_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: String source is not valid UTF-8")
        );
    }

    #[test]
    fn allocation_limit_fails_with_exit_70() {
        let output = run_fatal_child("tests::allocation_limit_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: allocation exceeds the limit")
        );
    }

    #[test]
    fn root_frame_underflow_fails_with_exit_70() {
        let output = run_fatal_child("tests::root_pop_underflow_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: root frame underflow")
        );
    }

    #[test]
    fn non_object_text_pointer_fails_with_exit_70() {
        let output = run_fatal_child("tests::non_object_text_pointer_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: managed pointer is not a live object")
        );
    }

    #[test]
    fn trusted_descriptor_mismatch_fails_closed() {
        let output = run_fatal_child("tests::trusted_descriptor_mismatch_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(String::from_utf8_lossy(&output.stderr).contains("managed descriptor mismatch"));
    }

    #[test]
    fn trusted_malformed_header_fails_closed() {
        let output = run_fatal_child("tests::trusted_malformed_header_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(String::from_utf8_lossy(&output.stderr).contains("invalid managed object"));
    }

    #[test]
    fn trusted_payload_over_limit_fails_closed() {
        let output = run_fatal_child("tests::trusted_payload_over_limit_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(String::from_utf8_lossy(&output.stderr).contains("exceeds allocation limit"));
    }

    #[test]
    #[ignore = "spawned by the allocation-limit regression test"]
    fn allocation_limit_child() {
        let _guard = test_lock();
        unsafe {
            scatto_rt_alloc(
                &STRING_DESCRIPTOR as *const ObjectDescriptor,
                GC_MAX_ALLOCATION + 1,
            );
        }
    }

    #[test]
    #[ignore = "spawned by the root-underflow regression test"]
    fn root_pop_underflow_child() {
        let _guard = test_lock();
        scatto_rt_roots_pop();
    }

    #[test]
    #[ignore = "spawned by the non-object-pointer regression test"]
    fn non_object_text_pointer_child() {
        let _guard = test_lock();
        let not_an_object = [0_u8; 8];
        unsafe {
            scatto_rt_string_len(not_an_object.as_ptr());
        }
    }

    #[test]
    #[ignore = "spawned by the trusted descriptor mismatch regression test"]
    fn trusted_descriptor_mismatch_child() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_ARRAY, &INT_ARRAY_BLOB);
        let different_descriptor = container_descriptor(OBJECT_KIND_ARRAY, &STRING_ARRAY_BLOB);
        let descriptor_ptr = &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let different_ptr =
            &different_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut root = 0usize;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        // SAFETY: the root entry points to writable stack storage and a static
        // pointer-root descriptor valid for the duration of this child test.
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        // SAFETY: `descriptor_ptr` references a valid local Array descriptor.
        root = unsafe { scatto_rt_array_empty(descriptor_ptr) } as usize;
        // SAFETY: the object remains live in `root`; `different_ptr` is a valid
        // descriptor but intentionally does not match the object's descriptor.
        unsafe { scatto_rt_array_len_trusted(root as *const u8, different_ptr) };
    }

    #[test]
    #[ignore = "spawned by the trusted malformed header regression test"]
    fn trusted_malformed_header_child() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_ARRAY, &INT_ARRAY_BLOB);
        let descriptor_ptr = &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut root = 0usize;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        // SAFETY: the root entry points to writable stack storage and a static
        // pointer-root descriptor valid for the duration of this child test.
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        // SAFETY: `descriptor_ptr` references a valid local Array descriptor.
        root = unsafe { scatto_rt_array_empty(descriptor_ptr) } as usize;
        let payload_offset = std::mem::size_of::<ObjectHeader>();
        let header_address = root
            .checked_sub(payload_offset)
            .expect("array payload follows its header");
        // SAFETY: this test deliberately corrupts the initialized header of its
        // rooted live object to verify fail-closed validation.
        unsafe { ptr::write_unaligned(header_address as *mut u64, 0) };
        // SAFETY: the pointer and descriptor are valid; the header is
        // intentionally malformed by the write above.
        unsafe { scatto_rt_array_len_trusted(root as *const u8, descriptor_ptr) };
    }

    #[test]
    #[ignore = "spawned by the trusted allocation-cap regression test"]
    fn trusted_payload_over_limit_child() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_ARRAY, &INT_ARRAY_BLOB);
        let descriptor_ptr = &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut root = 0usize;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        // SAFETY: the root entry points to writable stack storage and a static
        // pointer-root descriptor valid for the duration of this child test.
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        // SAFETY: `descriptor_ptr` references a valid local Array descriptor.
        root = unsafe { scatto_rt_array_empty(descriptor_ptr) } as usize;
        let payload_offset = std::mem::size_of::<ObjectHeader>();
        let header_address = root
            .checked_sub(payload_offset)
            .expect("array payload follows its header");
        // SAFETY: the object header is initialized and rooted; changing its size
        // field to exceed the cap exercises the trusted path's bound check.
        unsafe {
            ptr::write_unaligned(
                (header_address + std::mem::offset_of!(ObjectHeader, total_size)) as *mut usize,
                payload_offset + GC_MAX_ALLOCATION + 1,
            );
        }
        // SAFETY: the pointer and descriptor are valid; only total_size was
        // intentionally corrupted above.
        unsafe { scatto_rt_array_len_trusted(root as *const u8, descriptor_ptr) };
    }

    #[test]
    #[ignore = "spawned by the malformed-root regression test"]
    fn malformed_root_descriptor_child() {
        let _guard = test_lock();
        let mut bad = TestRootDescriptor {
            magic: 0,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_POINTER,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 0,
            fields_offset: 0,
            variant_count: 0,
            variants_offset: 0,
            blob_size: ROOT_HEADER_SIZE as u32,
            reserved: [0; 8],
        };
        let mut root = 0usize;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &mut bad as *mut TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        scatto_rt_gc_collect();
    }

    #[test]
    #[ignore = "spawned by the malformed-object regression test"]
    fn malformed_object_descriptor_child() {
        let _guard = test_lock();
        let bad = TestObjectDescriptor {
            magic: 0,
            version: OBJECT_DESCRIPTOR_VERSION,
            kind: 99,
            align: 8,
            payload_align: 8,
            root_blob: 0,
            root_offset: 0,
            reserved: 0,
        };
        unsafe {
            scatto_rt_alloc(
                &bad as *const TestObjectDescriptor as *const ObjectDescriptor,
                8,
            );
        }
    }

    #[test]
    #[ignore = "spawned by the malformed Map length regression test"]
    fn map_len_malformed_length_child() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_MAP, &INT_MAP_BLOB);
        // SAFETY: the local descriptor and static root blob stay live through
        // allocation; no further allocation occurs before this child exits.
        let map = unsafe {
            scatto_rt_map_empty(
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
            )
        };
        // SAFETY: the runtime returned a live object with a complete MapHeader;
        // the child test deliberately alters only the header's logical length.
        let mut header = unsafe { ptr::read_unaligned(map as *const MapHeader) };
        header.length = 1;
        // SAFETY: `map` is a writable live runtime allocation; the write is
        // confined to its initialized header in this single-threaded child.
        unsafe { ptr::write_unaligned(map as *mut MapHeader, header) };
        // SAFETY: the pointer remains a live Map allocation; its malformed
        // length is the input under test and must fail closed.
        unsafe { scatto_rt_map_len(map) };
    }

    #[test]
    #[ignore = "spawned by the malformed Map keys regression test"]
    fn map_keys_malformed_length_child() {
        let _guard = test_lock();
        let map_descriptor = container_descriptor(OBJECT_KIND_MAP, &INT_MAP_BLOB);
        let array_descriptor = container_descriptor(OBJECT_KIND_ARRAY, &INT_ARRAY_BLOB);
        let map_descriptor_ptr =
            &map_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let array_descriptor_ptr =
            &array_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut map_root = 0usize;
        let mut root = RootEntry {
            address: &mut map_root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        // SAFETY: the root entry points to writable stack storage and a stable
        // pointer-root descriptor for this child process.
        unsafe { scatto_rt_roots_push(&mut root, 1) };
        // SAFETY: the descriptor stays live and the returned Map is immediately
        // published to its active root slot.
        map_root = unsafe { scatto_rt_map_empty(map_descriptor_ptr) } as usize;
        let map = map_root as *mut u8;
        // SAFETY: `map` is a live allocation and this child intentionally
        // changes its initialized header before invoking the validator.
        let mut header = unsafe { ptr::read_unaligned(map as *const MapHeader) };
        header.length = 1;
        // SAFETY: write stays within the live Map's initialized header.
        unsafe { ptr::write_unaligned(map as *mut MapHeader, header) };
        // SAFETY: input and static test descriptors are valid; the Map length
        // is the intentionally malformed property under test.
        // SAFETY: source Map is rooted, descriptors are valid, and malformed
        // length is intentionally passed to the fail-closed validator.
        unsafe {
            scatto_rt_map_keys(map, map_descriptor_ptr, array_descriptor_ptr);
        }
    }

    #[test]
    #[ignore = "spawned by the map.keys output-descriptor regression test"]
    fn map_keys_wrong_output_descriptor_child() {
        let _guard = test_lock();
        let map_descriptor = container_descriptor(OBJECT_KIND_MAP, &INT_MAP_BLOB);
        let map_descriptor_ptr =
            &map_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut map_root = 0usize;
        let mut root = RootEntry {
            address: &mut map_root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        // SAFETY: the root entry points to writable stack storage and a stable
        // pointer-root descriptor for this child process.
        unsafe { scatto_rt_roots_push(&mut root, 1) };
        // SAFETY: the matching Map descriptor is valid and the returned Map is
        // immediately published into its active root slot.
        map_root = unsafe { scatto_rt_map_empty(map_descriptor_ptr) } as usize;
        let map = map_root as *const u8;
        // SAFETY: the live Map and both descriptors remain valid; deliberately
        // pass a Map descriptor where map.keys requires an Array descriptor.
        unsafe { scatto_rt_map_keys(map, map_descriptor_ptr, map_descriptor_ptr) };
    }

    #[test]
    #[ignore = "spawned by the malformed-UTF-8 regression test"]
    fn malformed_utf8_child() {
        let _guard = test_lock();
        unsafe { scatto_rt_string_new([0xff].as_ptr(), 1) };
    }

    #[test]
    fn environment_args_without_runner_permission_fail_with_exit_70() {
        let output = run_fatal_child_without_env("tests::environment_args_denied_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: environment arguments access denied")
        );
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_arguments_fail_with_exit_70() {
        let output = run_fatal_child("tests::environment_args_non_utf8_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: process argument is not UTF-8")
        );
    }

    #[test]
    fn excessive_argument_count_fails_with_exit_70() {
        let output = run_fatal_child("tests::environment_args_count_limit_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: too many process arguments")
        );
    }

    #[test]
    #[ignore = "spawned by the denied arguments regression test"]
    fn environment_args_denied_child() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_ARRAY, &STRING_ARRAY_BLOB);
        unsafe {
            scatto_rt_env_args(
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
            );
        }
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "spawned by the non-UTF-8 arguments regression test"]
    fn environment_args_non_utf8_child() {
        let _guard = test_lock();
        use std::os::unix::ffi::OsStringExt;

        let descriptor = container_descriptor(OBJECT_KIND_ARRAY, &STRING_ARRAY_BLOB);
        env_args_with(
            &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
            [OsString::from_vec(vec![b'x', 0xff])],
        );
    }

    #[test]
    #[ignore = "spawned by the argument-count regression test"]
    fn environment_args_count_limit_child() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_ARRAY, &STRING_ARRAY_BLOB);
        env_args_with(
            &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
            (0..=ENV_MAX_ARGUMENTS).map(|_| OsString::new()),
        );
    }

    #[test]
    fn trap_codes_have_stable_bounded_messages() {
        assert_eq!(
            trap_message(TRAP_INTEGER_OVERFLOW),
            "scatto trap: integer overflow\n"
        );
        assert_eq!(
            trap_message(TRAP_DIVIDE_BY_ZERO),
            "scatto trap: integer division by zero\n"
        );
        assert_eq!(
            trap_message(TRAP_MIN_DIV_NEG_ONE),
            "scatto trap: integer overflow\n"
        );
        assert_eq!(
            trap_message(u32::MAX),
            "scatto trap: internal runtime failure\n"
        );
    }

    fn container_descriptor(kind: u16, blob: &ContainerBlob) -> TestObjectDescriptor {
        TestObjectDescriptor {
            magic: OBJECT_DESCRIPTOR_MAGIC,
            version: OBJECT_DESCRIPTOR_VERSION,
            kind,
            align: 8,
            payload_align: 8,
            root_blob: blob as *const ContainerBlob as usize,
            root_offset: 0,
            reserved: 0,
        }
    }

    fn pointer_array_blob() -> ContainerBlob {
        ContainerBlob {
            wrapper: TestRootDescriptor {
                magic: ROOT_DESCRIPTOR_MAGIC,
                version: ROOT_DESCRIPTOR_VERSION,
                kind: ROOT_KIND_ARRAY,
                size: 8,
                align: 8,
                tag_offset: 0,
                field_count: 1,
                fields_offset: ROOT_HEADER_SIZE as u32,
                variant_count: 0,
                variants_offset: 0,
                blob_size: (ROOT_HEADER_SIZE * 2) as u32,
                reserved: [0; 8],
            },
            child: TestRootDescriptor {
                magic: ROOT_DESCRIPTOR_MAGIC,
                version: ROOT_DESCRIPTOR_VERSION,
                kind: ROOT_KIND_POINTER,
                size: 8,
                align: 8,
                tag_offset: 0,
                field_count: 0,
                fields_offset: 0,
                variant_count: 0,
                variants_offset: 0,
                blob_size: (ROOT_HEADER_SIZE * 2) as u32,
                reserved: [0; 8],
            },
        }
    }

    fn bytes_int_map_blob() -> ContainerBlob {
        ContainerBlob {
            wrapper: TestRootDescriptor {
                magic: ROOT_DESCRIPTOR_MAGIC,
                version: ROOT_DESCRIPTOR_VERSION,
                kind: ROOT_KIND_MAP,
                size: 8,
                align: 8,
                tag_offset: KEY_KIND_BYTES,
                field_count: 1,
                fields_offset: ROOT_HEADER_SIZE as u32,
                variant_count: 0,
                variants_offset: 0,
                blob_size: (ROOT_HEADER_SIZE * 2) as u32,
                reserved: [0; 8],
            },
            child: TestRootDescriptor {
                magic: ROOT_DESCRIPTOR_MAGIC,
                version: ROOT_DESCRIPTOR_VERSION,
                kind: ROOT_KIND_SCALAR,
                size: 8,
                align: 8,
                tag_offset: 0,
                field_count: 0,
                fields_offset: 0,
                variant_count: 0,
                variants_offset: 0,
                blob_size: (ROOT_HEADER_SIZE * 2) as u32,
                reserved: [0; 8],
            },
        }
    }

    fn shared_string_array_object_descriptor() -> &'static TestObjectDescriptor {
        static DESCRIPTOR: OnceLock<TestObjectDescriptor> = OnceLock::new();
        DESCRIPTOR.get_or_init(|| container_descriptor(OBJECT_KIND_ARRAY, &STRING_ARRAY_BLOB))
    }

    #[test]
    fn trusted_array_reads_match_checked_after_gc_stress() {
        let _guard = test_lock();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();
        let descriptor = container_descriptor(OBJECT_KIND_ARRAY, &INT_ARRAY_BLOB);
        let descriptor_ptr = &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut root = 0usize;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        // SAFETY: the entry points to stack root storage with a valid pointer descriptor.
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        scatto_rt_gc_stress(1);
        // SAFETY: the descriptor is valid and the root frame is active.
        root = unsafe { scatto_rt_array_empty(descriptor_ptr) } as usize;
        for value in [10_i64, 20, 30] {
            let mut value = value;
            // SAFETY: the prior array is rooted and `value` points to a readable i64.
            root = unsafe {
                scatto_rt_array_push(
                    root as *const u8,
                    descriptor_ptr,
                    (&mut value as *mut i64).cast(),
                )
            } as usize;
        }
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        assert_eq!(
            // SAFETY: the array remains live in the registered root.
            unsafe { scatto_rt_array_len_trusted(root as *const u8, descriptor_ptr) },
            // SAFETY: the same rooted array is a live checked-runtime operand.
            unsafe { scatto_rt_array_len(root as *const u8) }
        );
        for index in 0..3 {
            // SAFETY: the rooted array remains live across this checked access.
            let checked = unsafe { scatto_rt_array_get(root as *const u8, index) };
            // SAFETY: the array root and exact static descriptor remain valid.
            let trusted =
                unsafe { scatto_rt_array_get_trusted(root as *const u8, index, descriptor_ptr) };
            assert_eq!(trusted, checked);
            // SAFETY: a successful in-bounds access returns a readable i64 element.
            assert_eq!(
                unsafe { ptr::read_unaligned(trusted.cast::<i64>()) },
                10 * (index + 1)
            );
        }
        for index in [-1, 3, i64::MAX] {
            assert_eq!(
                // SAFETY: the rooted array remains live with its exact descriptor.
                unsafe { scatto_rt_array_get_trusted(root as *const u8, index, descriptor_ptr) },
                // SAFETY: the same rooted array is a live checked-runtime operand.
                unsafe { scatto_rt_array_get(root as *const u8, index) }
            );
        }
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
    }

    #[test]
    fn trusted_map_reads_match_checked_for_hits_and_misses() {
        let _guard = test_lock();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();
        let descriptor = container_descriptor(OBJECT_KIND_MAP, &INT_MAP_BLOB);
        let descriptor_ptr = &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut root = 0usize;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        // SAFETY: the entry points to stack root storage with a valid pointer descriptor.
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        // SAFETY: the descriptor is valid and the root frame is active.
        root = unsafe { scatto_rt_map_empty(descriptor_ptr) } as usize;
        scatto_rt_gc_stress(1);
        for (key, value) in [(1_i64, 10_i64), (2, 20), (3, 30), (4, 40), (5, 50)] {
            let mut value = value;
            // SAFETY: the prior map is rooted and `value` points to a readable i64.
            root = unsafe {
                scatto_rt_map_insert(
                    root as *const u8,
                    descriptor_ptr,
                    KEY_KIND_I64,
                    key as usize,
                    (&mut value as *mut i64).cast(),
                )
            } as usize;
        }
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        for (key, expected) in [(1_i64, 10_i64), (2, 20), (3, 30), (4, 40), (5, 50)] {
            // SAFETY: the map remains live in the registered root.
            let checked =
                unsafe { scatto_rt_map_get(root as *const u8, KEY_KIND_I64, key as usize) };
            // SAFETY: the map root and exact descriptor remain valid; key is scalar.
            let trusted = unsafe {
                scatto_rt_map_get_trusted(root as *const u8, descriptor_ptr, key as usize)
            };
            assert_eq!(trusted, checked);
            assert!(!trusted.is_null());
            // SAFETY: a successful map lookup returns a readable i64 value.
            assert_eq!(
                unsafe { ptr::read_unaligned(trusted.cast::<i64>()) },
                expected
            );
        }
        for key in [0_usize, 6, 99] {
            assert_eq!(
                // SAFETY: the rooted map remains live with its exact descriptor.
                unsafe { scatto_rt_map_get_trusted(root as *const u8, descriptor_ptr, key) },
                // SAFETY: the same rooted map is a live checked-runtime operand.
                unsafe { scatto_rt_map_get(root as *const u8, KEY_KIND_I64, key) }
            );
        }
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
    }

    #[test]
    fn trusted_array_get_preserves_managed_elements_across_collection() {
        let _guard = test_lock();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();
        let descriptor = container_descriptor(OBJECT_KIND_ARRAY, &STRING_ARRAY_BLOB);
        let descriptor_ptr = &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut roots = [0usize; 2];
        let mut entries = [
            RootEntry {
                address: 0,
                descriptor: 0,
            },
            RootEntry {
                address: 0,
                descriptor: 0,
            },
        ];
        for (entry, root) in entries.iter_mut().zip(&mut roots) {
            *entry = RootEntry {
                address: root as *mut usize as usize,
                descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
            };
        }
        // SAFETY: every entry points to stack root storage with a valid pointer descriptor.
        unsafe { scatto_rt_roots_push(entries.as_mut_ptr(), entries.len()) };
        scatto_rt_gc_stress(1);
        let content = b"trusted managed element";
        // SAFETY: content is a readable byte slice and the root frame is active.
        roots[0] = unsafe { scatto_rt_string_new(content.as_ptr(), content.len()) } as usize;
        // SAFETY: the descriptor is valid and the root frame is active.
        roots[1] = unsafe { scatto_rt_array_empty(descriptor_ptr) } as usize;
        // SAFETY: the array is rooted and the element points to a rooted managed handle.
        roots[1] = unsafe {
            scatto_rt_array_push(
                roots[1] as *const u8,
                descriptor_ptr,
                (&mut roots[0] as *mut usize).cast(),
            )
        } as usize;
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        // SAFETY: the array remains live in its registered root.
        let checked = unsafe { scatto_rt_array_get(roots[1] as *const u8, 0) };
        // SAFETY: the array root and exact static descriptor remain valid.
        let trusted =
            unsafe { scatto_rt_array_get_trusted(roots[1] as *const u8, 0, descriptor_ptr) };
        assert_eq!(trusted, checked);
        // SAFETY: the successful access returns a readable managed handle slot.
        assert_eq!(
            unsafe { ptr::read_unaligned(trusted.cast::<usize>()) },
            roots[0]
        );
        // SAFETY: the String handle is independently rooted and remains live.
        assert!(unsafe { scatto_rt_string_len(roots[0] as *const u8) } > 0);
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
    }

    #[test]
    fn legacy_zero_capacity_means_length() {
        assert_eq!(
            array_capacity(&ArrayHeader {
                length: 17,
                capacity: 0
            }),
            17
        );
        assert_eq!(
            array_capacity(&ArrayHeader {
                length: 17,
                capacity: 24
            }),
            24
        );
    }

    #[test]
    fn push_growth_uses_exact_capacity_when_geometric_slack_exceeds_limit() {
        let current = GC_MAX_ALLOCATION / 16;
        let new_length = current + 1;
        let exact_payload = array_payload_size(16, new_length, 8).expect("exact size fits usize");
        assert!(exact_payload <= GC_MAX_ALLOCATION);
        assert_eq!(push_capacity(16, 8, current, new_length), new_length);
    }

    #[test]
    fn array_concat_rejects_oversized_results_before_allocation() {
        let _guard = test_lock();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();
        let descriptor = container_descriptor(OBJECT_KIND_ARRAY, &INT_ARRAY_BLOB);
        // SAFETY: the aligned repr(C) test descriptor matches ObjectDescriptor
        // and points at a static root blob. It outlives the managed array.
        let descriptor =
            unsafe { &*(&descriptor as *const TestObjectDescriptor).cast::<ObjectDescriptor>() };
        let (offset, _, _, stride) = array_layout(descriptor);
        let half_capacity = (GC_MAX_ALLOCATION - offset) / stride / 2;
        let mut source = allocate_array(descriptor, half_capacity + 1);
        let mut entry = RootEntry {
            address: &mut source as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        // SAFETY: the initialized payload is rooted with live stack storage
        // and a valid pointer descriptor.
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        let before = HEAP_BYTES.load(Ordering::Acquire);
        // SAFETY: both operands refer to the same live, rooted Int array.
        let result = unsafe { scatto_rt_array_concat(source as *const u8, source as *const u8) };
        let after = HEAP_BYTES.load(Ordering::Acquire);
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert!(result.is_null());
        assert_eq!(before, after);
    }

    #[test]
    fn array_push_get_set_and_bounds_are_persistent() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_ARRAY, &INT_ARRAY_BLOB);
        let mut root = 0usize;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };

        let empty = unsafe {
            scatto_rt_array_empty(
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
            )
        };
        root = empty as usize;
        let mut one = 1_i64;
        let mut pushed = unsafe {
            scatto_rt_array_push(
                root as *const u8,
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                (&mut one as *mut i64).cast(),
            )
        };
        root = pushed as usize;
        let mut two = 2_i64;
        pushed = unsafe {
            scatto_rt_array_push(
                root as *const u8,
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                (&mut two as *mut i64).cast(),
            )
        };
        assert_eq!(unsafe { scatto_rt_array_len(pushed) }, 2);
        assert_eq!(unsafe { scatto_rt_array_len(empty) }, 0);
        let first = unsafe { scatto_rt_array_get(pushed, 0) };
        assert!(!first.is_null());
        assert_eq!(unsafe { ptr::read_unaligned(first as *const i64) }, 1);
        let mut nine = 9_i64;
        let replaced = unsafe {
            scatto_rt_array_set(
                pushed,
                1,
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                (&mut nine as *mut i64).cast(),
            )
        };
        assert!(!replaced.is_null());
        assert_eq!(
            unsafe { ptr::read_unaligned(scatto_rt_array_get(pushed, 1) as *const i64) },
            2
        );
        assert_eq!(
            unsafe { ptr::read_unaligned(scatto_rt_array_get(replaced, 1) as *const i64) },
            9
        );
        assert!(unsafe { scatto_rt_array_get(pushed, -1) }.is_null());
        assert!(unsafe { scatto_rt_array_get(pushed, 2) }.is_null());
        assert!(
            unsafe {
                scatto_rt_array_set(
                    pushed,
                    2,
                    &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                    (&mut nine as *mut i64).cast(),
                )
            }
            .is_null()
        );
        let unique = unsafe {
            scatto_rt_array_set_unique(
                pushed,
                0,
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                (&mut nine as *mut i64).cast(),
            )
        };
        assert_eq!(unique, pushed, "unique update preserves the object address");
        assert_eq!(
            unsafe { ptr::read_unaligned(scatto_rt_array_get(unique, 0) as *const i64) },
            9
        );
        assert!(
            unsafe {
                scatto_rt_array_set_unique(
                    unique,
                    -1,
                    &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                    (&mut one as *mut i64).cast(),
                )
            }
            .is_null()
        );
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn container_allocations_zero_unwritten_managed_slots_before_gc() {
        let _guard = test_lock();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();

        let array_descriptor = container_descriptor(OBJECT_KIND_ARRAY, &STRING_ARRAY_BLOB);
        let array_object_descriptor = unsafe {
            &*(&array_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor)
        };
        let array = allocate_array(array_object_descriptor, 2);
        let (array_data, _, _, array_stride) = array_layout(array_object_descriptor);
        for index in 0..2 {
            let slot = unsafe {
                ptr::read_unaligned((array + array_data + index * array_stride) as *const usize)
            };
            assert_eq!(slot, 0);
        }

        let map_descriptor = container_descriptor(OBJECT_KIND_MAP, &STRING_MAP_BLOB);
        let map_object_descriptor = unsafe {
            &*(&map_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor)
        };
        let map = allocate_map(map_object_descriptor, 1);
        let (entries_offset, _, entry_stride, _, _) = map_layout(map_object_descriptor);
        let key = unsafe { ptr::read_unaligned((map + entries_offset) as *const usize) };
        let value = unsafe {
            ptr::read_unaligned(
                (map + entries_offset + std::mem::size_of::<usize>()) as *const usize,
            )
        };
        assert_eq!(key, 0);
        assert_eq!(value, 0);
        assert!(entry_stride >= std::mem::size_of::<usize>() * 2);

        let mut roots = [array, map];
        let mut entries = roots
            .iter_mut()
            .map(|root| RootEntry {
                address: root as *mut usize as usize,
                descriptor: &POINTER_ROOT_DESCRIPTOR as *const PointerRootDescriptor as usize,
            })
            .collect::<Vec<_>>();
        unsafe { scatto_rt_roots_push(entries.as_mut_ptr(), entries.len()) };
        scatto_rt_gc_collect();
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    #[expect(
        unused_assignments,
        reason = "the GC observes root updates through the raw RootEntry"
    )]
    fn unique_map_insert_grows_amortized_and_keeps_all_keys() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_MAP, &INT_MAP_BLOB);
        let mut root = 0usize;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };

        let mut map = unsafe {
            scatto_rt_map_empty(
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
            )
        };
        root = map as usize;

        let count = 1000_i64;
        for key in 0..count {
            let mut value = key * 7;
            map = unsafe {
                scatto_rt_map_insert_unique(
                    map,
                    &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                    KEY_KIND_I64,
                    key as usize,
                    (&mut value as *mut i64).cast(),
                )
            };
            root = map as usize;
        }

        let payload = map as usize;
        let object_descriptor = validate_object_descriptor(object_header(payload).1.descriptor);
        let header = map_geometry(payload, object_payload_size(payload), object_descriptor);
        assert_eq!(header.length, count as usize);
        let capacity = map_entry_capacity(&header);
        assert!(
            capacity >= count as usize && capacity < 2 * count as usize,
            "capacity {capacity} should be amortized for length {}",
            header.length
        );

        for key in 0..count {
            let value = unsafe { scatto_rt_map_get(map, KEY_KIND_I64, key as usize) };
            assert!(!value.is_null(), "missing key {key}");
            assert_eq!(unsafe { ptr::read_unaligned(value as *const i64) }, key * 7);
        }
        assert!(unsafe { scatto_rt_map_get(map, KEY_KIND_I64, count as usize + 1) }.is_null());

        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn map_entry_capacity_handles_power_of_two_and_arbitrary_strides() {
        // The 24-byte entry header makes 24 the smallest valid stride; 32 is
        // a representative power-of-two stride for an Int value.
        for stride in [24, 32] {
            let header = MapHeader {
                length: 0,
                table_capacity: 4,
                table_offset: MAP_HEADER_SIZE + stride * 10,
                seed: 0,
                entry_stride: stride,
                entries_offset: MAP_HEADER_SIZE,
            };
            assert_eq!(map_entry_capacity(&header), 10);
        }
    }

    #[test]
    #[expect(
        unused_assignments,
        reason = "the GC observes root updates through the raw RootEntry"
    )]
    fn unique_map_insert_reuses_pointer_while_capacity_remains() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_MAP, &INT_MAP_BLOB);
        let mut root = 0usize;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        let map = unsafe {
            scatto_rt_map_empty(
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
            )
        };
        root = map as usize;
        let descriptor_ptr = &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;

        let mut value = 1_i64;
        let after_first = unsafe {
            scatto_rt_map_insert_unique(
                map,
                descriptor_ptr,
                KEY_KIND_I64,
                1,
                (&mut value as *mut i64).cast(),
            )
        };
        root = after_first as usize;
        // Grows from an empty map: a fresh object.
        assert_ne!(after_first, map);

        let mut second = 2_i64;
        let after_second = unsafe {
            scatto_rt_map_insert_unique(
                after_first,
                descriptor_ptr,
                KEY_KIND_I64,
                2,
                (&mut second as *mut i64).cast(),
            )
        };
        root = after_second as usize;
        // Still within the grown capacity: mutates the same object.
        assert_eq!(after_second, after_first);

        let mut replacement = 99_i64;
        let after_replace = unsafe {
            scatto_rt_map_insert_unique(
                after_second,
                descriptor_ptr,
                KEY_KIND_I64,
                1,
                (&mut replacement as *mut i64).cast(),
            )
        };
        root = after_replace as usize;
        assert_eq!(after_replace, after_first);
        assert_eq!(
            unsafe {
                ptr::read_unaligned(scatto_rt_map_get(after_replace, KEY_KIND_I64, 1) as *const i64)
            },
            99
        );
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn unique_and_immutable_insert_agree_on_lookup() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_MAP, &INT_MAP_BLOB);
        let descriptor_ptr = &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut roots = [0usize, 0usize];
        let mut entries = [
            RootEntry {
                address: &mut roots[0] as *mut usize as usize,
                descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
            },
            RootEntry {
                address: &mut roots[1] as *mut usize as usize,
                descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
            },
        ];
        unsafe { scatto_rt_roots_push(entries.as_mut_ptr(), 2) };

        let mut immutable = unsafe { scatto_rt_map_empty(descriptor_ptr) };
        let mut unique = unsafe { scatto_rt_map_empty(descriptor_ptr) };
        roots[0] = immutable as usize;
        roots[1] = unique as usize;
        for key in 0..200_i64 {
            let mut value = (key * 3) % 97;
            immutable = unsafe {
                scatto_rt_map_insert(
                    immutable,
                    descriptor_ptr,
                    KEY_KIND_I64,
                    key as usize,
                    (&mut value as *mut i64).cast(),
                )
            };
            unique = unsafe {
                scatto_rt_map_insert_unique(
                    unique,
                    descriptor_ptr,
                    KEY_KIND_I64,
                    key as usize,
                    (&mut value as *mut i64).cast(),
                )
            };
            roots[0] = immutable as usize;
            roots[1] = unique as usize;
        }
        for key in 0..200_i64 {
            let left = unsafe { scatto_rt_map_get(immutable, KEY_KIND_I64, key as usize) };
            let right = unsafe { scatto_rt_map_get(unique, KEY_KIND_I64, key as usize) };
            assert!(!left.is_null() && !right.is_null());
            assert_eq!(unsafe { ptr::read_unaligned(left as *const i64) }, unsafe {
                ptr::read_unaligned(right as *const i64)
            });
        }
        // An immutable insert must accept a map that carries spare capacity.
        let mut extra = 5_i64;
        let extended = unsafe {
            scatto_rt_map_insert(
                unique,
                descriptor_ptr,
                KEY_KIND_I64,
                1000,
                (&mut extra as *mut i64).cast(),
            )
        };
        assert_eq!(
            unsafe {
                ptr::read_unaligned(scatto_rt_map_get(extended, KEY_KIND_I64, 1000) as *const i64)
            },
            5
        );
        assert_eq!(
            unsafe {
                ptr::read_unaligned(scatto_rt_map_get(extended, KEY_KIND_I64, 3) as *const i64)
            },
            9
        );
        assert!(unsafe { scatto_rt_map_get(unique, KEY_KIND_I64, 1000) }.is_null());
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    #[expect(
        unused_assignments,
        reason = "the GC observes root updates through the raw RootEntry"
    )]
    fn array_descriptors_mark_managed_elements_under_stress() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_ARRAY, &STRING_ARRAY_BLOB);
        let mut array_root = 0usize;
        let mut text_root = 0usize;
        let mut entries = [
            RootEntry {
                address: &mut array_root as *mut usize as usize,
                descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
            },
            RootEntry {
                address: &mut text_root as *mut usize as usize,
                descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
            },
        ];
        unsafe { scatto_rt_roots_push(entries.as_mut_ptr(), entries.len()) };
        text_root = unsafe { scatto_rt_string_new(b"kept".as_ptr(), 4) } as usize;
        let empty = unsafe {
            scatto_rt_array_empty(
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
            )
        };
        array_root = empty as usize;
        scatto_rt_gc_stress(1);
        let pushed = unsafe {
            scatto_rt_array_push(
                array_root as *const u8,
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                &text_root as *const usize as *const u8,
            )
        };
        array_root = pushed as usize;
        text_root = 0;
        scatto_rt_gc_collect();
        scatto_rt_gc_stress(0);
        let element = unsafe { scatto_rt_array_get(pushed, 0) };
        assert!(!element.is_null());
        let text = unsafe { ptr::read_unaligned(element as *const usize) };
        assert_eq!(unsafe { scatto_rt_text_char_count(text as *const u8) }, 4);
        scatto_rt_gc_stress(0);
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn unique_array_push_preserves_managed_elements_under_gc_stress() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_ARRAY, &STRING_ARRAY_BLOB);
        let descriptor_ptr = &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut array_root = 0usize;
        let mut text_root = 0usize;
        let mut roots = [
            RootEntry {
                address: &mut array_root as *mut usize as usize,
                descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
            },
            RootEntry {
                address: &mut text_root as *mut usize as usize,
                descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
            },
        ];
        // SAFETY: both entries point to live stack slots with pointer descriptors.
        unsafe { scatto_rt_roots_push(roots.as_mut_ptr(), roots.len()) };
        scatto_rt_gc_stress(1);
        // SAFETY: the descriptor is valid and the root frame is active.
        array_root = unsafe { scatto_rt_array_empty(descriptor_ptr) } as usize;

        const COUNT: usize = 24;
        for index in 0..COUNT {
            let value = format!("managed-{index}-{}", "x".repeat(index));
            // SAFETY: the input bytes are readable, and the returned handle is immediately rooted.
            text_root = unsafe { scatto_rt_string_new(value.as_ptr(), value.len()) } as usize;
            // SAFETY: the array and string are rooted; the descriptor describes Array<String>.
            array_root = unsafe {
                scatto_rt_array_push_unique(
                    array_root as *const u8,
                    descriptor_ptr,
                    (&text_root as *const usize).cast(),
                )
            } as usize;
            // Publish the new array root before forcing collection. The runtime
            // publishes array length only after copying the pointer element.
            scatto_rt_gc_collect();
        }

        scatto_rt_gc_stress(0);
        let array = array_root as *const u8;
        assert_eq!(unsafe { scatto_rt_array_len(array) }, COUNT as i64);
        for index in 0..COUNT {
            let address = unsafe { scatto_rt_array_get(array, index as i64) };
            assert!(!address.is_null(), "missing managed element {index}");
            let text = unsafe { ptr::read_unaligned(address as *const usize) };
            let expected = format!("managed-{index}-{}", "x".repeat(index));
            assert_eq!(
                unsafe { scatto_rt_text_char_count(text as *const u8) },
                expected.chars().count() as i64,
                "managed element {index} was lost or corrupted"
            );
        }

        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    #[expect(
        unused_assignments,
        reason = "the GC observes root updates through the raw RootEntry"
    )]
    fn map_insert_replaces_values_and_preserves_order() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_MAP, &INT_MAP_BLOB);
        let mut root = 0usize;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        let mut map = unsafe {
            scatto_rt_map_empty(
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
            )
        };
        root = map as usize;
        // SAFETY: `map` is the live Map just returned by the runtime and is
        // published in the active root slot for this test.
        assert_eq!(unsafe { scatto_rt_map_len(map) }, 0);
        for (key, value) in [(1_i64, 10_i64), (2, 20), (3, 30)] {
            let mut value = value;
            map = unsafe {
                scatto_rt_map_insert(
                    map,
                    &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                    KEY_KIND_I64,
                    key as usize,
                    (&mut value as *mut i64).cast(),
                )
            };
            root = map as usize;
        }
        // SAFETY: the Map with three inserted keys is published in the active
        // root slot and remains live through this non-allocating query.
        assert_eq!(unsafe { scatto_rt_map_len(map) }, 3);
        let mut replacement = 200_i64;
        map = unsafe {
            scatto_rt_map_insert(
                map,
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                KEY_KIND_I64,
                2,
                (&mut replacement as *mut i64).cast(),
            )
        };
        // SAFETY: the replacement Map has been published in the active root
        // slot and remains live through this non-allocating query.
        assert_eq!(unsafe { scatto_rt_map_len(map) }, 3);
        root = map as usize;
        let payload = map as usize;
        let object_descriptor = validate_object_descriptor(object_header(payload).1.descriptor);
        let header = map_geometry(payload, object_payload_size(payload), object_descriptor);
        assert_eq!(header.length, 3);
        let keys = (0..header.length)
            .map(|index| unsafe {
                ptr::read_unaligned((payload + map_entry_offset(&header, index)) as *const usize)
                    as i64
            })
            .collect::<Vec<_>>();
        assert_eq!(keys, vec![1, 2, 3]);
        let value = unsafe { scatto_rt_map_get(map, KEY_KIND_I64, 2) };
        assert_eq!(unsafe { ptr::read_unaligned(value as *const i64) }, 200);
        assert!(unsafe { scatto_rt_map_get(map, KEY_KIND_I64, 99) }.is_null());
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    #[expect(
        unused_assignments,
        reason = "the GC observes map and Array root updates through raw root slots"
    )]
    fn map_keys_preserves_scalar_insertion_order_under_gc_stress() {
        let _guard = test_lock();
        let map_descriptor = container_descriptor(OBJECT_KIND_MAP, &INT_MAP_BLOB);
        let array_descriptor = container_descriptor(OBJECT_KIND_ARRAY, &INT_ARRAY_BLOB);
        let map_descriptor_ptr =
            &map_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let array_descriptor_ptr =
            &array_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut map_root = 0usize;
        let mut array_root = 0usize;
        let pointer_descriptor = &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize;
        let mut roots = [
            RootEntry {
                address: &mut map_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut array_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
        ];
        // SAFETY: both entries point to writable stack root slots and the
        // pointer descriptor is valid for this test's entire lifetime.
        unsafe { scatto_rt_roots_push(roots.as_mut_ptr(), roots.len()) };
        scatto_rt_gc_stress(1);

        // SAFETY: the Map descriptor matches the requested empty Map type.
        map_root = unsafe { scatto_rt_map_empty(map_descriptor_ptr) } as usize;
        // SAFETY: the Map stays rooted during the output allocation and the
        // Array descriptor is the exact Int element layout.
        array_root = unsafe {
            scatto_rt_map_keys(
                map_root as *const u8,
                map_descriptor_ptr,
                array_descriptor_ptr,
            )
        } as usize;
        assert_eq!(unsafe { scatto_rt_array_len(array_root as *const u8) }, 0);

        for key in [-12_i64, 0, 9] {
            let mut value = key * 10;
            // SAFETY: the input Map stays rooted and the scalar key/value
            // words match the IntMap descriptor.
            map_root = unsafe {
                scatto_rt_map_insert(
                    map_root as *const u8,
                    map_descriptor_ptr,
                    KEY_KIND_I64,
                    key as usize,
                    (&mut value as *mut i64).cast(),
                )
            } as usize;
        }
        // SAFETY: the source Map is rooted across the one managed allocation;
        // the output descriptor is precisely Array<Int>.
        array_root = unsafe {
            scatto_rt_map_keys(
                map_root as *const u8,
                map_descriptor_ptr,
                array_descriptor_ptr,
            )
        } as usize;
        map_root = 0;
        scatto_rt_gc_collect();
        scatto_rt_gc_stress(0);

        let array = array_root as *const u8;
        assert_eq!(unsafe { scatto_rt_array_len(array) }, 3);
        let mut copied = Vec::new();
        for index in 0..3 {
            let element = unsafe { scatto_rt_array_get(array, index) };
            assert!(!element.is_null());
            // SAFETY: Array<Int>'s checked index returns one initialized i64
            // slot in the registered, live output Array.
            copied.push(unsafe { ptr::read_unaligned(element as *const i64) });
        }
        assert_eq!(copied, vec![-12, 0, 9]);
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    #[expect(
        unused_assignments,
        reason = "the GC observes map and Array root updates through raw root slots"
    )]
    fn map_keys_copies_subword_boolean_keys_without_overwriting_array_slots() {
        let _guard = test_lock();
        let map_descriptor = container_descriptor(OBJECT_KIND_MAP, &BOOL_MAP_BLOB);
        let array_descriptor = container_descriptor(OBJECT_KIND_ARRAY, &BOOL_ARRAY_BLOB);
        let map_descriptor_ptr =
            &map_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let array_descriptor_ptr =
            &array_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut map_root = 0usize;
        let mut array_root = 0usize;
        let pointer_descriptor = &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize;
        let mut roots = [
            RootEntry {
                address: &mut map_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut array_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
        ];
        // SAFETY: both entries point to writable stack root slots and the
        // pointer descriptor is valid for this test's entire lifetime.
        unsafe { scatto_rt_roots_push(roots.as_mut_ptr(), roots.len()) };
        scatto_rt_gc_stress(1);
        // SAFETY: the descriptor matches Map<Bool, Int>; the returned Map is
        // immediately published into its active root slot.
        map_root = unsafe { scatto_rt_map_empty(map_descriptor_ptr) } as usize;
        for (key, value) in [(true, 11_i64), (false, 22_i64)] {
            let mut value = value;
            let word = if key { 1usize } else { 0usize };
            // SAFETY: Map is rooted and the scalar Bool key and Int value use
            // the exact descriptor representations.
            map_root = unsafe {
                scatto_rt_map_insert(
                    map_root as *const u8,
                    map_descriptor_ptr,
                    KEY_KIND_BOOL,
                    word,
                    (&mut value as *mut i64).cast(),
                )
            } as usize;
        }
        // SAFETY: source Map is rooted across allocation, and the destination
        // descriptor describes an Array whose elements are one-byte Bools.
        array_root = unsafe {
            scatto_rt_map_keys(
                map_root as *const u8,
                map_descriptor_ptr,
                array_descriptor_ptr,
            )
        } as usize;
        map_root = 0;
        scatto_rt_gc_collect();
        scatto_rt_gc_stress(0);
        let array = array_root as *const u8;
        assert_eq!(unsafe { scatto_rt_array_len(array) }, 2);
        let first = unsafe { scatto_rt_array_get(array, 0) };
        let second = unsafe { scatto_rt_array_get(array, 1) };
        assert!(!first.is_null() && !second.is_null());
        // SAFETY: checked Array indices identify one initialized Bool byte per
        // element; the roots keep the Array alive through the reads.
        assert_eq!(unsafe { ptr::read_unaligned(first as *const u8) }, 1);
        // SAFETY: same checked element-slot guarantee as above.
        assert_eq!(unsafe { ptr::read_unaligned(second as *const u8) }, 0);
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    #[expect(
        unused_assignments,
        reason = "the GC observes the managed handles through raw root slots"
    )]
    fn map_keys_roots_managed_string_keys_after_source_collection() {
        let _guard = test_lock();
        let map_descriptor = container_descriptor(OBJECT_KIND_MAP, &STRING_MAP_BLOB);
        let array_descriptor = container_descriptor(OBJECT_KIND_ARRAY, &STRING_ARRAY_BLOB);
        let map_descriptor_ptr =
            &map_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let array_descriptor_ptr =
            &array_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut map_root = 0usize;
        let mut array_root = 0usize;
        let mut alpha_root = 0usize;
        let mut beta_root = 0usize;
        let mut equal_alpha_root = 0usize;
        let pointer_descriptor = &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize;
        let mut roots = [
            RootEntry {
                address: &mut map_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut array_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut alpha_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut beta_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut equal_alpha_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
        ];
        // SAFETY: each entry points to a live writable stack slot and the
        // static pointer descriptor remains valid throughout the test.
        unsafe { scatto_rt_roots_push(roots.as_mut_ptr(), roots.len()) };
        scatto_rt_gc_stress(1);

        // SAFETY: the descriptor matches Map<String, Int>.
        map_root = unsafe { scatto_rt_map_empty(map_descriptor_ptr) } as usize;
        // SAFETY: these byte literals are readable and returned handles are
        // immediately stored in registered pointer-root slots.
        alpha_root = unsafe { scatto_rt_string_new(b"alpha".as_ptr(), 5) } as usize;
        // SAFETY: same rooted literal-copy contract as alpha above.
        beta_root = unsafe { scatto_rt_string_new(b"beta".as_ptr(), 4) } as usize;
        for (key, value) in [(alpha_root, 1_i64), (beta_root, 2_i64)] {
            let mut value = value;
            // SAFETY: Map and managed key are rooted, and the value points to
            // one readable i64 for this synchronous insertion.
            map_root = unsafe {
                scatto_rt_map_insert(
                    map_root as *const u8,
                    map_descriptor_ptr,
                    KEY_KIND_STRING,
                    key,
                    (&mut value as *mut i64).cast(),
                )
            } as usize;
        }
        // SAFETY: readable bytes are copied into a managed String and the
        // returned handle is immediately stored in a registered root slot.
        equal_alpha_root = unsafe { scatto_rt_string_new(b"alpha".as_ptr(), 5) } as usize;
        let mut replacement = 3_i64;
        // SAFETY: the equal-but-distinct key and source Map are rooted; an
        // immutable replacement keeps the original insertion key in place.
        map_root = unsafe {
            scatto_rt_map_insert(
                map_root as *const u8,
                map_descriptor_ptr,
                KEY_KIND_STRING,
                equal_alpha_root,
                (&mut replacement as *mut i64).cast(),
            )
        } as usize;
        // SAFETY: the source Map is rooted across the allocation and the
        // output descriptor is the exact managed String Array layout.
        array_root = unsafe {
            scatto_rt_map_keys(
                map_root as *const u8,
                map_descriptor_ptr,
                array_descriptor_ptr,
            )
        } as usize;
        map_root = 0;
        alpha_root = 0;
        beta_root = 0;
        equal_alpha_root = 0;
        scatto_rt_gc_collect();
        scatto_rt_gc_stress(0);

        let array = array_root as *const u8;
        assert_eq!(unsafe { scatto_rt_array_len(array) }, 2);
        let mut copied = Vec::new();
        for index in 0..2 {
            let slot = unsafe { scatto_rt_array_get(array, index) };
            assert!(!slot.is_null());
            // SAFETY: the live Array descriptor marks initialized String
            // handles and the checked index returns an in-bounds pointer slot.
            let text = unsafe { ptr::read_unaligned(slot as *const usize) };
            copied.push(
                str::from_utf8(validate_text_object(text, OBJECT_KIND_STRING))
                    .expect("copied String key stays valid")
                    .to_owned(),
            );
        }
        assert_eq!(copied, vec!["alpha", "beta"]);
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    #[expect(
        unused_assignments,
        reason = "the GC observes the managed handles through raw root slots"
    )]
    fn map_keys_roots_managed_bytes_keys_after_source_collection() {
        let _guard = test_lock();
        let map_blob = bytes_int_map_blob();
        let array_blob = pointer_array_blob();
        let map_descriptor = container_descriptor(OBJECT_KIND_MAP, &map_blob);
        let array_descriptor = container_descriptor(OBJECT_KIND_ARRAY, &array_blob);
        let map_descriptor_ptr =
            &map_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let array_descriptor_ptr =
            &array_descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut map_root = 0usize;
        let mut array_root = 0usize;
        let mut key_root = 0usize;
        let pointer_descriptor = &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize;
        let mut roots = [
            RootEntry {
                address: &mut map_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut array_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut key_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
        ];
        // SAFETY: each entry points to a live writable stack slot and the
        // static pointer descriptor remains valid throughout the test.
        unsafe { scatto_rt_roots_push(roots.as_mut_ptr(), roots.len()) };
        scatto_rt_gc_stress(1);

        // SAFETY: descriptors remain live and the returned Map is immediately
        // published to its active root slot.
        map_root = unsafe { scatto_rt_map_empty(map_descriptor_ptr) } as usize;
        let key_bytes = [0, 0xff, b'k'];
        // SAFETY: the source slice is readable for its length and the returned
        // Bytes handle is immediately stored in a registered root slot.
        key_root = unsafe { scatto_rt_bytes_new(key_bytes.as_ptr(), key_bytes.len()) } as usize;
        let mut value = 99_i64;
        // SAFETY: Map and Bytes key remain rooted, and value points to one
        // readable i64 for this synchronous insertion.
        map_root = unsafe {
            scatto_rt_map_insert(
                map_root as *const u8,
                map_descriptor_ptr,
                KEY_KIND_BYTES,
                key_root,
                (&mut value as *mut i64).cast(),
            )
        } as usize;
        // SAFETY: source Map is rooted over the single Array allocation and
        // the descriptor matches Array<Bytes>.
        array_root = unsafe {
            scatto_rt_map_keys(
                map_root as *const u8,
                map_descriptor_ptr,
                array_descriptor_ptr,
            )
        } as usize;
        map_root = 0;
        key_root = 0;
        scatto_rt_gc_collect();
        scatto_rt_gc_stress(0);

        let array = array_root as *const u8;
        assert_eq!(unsafe { scatto_rt_array_len(array) }, 1);
        let slot = unsafe { scatto_rt_array_get(array, 0) };
        assert!(!slot.is_null());
        // SAFETY: Array<Bytes>'s root descriptor keeps this initialized handle
        // live after the source Map and temporary key roots were cleared.
        let bytes = unsafe { ptr::read_unaligned(slot as *const usize) };
        assert_eq!(validate_text_object(bytes, OBJECT_KIND_BYTES), key_bytes);

        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn map_remove_preserves_source_order_and_managed_entries_under_gc_stress() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_MAP, &STRING_MAP_BLOB);
        let descriptor_ptr = &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut source_root = 0usize;
        let mut removed_root = 0usize;
        let mut first_key_root = 0usize;
        let mut middle_key_root = 0usize;
        let mut last_key_root = 0usize;
        let mut absent_key_root = 0usize;
        let pointer_descriptor = &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize;
        let mut roots = [
            RootEntry {
                address: &mut source_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut removed_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut first_key_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut middle_key_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut last_key_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut absent_key_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
        ];
        // SAFETY: each root entry points to a live stack slot with the pointer
        // descriptor used by the runtime test harness.
        unsafe { scatto_rt_roots_push(roots.as_mut_ptr(), roots.len()) };
        scatto_rt_gc_stress(1);

        // SAFETY: descriptor is live and describes Map<String, Int>.
        source_root = unsafe { scatto_rt_map_empty(descriptor_ptr) } as usize;
        // SAFETY: each byte slice is readable for the supplied length and the
        // returned managed handle is written to a registered root slot.
        first_key_root = unsafe { scatto_rt_string_new(b"first".as_ptr(), 5) } as usize;
        middle_key_root = unsafe { scatto_rt_string_new(b"middle".as_ptr(), 6) } as usize;
        last_key_root = unsafe { scatto_rt_string_new(b"last".as_ptr(), 4) } as usize;
        for (key, value) in [
            (first_key_root, 10_i64),
            (middle_key_root, 20_i64),
            (last_key_root, 30_i64),
        ] {
            let mut value = value;
            // SAFETY: the source Map and managed key are rooted, and value is
            // readable for the Map<String, Int> descriptor.
            source_root = unsafe {
                scatto_rt_map_insert(
                    source_root as *const u8,
                    descriptor_ptr,
                    KEY_KIND_STRING,
                    key,
                    (&mut value as *mut i64).cast(),
                )
            } as usize;
        }
        scatto_rt_gc_collect();

        // SAFETY: bytes are readable, and the returned handle is immediately
        // published into its registered root slot.
        absent_key_root = unsafe { scatto_rt_string_new(b"absent".as_ptr(), 6) } as usize;
        scatto_rt_gc_collect();
        let before_absent_remove = scatto_rt_gc_live_bytes();
        // SAFETY: source Map and absent key are live in the active root frame.
        let absent_result = unsafe {
            scatto_rt_map_remove(
                source_root as *const u8,
                descriptor_ptr,
                KEY_KIND_STRING,
                absent_key_root,
            )
        };
        assert_eq!(absent_result as usize, source_root);
        assert_eq!(scatto_rt_gc_live_bytes(), before_absent_remove);

        // SAFETY: source Map and middle key remain live across the allocation.
        removed_root = unsafe {
            scatto_rt_map_remove(
                source_root as *const u8,
                descriptor_ptr,
                KEY_KIND_STRING,
                middle_key_root,
            )
        } as usize;
        scatto_rt_gc_collect();
        scatto_rt_gc_stress(0);

        // SAFETY: both returned maps are rooted and these queries do not allocate.
        assert_eq!(unsafe { scatto_rt_map_len(source_root as *const u8) }, 3);
        assert_eq!(unsafe { scatto_rt_map_len(removed_root as *const u8) }, 2);
        let source_middle = unsafe {
            scatto_rt_map_get(source_root as *const u8, KEY_KIND_STRING, middle_key_root)
        };
        assert!(!source_middle.is_null());
        // SAFETY: map_get returned a non-null address to a descriptor-bounded
        // Int payload in the rooted source Map.
        assert_eq!(
            unsafe { ptr::read_unaligned(source_middle as *const i64) },
            20
        );
        assert!(
            unsafe {
                scatto_rt_map_get(removed_root as *const u8, KEY_KIND_STRING, middle_key_root)
            }
            .is_null()
        );
        // SAFETY: each returned value address points to a descriptor-bounded
        // Int payload in the rooted destination Map.
        for (key, expected) in [(first_key_root, 10_i64), (last_key_root, 30_i64)] {
            let value =
                unsafe { scatto_rt_map_get(removed_root as *const u8, KEY_KIND_STRING, key) };
            assert!(!value.is_null());
            assert_eq!(
                unsafe { ptr::read_unaligned(value as *const i64) },
                expected
            );
        }

        // SAFETY: the destination root identifies a live Map object; verified
        // geometry bounds each key word read below.
        let payload = removed_root;
        let object_descriptor = validate_object_descriptor(object_header(payload).1.descriptor);
        let header = map_geometry(payload, object_payload_size(payload), object_descriptor);
        let keys = (0..header.length)
            .map(|index| unsafe {
                ptr::read_unaligned((payload + map_entry_offset(&header, index)) as *const usize)
            })
            .collect::<Vec<_>>();
        assert_eq!(keys, vec![first_key_root, last_key_root]);

        // A final-key removal must produce a valid empty Map, not a stale
        // length/table entry.
        removed_root = unsafe {
            scatto_rt_map_remove(
                removed_root as *const u8,
                descriptor_ptr,
                KEY_KIND_STRING,
                first_key_root,
            )
        } as usize;
        assert_eq!(unsafe { scatto_rt_map_len(removed_root as *const u8) }, 1);
        removed_root = unsafe {
            scatto_rt_map_remove(
                removed_root as *const u8,
                descriptor_ptr,
                KEY_KIND_STRING,
                last_key_root,
            )
        } as usize;
        assert_eq!(unsafe { scatto_rt_map_len(removed_root as *const u8) }, 0);
        assert!(
            unsafe { scatto_rt_map_get(removed_root as *const u8, KEY_KIND_STRING, last_key_root) }
                .is_null()
        );

        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    #[expect(
        unused_assignments,
        reason = "the GC reads root-slot updates through the raw RootEntry pointers"
    )]
    fn map_remove_keeps_managed_values_alive_in_the_result_under_gc_stress() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_MAP, &STRING_STRING_MAP_BLOB);
        let descriptor_ptr = &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut source_root = 0usize;
        let mut removed_root = 0usize;
        let mut removed_key_root = 0usize;
        let mut kept_key_root = 0usize;
        let mut removed_value_root = 0usize;
        let mut kept_value_root = 0usize;
        let pointer_descriptor = &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize;
        let mut roots = [
            RootEntry {
                address: &mut source_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut removed_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut removed_key_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut kept_key_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut removed_value_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
            RootEntry {
                address: &mut kept_value_root as *mut usize as usize,
                descriptor: pointer_descriptor,
            },
        ];
        // SAFETY: all entries point to live pointer slots, registered for this
        // runtime test's GC root frame.
        unsafe { scatto_rt_roots_push(roots.as_mut_ptr(), roots.len()) };
        scatto_rt_gc_stress(1);

        // SAFETY: the live descriptor describes Map<String, String>.
        source_root = unsafe { scatto_rt_map_empty(descriptor_ptr) } as usize;
        // SAFETY: the input slices are readable and returned handles are stored
        // immediately in their registered root slots.
        removed_key_root = unsafe { scatto_rt_string_new(b"remove".as_ptr(), 6) } as usize;
        kept_key_root = unsafe { scatto_rt_string_new(b"keep".as_ptr(), 4) } as usize;
        removed_value_root = unsafe { scatto_rt_string_new(b"discarded".as_ptr(), 9) } as usize;
        kept_value_root = unsafe { scatto_rt_string_new(b"survivor".as_ptr(), 8) } as usize;

        source_root = unsafe {
            scatto_rt_map_insert(
                source_root as *const u8,
                descriptor_ptr,
                KEY_KIND_STRING,
                removed_key_root,
                (&removed_value_root as *const usize).cast(),
            )
        } as usize;
        source_root = unsafe {
            scatto_rt_map_insert(
                source_root as *const u8,
                descriptor_ptr,
                KEY_KIND_STRING,
                kept_key_root,
                (&kept_value_root as *const usize).cast(),
            )
        } as usize;
        scatto_rt_gc_collect();

        // SAFETY: source, descriptor and managed key are live throughout the
        // allocation; the returned Map is immediately stored in a root slot.
        removed_root = unsafe {
            scatto_rt_map_remove(
                source_root as *const u8,
                descriptor_ptr,
                KEY_KIND_STRING,
                removed_key_root,
            )
        } as usize;
        source_root = 0;
        removed_key_root = 0;
        removed_value_root = 0;
        kept_value_root = 0;
        scatto_rt_gc_collect();
        scatto_rt_gc_stress(0);

        assert_eq!(unsafe { scatto_rt_map_len(removed_root as *const u8) }, 1);
        // SAFETY: the result Map and lookup key are rooted; map_get returns an
        // address within the validated entry holding a managed String handle.
        let value =
            unsafe { scatto_rt_map_get(removed_root as *const u8, KEY_KIND_STRING, kept_key_root) };
        assert!(!value.is_null());
        let retained_string = unsafe { ptr::read_unaligned(value as *const usize) };
        assert_eq!(
            unsafe { scatto_rt_text_char_count(retained_string as *const u8) },
            8
        );

        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn map_remove_accepts_integer_keys_and_returns_empty_map() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_MAP, &INT_MAP_BLOB);
        let descriptor_ptr = &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut map_root = 0usize;
        let mut root = RootEntry {
            address: &mut map_root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        // SAFETY: root points to a live stack slot with the pointer descriptor.
        unsafe { scatto_rt_roots_push(&mut root, 1) };
        // SAFETY: descriptor describes Map<Int, Int> and stays alive here.
        map_root = unsafe { scatto_rt_map_empty(descriptor_ptr) } as usize;
        for (key, mut value) in [(7_i64, 70_i64), (9_i64, 90_i64)] {
            // SAFETY: source map is rooted and value points to a readable Int.
            map_root = unsafe {
                scatto_rt_map_insert(
                    map_root as *const u8,
                    descriptor_ptr,
                    KEY_KIND_I64,
                    key as usize,
                    (&mut value as *mut i64).cast(),
                )
            } as usize;
        }
        // SAFETY: source map and descriptor are live; integer key is by value.
        map_root =
            unsafe { scatto_rt_map_remove(map_root as *const u8, descriptor_ptr, KEY_KIND_I64, 7) }
                as usize;
        assert_eq!(unsafe { scatto_rt_map_len(map_root as *const u8) }, 1);
        assert!(unsafe { scatto_rt_map_get(map_root as *const u8, KEY_KIND_I64, 7) }.is_null());
        let retained = unsafe { scatto_rt_map_get(map_root as *const u8, KEY_KIND_I64, 9) };
        assert_eq!(unsafe { ptr::read_unaligned(retained as *const i64) }, 90);

        // SAFETY: source map and descriptor are still live.
        map_root =
            unsafe { scatto_rt_map_remove(map_root as *const u8, descriptor_ptr, KEY_KIND_I64, 9) }
                as usize;
        assert_eq!(unsafe { scatto_rt_map_len(map_root as *const u8) }, 0);
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    #[expect(
        unused_assignments,
        reason = "the GC observes root updates through the raw RootEntry"
    )]
    fn map_hash_collisions_resolve_by_key_equality() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_MAP, &INT_MAP_BLOB);
        // SAFETY: TestObjectDescriptor is the test owner of the same repr(C)
        // field layout used by ObjectDescriptor, and stays live for the test.
        let object_descriptor =
            unsafe { &*(&descriptor as *const TestObjectDescriptor as *const ObjectDescriptor) };
        let mut root = 0usize;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };

        let map = allocate_map(object_descriptor, 2);
        root = map;
        let mut header = map_geometry(map, object_payload_size(map), object_descriptor);
        header.seed = 0;
        unsafe {
            ptr::write_unaligned(map as *mut MapHeader, header);
        }

        let mask = header.table_capacity - 1;
        let mut buckets = HashMap::new();
        let mut colliding = None;
        for key in 0..1024usize {
            let slot = (hash_key(KEY_KIND_I64, key, header.seed) as usize) & mask;
            if let Some(previous) = buckets.insert(slot, key) {
                colliding = Some((previous, key));
                break;
            }
        }
        let (first_key, second_key) = colliding.expect("two integer keys share a map bucket");
        let value_offset = map_layout(object_descriptor).1;
        for (index, (key, value)) in [(first_key, 10_i64), (second_key, 20_i64)]
            .into_iter()
            .enumerate()
        {
            let entry = map + map_entry_offset(&header, index);
            unsafe {
                ptr::write_unaligned(entry as *mut usize, key);
                ptr::write_unaligned((entry + value_offset) as *mut i64, value);
            }
        }
        let view = object_view(map);
        map_rebuild_table(
            map,
            view.payload_size,
            map_layout(object_descriptor),
            header,
        );

        let first = unsafe { scatto_rt_map_get(map as *const u8, KEY_KIND_I64, first_key) };
        let second = unsafe { scatto_rt_map_get(map as *const u8, KEY_KIND_I64, second_key) };
        assert_eq!(unsafe { ptr::read_unaligned(first as *const i64) }, 10);
        assert_eq!(unsafe { ptr::read_unaligned(second as *const i64) }, 20);

        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    #[expect(
        unused_assignments,
        reason = "the GC observes root updates through the raw RootEntry"
    )]
    fn map_keys_and_values_are_marked_under_stress() {
        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_MAP, &STRING_MAP_BLOB);
        let mut map_root = 0usize;
        let mut key_root = 0usize;
        let mut entries = [
            RootEntry {
                address: &mut map_root as *mut usize as usize,
                descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
            },
            RootEntry {
                address: &mut key_root as *mut usize as usize,
                descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
            },
        ];
        unsafe { scatto_rt_roots_push(entries.as_mut_ptr(), entries.len()) };
        key_root = unsafe { scatto_rt_string_new(b"key".as_ptr(), 3) } as usize;
        let empty = unsafe {
            scatto_rt_map_empty(
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
            )
        };
        map_root = empty as usize;
        scatto_rt_gc_stress(1);
        let mut value = 7_i64;
        let map = unsafe {
            scatto_rt_map_insert(
                map_root as *const u8,
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                KEY_KIND_STRING,
                key_root,
                (&mut value as *mut i64).cast(),
            )
        };
        map_root = map as usize;
        key_root = 0;
        scatto_rt_gc_collect();
        scatto_rt_gc_stress(0);
        let payload = map as usize;
        let object_descriptor = validate_object_descriptor(object_header(payload).1.descriptor);
        let header = map_geometry(payload, object_payload_size(payload), object_descriptor);
        let stored_key = unsafe {
            ptr::read_unaligned((payload + map_entry_offset(&header, 0)) as *const usize)
        };
        assert_eq!(
            unsafe { scatto_rt_text_char_count(stored_key as *const u8) },
            3
        );
        let stored = unsafe { scatto_rt_map_get(map, KEY_KIND_STRING, stored_key) };
        assert_eq!(unsafe { ptr::read_unaligned(stored as *const i64) }, 7);
        scatto_rt_gc_stress(0);
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn unique_map_growth_bulk_copy_preserves_managed_keys_under_gc_stress() {
        const COUNT: usize = 20;

        let _guard = test_lock();
        let descriptor = container_descriptor(OBJECT_KIND_MAP, &STRING_MAP_BLOB);
        let descriptor_ptr = &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor;
        let mut roots = [0usize; COUNT + 1];
        let mut entries = [RootEntry {
            address: 0,
            descriptor: 0,
        }; COUNT + 1];
        for (index, entry) in entries.iter_mut().enumerate() {
            *entry = RootEntry {
                address: &mut roots[index] as *mut usize as usize,
                descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
            };
        }
        unsafe { scatto_rt_roots_push(entries.as_mut_ptr(), entries.len()) };
        scatto_rt_gc_stress(1);

        for (index, root) in roots[1..].iter_mut().enumerate() {
            let key = format!("bulk-key-{index}");
            *root = unsafe { scatto_rt_string_new(key.as_ptr(), key.len()) } as usize;
        }

        roots[0] = unsafe { scatto_rt_map_empty(descriptor_ptr) } as usize;
        for index in 0..COUNT {
            let mut value = index as i64 * 13;
            roots[0] = unsafe {
                scatto_rt_map_insert_unique(
                    roots[0] as *const u8,
                    descriptor_ptr,
                    KEY_KIND_STRING,
                    roots[index + 1],
                    (&mut value as *mut i64).cast(),
                )
            } as usize;
        }

        scatto_rt_gc_collect();
        scatto_rt_gc_stress(0);
        let map = roots[0] as *const u8;
        for index in 0..COUNT {
            let address = unsafe { scatto_rt_map_get(map, KEY_KIND_STRING, roots[index + 1]) };
            assert!(!address.is_null(), "missing managed key {index}");
            assert_eq!(
                unsafe { ptr::read_unaligned(address as *const i64) },
                index as i64 * 13
            );
        }

        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }
}
