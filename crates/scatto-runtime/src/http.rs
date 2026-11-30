//! Runtime-owned values and lazy tasks for the compiler-recognised `std.http`
//! surface (M4.3a).

use std::collections::BTreeMap;
use std::ptr;
use std::slice;
use std::sync::{Mutex, MutexGuard};

use scatto_abi as abi;

const MAX_HTTP_REQUESTS: usize = 4_096;
const MAX_HTTP_RESPONSES: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestMode {
    Get,
    BodyBytes { max_bytes: usize },
    BodyText { max_bytes: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Outcome {
    error: Option<u32>,
    status: u16,
    body: Vec<u8>,
}

impl Outcome {
    fn failure(error: u32) -> Self {
        Self {
            error: Some(error),
            status: 0,
            body: Vec::new(),
        }
    }
}

#[derive(Debug)]
struct RequestRecord {
    handle: i64,
    generation: u32,
    mode: RequestMode,
    outcome: Option<Outcome>,
}

#[derive(Debug)]
struct ResponseRecord {
    generation: u32,
    status: u16,
    body: Vec<u8>,
}

#[derive(Debug, Default)]
struct HttpState {
    next_request_id: u64,
    requests: BTreeMap<u64, RequestRecord>,
    responses: Vec<Option<ResponseRecord>>,
    response_generations: Vec<u32>,
}

static HTTP_STATE: Mutex<HttpState> = Mutex::new(HttpState {
    next_request_id: 1,
    requests: BTreeMap::new(),
    responses: Vec::new(),
    response_generations: Vec::new(),
});

fn http_state() -> MutexGuard<'static, HttpState> {
    HTTP_STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn handle_parts(handle: i64) -> Option<(usize, u32)> {
    if handle <= 0 {
        return None;
    }
    let raw = handle as u64;
    let slot = u32::try_from(raw & 0xffff_ffff).ok()?;
    let generation = u32::try_from(raw >> 32).ok()?;
    if slot == 0 || generation == 0 {
        return None;
    }
    Some((slot as usize - 1, generation))
}

fn allocate_request(mode: RequestMode, outcome: Option<Outcome>) -> Option<u64> {
    let mut state = http_state();
    if state.requests.len() >= MAX_HTTP_REQUESTS {
        return None;
    }
    for _ in 0..=MAX_HTTP_REQUESTS {
        let id = state.next_request_id;
        state.next_request_id = state.next_request_id.wrapping_add(1).max(1);
        if id == 0 || state.requests.contains_key(&id) {
            continue;
        }
        state.requests.insert(
            id,
            RequestRecord {
                handle: 0,
                generation: 0,
                mode,
                outcome,
            },
        );
        return Some(id);
    }
    None
}

fn attach_request(id: u64, handle: i64) {
    let mut state = http_state();
    if let Some(record) = state.requests.get_mut(&id) {
        record.handle = handle;
        record.generation = handle_parts(handle).map_or(0, |(_, generation)| generation);
    }
}

fn request_target(id: u64) -> Option<(i64, u32)> {
    let state = http_state();
    let record = state.requests.get(&id)?;
    (record.handle != 0 && record.generation != 0).then_some((record.handle, record.generation))
}

fn complete_request(id: u64, outcome: Outcome) -> Option<(i64, u32)> {
    let mut state = http_state();
    let record = state.requests.get_mut(&id)?;
    if record.outcome.is_some() || record.handle == 0 || record.generation == 0 {
        return None;
    }
    record.outcome = Some(outcome);
    Some((record.handle, record.generation))
}

enum PollRecord {
    Pending,
    Ready(RequestMode, Outcome),
    Missing,
}

fn take_completed_request(id: u64) -> PollRecord {
    let mut state = http_state();
    let Some(record) = state.requests.get(&id) else {
        return PollRecord::Missing;
    };
    if record.outcome.is_none() {
        return PollRecord::Pending;
    }
    let Some(record) = state.requests.remove(&id) else {
        return PollRecord::Missing;
    };
    PollRecord::Ready(record.mode, record.outcome.expect("checked outcome"))
}

pub(crate) fn release_request(id: u64) {
    http_state().requests.remove(&id);
}

fn allocate_response(status: u16, body: Vec<u8>) -> Option<i64> {
    let mut state = http_state();
    if state.responses.len() >= MAX_HTTP_RESPONSES && state.responses.iter().all(Option::is_some) {
        return None;
    }
    let index = state
        .responses
        .iter()
        .position(Option::is_none)
        .unwrap_or_else(|| {
            state.responses.push(None);
            state.responses.len() - 1
        });
    let generation = state
        .response_generations
        .get(index)
        .copied()
        .unwrap_or(0)
        .wrapping_add(1)
        .max(1);
    if index == state.response_generations.len() {
        state.response_generations.push(generation);
    } else {
        state.response_generations[index] = generation;
    }
    state.responses[index] = Some(ResponseRecord {
        generation,
        status,
        body,
    });
    let slot = u32::try_from(index).ok()?.checked_add(1)?;
    Some((i64::from(generation) << 32) | i64::from(slot))
}

fn take_response(handle: i64) -> Option<(u16, Vec<u8>)> {
    let (index, generation) = handle_parts(handle)?;
    let mut state = http_state();
    let record = state.responses.get(index)?.as_ref()?;
    if record.generation != generation {
        return None;
    }
    let record = state.responses[index].take()?;
    Some((record.status, record.body))
}

fn write_error_result(payload: *mut u8, error: u32) {
    // SAFETY: the task payload is the compiler-declared 24-byte HTTP payload.
    unsafe {
        ptr::write_bytes(payload, 0, abi::HTTP_RESULT_SIZE);
        ptr::write_unaligned(
            payload.add(abi::HTTP_RESULT_TAG_OFFSET) as *mut u32,
            abi::HTTP_RESULT_ERR,
        );
        ptr::write_unaligned(
            payload.add(abi::HTTP_RESULT_PAYLOAD_OFFSET) as *mut u32,
            error,
        );
    }
}

fn write_ok_scalar(payload: *mut u8, value: i64) {
    // SAFETY: the task payload is the compiler-declared 24-byte HTTP payload.
    unsafe {
        ptr::write_bytes(payload, 0, abi::HTTP_RESULT_SIZE);
        ptr::write_unaligned(
            payload.add(abi::HTTP_RESULT_TAG_OFFSET) as *mut u32,
            abi::HTTP_RESULT_OK,
        );
        ptr::write_unaligned(
            payload.add(abi::HTTP_RESULT_PAYLOAD_OFFSET) as *mut i64,
            value,
        );
    }
}

extern "C" fn http_task_poll(payload: *mut u8) -> i32 {
    if payload.is_null() {
        return abi::TASK_STATUS_FAILURE;
    }
    // SAFETY: the runtime copied the compiler-declared HTTP payload before the
    // poll and keeps it alive for the duration of this call.
    let request_id =
        unsafe { ptr::read_unaligned(payload.add(abi::HTTP_TASK_REQUEST_ID_OFFSET) as *const u64) };
    match take_completed_request(request_id) {
        PollRecord::Pending => abi::TASK_STATUS_PENDING,
        PollRecord::Missing => {
            write_error_result(payload, abi::HTTP_ERROR_PROTOCOL);
            abi::TASK_STATUS_READY
        }
        PollRecord::Ready(mode, outcome) => {
            let Some(error) = outcome.error else {
                match mode {
                    RequestMode::Get => {
                        let Some(response) = allocate_response(outcome.status, outcome.body) else {
                            return abi::TASK_STATUS_FAILURE;
                        };
                        write_ok_scalar(payload, response);
                        return abi::TASK_STATUS_READY;
                    }
                    RequestMode::BodyBytes { .. } => {
                        let bytes = crate::alloc_text(crate::OBJECT_KIND_BYTES, &outcome.body);
                        write_ok_scalar(
                            payload,
                            i64::try_from(bytes).unwrap_or_else(|_| {
                                crate::runtime_failure(
                                    "scatto runtime: managed Bytes handle exceeds Int\n",
                                )
                            }),
                        );
                        return abi::TASK_STATUS_READY;
                    }
                    RequestMode::BodyText { .. } => {
                        let Ok(text) = std::str::from_utf8(&outcome.body) else {
                            write_error_result(payload, abi::HTTP_ERROR_INVALID_UTF8);
                            return abi::TASK_STATUS_READY;
                        };
                        let string = crate::alloc_text(crate::OBJECT_KIND_STRING, text.as_bytes());
                        write_ok_scalar(
                            payload,
                            i64::try_from(string).unwrap_or_else(|_| {
                                crate::runtime_failure(
                                    "scatto runtime: managed String handle exceeds Int\n",
                                )
                            }),
                        );
                        return abi::TASK_STATUS_READY;
                    }
                }
            };
            write_error_result(payload, error);
            abi::TASK_STATUS_READY
        }
    }
}

const HTTP_OPTIONS: [u8; abi::HTTP_OPTIONS_SIZE] = {
    let mut options = [0u8; abi::HTTP_OPTIONS_SIZE];
    let timeout = abi::HTTP_DEFAULT_TIMEOUT_MS.to_le_bytes();
    let redirects = abi::HTTP_DEFAULT_MAX_REDIRECTS.to_le_bytes();
    let body = abi::HTTP_DEFAULT_MAX_BODY_BYTES.to_le_bytes();
    let mut index = 0;
    while index < timeout.len() {
        options[abi::HTTP_OPTIONS_TIMEOUT_OFFSET + index] = timeout[index];
        index += 1;
    }
    index = 0;
    while index < redirects.len() {
        options[abi::HTTP_OPTIONS_REDIRECTS_OFFSET + index] = redirects[index];
        index += 1;
    }
    index = 0;
    while index < body.len() {
        options[abi::HTTP_OPTIONS_BODY_LIMIT_OFFSET + index] = body[index];
        index += 1;
    }
    options
};

fn options_from_managed(value: i64) -> Option<(u64, u32, u32)> {
    if value <= 0 {
        return None;
    }
    // SAFETY: checked programs can produce this value only through
    // `http.defaults`, which creates a managed Bytes object.
    let bytes = crate::validate_text_object(value as usize, crate::OBJECT_KIND_BYTES);
    if bytes.len() != abi::HTTP_OPTIONS_SIZE {
        return None;
    }
    let timeout = u64::from_le_bytes(
        bytes[abi::HTTP_OPTIONS_TIMEOUT_OFFSET..abi::HTTP_OPTIONS_TIMEOUT_OFFSET + 8]
            .try_into()
            .ok()?,
    );
    let redirects = u32::from_le_bytes(
        bytes[abi::HTTP_OPTIONS_REDIRECTS_OFFSET..abi::HTTP_OPTIONS_REDIRECTS_OFFSET + 4]
            .try_into()
            .ok()?,
    );
    let body = u32::from_le_bytes(
        bytes[abi::HTTP_OPTIONS_BODY_LIMIT_OFFSET..abi::HTTP_OPTIONS_BODY_LIMIT_OFFSET + 4]
            .try_into()
            .ok()?,
    );
    Some((timeout, redirects, body))
}

fn managed_string(value: i64) -> Option<Vec<u8>> {
    if value <= 0 {
        return None;
    }
    // SAFETY: checked programs pass a managed String at this boundary.
    let bytes = crate::validate_text_object(value as usize, crate::OBJECT_KIND_STRING);
    if bytes.len() > abi::HTTP_MAX_URL_BYTES {
        return None;
    }
    Some(bytes.to_vec())
}

fn submit_error(error: i32) -> u32 {
    match error {
        abi::HTTP_SUBMIT_INVALID_URL => abi::HTTP_ERROR_INVALID_URL,
        abi::HTTP_SUBMIT_DENIED => abi::HTTP_ERROR_DENIED,
        abi::HTTP_SUBMIT_DNS => abi::HTTP_ERROR_DNS,
        abi::HTTP_SUBMIT_CONNECT => abi::HTTP_ERROR_CONNECT,
        abi::HTTP_SUBMIT_TLS => abi::HTTP_ERROR_TLS,
        abi::HTTP_SUBMIT_TIMEOUT => abi::HTTP_ERROR_TIMEOUT,
        abi::HTTP_SUBMIT_BODY_LIMIT => abi::HTTP_ERROR_BODY_LIMIT,
        abi::HTTP_SUBMIT_INVALID_UTF8 => abi::HTTP_ERROR_INVALID_UTF8,
        abi::HTTP_SUBMIT_CANCELLED => abi::HTTP_ERROR_CANCELLED,
        _ => abi::HTTP_ERROR_PROTOCOL,
    }
}

type AdapterComplete = unsafe extern "C" fn(u64, u32, u32, *const u8, usize) -> i32;

fn signal_ready(id: u64) {
    if let Some((handle, generation)) = request_target(id) {
        let _ = crate::task::scatto_rt_reactor_post(handle, generation, abi::HTTP_COMPLETION_OK);
    }
}

fn immediate_failure(id: u64, error: u32) {
    let _ = complete_request(id, Outcome::failure(error));
    signal_ready(id);
}

fn create_payload(request_id: u64) -> [u8; abi::HTTP_TASK_PAYLOAD_SIZE] {
    let mut payload = [0u8; abi::HTTP_TASK_PAYLOAD_SIZE];
    payload[abi::HTTP_TASK_REQUEST_ID_OFFSET..].copy_from_slice(&request_id.to_ne_bytes());
    payload
}

#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_http_defaults() -> i64 {
    crate::worker::claim_managed_thread();
    crate::alloc_text(crate::OBJECT_KIND_BYTES, &HTTP_OPTIONS) as i64
}

#[unsafe(no_mangle)]
/// Creates the lazy `std.http.get` task.
///
/// # Safety
///
/// `root_descriptor` must be the compiler descriptor for the 24-byte HTTP
/// payload, and `submit` a valid adapter callback with the ABI declared in
/// `scatto-abi`.
pub unsafe extern "C" fn scatto_rt_http_get_task(
    url: i64,
    options: i64,
    submit: usize,
    root_descriptor: usize,
) -> i64 {
    crate::worker::claim_managed_thread();
    let Some(id) = allocate_request(RequestMode::Get, None) else {
        return 0;
    };
    let payload = create_payload(id);
    // SAFETY: the caller supplies the compiler-generated descriptor and a
    // payload that matches it exactly.
    let task = unsafe {
        crate::task::task_new_with_context(
            http_task_poll as *const () as usize,
            payload.as_ptr(),
            payload.len(),
            8,
            root_descriptor,
            Some(id),
            true,
        )
    };
    if task == 0 {
        release_request(id);
        return 0;
    }
    attach_request(id, task);

    let Some(url_bytes) = managed_string(url) else {
        immediate_failure(id, abi::HTTP_ERROR_INVALID_URL);
        return task;
    };
    let Some((timeout_ms, max_redirects, max_body_bytes)) = options_from_managed(options) else {
        immediate_failure(id, abi::HTTP_ERROR_INVALID_URL);
        return task;
    };
    if submit == 0 {
        immediate_failure(id, abi::HTTP_ERROR_PROTOCOL);
        return task;
    }
    // SAFETY: the function pointer is supplied by generated code and uses the
    // adapter ABI. The adapter copies the URL before returning.
    let submit: unsafe extern "C" fn(u64, *const u8, usize, u64, u32, usize, usize) -> i32 =
        unsafe { std::mem::transmute(submit) };
    let complete = scatto_rt_http_complete as AdapterComplete as usize;
    let result = unsafe {
        submit(
            id,
            url_bytes.as_ptr(),
            url_bytes.len(),
            timeout_ms,
            max_redirects,
            usize::try_from(max_body_bytes).unwrap_or(usize::MAX),
            complete,
        )
    };
    if result != abi::HTTP_SUBMIT_OK {
        immediate_failure(id, submit_error(result));
    }
    task
}

#[unsafe(no_mangle)]
/// Creates a lazy body task and consumes the response handle immediately.
pub extern "C" fn scatto_rt_http_body_task(
    response: i64,
    max_bytes: i64,
    mode: u32,
    root_descriptor: usize,
) -> i64 {
    crate::worker::claim_managed_thread();
    let request_mode = match mode {
        abi::HTTP_BODY_MODE_BYTES => RequestMode::BodyBytes {
            max_bytes: usize::try_from(max_bytes).unwrap_or(0),
        },
        abi::HTTP_BODY_MODE_TEXT => RequestMode::BodyText {
            max_bytes: usize::try_from(max_bytes).unwrap_or(0),
        },
        _ => {
            return 0;
        }
    };
    let outcome = match take_response(response) {
        None => Outcome::failure(abi::HTTP_ERROR_PROTOCOL),
        Some((_, _body)) if max_bytes < 0 || max_bytes as u64 > abi::HTTP_MAX_BODY_BYTES as u64 => {
            Outcome::failure(abi::HTTP_ERROR_BODY_LIMIT)
        }
        Some((_, body)) if body.len() > usize::try_from(max_bytes).unwrap_or(usize::MAX) => {
            Outcome::failure(abi::HTTP_ERROR_BODY_LIMIT)
        }
        Some((status, body)) if mode == abi::HTTP_BODY_MODE_TEXT => {
            if std::str::from_utf8(&body).is_err() {
                Outcome::failure(abi::HTTP_ERROR_INVALID_UTF8)
            } else {
                Outcome {
                    error: None,
                    status,
                    body,
                }
            }
        }
        Some((status, body)) => Outcome {
            error: None,
            status,
            body,
        },
    };
    let Some(id) = allocate_request(request_mode, Some(outcome)) else {
        return 0;
    };
    let payload = create_payload(id);
    let task = unsafe {
        crate::task::task_new_with_context(
            http_task_poll as *const () as usize,
            payload.as_ptr(),
            payload.len(),
            8,
            root_descriptor,
            Some(id),
            true,
        )
    };
    if task == 0 {
        release_request(id);
        return 0;
    }
    attach_request(id, task);
    task
}

#[unsafe(no_mangle)]
/// Consumes one response handle. Returns 0 on success and 1 for a stale handle.
pub extern "C" fn scatto_rt_http_close(response: i64) -> i32 {
    i32::from(take_response(response).is_none())
}

#[unsafe(no_mangle)]
/// Stores one adapter completion and wakes the owning task.
///
/// `error` is `HTTP_COMPLETION_OK` for a successful response or one of the
/// closed `HttpError` tags. The body is copied before this function returns.
pub extern "C" fn scatto_rt_http_complete(
    request_id: u64,
    error: u32,
    http_status: u32,
    body: *const u8,
    body_len: usize,
) -> i32 {
    if error != abi::HTTP_COMPLETION_OK && error > abi::HTTP_ERROR_CANCELLED {
        return 2;
    }
    if body_len > abi::HTTP_MAX_BODY_BYTES || (body_len != 0 && body.is_null()) {
        return 2;
    }
    // SAFETY: the adapter owns a readable body buffer for `body_len` bytes and
    // promises not to mutate or free it until this callback returns.
    let body = if body_len == 0 {
        Vec::new()
    } else {
        unsafe { slice::from_raw_parts(body, body_len) }.to_vec()
    };
    let outcome = if error == abi::HTTP_COMPLETION_OK {
        let Ok(status) = u16::try_from(http_status) else {
            return 2;
        };
        Outcome {
            error: None,
            status,
            body,
        }
    } else {
        Outcome {
            error: Some(error),
            status: 0,
            body: Vec::new(),
        }
    };
    let Some((handle, generation)) = complete_request(request_id, outcome) else {
        return 1;
    };
    match crate::task::scatto_rt_reactor_post(handle, generation, error) {
        0 => 0,
        _ => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::{
        TASK_STATUS_READY, scatto_rt_reactor_drain, scatto_rt_task_await, scatto_rt_task_cancel,
    };

    fn test_lock() -> crate::tests::TestGuard {
        crate::tests::test_lock()
    }

    unsafe extern "C" fn complete_ok(
        request_id: u64,
        _url: *const u8,
        _url_len: usize,
        _timeout: u64,
        _redirects: u32,
        _body_limit: usize,
        complete: usize,
    ) -> i32 {
        let complete: AdapterComplete = unsafe { std::mem::transmute(complete) };
        unsafe {
            complete(
                request_id,
                abi::HTTP_COMPLETION_OK,
                200,
                b"hello".as_ptr(),
                5,
            )
        }
    }

    unsafe extern "C" fn complete_timeout(
        request_id: u64,
        _url: *const u8,
        _url_len: usize,
        _timeout: u64,
        _redirects: u32,
        _body_limit: usize,
        complete: usize,
    ) -> i32 {
        let complete: AdapterComplete = unsafe { std::mem::transmute(complete) };
        unsafe { complete(request_id, abi::HTTP_ERROR_TIMEOUT, 0, ptr::null(), 0) }
    }

    fn managed(text: &[u8]) -> i64 {
        crate::worker::claim_managed_thread();
        crate::alloc_text(crate::OBJECT_KIND_STRING, text) as i64
    }

    fn options() -> i64 {
        scatto_rt_http_defaults()
    }

    #[test]
    fn get_task_completes_through_the_reactor_and_close_consumes_it() {
        let _guard = test_lock();
        let task = unsafe {
            scatto_rt_http_get_task(
                managed(b"https://example.com/"),
                options(),
                complete_ok as *const () as usize,
                0,
            )
        };
        assert_ne!(task, 0);
        let mut result = [0u64; 2];
        let status = unsafe {
            scatto_rt_task_await(task, result.as_mut_ptr().cast(), 0, abi::HTTP_RESULT_SIZE)
        };
        assert_eq!(status, TASK_STATUS_READY);
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) },
            abi::HTTP_RESULT_OK
        );
        let response = unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const i64) };
        assert_eq!(scatto_rt_http_close(response), 0);
        assert_eq!(scatto_rt_http_close(response), 1);
    }

    #[test]
    fn timeout_is_reported_as_the_closed_error_tag() {
        let _guard = test_lock();
        let task = unsafe {
            scatto_rt_http_get_task(
                managed(b"https://example.com/"),
                options(),
                complete_timeout as *const () as usize,
                0,
            )
        };
        let mut result = [0u64; 2];
        let status = unsafe {
            scatto_rt_task_await(task, result.as_mut_ptr().cast(), 0, abi::HTTP_RESULT_SIZE)
        };
        assert_eq!(status, TASK_STATUS_READY);
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) },
            abi::HTTP_RESULT_ERR
        );
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const u32) },
            abi::HTTP_ERROR_TIMEOUT
        );
    }

    #[test]
    fn cancelling_a_waiting_http_task_releases_its_request_state() {
        let _guard = test_lock();
        unsafe extern "C" fn never_complete(
            _: u64,
            _: *const u8,
            _: usize,
            _: u64,
            _: u32,
            _: usize,
            _: usize,
        ) -> i32 {
            abi::HTTP_SUBMIT_OK
        }
        let task = unsafe {
            scatto_rt_http_get_task(
                managed(b"https://example.com/"),
                options(),
                never_complete as *const () as usize,
                0,
            )
        };
        assert_ne!(task, 0);
        assert_eq!(scatto_rt_task_cancel(task), 0);
        assert_eq!(scatto_rt_reactor_drain(), 0);
        assert_eq!(http_state().requests.len(), 0);
    }

    #[test]
    fn body_tasks_consume_the_response_and_enforce_limits_and_utf8() {
        let _guard = test_lock();
        let response = allocate_response(200, b"hello".to_vec()).expect("response handle");
        let task = scatto_rt_http_body_task(response, 5, abi::HTTP_BODY_MODE_BYTES, 0);
        assert_ne!(task, 0);
        let mut result = [0u64; 2];
        assert_eq!(
            unsafe {
                scatto_rt_task_await(task, result.as_mut_ptr().cast(), 0, abi::HTTP_RESULT_SIZE)
            },
            TASK_STATUS_READY
        );
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) },
            abi::HTTP_RESULT_OK
        );
        let bytes = unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const usize) };
        assert_eq!(crate::object_bytes(bytes), b"hello");
        assert_eq!(scatto_rt_http_close(response), 1);

        let invalid = allocate_response(200, vec![0xff]).expect("invalid UTF-8 response");
        let task = scatto_rt_http_body_task(invalid, 8, abi::HTTP_BODY_MODE_TEXT, 0);
        let mut result = [0u64; 2];
        assert_eq!(
            unsafe {
                scatto_rt_task_await(task, result.as_mut_ptr().cast(), 0, abi::HTTP_RESULT_SIZE)
            },
            TASK_STATUS_READY
        );
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const u32) },
            abi::HTTP_ERROR_INVALID_UTF8
        );

        let limited = allocate_response(200, b"too long".to_vec()).expect("limited response");
        let task = scatto_rt_http_body_task(limited, 2, abi::HTTP_BODY_MODE_BYTES, 0);
        let mut result = [0u64; 2];
        assert_eq!(
            unsafe {
                scatto_rt_task_await(task, result.as_mut_ptr().cast(), 0, abi::HTTP_RESULT_SIZE)
            },
            TASK_STATUS_READY
        );
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const u32) },
            abi::HTTP_ERROR_BODY_LIMIT
        );
    }
}
