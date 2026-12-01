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
    let format = abi::HTTP_OPTIONS_FORMAT_VERSION.to_le_bytes();
    index = 0;
    while index < format.len() {
        options[abi::HTTP_OPTIONS_FORMAT_OFFSET + index] = format[index];
        index += 1;
    }
    options
};

struct ParsedOptions {
    timeout_ms: u64,
    max_redirects: u32,
    max_body_bytes: u32,
    header_records: &'static [u8],
}

#[derive(Clone, Copy, Debug)]
enum OptionsError {
    Invalid,
    Protocol,
}

fn options_from_managed(value: i64) -> Result<ParsedOptions, OptionsError> {
    if value <= 0 {
        return Err(OptionsError::Invalid);
    }
    // SAFETY: checked programs produce this value only through the HTTP
    // constructors, which allocate a managed Bytes object.
    let bytes = crate::validate_text_object(value as usize, crate::OBJECT_KIND_BYTES);
    if bytes.len() < abi::HTTP_OPTIONS_SIZE {
        return Err(OptionsError::Invalid);
    }
    let format = u32::from_le_bytes(
        bytes[abi::HTTP_OPTIONS_FORMAT_OFFSET..abi::HTTP_OPTIONS_FORMAT_OFFSET + 4]
            .try_into()
            .map_err(|_| OptionsError::Invalid)?,
    );
    let flags = u32::from_le_bytes(
        bytes[abi::HTTP_OPTIONS_FLAGS_OFFSET..abi::HTTP_OPTIONS_FLAGS_OFFSET + 4]
            .try_into()
            .map_err(|_| OptionsError::Invalid)?,
    );
    if format != abi::HTTP_OPTIONS_FORMAT_VERSION {
        return Err(OptionsError::Invalid);
    }
    if flags == abi::HTTP_OPTIONS_INVALID {
        return Err(OptionsError::Protocol);
    }
    if flags != abi::HTTP_OPTIONS_VALID {
        return Err(OptionsError::Invalid);
    }
    let timeout = u64::from_le_bytes(
        bytes[abi::HTTP_OPTIONS_TIMEOUT_OFFSET..abi::HTTP_OPTIONS_TIMEOUT_OFFSET + 8]
            .try_into()
            .map_err(|_| OptionsError::Invalid)?,
    );
    let redirects = u32::from_le_bytes(
        bytes[abi::HTTP_OPTIONS_REDIRECTS_OFFSET..abi::HTTP_OPTIONS_REDIRECTS_OFFSET + 4]
            .try_into()
            .map_err(|_| OptionsError::Invalid)?,
    );
    let body = u32::from_le_bytes(
        bytes[abi::HTTP_OPTIONS_BODY_LIMIT_OFFSET..abi::HTTP_OPTIONS_BODY_LIMIT_OFFSET + 4]
            .try_into()
            .map_err(|_| OptionsError::Invalid)?,
    );
    let header_count = u32::from_le_bytes(
        bytes[abi::HTTP_OPTIONS_HEADER_COUNT_OFFSET..abi::HTTP_OPTIONS_HEADER_COUNT_OFFSET + 4]
            .try_into()
            .map_err(|_| OptionsError::Invalid)?,
    ) as usize;
    if header_count > abi::HTTP_MAX_REQUEST_HEADERS {
        return Err(OptionsError::Protocol);
    }
    let header_records = &bytes[abi::HTTP_OPTIONS_SIZE..];
    let mut cursor = 0usize;
    for _ in 0..header_count {
        let (name, value, next) =
            parse_header_record(header_records, cursor).ok_or(OptionsError::Protocol)?;
        if !valid_header_name(name) || !valid_header_value(value) {
            return Err(OptionsError::Protocol);
        }
        cursor = next;
    }
    if cursor != header_records.len() {
        return Err(OptionsError::Protocol);
    }
    Ok(ParsedOptions {
        timeout_ms: timeout,
        max_redirects: redirects,
        max_body_bytes: body,
        header_records,
    })
}

fn parse_header_record(bytes: &[u8], cursor: usize) -> Option<(&[u8], &[u8], usize)> {
    let name_len = u32::from_le_bytes(bytes.get(cursor..cursor + 4)?.try_into().ok()?) as usize;
    let value_len =
        u32::from_le_bytes(bytes.get(cursor + 4..cursor + 8)?.try_into().ok()?) as usize;
    let name_start = cursor.checked_add(8)?;
    let value_start = name_start.checked_add(name_len)?;
    let next = value_start.checked_add(value_len)?;
    Some((
        bytes.get(name_start..value_start)?,
        bytes.get(value_start..next)?,
        next,
    ))
}

fn valid_header_name(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= abi::HTTP_MAX_HEADER_NAME_BYTES
        && !is_forbidden_header_name(name)
        && name.iter().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn is_forbidden_header_name(name: &[u8]) -> bool {
    [
        b"connection".as_slice(),
        b"content-length",
        b"host",
        b"keep-alive",
        b"proxy-authenticate",
        b"proxy-authorization",
        b"te",
        b"trailer",
        b"transfer-encoding",
        b"upgrade",
    ]
    .iter()
    .any(|forbidden| name.eq_ignore_ascii_case(forbidden))
}

fn valid_header_value(value: &[u8]) -> bool {
    value.len() <= abi::HTTP_MAX_HEADER_VALUE_BYTES
        && value
            .iter()
            .all(|byte| *byte == b'\t' || (0x20..=0x7e).contains(byte))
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

struct ManagedRootGuard {
    active: bool,
    _entries: Vec<crate::RootEntry>,
}

impl ManagedRootGuard {
    fn new(mut entries: Vec<crate::RootEntry>) -> Self {
        if entries.is_empty() {
            return Self {
                active: false,
                _entries: entries,
            };
        }
        // SAFETY: the vector storage remains alive until the matching pop in
        // `Drop`, and each entry points at a live managed-pointer slot.
        unsafe { crate::scatto_rt_roots_push(entries.as_mut_ptr(), entries.len()) };
        Self {
            active: true,
            _entries: entries,
        }
    }
}

impl Drop for ManagedRootGuard {
    fn drop(&mut self) {
        if self.active {
            crate::scatto_rt_roots_pop();
        }
    }
}

fn managed_root(address: &mut usize) -> crate::RootEntry {
    crate::RootEntry {
        address: address as *mut usize as usize,
        descriptor: &crate::POINTER_ROOT_DESCRIPTOR as *const _ as usize,
    }
}

fn write_http_result(output: *mut u8, result: Result<i64, u32>) {
    if output.is_null() {
        crate::runtime_failure("scatto runtime: null http options result storage\n");
    }
    // SAFETY: generated callers reserve `HTTP_RESULT_SIZE` bytes.
    unsafe { ptr::write_bytes(output, 0, abi::HTTP_RESULT_SIZE) };
    match result {
        Ok(value) => {
            // SAFETY: `output` points at the documented result slot.
            unsafe {
                ptr::write_unaligned(
                    output.add(abi::HTTP_RESULT_TAG_OFFSET) as *mut u32,
                    abi::HTTP_RESULT_OK.to_le(),
                )
            };
            // SAFETY: the payload begins at offset 8 in the same slot.
            unsafe {
                ptr::write_unaligned(
                    output.add(abi::HTTP_RESULT_PAYLOAD_OFFSET) as *mut i64,
                    value.to_le(),
                )
            };
        }
        Err(error) => {
            // SAFETY: `output` points at the documented result slot.
            unsafe {
                ptr::write_unaligned(
                    output.add(abi::HTTP_RESULT_TAG_OFFSET) as *mut u32,
                    abi::HTTP_RESULT_ERR.to_le(),
                )
            };
            // SAFETY: the error tag occupies the payload's first four bytes.
            unsafe {
                ptr::write_unaligned(
                    output.add(abi::HTTP_RESULT_PAYLOAD_OFFSET) as *mut u32,
                    error.to_le(),
                )
            };
        }
    }
}

fn session_options_payload(
    max_idle_connections: i64,
    max_idle_connections_per_host: i64,
    max_idle_age_ms: i64,
    cookie_jar: i64,
) -> Result<Vec<u8>, u32> {
    let max_idle_connections =
        u32::try_from(max_idle_connections).map_err(|_| abi::HTTP_ERROR_PROTOCOL)?;
    let max_idle_connections_per_host =
        u32::try_from(max_idle_connections_per_host).map_err(|_| abi::HTTP_ERROR_PROTOCOL)?;
    let max_idle_age_ms = u32::try_from(max_idle_age_ms).map_err(|_| abi::HTTP_ERROR_PROTOCOL)?;
    let cookie_jar = match cookie_jar {
        0 => 0u32,
        1 => 1u32,
        _ => return Err(abi::HTTP_ERROR_PROTOCOL),
    };
    if max_idle_connections > abi::HTTP_SESSION_MAX_IDLE_CONNECTIONS_CAP
        || max_idle_connections_per_host > abi::HTTP_SESSION_MAX_IDLE_CONNECTIONS_PER_HOST_CAP
        || !(abi::HTTP_SESSION_MIN_MAX_IDLE_AGE_MS..=abi::HTTP_SESSION_MAX_MAX_IDLE_AGE_MS)
            .contains(&max_idle_age_ms)
    {
        return Err(abi::HTTP_ERROR_PROTOCOL);
    }
    let mut payload = vec![0u8; abi::HTTP_SESSION_OPTIONS_SIZE];
    payload[abi::HTTP_SESSION_OPTIONS_FORMAT_OFFSET..abi::HTTP_SESSION_OPTIONS_FORMAT_OFFSET + 4]
        .copy_from_slice(&abi::HTTP_SESSION_OPTIONS_FORMAT_VERSION.to_le_bytes());
    payload[abi::HTTP_SESSION_OPTIONS_FLAGS_OFFSET..abi::HTTP_SESSION_OPTIONS_FLAGS_OFFSET + 4]
        .copy_from_slice(&abi::HTTP_SESSION_OPTIONS_VALID.to_le_bytes());
    payload[abi::HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_OFFSET
        ..abi::HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_OFFSET + 4]
        .copy_from_slice(&max_idle_connections.to_le_bytes());
    payload[abi::HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_PER_HOST_OFFSET
        ..abi::HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_PER_HOST_OFFSET + 4]
        .copy_from_slice(&max_idle_connections_per_host.to_le_bytes());
    payload[abi::HTTP_SESSION_OPTIONS_MAX_IDLE_AGE_OFFSET
        ..abi::HTTP_SESSION_OPTIONS_MAX_IDLE_AGE_OFFSET + 4]
        .copy_from_slice(&max_idle_age_ms.to_le_bytes());
    payload[abi::HTTP_SESSION_OPTIONS_COOKIE_JAR_OFFSET
        ..abi::HTTP_SESSION_OPTIONS_COOKIE_JAR_OFFSET + 4]
        .copy_from_slice(&cookie_jar.to_le_bytes());
    payload[abi::HTTP_SESSION_OPTIONS_ORIGIN_COUNT_OFFSET
        ..abi::HTTP_SESSION_OPTIONS_ORIGIN_COUNT_OFFSET + 4]
        .copy_from_slice(&0u32.to_le_bytes());
    Ok(payload)
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    bytes
        .get(offset..offset + 4)
        .and_then(|slice| slice.try_into().ok())
        .map(u32::from_le_bytes)
        .unwrap_or(0)
}

fn parse_session_options(bytes: &[u8]) -> Result<(Vec<u8>, u32), u32> {
    if bytes.len() < abi::HTTP_SESSION_OPTIONS_SIZE
        || bytes.len() > abi::HTTP_SESSION_MAX_PAYLOAD_BYTES
    {
        return Err(abi::HTTP_ERROR_PROTOCOL);
    }
    let format = read_u32(bytes, abi::HTTP_SESSION_OPTIONS_FORMAT_OFFSET);
    let flags = read_u32(bytes, abi::HTTP_SESSION_OPTIONS_FLAGS_OFFSET);
    let max_idle_connections =
        read_u32(bytes, abi::HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_OFFSET);
    let max_idle_connections_per_host = read_u32(
        bytes,
        abi::HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_PER_HOST_OFFSET,
    );
    let max_idle_age_ms = read_u32(bytes, abi::HTTP_SESSION_OPTIONS_MAX_IDLE_AGE_OFFSET);
    let cookie_jar = read_u32(bytes, abi::HTTP_SESSION_OPTIONS_COOKIE_JAR_OFFSET);
    let origin_count = read_u32(bytes, abi::HTTP_SESSION_OPTIONS_ORIGIN_COUNT_OFFSET) as usize;
    let reserved = read_u32(bytes, abi::HTTP_SESSION_OPTIONS_RESERVED_OFFSET);
    if format != abi::HTTP_SESSION_OPTIONS_FORMAT_VERSION
        || flags != abi::HTTP_SESSION_OPTIONS_VALID
        || reserved != 0
        || max_idle_connections > abi::HTTP_SESSION_MAX_IDLE_CONNECTIONS_CAP
        || max_idle_connections_per_host > abi::HTTP_SESSION_MAX_IDLE_CONNECTIONS_PER_HOST_CAP
        || !(abi::HTTP_SESSION_MIN_MAX_IDLE_AGE_MS..=abi::HTTP_SESSION_MAX_MAX_IDLE_AGE_MS)
            .contains(&max_idle_age_ms)
        || cookie_jar > 1
        || origin_count > abi::HTTP_SESSION_MAX_REDIRECT_ORIGINS
    {
        return Err(abi::HTTP_ERROR_PROTOCOL);
    }
    let mut cursor = abi::HTTP_SESSION_OPTIONS_SIZE;
    let mut origins: Vec<Vec<u8>> = Vec::with_capacity(origin_count);
    for _ in 0..origin_count {
        let length = bytes
            .get(cursor..cursor + 2)
            .and_then(|slice| slice.try_into().ok())
            .map(u16::from_le_bytes)
            .map(usize::from)
            .ok_or(abi::HTTP_ERROR_PROTOCOL)?;
        cursor += 2;
        let origin = bytes
            .get(cursor..cursor + length)
            .ok_or(abi::HTTP_ERROR_PROTOCOL)?;
        cursor += length;
        let canonical = canonical_origin(origin).map_err(|_| abi::HTTP_ERROR_PROTOCOL)?;
        if canonical.as_slice() != origin || origins.iter().any(|existing| existing == &canonical) {
            return Err(abi::HTTP_ERROR_PROTOCOL);
        }
        origins.push(canonical);
    }
    if cursor != bytes.len() {
        return Err(abi::HTTP_ERROR_PROTOCOL);
    }
    let mut payload = bytes.to_vec();
    payload[abi::HTTP_SESSION_OPTIONS_FLAGS_OFFSET..abi::HTTP_SESSION_OPTIONS_FLAGS_OFFSET + 4]
        .copy_from_slice(&abi::HTTP_SESSION_OPTIONS_VALID.to_le_bytes());
    Ok((payload, origin_count as u32))
}

fn canonical_origin(input: &[u8]) -> Result<Vec<u8>, ()> {
    if input.is_empty() || input.len() > abi::HTTP_SESSION_MAX_ORIGIN_BYTES {
        return Err(());
    }
    if input
        .iter()
        .any(|byte| !byte.is_ascii() || byte.is_ascii_control() || byte.is_ascii_whitespace())
    {
        return Err(());
    }
    if input.contains(&b'#') || input.contains(&b'?') {
        return Err(());
    }
    let rest = input
        .strip_prefix(b"https://")
        .or_else(|| {
            input
                .get(..8)
                .filter(|prefix| prefix.eq_ignore_ascii_case(b"https://"))
                .map(|_| &input[8..])
        })
        .ok_or(())?;
    let (authority, path) = match rest.iter().position(|byte| *byte == b'/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, &b""[..]),
    };
    if !path.is_empty() && path != b"/" {
        return Err(());
    }
    if authority.is_empty() || authority.contains(&b'@') || authority.contains(&b'*') {
        return Err(());
    }
    let (host, port) = if authority.first() == Some(&b'[') {
        let end = authority.iter().position(|byte| *byte == b']').ok_or(())?;
        let inner = &authority[1..end];
        let parsed = std::str::from_utf8(inner)
            .ok()
            .and_then(|text| text.parse::<std::net::Ipv6Addr>().ok())
            .ok_or(())?;
        let host = format!("[{parsed}]").into_bytes();
        let remainder = &authority[end + 1..];
        let port = if remainder.is_empty() {
            None
        } else {
            Some(remainder.strip_prefix(b":").ok_or(())?)
        };
        (host, port)
    } else {
        let colon = authority.iter().position(|byte| *byte == b':');
        let (host, port) = match colon {
            Some(index) if authority[index + 1..].contains(&b':') => return Err(()),
            Some(index) => (&authority[..index], Some(&authority[index + 1..])),
            None => (authority, None),
        };
        if !valid_dns_host(host) {
            return Err(());
        }
        (host.to_ascii_lowercase(), port)
    };
    let mut canonical = Vec::with_capacity(16 + host.len());
    canonical.extend_from_slice(b"https://");
    canonical.extend_from_slice(&host);
    if let Some(port) = port {
        if port.is_empty() || !port.iter().all(u8::is_ascii_digit) {
            return Err(());
        }
        let value: u32 = std::str::from_utf8(port)
            .map_err(|_| ())?
            .parse()
            .map_err(|_| ())?;
        if !(1..=65_535).contains(&value) {
            return Err(());
        }
        if value != 443 {
            canonical.push(b':');
            canonical.extend_from_slice(value.to_string().as_bytes());
        }
    }
    if canonical.len() > abi::HTTP_SESSION_MAX_ORIGIN_BYTES {
        return Err(());
    }
    Ok(canonical)
}

fn valid_dns_host(host: &[u8]) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    host.split(|byte| *byte == b'.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label.first() != Some(&b'-')
            && label.last() != Some(&b'-')
            && label
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_http_defaults() -> i64 {
    crate::worker::claim_managed_thread();
    crate::alloc_text(crate::OBJECT_KIND_BYTES, &HTTP_OPTIONS) as i64
}

#[unsafe(no_mangle)]
/// Creates one immutable `RequestOptions` value from explicit transport fields.
pub extern "C" fn scatto_rt_http_options(
    timeout_ms: i64,
    max_redirects: i64,
    max_body_bytes: i64,
) -> i64 {
    crate::worker::claim_managed_thread();
    let valid = timeout_ms > 0
        && (0..=i64::from(u32::MAX)).contains(&max_redirects)
        && (0..=i64::from(u32::MAX)).contains(&max_body_bytes);
    let mut options = [0u8; abi::HTTP_OPTIONS_SIZE];
    options[abi::HTTP_OPTIONS_TIMEOUT_OFFSET..abi::HTTP_OPTIONS_TIMEOUT_OFFSET + 8]
        .copy_from_slice(&(if valid { timeout_ms as u64 } else { 0 }).to_le_bytes());
    if valid {
        options[abi::HTTP_OPTIONS_REDIRECTS_OFFSET..abi::HTTP_OPTIONS_REDIRECTS_OFFSET + 4]
            .copy_from_slice(&(max_redirects as u32).to_le_bytes());
        options[abi::HTTP_OPTIONS_BODY_LIMIT_OFFSET..abi::HTTP_OPTIONS_BODY_LIMIT_OFFSET + 4]
            .copy_from_slice(&(max_body_bytes as u32).to_le_bytes());
    }
    options[abi::HTTP_OPTIONS_FORMAT_OFFSET..abi::HTTP_OPTIONS_FORMAT_OFFSET + 4]
        .copy_from_slice(&abi::HTTP_OPTIONS_FORMAT_VERSION.to_le_bytes());
    crate::alloc_text(crate::OBJECT_KIND_BYTES, &options) as i64
}

#[unsafe(no_mangle)]
/// Creates one immutable request header blob.
pub extern "C" fn scatto_rt_http_header(name: i64, value: i64) -> i64 {
    crate::worker::claim_managed_thread();
    let Some(name) = managed_string(name) else {
        return crate::alloc_text(crate::OBJECT_KIND_BYTES, &[]) as i64;
    };
    let Some(value) = managed_string(value) else {
        return crate::alloc_text(crate::OBJECT_KIND_BYTES, &[]) as i64;
    };
    if !valid_header_name(&name)
        || !valid_header_value(&value)
        || name.len() > u32::MAX as usize
        || value.len() > u32::MAX as usize
    {
        return crate::alloc_text(crate::OBJECT_KIND_BYTES, &[]) as i64;
    }
    let mut header = Vec::with_capacity(8 + name.len() + value.len());
    header.extend_from_slice(&(name.len() as u32).to_le_bytes());
    header.extend_from_slice(&(value.len() as u32).to_le_bytes());
    header.extend_from_slice(&name);
    header.extend_from_slice(&value);
    crate::alloc_text(crate::OBJECT_KIND_BYTES, &header) as i64
}

#[unsafe(no_mangle)]
/// Returns a new immutable options value with one header appended.
pub extern "C" fn scatto_rt_http_with_header(options: i64, header: i64) -> i64 {
    crate::worker::claim_managed_thread();
    let options_bytes = if options > 0 {
        crate::validate_text_object(options as usize, crate::OBJECT_KIND_BYTES)
    } else {
        &[]
    };
    let header_bytes = if header > 0 {
        crate::validate_text_object(header as usize, crate::OBJECT_KIND_BYTES)
    } else {
        &[]
    };
    let mut result = if options_bytes.len() >= abi::HTTP_OPTIONS_SIZE {
        options_bytes[..abi::HTTP_OPTIONS_SIZE].to_vec()
    } else {
        HTTP_OPTIONS.to_vec()
    };
    let mut invalid = options <= 0
        || options_bytes.len() < abi::HTTP_OPTIONS_SIZE
        || result[abi::HTTP_OPTIONS_FLAGS_OFFSET..abi::HTTP_OPTIONS_FLAGS_OFFSET + 4]
            == abi::HTTP_OPTIONS_INVALID.to_le_bytes();
    let format = u32::from_le_bytes(
        result[abi::HTTP_OPTIONS_FORMAT_OFFSET..abi::HTTP_OPTIONS_FORMAT_OFFSET + 4]
            .try_into()
            .unwrap_or([0; 4]),
    );
    let header_count = u32::from_le_bytes(
        result[abi::HTTP_OPTIONS_HEADER_COUNT_OFFSET..abi::HTTP_OPTIONS_HEADER_COUNT_OFFSET + 4]
            .try_into()
            .unwrap_or([0; 4]),
    ) as usize;
    invalid |= format != abi::HTTP_OPTIONS_FORMAT_VERSION;
    invalid |= header_count > abi::HTTP_MAX_REQUEST_HEADERS;
    let existing_records = if options_bytes.len() >= abi::HTTP_OPTIONS_SIZE
        && format == abi::HTTP_OPTIONS_FORMAT_VERSION
        && !invalid
    {
        &options_bytes[abi::HTTP_OPTIONS_SIZE..]
    } else {
        &[]
    };
    let valid_header = !header_bytes.is_empty()
        && parse_header_record(header_bytes, 0).is_some_and(|(name, value, next)| {
            next == header_bytes.len() && valid_header_name(name) && valid_header_value(value)
        });
    if invalid
        || !valid_header
        || header_count >= abi::HTTP_MAX_REQUEST_HEADERS
        || existing_records.len().saturating_add(header_bytes.len())
            > abi::HTTP_MAX_HEADER_TOTAL_BYTES
    {
        result[abi::HTTP_OPTIONS_FLAGS_OFFSET..abi::HTTP_OPTIONS_FLAGS_OFFSET + 4]
            .copy_from_slice(&abi::HTTP_OPTIONS_INVALID.to_le_bytes());
        result[abi::HTTP_OPTIONS_HEADER_COUNT_OFFSET..abi::HTTP_OPTIONS_HEADER_COUNT_OFFSET + 4]
            .copy_from_slice(&0u32.to_le_bytes());
        result.truncate(abi::HTTP_OPTIONS_SIZE);
        return crate::alloc_text(crate::OBJECT_KIND_BYTES, &result) as i64;
    }
    result.extend_from_slice(existing_records);
    result.extend_from_slice(header_bytes);
    result[abi::HTTP_OPTIONS_HEADER_COUNT_OFFSET..abi::HTTP_OPTIONS_HEADER_COUNT_OFFSET + 4]
        .copy_from_slice(&((header_count + 1) as u32).to_le_bytes());
    crate::alloc_text(crate::OBJECT_KIND_BYTES, &result) as i64
}

#[unsafe(no_mangle)]
/// Builds one immutable `SessionOptions` value, writing `Result` into `output`.
///
/// # Safety
///
/// `output` must point to at least `HTTP_RESULT_SIZE` writable bytes.
pub unsafe extern "C" fn scatto_rt_http_session_options(
    max_idle_connections: i64,
    max_idle_connections_per_host: i64,
    max_idle_age_ms: i64,
    cookie_jar: i64,
    output: *mut u8,
) -> i32 {
    crate::worker::claim_managed_thread();
    let result = session_options_payload(
        max_idle_connections,
        max_idle_connections_per_host,
        max_idle_age_ms,
        cookie_jar,
    )
    .map(|payload| crate::alloc_text(crate::OBJECT_KIND_BYTES, &payload) as i64);
    write_http_result(output, result);
    0
}

#[unsafe(no_mangle)]
/// Returns a new `SessionOptions` with one canonical redirect origin appended.
///
/// # Safety
///
/// `output` must point to at least `HTTP_RESULT_SIZE` writable bytes. Managed
/// handles are runtime-checked before access.
pub unsafe extern "C" fn scatto_rt_http_with_redirect_origin(
    options: i64,
    origin: i64,
    output: *mut u8,
) -> i32 {
    crate::worker::claim_managed_thread();
    let mut options_root = usize::try_from(options).unwrap_or(0);
    let mut origin_root = usize::try_from(origin).unwrap_or(0);
    let mut roots = Vec::new();
    if options > 0 {
        roots.push(managed_root(&mut options_root));
    }
    if origin > 0 {
        roots.push(managed_root(&mut origin_root));
    }
    let _roots = ManagedRootGuard::new(roots);
    let result = (|| {
        if options <= 0 {
            return Err(abi::HTTP_ERROR_PROTOCOL);
        }
        let options_bytes = crate::validate_text_object(options as usize, crate::OBJECT_KIND_BYTES);
        let (mut payload, origin_count) = parse_session_options(options_bytes)?;
        let origin_bytes = managed_string(origin).ok_or(abi::HTTP_ERROR_INVALID_URL)?;
        let canonical = canonical_origin(&origin_bytes).map_err(|_| abi::HTTP_ERROR_INVALID_URL)?;
        let count = origin_count as usize;
        let mut cursor = abi::HTTP_SESSION_OPTIONS_SIZE;
        let mut duplicate = false;
        for _ in 0..count {
            let length = payload
                .get(cursor..cursor + 2)
                .and_then(|slice| slice.try_into().ok())
                .map(u16::from_le_bytes)
                .map(usize::from)
                .ok_or(abi::HTTP_ERROR_PROTOCOL)?;
            cursor += 2;
            let existing = payload
                .get(cursor..cursor + length)
                .ok_or(abi::HTTP_ERROR_PROTOCOL)?;
            cursor += length;
            if existing == canonical.as_slice() {
                duplicate = true;
                break;
            }
        }
        if !duplicate {
            if count >= abi::HTTP_SESSION_MAX_REDIRECT_ORIGINS {
                return Err(abi::HTTP_ERROR_PROTOCOL);
            }
            let length = u16::try_from(canonical.len()).map_err(|_| abi::HTTP_ERROR_INVALID_URL)?;
            payload.extend_from_slice(&length.to_le_bytes());
            payload.extend_from_slice(&canonical);
            payload[abi::HTTP_SESSION_OPTIONS_ORIGIN_COUNT_OFFSET
                ..abi::HTTP_SESSION_OPTIONS_ORIGIN_COUNT_OFFSET + 4]
                .copy_from_slice(&((count + 1) as u32).to_le_bytes());
        }
        Ok(crate::alloc_text(crate::OBJECT_KIND_BYTES, &payload) as i64)
    })();
    write_http_result(output, result);
    0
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
    let options = match options_from_managed(options) {
        Ok(options) => options,
        Err(OptionsError::Invalid) => {
            immediate_failure(id, abi::HTTP_ERROR_INVALID_URL);
            return task;
        }
        Err(OptionsError::Protocol) => {
            immediate_failure(id, abi::HTTP_ERROR_PROTOCOL);
            return task;
        }
    };
    if submit == 0 {
        immediate_failure(id, abi::HTTP_ERROR_PROTOCOL);
        return task;
    }
    // SAFETY: the function pointer is supplied by generated code and uses the
    // adapter ABI. The adapter copies the URL before returning.
    let submit: unsafe extern "C" fn(
        u64,
        *const u8,
        usize,
        u64,
        u32,
        usize,
        *const u8,
        usize,
        usize,
    ) -> i32 = unsafe { std::mem::transmute(submit) };
    let complete = scatto_rt_http_complete as AdapterComplete as usize;
    let result = unsafe {
        submit(
            id,
            url_bytes.as_ptr(),
            url_bytes.len(),
            options.timeout_ms,
            options.max_redirects,
            usize::try_from(options.max_body_bytes).unwrap_or(usize::MAX),
            options.header_records.as_ptr(),
            options.header_records.len(),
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
        _headers: *const u8,
        _headers_len: usize,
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
        _headers: *const u8,
        _headers_len: usize,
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
    fn options_and_headers_carry_bounded_immutable_records() {
        let _guard = test_lock();
        let options = scatto_rt_http_options(2_500, 2, 4096);
        let header = scatto_rt_http_header(managed(b"X-Trace"), managed(b"agent-test"));
        let options = scatto_rt_http_with_header(options, header);
        let parsed = options_from_managed(options).expect("valid options");
        assert_eq!(parsed.timeout_ms, 2_500);
        assert_eq!(parsed.max_redirects, 2);
        assert_eq!(parsed.max_body_bytes, 4096);
        assert_eq!(parsed.header_records.len(), 25);
        assert!(
            parsed
                .header_records
                .windows(4)
                .any(|window| window == b"X-Tr")
        );

        let first = scatto_rt_http_header(managed(b"X-First"), managed(b"one"));
        let second = scatto_rt_http_header(managed(b"X-Second"), managed(b"two"));
        let ordered =
            scatto_rt_http_with_header(scatto_rt_http_with_header(options, first), second);
        let parsed = options_from_managed(ordered).expect("ordered options");
        let mut cursor = 0;
        let mut names = Vec::new();
        for _ in 0..2 {
            let (name, _, next) =
                parse_header_record(parsed.header_records, cursor).expect("header record");
            names.push(name.to_vec());
            cursor = next;
        }
        assert_eq!(names, vec![b"X-Trace".to_vec(), b"X-First".to_vec()]);

        let duplicate_one = scatto_rt_http_header(managed(b"X-Dup"), managed(b"one"));
        let duplicate_two = scatto_rt_http_header(managed(b"X-Dup"), managed(b"two"));
        let duplicates = scatto_rt_http_with_header(
            scatto_rt_http_with_header(options, duplicate_one),
            duplicate_two,
        );
        let parsed = options_from_managed(duplicates).expect("duplicate headers");
        assert_eq!(parsed.header_records.len(), 57);

        let invalid_header = scatto_rt_http_header(managed(b"bad name"), managed(b"x"));
        let invalid = scatto_rt_http_with_header(options, invalid_header);
        assert!(matches!(
            options_from_managed(invalid),
            Err(OptionsError::Protocol)
        ));

        let invalid_base = scatto_rt_http_with_header(0, header);
        assert!(matches!(
            options_from_managed(invalid_base),
            Err(OptionsError::Protocol)
        ));

        let forbidden_header = scatto_rt_http_header(managed(b"Content-Length"), managed(b"10"));
        let invalid = scatto_rt_http_with_header(options, forbidden_header);
        assert!(matches!(
            options_from_managed(invalid),
            Err(OptionsError::Protocol)
        ));

        let mut full = scatto_rt_http_options(2_500, 2, 4096);
        for revision in 0..abi::HTTP_MAX_REQUEST_HEADERS {
            let name = managed(format!("X-{revision}").as_bytes());
            let value = managed(b"ok");
            full = scatto_rt_http_with_header(full, scatto_rt_http_header(name, value));
        }
        let overflow_header = scatto_rt_http_header(managed(b"X-Overflow"), managed(b"no"));
        let overflow = scatto_rt_http_with_header(full, overflow_header);
        assert!(matches!(
            options_from_managed(overflow),
            Err(OptionsError::Protocol)
        ));

        let task = unsafe {
            scatto_rt_http_get_task(
                managed(b"https://example.com/"),
                invalid,
                complete_ok as *const () as usize,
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
            abi::HTTP_ERROR_PROTOCOL
        );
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
            _: *const u8,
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

    fn session_result(result: &mut [u64; 2]) -> (u32, u64) {
        (
            unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) },
            unsafe { ptr::read_unaligned(result.as_ptr().add(1)) },
        )
    }

    fn session_options(handle: i64) -> &'static [u8] {
        crate::validate_text_object(handle as usize, crate::OBJECT_KIND_BYTES)
    }

    #[test]
    fn session_options_validate_pool_bounds_and_encode_pointer_free_payload() {
        let _guard = test_lock();
        let mut result = [0u64; 2];
        unsafe {
            scatto_rt_http_session_options(
                10,
                3,
                i64::from(abi::HTTP_SESSION_DEFAULT_MAX_IDLE_AGE_MS),
                0,
                result.as_mut_ptr().cast(),
            )
        };
        let (tag, handle) = session_result(&mut result);
        assert_eq!(tag, abi::HTTP_RESULT_OK);
        let bytes = session_options(handle as i64);
        assert_eq!(
            read_u32(bytes, abi::HTTP_SESSION_OPTIONS_FORMAT_OFFSET),
            abi::HTTP_SESSION_OPTIONS_FORMAT_VERSION
        );
        assert_eq!(
            read_u32(bytes, abi::HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_OFFSET),
            10
        );
        assert_eq!(
            read_u32(
                bytes,
                abi::HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_PER_HOST_OFFSET
            ),
            3
        );
        assert_eq!(
            read_u32(bytes, abi::HTTP_SESSION_OPTIONS_MAX_IDLE_AGE_OFFSET),
            15_000
        );
        assert_eq!(
            read_u32(bytes, abi::HTTP_SESSION_OPTIONS_COOKIE_JAR_OFFSET),
            0
        );
        assert_eq!(
            read_u32(bytes, abi::HTTP_SESSION_OPTIONS_ORIGIN_COUNT_OFFSET),
            0
        );

        unsafe {
            scatto_rt_http_session_options(65, 3, 15_000, 0, result.as_mut_ptr().cast());
        }
        assert_eq!(session_result(&mut result).0, abi::HTTP_RESULT_ERR);
        assert_eq!(
            session_result(&mut result).1,
            abi::HTTP_ERROR_PROTOCOL as u64
        );

        unsafe {
            scatto_rt_http_session_options(10, 3, 999, 0, result.as_mut_ptr().cast());
        }
        assert_eq!(
            session_result(&mut result).1,
            abi::HTTP_ERROR_PROTOCOL as u64
        );
        unsafe {
            scatto_rt_http_session_options(10, 3, 15_000, 2, result.as_mut_ptr().cast());
        }
        assert_eq!(
            session_result(&mut result).1,
            abi::HTTP_ERROR_PROTOCOL as u64
        );
    }

    #[test]
    fn redirect_origins_canonicalize_deduplicate_and_reject_invalid_inputs() {
        let _guard = test_lock();
        let mut result = [0u64; 2];
        unsafe {
            scatto_rt_http_session_options(10, 3, 15_000, 0, result.as_mut_ptr().cast());
        }
        let (tag, handle) = session_result(&mut result);
        assert_eq!(tag, abi::HTTP_RESULT_OK);

        let origin = managed(b"HTTPS://Example.COM:443/");
        unsafe {
            scatto_rt_http_with_redirect_origin(handle as i64, origin, result.as_mut_ptr().cast());
        }
        let (tag, first) = session_result(&mut result);
        assert_eq!(tag, abi::HTTP_RESULT_OK);
        let bytes = session_options(first as i64);
        assert_eq!(
            read_u32(bytes, abi::HTTP_SESSION_OPTIONS_ORIGIN_COUNT_OFFSET),
            1
        );
        assert!(bytes.ends_with(b"https://example.com"));

        let equivalent = managed(b"https://example.com");
        unsafe {
            scatto_rt_http_with_redirect_origin(
                first as i64,
                equivalent,
                result.as_mut_ptr().cast(),
            );
        }
        let (tag, duplicate) = session_result(&mut result);
        assert_eq!(tag, abi::HTTP_RESULT_OK);
        assert_eq!(
            read_u32(
                session_options(duplicate as i64),
                abi::HTTP_SESSION_OPTIONS_ORIGIN_COUNT_OFFSET
            ),
            1
        );

        for invalid in [
            b"http://example.com".as_slice(),
            b"https://user@example.com".as_slice(),
            b"https://*.example.com".as_slice(),
            b"https://example.com/path".as_slice(),
            b"https://example.com?x=1".as_slice(),
            b"https://example.com#fragment".as_slice(),
            b"https://example.com:0".as_slice(),
            b"https://example.com:99999".as_slice(),
            b"https://bad_host.example".as_slice(),
            b"https://-bad.example".as_slice(),
            b"https://a..b".as_slice(),
            b"https://[not-ipv6]".as_slice(),
            b"https://[::1".as_slice(),
        ] {
            unsafe {
                scatto_rt_http_with_redirect_origin(
                    first as i64,
                    managed(invalid),
                    result.as_mut_ptr().cast(),
                );
            }
            assert_eq!(session_result(&mut result).0, abi::HTTP_RESULT_ERR);
            assert_eq!(
                session_result(&mut result).1,
                abi::HTTP_ERROR_INVALID_URL as u64
            );
        }
    }

    #[test]
    fn redirect_origin_cap_and_forged_payload_fail_closed() {
        let _guard = test_lock();
        let mut result = [0u64; 2];
        unsafe {
            scatto_rt_http_session_options(10, 3, 15_000, 0, result.as_mut_ptr().cast());
        }
        let (_, mut handle) = session_result(&mut result);
        for index in 0..abi::HTTP_SESSION_MAX_REDIRECT_ORIGINS {
            let origin = managed(format!("https://host{index}.example").as_bytes());
            unsafe {
                scatto_rt_http_with_redirect_origin(
                    handle as i64,
                    origin,
                    result.as_mut_ptr().cast(),
                );
            }
            let (tag, next) = session_result(&mut result);
            assert_eq!(tag, abi::HTTP_RESULT_OK);
            handle = next;
        }
        let overflow = managed(b"https://overflow.example");
        unsafe {
            scatto_rt_http_with_redirect_origin(
                handle as i64,
                overflow,
                result.as_mut_ptr().cast(),
            );
        }
        assert_eq!(session_result(&mut result).0, abi::HTTP_RESULT_ERR);
        assert_eq!(
            session_result(&mut result).1,
            abi::HTTP_ERROR_PROTOCOL as u64
        );

        let mut forged = session_options(handle as i64).to_vec();
        let record = abi::HTTP_SESSION_OPTIONS_SIZE + 2;
        forged[record..record + 14].copy_from_slice(b"https://HOST0x");
        let forged_handle = crate::alloc_text(crate::OBJECT_KIND_BYTES, &forged) as i64;
        let origin = managed(b"https://valid.example");
        unsafe {
            scatto_rt_http_with_redirect_origin(forged_handle, origin, result.as_mut_ptr().cast());
        }
        assert_eq!(session_result(&mut result).0, abi::HTTP_RESULT_ERR);
        assert_eq!(
            session_result(&mut result).1,
            abi::HTTP_ERROR_PROTOCOL as u64
        );

        let mut reserved = session_options(handle as i64).to_vec();
        reserved[abi::HTTP_SESSION_OPTIONS_RESERVED_OFFSET] = 1;
        let reserved_handle = crate::alloc_text(crate::OBJECT_KIND_BYTES, &reserved) as i64;
        unsafe {
            scatto_rt_http_with_redirect_origin(
                reserved_handle,
                origin,
                result.as_mut_ptr().cast(),
            );
        }
        assert_eq!(session_result(&mut result).0, abi::HTTP_RESULT_ERR);
        assert_eq!(
            session_result(&mut result).1,
            abi::HTTP_ERROR_PROTOCOL as u64
        );
    }
}
