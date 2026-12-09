//! Runtime-owned values and lazy tasks for the compiler-recognised `std.http`
//! surface (M4.3a).

use std::collections::BTreeMap;
use std::ptr;
use std::slice;
use std::sync::{Mutex, MutexGuard};

use scatto_abi as abi;

mod values;

const MAX_HTTP_REQUESTS: usize = 4_096;
const MAX_HTTP_RESPONSES: usize = 4_096;
const MAX_HTTP_SESSIONS: usize = abi::HTTP_MAX_SESSIONS;
const MAX_HTTP_STREAMS: usize = abi::HTTP_MAX_STREAMS;
type HeaderRecords = Vec<(String, String)>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ResponseMetadata {
    url: String,
    headers: HeaderRecords,
}

#[derive(Debug)]
struct PendingSubmission {
    session: u64,
    stream: u64,
    method: abi::HttpMethod,
    url: Vec<u8>,
    body: Vec<u8>,
    timeout_ms: u64,
    max_redirects: u32,
    max_body_bytes: usize,
    headers: Vec<u8>,
    submit: abi::HttpSubmitCallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestMode {
    Buffered,
    BodyBytes { max_bytes: usize },
    BodyText { max_bytes: usize },
    StreamOpen { stream: i64 },
    StreamNext { stream: i64, max_chunk_bytes: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Outcome {
    error: Option<u32>,
    status: u16,
    metadata: ResponseMetadata,
    body: Vec<u8>,
}

impl Outcome {
    fn failure(error: u32) -> Self {
        Self {
            error: Some(error),
            status: 0,
            metadata: ResponseMetadata::default(),
            body: Vec::new(),
        }
    }
}

#[derive(Debug)]
struct RequestRecord {
    handle: i64,
    generation: u32,
    mode: RequestMode,
    submission: Option<PendingSubmission>,
    metadata: Option<Result<ResponseMetadata, u32>>,
    outcome: Option<Outcome>,
}

#[derive(Debug)]
struct ResponseRecord {
    generation: u32,
    status: u16,
    metadata: ResponseMetadata,
    body: Vec<u8>,
}

#[derive(Debug)]
struct SessionRecord {
    generation: u32,
    owner_task: Option<i64>,
    adapter_close: usize,
}

#[derive(Debug)]
struct StreamRecord {
    generation: u32,
    owner_task: i64,
    session: i64,
    adapter_close: usize,
    status: Option<u16>,
    metadata: ResponseMetadata,
    pending_pull: Option<u64>,
}

#[derive(Debug, Default)]
struct HttpState {
    next_request_id: u64,
    requests: BTreeMap<u64, RequestRecord>,
    staged_upload_bytes: usize,
    responses: Vec<Option<ResponseRecord>>,
    response_generations: Vec<u32>,
    sessions: Vec<Option<SessionRecord>>,
    session_generations: Vec<u32>,
    streams: Vec<Option<StreamRecord>>,
    stream_generations: Vec<u32>,
}

static HTTP_STATE: Mutex<HttpState> = Mutex::new(HttpState {
    next_request_id: 1,
    requests: BTreeMap::new(),
    staged_upload_bytes: 0,
    responses: Vec::new(),
    response_generations: Vec::new(),
    sessions: Vec::new(),
    session_generations: Vec::new(),
    streams: Vec::new(),
    stream_generations: Vec::new(),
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
                submission: None,
                metadata: None,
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
    let (target, mode) = {
        let record = state.requests.get_mut(&id)?;
        if record.outcome.is_some() || record.handle == 0 || record.generation == 0 {
            return None;
        }
        let mut outcome = outcome;
        if outcome.error.is_none()
            && matches!(
                record.mode,
                RequestMode::Buffered | RequestMode::StreamOpen { .. }
            )
        {
            match record.metadata.take() {
                Some(Ok(metadata)) => outcome.metadata = metadata,
                Some(Err(error)) => outcome = Outcome::failure(error),
                None => outcome = Outcome::failure(abi::HTTP_ERROR_PROTOCOL),
            }
        }
        record.outcome = Some(outcome);
        ((record.handle, record.generation), record.mode)
    };
    let active_stream = match mode {
        RequestMode::StreamOpen { stream } => {
            handle_parts(stream).is_some_and(|(index, generation)| {
                state
                    .streams
                    .get(index)
                    .and_then(Option::as_ref)
                    .is_some_and(|record| record.generation == generation)
            })
        }
        RequestMode::StreamNext { stream, .. } => {
            let Some((index, generation)) = handle_parts(stream) else {
                return Some(target);
            };
            let Some(record) = state.streams.get_mut(index).and_then(Option::as_mut) else {
                if let Some(record) = state.requests.get_mut(&id) {
                    record.outcome = Some(Outcome::failure(abi::HTTP_ERROR_CANCELLED));
                }
                return Some(target);
            };
            if record.generation != generation || record.pending_pull != Some(id) {
                if let Some(record) = state.requests.get_mut(&id) {
                    record.outcome = Some(Outcome::failure(abi::HTTP_ERROR_CANCELLED));
                }
                return Some(target);
            }
            record.pending_pull = None;
            true
        }
        _ => true,
    };
    if !active_stream && let Some(record) = state.requests.get_mut(&id) {
        // A close/cancel may win the race with a queued adapter completion.
        // Never publish an open result for a stream whose generation is gone.
        record.outcome = Some(Outcome::failure(abi::HTTP_ERROR_CANCELLED));
    }
    Some(target)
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

pub(crate) fn release_request_for_task(id: u64) -> Option<i64> {
    let mut state = http_state();
    let record = state.requests.remove(&id)?;
    if let Some(submission) = record.submission {
        state.staged_upload_bytes -= submission.body.len();
    }
    if let RequestMode::StreamNext { stream, .. } = record.mode
        && let Some((index, generation)) = handle_parts(stream)
        && let Some(record) = state.streams.get_mut(index).and_then(Option::as_mut)
        && record.generation == generation
        && record.pending_pull == Some(id)
    {
        record.pending_pull = None;
    }
    match record.mode {
        // A cancelled pending pull closes the stream as well: the transport
        // reader is a one-way blocking read and cannot be safely resumed after
        // the awaited child has been removed.
        RequestMode::StreamOpen { stream } | RequestMode::StreamNext { stream, .. } => Some(stream),
        _ => None,
    }
}

pub(crate) fn release_request(id: u64) {
    let _ = release_request_for_task(id);
}

fn allocate_response(status: u16, metadata: ResponseMetadata, body: Vec<u8>) -> Option<i64> {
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
        metadata,
        body,
    });
    let slot = u32::try_from(index).ok()?.checked_add(1)?;
    Some((i64::from(generation) << 32) | i64::from(slot))
}

fn take_response(handle: i64) -> Option<ResponseRecord> {
    let (index, generation) = handle_parts(handle)?;
    let mut state = http_state();
    let record = state.responses.get(index)?.as_ref()?;
    if record.generation != generation {
        return None;
    }
    state.responses[index].take()
}

fn response_metadata(bytes: &[u8]) -> Result<ResponseMetadata, u32> {
    let invalid = abi::HTTP_ERROR_PROTOCOL;
    let size = read_u32(bytes.get(..4).ok_or(invalid)?, 0) as usize;
    if !(1..=abi::HTTP_MAX_URL_BYTES).contains(&size) {
        return Err(invalid);
    }
    let (url, headers) = bytes
        .get(4..)
        .and_then(|bytes| bytes.split_at_checked(size))
        .ok_or(invalid)?;
    let url = std::str::from_utf8(url).map_err(|_| invalid)?;
    if !url.starts_with("https://") || url.contains('#') {
        return Err(invalid);
    }
    Ok(ResponseMetadata {
        url: url.to_owned(),
        headers: response_header_records(headers)?,
    })
}

fn response_header_records(bytes: &[u8]) -> Result<HeaderRecords, u32> {
    let mut headers = Vec::new();
    let mut cursor = 0usize;
    let mut total_bytes = 0usize;
    while cursor < bytes.len() {
        if headers.len() >= abi::HTTP_MAX_RESPONSE_HEADERS {
            return Err(abi::HTTP_ERROR_PROTOCOL);
        }
        let name_len = u32::from_le_bytes(
            bytes
                .get(cursor..cursor + 4)
                .ok_or(abi::HTTP_ERROR_PROTOCOL)?
                .try_into()
                .map_err(|_| abi::HTTP_ERROR_PROTOCOL)?,
        ) as usize;
        let value_len = u32::from_le_bytes(
            bytes
                .get(cursor + 4..cursor + 8)
                .ok_or(abi::HTTP_ERROR_PROTOCOL)?
                .try_into()
                .map_err(|_| abi::HTTP_ERROR_PROTOCOL)?,
        ) as usize;
        let name_start = cursor.checked_add(8).ok_or(abi::HTTP_ERROR_PROTOCOL)?;
        let value_start = name_start
            .checked_add(name_len)
            .ok_or(abi::HTTP_ERROR_PROTOCOL)?;
        let next = value_start
            .checked_add(value_len)
            .ok_or(abi::HTTP_ERROR_PROTOCOL)?;
        let name = bytes
            .get(name_start..value_start)
            .ok_or(abi::HTTP_ERROR_PROTOCOL)?;
        let value = bytes
            .get(value_start..next)
            .ok_or(abi::HTTP_ERROR_PROTOCOL)?;
        if name.is_empty()
            || name.len() > abi::HTTP_MAX_RESPONSE_HEADER_NAME_BYTES
            || value.len() > abi::HTTP_MAX_RESPONSE_HEADER_VALUE_BYTES
            || !valid_response_header_name(name)
            || !valid_header_value(value)
        {
            return Err(abi::HTTP_ERROR_PROTOCOL);
        }
        total_bytes = total_bytes
            .checked_add(8)
            .and_then(|total| total.checked_add(name.len()))
            .and_then(|total| total.checked_add(value.len()))
            .ok_or(abi::HTTP_ERROR_PROTOCOL)?;
        if total_bytes > abi::HTTP_MAX_RESPONSE_HEADER_TOTAL_BYTES {
            return Err(abi::HTTP_ERROR_PROTOCOL);
        }
        let name = std::str::from_utf8(name).map_err(|_| abi::HTTP_ERROR_PROTOCOL)?;
        let value = std::str::from_utf8(value).map_err(|_| abi::HTTP_ERROR_PROTOCOL)?;
        headers.push((name.to_owned(), value.to_owned()));
        cursor = next;
    }
    Ok(headers)
}

fn allocate_session(owner_task: Option<i64>, adapter_close: usize) -> Option<i64> {
    if adapter_close == 0 {
        return None;
    }
    let mut state = http_state();
    if state.sessions.len() >= MAX_HTTP_SESSIONS && state.sessions.iter().all(Option::is_some) {
        return None;
    }
    let index = state
        .sessions
        .iter()
        .position(Option::is_none)
        .unwrap_or_else(|| {
            state.sessions.push(None);
            state.sessions.len() - 1
        });
    let generation = state
        .session_generations
        .get(index)
        .copied()
        .unwrap_or(0)
        .wrapping_add(1)
        .max(1);
    if index == state.session_generations.len() {
        state.session_generations.push(generation);
    } else {
        state.session_generations[index] = generation;
    }
    state.sessions[index] = Some(SessionRecord {
        generation,
        owner_task,
        adapter_close,
    });
    let slot = u32::try_from(index).ok()?.checked_add(1)?;
    Some((i64::from(generation) << 32) | i64::from(slot))
}

fn allocate_stream(owner_task: i64, session: i64, adapter_close: usize) -> Option<i64> {
    if owner_task <= 0 || adapter_close == 0 {
        return None;
    }
    let (session_index, session_generation) = handle_parts(session)?;
    let mut state = http_state();
    let session_record = state
        .sessions
        .get(session_index)?
        .as_ref()
        .filter(|record| {
            record.generation == session_generation && record.owner_task == Some(owner_task)
        })?;
    let _ = session_record;
    if state.streams.iter().flatten().count() >= MAX_HTTP_STREAMS
        || state
            .streams
            .iter()
            .flatten()
            .filter(|record| record.session == session)
            .count()
            >= abi::HTTP_MAX_STREAMS_PER_SESSION
    {
        return None;
    }
    let index = state
        .streams
        .iter()
        .position(Option::is_none)
        .unwrap_or_else(|| {
            state.streams.push(None);
            state.streams.len() - 1
        });
    let generation = state
        .stream_generations
        .get(index)
        .copied()
        .unwrap_or(0)
        .wrapping_add(1)
        .max(1);
    if index == state.stream_generations.len() {
        state.stream_generations.push(generation);
    } else {
        state.stream_generations[index] = generation;
    }
    state.streams[index] = Some(StreamRecord {
        generation,
        owner_task,
        session,
        adapter_close,
        status: None,
        metadata: ResponseMetadata::default(),
        pending_pull: None,
    });
    let slot = u32::try_from(index).ok()?.checked_add(1)?;
    Some((i64::from(generation) << 32) | i64::from(slot))
}

fn take_stream(handle: i64, owner_task: Option<i64>) -> Option<StreamRecord> {
    let (index, generation) = handle_parts(handle)?;
    let mut state = http_state();
    let record = state.streams.get(index)?.as_ref()?;
    if record.generation != generation || owner_task.is_some_and(|owner| record.owner_task != owner)
    {
        return None;
    }
    state.streams[index].take()
}

fn take_stream_with_callback(
    handle: i64,
    owner_task: Option<i64>,
    adapter_close: usize,
) -> Result<Option<StreamRecord>, ()> {
    let (index, generation) = handle_parts(handle).ok_or(())?;
    let mut state = http_state();
    let current_generation = *state.stream_generations.get(index).ok_or(())?;
    let Some(record) = state.streams.get(index).ok_or(())?.as_ref() else {
        return (generation <= current_generation).then_some(None).ok_or(());
    };
    if record.generation != generation {
        return (generation < record.generation).then_some(None).ok_or(());
    }
    if record.adapter_close != adapter_close
        || owner_task.is_some_and(|owner| record.owner_task != owner)
    {
        return Err(());
    }
    Ok(state.streams[index].take())
}

fn stream_is_owned_by_current_task(handle: i64) -> bool {
    let Some((index, generation)) = handle_parts(handle) else {
        return false;
    };
    let current_task = crate::worker::current_task();
    let state = http_state();
    state
        .streams
        .get(index)
        .and_then(Option::as_ref)
        .is_some_and(|record| {
            record.generation == generation && Some(record.owner_task) == current_task
        })
}

fn mark_stream_open(handle: i64, status: u16, metadata: ResponseMetadata) -> bool {
    let Some((index, generation)) = handle_parts(handle) else {
        return false;
    };
    let mut state = http_state();
    let Some(record) = state.streams.get_mut(index).and_then(Option::as_mut) else {
        return false;
    };
    if record.generation != generation || record.status.is_some() {
        return false;
    }
    record.status = Some(status);
    record.metadata = metadata;
    true
}

fn mark_stream_pull_pending(handle: i64, request_id: u64) -> bool {
    let Some((index, generation)) = handle_parts(handle) else {
        return false;
    };
    let mut state = http_state();
    let Some(record) = state.streams.get_mut(index).and_then(Option::as_mut) else {
        return false;
    };
    if record.generation != generation || record.status.is_none() || record.pending_pull.is_some() {
        return false;
    }
    record.pending_pull = Some(request_id);
    true
}

fn stream_status_and_headers(handle: i64) -> Option<(u16, HeaderRecords)> {
    let (index, generation) = handle_parts(handle)?;
    let state = http_state();
    let record = state.streams.get(index)?.as_ref()?;
    if record.generation != generation || Some(record.owner_task) != crate::worker::current_task() {
        return None;
    }
    Some((record.status?, record.metadata.headers.clone()))
}

fn close_stream_callback(handle: i64, adapter_close: usize) {
    if adapter_close == 0 {
        return;
    }
    // The adapter closes an isolated HTTP agent and joins its worker. Publish
    // roots before crossing that blocking native boundary.
    let _native = crate::worker::NativeBoundary::enter();
    // SAFETY: every stored callback comes from the compiler-generated adapter
    // import and is paired with this stream generation before it is stored.
    let close: extern "C" fn(u64) -> i32 = unsafe { std::mem::transmute(adapter_close) };
    if close(handle as u64) != abi::HTTP_SUBMIT_OK {
        crate::runtime_failure("scatto runtime: HTTP stream cleanup failed\n");
    }
}

fn consume_stream(handle: i64, owner_task: Option<i64>) {
    if let Some(record) = take_stream(handle, owner_task) {
        crate::task::clear_http_stream(record.owner_task, handle);
        close_stream_callback(handle, record.adapter_close);
    }
}

fn discard_reserved_stream(handle: i64) {
    if let Some(record) = take_stream(handle, None) {
        crate::task::clear_http_stream(record.owner_task, handle);
    }
}

pub(crate) fn cleanup_owned_stream(handle: i64) {
    consume_stream(handle, None);
}

pub(crate) fn cleanup_session_streams(session: i64) {
    let streams = {
        let mut state = http_state();
        state
            .streams
            .iter_mut()
            .enumerate()
            .filter_map(|(index, slot)| {
                let record = slot.as_ref()?;
                (record.session == session).then(|| {
                    let record = slot.take().expect("stream slot was present");
                    let handle = (i64::from(record.generation) << 32)
                        | i64::try_from(index + 1).expect("stream slot index fits i64");
                    (handle, record)
                })
            })
            .collect::<Vec<_>>()
    };
    for (handle, record) in streams {
        crate::task::clear_http_stream(record.owner_task, handle);
        close_stream_callback(handle, record.adapter_close);
    }
}

#[cfg(test)]
fn has_session(handle: i64) -> bool {
    let Some((index, generation)) = handle_parts(handle) else {
        return false;
    };
    let state = http_state();
    state
        .sessions
        .get(index)
        .and_then(Option::as_ref)
        .is_some_and(|record| record.generation == generation)
}

fn release_session(handle: i64) -> bool {
    let Some((index, generation)) = handle_parts(handle) else {
        return false;
    };
    let mut state = http_state();
    if !state
        .sessions
        .get(index)
        .and_then(Option::as_ref)
        .is_some_and(|record| record.generation == generation)
    {
        return false;
    }
    state.sessions[index].take().is_some()
}

fn take_session(
    handle: i64,
    owner_task: Option<i64>,
    adapter_close: usize,
) -> Option<SessionRecord> {
    let (index, generation) = handle_parts(handle)?;
    let mut state = http_state();
    let record = state.sessions.get(index)?.as_ref()?;
    if record.generation != generation
        || record.owner_task != owner_task
        || record.adapter_close != adapter_close
    {
        return None;
    }
    state.sessions[index].take()
}

fn session_owned_by_current_task(handle: i64) -> bool {
    let Some((index, generation)) = handle_parts(handle) else {
        return false;
    };
    let current_task = crate::worker::current_task();
    let state = http_state();
    state
        .sessions
        .get(index)
        .and_then(Option::as_ref)
        .is_some_and(|record| {
            record.generation == generation
                && record.owner_task.is_some()
                && record.owner_task == current_task
        })
}

/// Closes every session owned by a task after the task table lock is released.
pub(crate) fn cleanup_owned_session(handle: i64) {
    let Some(record) = take_session_by_handle(handle) else {
        return;
    };
    close_session_callback(handle, record.adapter_close);
}

fn take_session_by_handle(handle: i64) -> Option<SessionRecord> {
    let (index, generation) = handle_parts(handle)?;
    let mut state = http_state();
    if state.sessions.get(index)?.as_ref()?.generation != generation {
        return None;
    }
    state.sessions[index].take()
}

fn close_session_callback(handle: i64, adapter_close: usize) {
    // SAFETY: the close callback was captured from the compiler-generated
    // entry point at session creation and stored with this generation.
    let close: extern "C" fn(u64) -> i32 = unsafe { std::mem::transmute(adapter_close) };
    let status = close(handle as u64);
    if status != abi::HTTP_SUBMIT_OK {
        crate::runtime_failure("scatto runtime: owned HTTP session cleanup failed\n");
    }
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

fn write_stream_next_error(payload: *mut u8, error: u32) {
    unsafe {
        ptr::write_bytes(payload, 0, abi::HTTP_STREAM_NEXT_RESULT_SIZE);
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

fn write_stream_next_value(payload: *mut u8, bytes: Option<usize>) {
    unsafe {
        ptr::write_bytes(payload, 0, abi::HTTP_STREAM_NEXT_RESULT_SIZE);
        ptr::write_unaligned(
            payload.add(abi::HTTP_RESULT_TAG_OFFSET) as *mut u32,
            abi::HTTP_RESULT_OK,
        );
        match bytes {
            Some(bytes) => {
                ptr::write_unaligned(
                    payload.add(abi::HTTP_STREAM_NEXT_OPTION_TAG_OFFSET) as *mut u32,
                    abi::HTTP_OPTION_SOME,
                );
                ptr::write_unaligned(
                    payload.add(abi::HTTP_STREAM_NEXT_BYTES_OFFSET) as *mut usize,
                    bytes,
                );
            }
            None => {
                ptr::write_unaligned(
                    payload.add(abi::HTTP_STREAM_NEXT_OPTION_TAG_OFFSET) as *mut u32,
                    abi::HTTP_OPTION_NONE,
                );
            }
        }
    }
}

fn poll_http_request(payload: *mut u8, request_id_offset: usize) -> i32 {
    if payload.is_null() {
        return abi::TASK_STATUS_FAILURE;
    }
    // SAFETY: the runtime copied the compiler-declared HTTP payload before the
    // poll and keeps it alive for the duration of this call.
    let request_id = unsafe { ptr::read_unaligned(payload.add(request_id_offset) as *const u64) };
    dispatch_request(request_id);
    match take_completed_request(request_id) {
        PollRecord::Pending => abi::TASK_STATUS_PENDING,
        PollRecord::Missing => {
            write_error_result(payload, abi::HTTP_ERROR_PROTOCOL);
            abi::TASK_STATUS_READY
        }
        PollRecord::Ready(mode, outcome) => {
            let Some(error) = outcome.error else {
                match mode {
                    RequestMode::Buffered => {
                        let Some(response) =
                            allocate_response(outcome.status, outcome.metadata, outcome.body)
                        else {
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
                    RequestMode::StreamOpen { stream } => {
                        if !mark_stream_open(stream, outcome.status, outcome.metadata) {
                            cleanup_owned_stream(stream);
                            write_error_result(payload, abi::HTTP_ERROR_PROTOCOL);
                            return abi::TASK_STATUS_READY;
                        }
                        write_ok_scalar(payload, stream);
                        return abi::TASK_STATUS_READY;
                    }
                    RequestMode::StreamNext { .. } => {
                        return abi::TASK_STATUS_FAILURE;
                    }
                }
            };
            if let RequestMode::StreamOpen { stream } = mode {
                cleanup_owned_stream(stream);
            }
            write_error_result(payload, error);
            abi::TASK_STATUS_READY
        }
    }
}

extern "C" fn http_task_poll(payload: *mut u8) -> i32 {
    poll_http_request(payload, abi::HTTP_TASK_REQUEST_ID_OFFSET)
}

extern "C" fn http_stream_open_poll(payload: *mut u8) -> i32 {
    poll_http_request(payload, abi::HTTP_STREAM_TASK_REQUEST_ID_OFFSET)
}

extern "C" fn http_stream_next_poll(payload: *mut u8) -> i32 {
    if payload.is_null() {
        return abi::TASK_STATUS_FAILURE;
    }
    let request_id = unsafe {
        ptr::read_unaligned(payload.add(abi::HTTP_STREAM_TASK_REQUEST_ID_OFFSET) as *const u64)
    };
    match take_completed_request(request_id) {
        PollRecord::Pending => abi::TASK_STATUS_PENDING,
        PollRecord::Missing => {
            write_stream_next_error(payload, abi::HTTP_ERROR_PROTOCOL);
            abi::TASK_STATUS_READY
        }
        PollRecord::Ready(
            RequestMode::StreamNext {
                stream: _,
                max_chunk_bytes,
            },
            outcome,
        ) => {
            if outcome.error == Some(abi::HTTP_COMPLETION_STREAM_EOF) {
                write_stream_next_value(payload, None);
                return abi::TASK_STATUS_READY;
            }
            if let Some(error) = outcome.error {
                write_stream_next_error(payload, error);
                return abi::TASK_STATUS_READY;
            }
            if outcome.body.len() > max_chunk_bytes {
                write_stream_next_error(payload, abi::HTTP_ERROR_PROTOCOL);
                return abi::TASK_STATUS_READY;
            }
            let bytes = crate::alloc_text(crate::OBJECT_KIND_BYTES, &outcome.body);
            write_stream_next_value(payload, Some(bytes));
            abi::TASK_STATUS_READY
        }
        PollRecord::Ready(_, _) => {
            write_stream_next_error(payload, abi::HTTP_ERROR_PROTOCOL);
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
    valid_response_header_name(name) && !is_forbidden_header_name(name)
}

fn valid_response_header_name(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= abi::HTTP_MAX_HEADER_NAME_BYTES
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
    {
        let mut state = http_state();
        let Some(request) = state.requests.get(&id) else {
            return;
        };
        if request.outcome.is_some() || request.handle == 0 || request.generation == 0 {
            return;
        }
        let mode = request.mode;
        if let RequestMode::StreamNext { stream, .. } = mode
            && let Some((index, generation)) = handle_parts(stream)
            && let Some(record) = state.streams.get_mut(index).and_then(Option::as_mut)
            && record.generation == generation
            && record.pending_pull == Some(id)
        {
            record.pending_pull = None;
        }
        if let Some(request) = state.requests.get_mut(&id) {
            request.outcome = Some(Outcome::failure(error));
        }
    }
    signal_ready(id);
}

fn create_payload(request_id: u64) -> [u8; abi::HTTP_TASK_PAYLOAD_SIZE] {
    let mut payload = [0u8; abi::HTTP_TASK_PAYLOAD_SIZE];
    payload[abi::HTTP_TASK_REQUEST_ID_OFFSET..].copy_from_slice(&request_id.to_ne_bytes());
    payload
}

fn immediate_http_stream_failure_task(error: u32, root_descriptor: usize) -> i64 {
    let Some(id) = allocate_request(RequestMode::StreamOpen { stream: 0 }, None) else {
        return 0;
    };
    let payload = create_stream_payload(id);
    // SAFETY: this is the compiler-declared stream task payload, including its
    // trailing request id; the result descriptor covers the first 24 bytes.
    let task = unsafe {
        crate::task::task_new_with_context(
            http_stream_open_poll as *const () as usize,
            payload.as_ptr(),
            payload.len(),
            8,
            root_descriptor,
            Some(crate::task::NativeTaskContext::Http(id)),
            true,
        )
    };
    if task == 0 {
        release_request(id);
        return 0;
    }
    attach_request(id, task);
    immediate_failure(id, error);
    task
}

fn create_stream_payload(request_id: u64) -> [u8; abi::HTTP_STREAM_TASK_PAYLOAD_SIZE] {
    let mut payload = [0u8; abi::HTTP_STREAM_TASK_PAYLOAD_SIZE];
    payload[abi::HTTP_STREAM_TASK_REQUEST_ID_OFFSET..].copy_from_slice(&request_id.to_ne_bytes());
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
/// Creates an affine `HttpSession` from a checked, versioned options payload.
///
/// # Safety
///
/// `adapter_open` must be the adapter ABI callback. `output` must point to
/// `HTTP_RESULT_SIZE` writable bytes.
pub unsafe extern "C" fn scatto_rt_http_session(
    options: i64,
    adapter_open: usize,
    adapter_close: usize,
    output: *mut u8,
) -> i32 {
    crate::worker::claim_managed_thread();
    let mut options_root = usize::try_from(options).unwrap_or(0);
    let _roots = ManagedRootGuard::new(if options > 0 {
        vec![managed_root(&mut options_root)]
    } else {
        Vec::new()
    });
    let result = (|| {
        if options <= 0 || adapter_open == 0 || adapter_close == 0 {
            return Err(abi::HTTP_ERROR_PROTOCOL);
        }
        let bytes = crate::validate_text_object(options as usize, crate::OBJECT_KIND_BYTES);
        let (payload, _) = parse_session_options(bytes)?;
        let session = allocate_session(crate::worker::current_task(), adapter_close)
            .ok_or(abi::HTTP_ERROR_PROTOCOL)?;
        // SAFETY: this callback is supplied by the compiler-generated adapter import.
        let open: unsafe extern "C" fn(u64, *const u8, usize) -> i32 =
            unsafe { std::mem::transmute(adapter_open) };
        let status = unsafe { open(session as u64, payload.as_ptr(), payload.len()) };
        if status != abi::HTTP_SUBMIT_OK {
            release_session(session);
            return Err(submit_error(status));
        }
        if let Some(owner_task) = crate::worker::current_task()
            && !crate::task::register_http_session(owner_task, session)
        {
            cleanup_owned_session(session);
            return Err(abi::HTTP_ERROR_PROTOCOL);
        }
        Ok(session)
    })();
    write_http_result(output, result);
    0
}

#[unsafe(no_mangle)]
/// Closes an affine session, its pooled connections and its cookie jar.
///
/// # Safety
///
/// `adapter_close` must be the matching adapter ABI callback.
pub unsafe extern "C" fn scatto_rt_http_session_close(session: i64, adapter_close: usize) -> i32 {
    crate::worker::claim_managed_thread();
    if adapter_close == 0 {
        return 1;
    }
    let owner_task = crate::worker::current_task();
    let Some(record) = take_session(session, owner_task, adapter_close) else {
        return 1;
    };
    if let Some(owner_task) = record.owner_task {
        crate::task::clear_http_session(owner_task, session);
    }
    cleanup_session_streams(session);
    close_session_callback(session, record.adapter_close);
    0
}

#[unsafe(no_mangle)]
/// Creates a lazy task that pulls one bounded chunk from a response stream.
///
/// # Safety
///
/// The adapter callback and payload root descriptor must be compiler supplied.
pub unsafe extern "C" fn scatto_rt_http_stream_next_task(
    stream: i64,
    max_chunk_bytes: i64,
    adapter_next: usize,
    root_descriptor: usize,
) -> i64 {
    crate::worker::claim_managed_thread();
    let chunk_size = usize::try_from(max_chunk_bytes).unwrap_or(0);
    let Some(id) = allocate_request(
        RequestMode::StreamNext {
            stream,
            max_chunk_bytes: chunk_size,
        },
        None,
    ) else {
        return 0;
    };
    let payload = create_stream_payload(id);
    // SAFETY: the compiler supplies the descriptor for the 32-byte stream task.
    let task = unsafe {
        crate::task::task_new_with_context(
            http_stream_next_poll as *const () as usize,
            payload.as_ptr(),
            payload.len(),
            8,
            root_descriptor,
            Some(crate::task::NativeTaskContext::Http(id)),
            true,
        )
    };
    if task == 0 {
        release_request(id);
        return 0;
    }
    attach_request(id, task);
    if !stream_is_owned_by_current_task(stream) {
        immediate_failure(id, abi::HTTP_ERROR_PROTOCOL);
        return task;
    }
    if !(1..=abi::HTTP_MAX_STREAM_CHUNK_BYTES).contains(&chunk_size) || adapter_next == 0 {
        immediate_failure(id, abi::HTTP_ERROR_PROTOCOL);
        return task;
    }
    if !mark_stream_pull_pending(stream, id) {
        immediate_failure(id, abi::HTTP_ERROR_PROTOCOL);
        return task;
    }
    // SAFETY: this callback receives only opaque IDs, a bounded length and the
    // runtime completion entry point.
    let next: unsafe extern "C" fn(u64, u64, usize, usize) -> i32 =
        unsafe { std::mem::transmute(adapter_next) };
    let complete = scatto_rt_http_complete as AdapterComplete as usize;
    let status = unsafe { next(stream as u64, id, chunk_size, complete) };
    if status != abi::HTTP_SUBMIT_OK {
        immediate_failure(id, submit_error(status));
    }
    task
}

fn stage_submission(id: u64, submission: PendingSubmission) -> Result<(), u32> {
    let mut state = http_state();
    let next = state
        .staged_upload_bytes
        .checked_add(submission.body.len())
        .filter(|&bytes| bytes <= abi::HTTP_MAX_PENDING_UPLOAD_BYTES)
        .ok_or(abi::HTTP_ERROR_BODY_LIMIT)?;
    let request = state
        .requests
        .get_mut(&id)
        .ok_or(abi::HTTP_ERROR_PROTOCOL)?;
    request.submission = Some(submission);
    state.staged_upload_bytes = next;
    Ok(())
}

extern "C" fn request_is_live(id: u64) -> bool {
    http_state()
        .requests
        .get(&id)
        .is_some_and(|request| request.outcome.is_none())
}

fn dispatch_request(id: u64) {
    let submission = {
        let mut state = http_state();
        let Some(submission) = state
            .requests
            .get_mut(&id)
            .and_then(|record| record.submission.take())
        else {
            return;
        };
        state.staged_upload_bytes -= submission.body.len();
        submission
    };
    let wire = abi::HttpSubmit {
        session: submission.session,
        stream: submission.stream,
        request: id,
        method: submission.method as u32,
        url: submission.url.as_ptr(),
        url_len: submission.url.len(),
        body: submission.body.as_ptr(),
        body_len: submission.body.len(),
        timeout_ms: submission.timeout_ms,
        max_redirects: submission.max_redirects,
        max_body_bytes: submission.max_body_bytes,
        headers: submission.headers.as_ptr(),
        headers_len: submission.headers.len(),
        complete: scatto_rt_http_complete,
        is_live: request_is_live,
    };
    // SAFETY: the compiler supplied the ABI-6 callback. All descriptor
    // ranges are owned by submission and stay live for the synchronous copy.
    let result = unsafe { (submission.submit)(&wire) };
    if result != abi::HTTP_SUBMIT_OK {
        immediate_failure(id, submit_error(result));
    }
}

#[unsafe(no_mangle)]
/// Creates a lazy buffered request or response stream open task.
///
/// # Safety
///
/// The compiler provides the managed operands, the 24-byte task payload's
/// descriptor and ABI-6 adapter callback(s). A nonzero stream close callback
/// selects streaming and requires a task-owned session.
pub unsafe extern "C" fn scatto_rt_http_request_task(
    session: i64,
    method: u32,
    url: i64,
    body: i64,
    options: i64,
    adapter_submit: usize,
    adapter_stream_close: usize,
    root_descriptor: usize,
) -> i64 {
    crate::worker::claim_managed_thread();
    let owner = crate::worker::current_task();
    if adapter_submit == 0 || (session != 0 && !session_owned_by_current_task(session)) {
        return 0;
    }
    let stream = if adapter_stream_close != 0 {
        let Some(owner) = owner else {
            return 0;
        };
        let Some(stream) = allocate_stream(owner, session, adapter_stream_close) else {
            return immediate_http_stream_failure_task(abi::HTTP_ERROR_PROTOCOL, root_descriptor);
        };
        if !crate::task::register_http_stream(owner, stream) {
            discard_reserved_stream(stream);
            return 0;
        }
        stream
    } else {
        0
    };
    let mode = if stream == 0 {
        RequestMode::Buffered
    } else {
        RequestMode::StreamOpen { stream }
    };
    let Some(id) = allocate_request(mode, None) else {
        if stream != 0 {
            discard_reserved_stream(stream);
        }
        return 0;
    };
    let payload = create_payload(id);
    // SAFETY: the compiler provides the descriptor for this exact payload.
    let task = unsafe {
        crate::task::task_new_with_context(
            http_task_poll as *const () as usize,
            payload.as_ptr(),
            payload.len(),
            8,
            root_descriptor,
            Some(crate::task::NativeTaskContext::Http(id)),
            true,
        )
    };
    if task == 0 {
        release_request(id);
        if stream != 0 {
            discard_reserved_stream(stream);
        }
        return 0;
    }
    attach_request(id, task);

    let staged = (|| {
        let method = abi::HttpMethod::from_tag(method).ok_or(abi::HTTP_ERROR_PROTOCOL)?;
        let url = managed_string(url).ok_or(abi::HTTP_ERROR_INVALID_URL)?;
        let options = options_from_managed(options).map_err(|error| match error {
            OptionsError::Invalid => abi::HTTP_ERROR_INVALID_URL,
            OptionsError::Protocol => abi::HTTP_ERROR_PROTOCOL,
        })?;
        let body = if body == 0 {
            &[]
        } else {
            crate::validate_text_object(body as usize, crate::OBJECT_KIND_BYTES)
        };
        if body.len() > abi::HTTP_MAX_UPLOAD_BYTES {
            return Err(abi::HTTP_ERROR_BODY_LIMIT);
        }
        if !body.is_empty() && !method.accepts_body() {
            return Err(abi::HTTP_ERROR_PROTOCOL);
        }
        // SAFETY: the address is the compiler-imported ABI-6 submit symbol.
        let submit: abi::HttpSubmitCallback = unsafe { std::mem::transmute(adapter_submit) };
        stage_submission(
            id,
            PendingSubmission {
                session: session as u64,
                stream: stream as u64,
                method,
                url,
                body: body.to_vec(),
                timeout_ms: options.timeout_ms,
                max_redirects: options.max_redirects,
                max_body_bytes: options.max_body_bytes as usize,
                headers: options.header_records.to_vec(),
                submit,
            },
        )
    })();
    if let Err(error) = staged {
        immediate_failure(id, error);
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
        Some(_) if max_bytes < 0 || max_bytes as u64 > abi::HTTP_MAX_BODY_BYTES as u64 => {
            Outcome::failure(abi::HTTP_ERROR_BODY_LIMIT)
        }
        Some(ResponseRecord { body, .. })
            if body.len() > usize::try_from(max_bytes).unwrap_or(usize::MAX) =>
        {
            Outcome::failure(abi::HTTP_ERROR_BODY_LIMIT)
        }
        Some(ResponseRecord { status, body, .. }) if mode == abi::HTTP_BODY_MODE_TEXT => {
            if std::str::from_utf8(&body).is_err() {
                Outcome::failure(abi::HTTP_ERROR_INVALID_UTF8)
            } else {
                Outcome {
                    error: None,
                    status,
                    metadata: ResponseMetadata::default(),
                    body,
                }
            }
        }
        Some(ResponseRecord { status, body, .. }) => Outcome {
            error: None,
            status,
            metadata: ResponseMetadata::default(),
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
            Some(crate::task::NativeTaskContext::Http(id)),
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

/// Returns response header values in wire order without consuming the response.
///
/// # Safety
///
/// `array_descriptor` must be the compiler descriptor for `Array<String>`.
fn response_header_values_impl(response: i64, name: i64, array_descriptor: usize) -> i64 {
    crate::worker::claim_managed_thread();
    let mut name_root = usize::try_from(name).unwrap_or(0);
    let _roots = ManagedRootGuard::new(if name > 0 {
        vec![managed_root(&mut name_root)]
    } else {
        Vec::new()
    });
    if response <= 0 {
        crate::runtime_failure("scatto runtime: invalid HTTP response handle\n");
    }
    let name_bytes = if name > 0 {
        crate::validate_text_object(name as usize, crate::OBJECT_KIND_STRING)
    } else {
        crate::runtime_failure("scatto runtime: invalid response header name\n");
    };
    let Ok(name) = std::str::from_utf8(name_bytes) else {
        crate::runtime_failure("scatto runtime: invalid response header name UTF-8\n");
    };
    let values = if name.len() <= abi::HTTP_MAX_HEADER_NAME_BYTES
        && valid_response_header_name(name.as_bytes())
    {
        let Some((index, generation)) = handle_parts(response) else {
            crate::runtime_failure("scatto runtime: invalid HTTP response handle\n");
        };
        let state = http_state();
        let Some(record) = state
            .responses
            .get(index)
            .and_then(Option::as_ref)
            .filter(|record| record.generation == generation)
        else {
            crate::runtime_failure("scatto runtime: stale HTTP response handle\n");
        };
        record
            .metadata
            .headers
            .iter()
            .filter(|(header_name, _)| header_name.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };

    let descriptor = crate::validate_object_descriptor(array_descriptor);
    if descriptor.kind != crate::OBJECT_KIND_ARRAY {
        crate::runtime_failure(
            "scatto runtime: response header result descriptor is not an array\n",
        );
    }
    let blob = descriptor.root_blob;
    let (array_size, array_align, child_offset) =
        crate::validate_root_descriptor_header(blob, crate::ROOT_KIND_ARRAY);
    let child = blob.checked_add(child_offset).unwrap_or_else(|| {
        crate::runtime_failure("scatto runtime: response array descriptor overflow\n")
    });
    let (data_offset, element_size, element_align, stride) = crate::array_layout(descriptor);
    if array_size != std::mem::size_of::<usize>()
        || array_align != std::mem::align_of::<usize>()
        || crate::read_descriptor_u16(child, 6) != crate::ROOT_KIND_POINTER
        || crate::read_descriptor_u32(child, 8) != std::mem::size_of::<usize>() as u32
        || crate::read_descriptor_u32(child, 12) != std::mem::align_of::<usize>() as u32
        || element_size != std::mem::size_of::<usize>()
        || element_align != std::mem::align_of::<usize>()
        || stride != std::mem::size_of::<usize>()
    {
        crate::runtime_failure("scatto runtime: response header descriptor is not Array<String>\n");
    }
    let array = crate::allocate_array(descriptor, values.len());
    let mut array_root = array;
    let _array_roots = ManagedRootGuard::new(vec![managed_root(&mut array_root)]);
    for (index, value) in values.iter().enumerate() {
        let string = crate::alloc_text(crate::OBJECT_KIND_STRING, value.as_bytes());
        let address = array
            .checked_add(data_offset)
            .and_then(|base| base.checked_add(index.checked_mul(stride)?))
            .unwrap_or_else(|| {
                crate::runtime_failure("scatto runtime: response header array overflow\n")
            });
        // SAFETY: the verified String array descriptor reserves an eight-byte
        // managed pointer slot and allocate_array zeroed every slot first.
        unsafe { ptr::write_unaligned(address as *mut usize, string) };
    }
    i64::try_from(array)
        .unwrap_or_else(|_| crate::runtime_failure("scatto runtime: Array handle exceeds Int\n"))
}

#[unsafe(no_mangle)]
/// Returns matching response header values in their observed order.
///
/// # Safety
///
/// `array_descriptor` must be the compiler descriptor for `Array<String>`.
pub unsafe extern "C" fn scatto_rt_http_response_header_values(
    response: i64,
    name: i64,
    array_descriptor: usize,
) -> i64 {
    crate::worker::claim_managed_thread();
    response_header_values_impl(response, name, array_descriptor)
}

#[unsafe(no_mangle)]
/// Returns the status of an open response stream.
pub extern "C" fn scatto_rt_http_stream_status(stream: i64) -> i64 {
    crate::worker::claim_managed_thread();
    stream_status_and_headers(stream)
        .map(|(status, _)| i64::from(status))
        .unwrap_or_else(|| {
            crate::runtime_failure("scatto runtime: invalid or unopened response stream\n")
        })
}

fn stream_header_values_impl(stream: i64, name: i64, array_descriptor: usize) -> i64 {
    crate::worker::claim_managed_thread();
    let mut name_root = usize::try_from(name).unwrap_or(0);
    let _roots = ManagedRootGuard::new(if name > 0 {
        vec![managed_root(&mut name_root)]
    } else {
        Vec::new()
    });
    if name <= 0 {
        crate::runtime_failure("scatto runtime: invalid stream header name\n");
    }
    let name_bytes = crate::validate_text_object(name as usize, crate::OBJECT_KIND_STRING);
    let Ok(name) = std::str::from_utf8(name_bytes) else {
        crate::runtime_failure("scatto runtime: invalid stream header name UTF-8\n");
    };
    let Some((_, headers)) = stream_status_and_headers(stream) else {
        crate::runtime_failure("scatto runtime: invalid or unopened response stream\n");
    };
    let values = if name.len() <= abi::HTTP_MAX_HEADER_NAME_BYTES
        && valid_response_header_name(name.as_bytes())
    {
        headers
            .iter()
            .filter(|(header_name, _)| header_name.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };

    let descriptor = crate::validate_object_descriptor(array_descriptor);
    if descriptor.kind != crate::OBJECT_KIND_ARRAY {
        crate::runtime_failure("scatto runtime: stream header descriptor is not an array\n");
    }
    let blob = descriptor.root_blob;
    let (array_size, array_align, child_offset) =
        crate::validate_root_descriptor_header(blob, crate::ROOT_KIND_ARRAY);
    let child = blob.checked_add(child_offset).unwrap_or_else(|| {
        crate::runtime_failure("scatto runtime: stream array descriptor overflow\n")
    });
    let (data_offset, element_size, element_align, stride) = crate::array_layout(descriptor);
    if array_size != std::mem::size_of::<usize>()
        || array_align != std::mem::align_of::<usize>()
        || crate::read_descriptor_u16(child, 6) != crate::ROOT_KIND_POINTER
        || crate::read_descriptor_u32(child, 8) != std::mem::size_of::<usize>() as u32
        || crate::read_descriptor_u32(child, 12) != std::mem::align_of::<usize>() as u32
        || element_size != std::mem::size_of::<usize>()
        || element_align != std::mem::align_of::<usize>()
        || stride != std::mem::size_of::<usize>()
    {
        crate::runtime_failure("scatto runtime: stream header descriptor is not Array<String>\n");
    }
    let array = crate::allocate_array(descriptor, values.len());
    let mut array_root = array;
    let _array_roots = ManagedRootGuard::new(vec![managed_root(&mut array_root)]);
    for (index, value) in values.iter().enumerate() {
        let string = crate::alloc_text(crate::OBJECT_KIND_STRING, value.as_bytes());
        let address = array
            .checked_add(data_offset)
            .and_then(|base| base.checked_add(index.checked_mul(stride)?))
            .unwrap_or_else(|| {
                crate::runtime_failure("scatto runtime: stream header array overflow\n")
            });
        unsafe { ptr::write_unaligned(address as *mut usize, string) };
    }
    i64::try_from(array)
        .unwrap_or_else(|_| crate::runtime_failure("scatto runtime: Array handle exceeds Int\n"))
}

#[unsafe(no_mangle)]
/// Returns matching response stream header values in wire order.
///
/// # Safety
///
/// array_descriptor must be the compiler descriptor for Array<String>.
pub unsafe extern "C" fn scatto_rt_http_stream_header_values(
    stream: i64,
    name: i64,
    array_descriptor: usize,
) -> i64 {
    stream_header_values_impl(stream, name, array_descriptor)
}

#[unsafe(no_mangle)]
/// Closes one response stream and interrupts its outstanding pull, if any.
///
/// # Safety
///
/// `adapter_close` must be the matching stream-close callback supplied by the
/// compiler for this stream's network adapter ABI.
pub unsafe extern "C" fn scatto_rt_http_stream_close(stream: i64, adapter_close: usize) -> i32 {
    crate::worker::claim_managed_thread();
    if adapter_close == 0 {
        return 1;
    }
    let owner = crate::worker::current_task();
    let record = match take_stream_with_callback(stream, owner, adapter_close) {
        Ok(Some(record)) => record,
        // A timeout/removal may already have consumed the stream while its
        // lexical `using` cleanup is still pending. The generation check makes
        // that second cleanup a no-op without reaching a recycled stream.
        Ok(None) => return 0,
        Err(()) => return 1,
    };
    crate::task::clear_http_stream(record.owner_task, stream);
    close_stream_callback(stream, record.adapter_close);
    0
}

#[unsafe(no_mangle)]
/// Consumes one response handle. Returns 0 on success and 1 for a stale handle.
pub extern "C" fn scatto_rt_http_close(response: i64) -> i32 {
    i32::from(take_response(response).is_none())
}

#[unsafe(no_mangle)]
/// Returns the status of an open HTTP response without consuming its handle.
pub extern "C" fn scatto_rt_http_response_status(response: i64) -> i64 {
    crate::worker::claim_managed_thread();
    let Some((index, generation)) = handle_parts(response) else {
        crate::runtime_failure("scatto runtime: invalid HTTP response handle\n");
    };
    let status = {
        let state = http_state();
        state
            .responses
            .get(index)
            .and_then(Option::as_ref)
            .filter(|record| record.generation == generation)
            .map(|record| record.status)
    };
    status
        .map(i64::from)
        .unwrap_or_else(|| crate::runtime_failure("scatto runtime: stale HTTP response handle\n"))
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
    if error == abi::HTTP_COMPLETION_METADATA {
        let parsed = if http_status != 0
            || !(5..=4 + abi::HTTP_MAX_URL_BYTES + abi::HTTP_MAX_RESPONSE_HEADER_TOTAL_BYTES)
                .contains(&body_len)
            || body.is_null()
        {
            Err(abi::HTTP_ERROR_PROTOCOL)
        } else {
            // SAFETY: the adapter owns the readable metadata record until
            // this callback returns.
            response_metadata(unsafe { slice::from_raw_parts(body, body_len) })
        };
        let mut state = http_state();
        let Some(record) = state.requests.get_mut(&request_id) else {
            return 1;
        };
        if record.outcome.is_some()
            || record.metadata.is_some()
            || !matches!(
                record.mode,
                RequestMode::Buffered | RequestMode::StreamOpen { .. }
            )
        {
            return 2;
        }
        record.metadata = Some(parsed);
        return 0;
    }
    let mode = http_state()
        .requests
        .get(&request_id)
        .map(|record| record.mode);
    if error == abi::HTTP_COMPLETION_STREAM_OPEN
        && !mode.is_some_and(|mode| matches!(mode, RequestMode::StreamOpen { .. }))
    {
        return 2;
    }
    if error == abi::HTTP_COMPLETION_STREAM_EOF
        && !mode.is_some_and(|mode| matches!(mode, RequestMode::StreamNext { .. }))
    {
        return 2;
    }
    if error != abi::HTTP_COMPLETION_OK
        && error != abi::HTTP_COMPLETION_STREAM_OPEN
        && error != abi::HTTP_COMPLETION_STREAM_EOF
        && error > abi::HTTP_ERROR_CANCELLED
    {
        return 2;
    }
    if body_len > abi::HTTP_MAX_BODY_BYTES || (body_len != 0 && body.is_null()) {
        return 2;
    }
    if error == abi::HTTP_COMPLETION_STREAM_OPEN
        && (body_len != 0 || !(100..=599).contains(&http_status))
    {
        return 2;
    }
    if error == abi::HTTP_COMPLETION_STREAM_EOF && (body_len != 0 || http_status != 0) {
        return 2;
    }
    // SAFETY: the adapter owns a readable body buffer for `body_len` bytes and
    // promises not to mutate or free it until this callback returns.
    let body = if body_len == 0 {
        Vec::new()
    } else {
        unsafe { slice::from_raw_parts(body, body_len) }.to_vec()
    };
    let outcome = if error == abi::HTTP_COMPLETION_OK || error == abi::HTTP_COMPLETION_STREAM_OPEN {
        let Ok(status) = u16::try_from(http_status) else {
            return 2;
        };
        Outcome {
            error: None,
            status,
            metadata: ResponseMetadata::default(),
            body,
        }
    } else if error == abi::HTTP_COMPLETION_STREAM_EOF {
        Outcome {
            error: Some(abi::HTTP_COMPLETION_STREAM_EOF),
            status: 0,
            metadata: ResponseMetadata::default(),
            body: Vec::new(),
        }
    } else {
        Outcome {
            error: Some(error),
            status: 0,
            metadata: ResponseMetadata::default(),
            body: Vec::new(),
        }
    };
    let Some((handle, generation)) = complete_request(request_id, outcome) else {
        return 1;
    };
    let reactor_status = if matches!(
        error,
        abi::HTTP_COMPLETION_STREAM_OPEN | abi::HTTP_COMPLETION_STREAM_EOF
    ) {
        abi::HTTP_COMPLETION_OK
    } else {
        error
    };
    match crate::task::scatto_rt_reactor_post(handle, generation, reactor_status) {
        0 => 0,
        _ => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::{
        TASK_STATUS_FAILURE, TASK_STATUS_PENDING, TASK_STATUS_READY, scatto_rt_reactor_drain,
        scatto_rt_task_await, scatto_rt_task_cancel, scatto_rt_task_new,
    };
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

    fn test_lock() -> crate::tests::TestGuard {
        crate::tests::test_lock()
    }

    unsafe extern "C" fn complete_ok(submit: *const abi::HttpSubmit) -> i32 {
        // SAFETY: dispatch passes a readable descriptor for this call.
        let submit = unsafe { &*submit };
        let url = b"https://example.com/";
        let mut metadata = (url.len() as u32).to_le_bytes().to_vec();
        metadata.extend_from_slice(url);
        // SAFETY: metadata and body buffers outlive both synchronous callbacks.
        unsafe {
            (submit.complete)(
                submit.request,
                abi::HTTP_COMPLETION_METADATA,
                0,
                metadata.as_ptr(),
                metadata.len(),
            );
            (submit.complete)(
                submit.request,
                abi::HTTP_COMPLETION_OK,
                200,
                b"hello".as_ptr(),
                5,
            )
        }
    }

    unsafe extern "C" fn complete_timeout(submit: *const abi::HttpSubmit) -> i32 {
        // SAFETY: dispatch provides this readable descriptor and callback.
        let submit = unsafe { &*submit };
        unsafe { (submit.complete)(submit.request, abi::HTTP_ERROR_TIMEOUT, 0, ptr::null(), 0) }
    }

    /// # Safety
    /// The caller supplies managed inputs and a test fixture's ABI callback.
    unsafe fn get_task(url: i64, options: i64, submit: usize) -> i64 {
        // SAFETY: the managed values and typed callback meet the runtime ABI.
        unsafe {
            scatto_rt_http_request_task(
                0,
                abi::HttpMethod::Get as u32,
                url,
                0,
                options,
                submit,
                0,
                0,
            )
        }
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
            get_task(
                managed(b"https://example.com/"),
                invalid,
                complete_ok as *const () as usize,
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
            get_task(
                managed(b"https://example.com/"),
                options(),
                complete_ok as *const () as usize,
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
            get_task(
                managed(b"https://example.com/"),
                options(),
                complete_timeout as *const () as usize,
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
        unsafe extern "C" fn never_complete(_: *const abi::HttpSubmit) -> i32 {
            abi::HTTP_SUBMIT_OK
        }
        let task = unsafe {
            get_task(
                managed(b"https://example.com/"),
                options(),
                never_complete as *const () as usize,
            )
        };
        assert_ne!(task, 0);
        assert_eq!(scatto_rt_task_cancel(task), 0);
        assert_eq!(scatto_rt_reactor_drain(), 0);
        assert_eq!(http_state().requests.len(), 0);
    }

    #[test]
    fn cancelling_an_unpolled_post_releases_its_body_without_dispatch() {
        let _guard = test_lock();
        static SUBMITS: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "C" fn count_submit(_: *const abi::HttpSubmit) -> i32 {
            SUBMITS.fetch_add(1, Ordering::AcqRel);
            abi::HTTP_SUBMIT_OK
        }
        let mut url = managed(b"https://example.com/") as usize;
        let _url_root = ManagedRootGuard::new(vec![managed_root(&mut url)]);
        let mut body = crate::alloc_text(crate::OBJECT_KIND_BYTES, b"form=one");
        let _body_root = ManagedRootGuard::new(vec![managed_root(&mut body)]);
        let options = options();
        // SAFETY: the managed operands are live and count_submit has the
        // submission ABI. The test uses an unrooted scalar result payload.
        let task = unsafe {
            scatto_rt_http_request_task(
                0,
                abi::HttpMethod::Post as u32,
                url as i64,
                body as i64,
                options,
                count_submit as *const () as usize,
                0,
                0,
            )
        };
        assert_ne!(task, 0);
        assert_eq!(SUBMITS.load(Ordering::Acquire), 0);
        assert_eq!(http_state().staged_upload_bytes, 8);
        assert_eq!(scatto_rt_task_cancel(task), 0);
        assert_eq!(http_state().staged_upload_bytes, 0);
        assert_eq!(SUBMITS.load(Ordering::Acquire), 0);
    }

    #[test]
    fn body_tasks_consume_the_response_and_enforce_limits_and_utf8() {
        let _guard = test_lock();
        let response = allocate_response(200, ResponseMetadata::default(), b"hello".to_vec())
            .expect("response handle");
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

        let invalid = allocate_response(200, ResponseMetadata::default(), vec![0xff])
            .expect("invalid UTF-8 response");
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

        let limited = allocate_response(200, ResponseMetadata::default(), b"too long".to_vec())
            .expect("limited response");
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

    #[test]
    fn response_status_reads_without_consuming_the_response() {
        let _guard = test_lock();
        let response = allocate_response(418, ResponseMetadata::default(), b"hello".to_vec())
            .expect("response handle");
        assert_eq!(scatto_rt_http_response_status(response), 418);

        let task = scatto_rt_http_body_task(response, 5, abi::HTTP_BODY_MODE_BYTES, 0);
        assert_ne!(
            task, 0,
            "status inspection must leave body access available"
        );
        let mut result = [0u64; 2];
        // SAFETY: `result` has the ABI result size and is writable for the
        // duration of the synchronous await call.
        assert_eq!(
            unsafe {
                scatto_rt_task_await(task, result.as_mut_ptr().cast(), 0, abi::HTTP_RESULT_SIZE)
            },
            TASK_STATUS_READY
        );
        // SAFETY: `result` is a live local buffer initialized by the completed
        // await call; the tag is stored in its first four bytes.
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) },
            abi::HTTP_RESULT_OK
        );
        // SAFETY: `result` is a live local buffer initialized by the completed
        // await call; the payload word is stored in its second slot.
        let bytes = unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const usize) };
        assert_eq!(crate::object_bytes(bytes), b"hello");
        assert_eq!(
            scatto_rt_http_close(response),
            1,
            "body consumption should remain the operation that consumes the handle"
        );

        let close_only = allocate_response(204, ResponseMetadata::default(), Vec::new())
            .expect("response handle");
        assert_eq!(scatto_rt_http_response_status(close_only), 204);
        assert_eq!(
            scatto_rt_http_close(close_only),
            0,
            "status inspection must leave an explicit close available"
        );
        assert_eq!(scatto_rt_http_close(close_only), 1);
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

    unsafe extern "C" fn adapter_session_open_ok(
        session_id: u64,
        options: *const u8,
        options_len: usize,
    ) -> i32 {
        if session_id == 0 || options.is_null() || options_len < abi::HTTP_SESSION_OPTIONS_SIZE {
            abi::HTTP_SUBMIT_PROTOCOL
        } else {
            abi::HTTP_SUBMIT_OK
        }
    }

    extern "C" fn adapter_session_close_ok(_session_id: u64) -> i32 {
        abi::HTTP_SUBMIT_OK
    }

    static SESSION_CLEANUP_CLOSES: AtomicUsize = AtomicUsize::new(0);
    static SESSION_CLEANUP_OWNER: AtomicI64 = AtomicI64::new(0);
    static SESSION_CLEANUP_HANDLE: AtomicI64 = AtomicI64::new(0);
    static STREAM_CLEANUP_CLOSES: AtomicUsize = AtomicUsize::new(0);
    static STREAM_CLEANUP_HANDLE: AtomicI64 = AtomicI64::new(0);
    static STREAM_CLEANUP_SESSION: AtomicI64 = AtomicI64::new(0);
    static STREAM_TASK_ACTION: AtomicUsize = AtomicUsize::new(0);
    static STREAM_PENDING_CHILD: AtomicI64 = AtomicI64::new(0);
    static STREAM_PENDING_REQUEST: AtomicUsize = AtomicUsize::new(0);
    static STREAM_CAP_FAILURE_TASK: AtomicI64 = AtomicI64::new(0);

    extern "C" fn adapter_session_close_counted(session_id: u64) -> i32 {
        let owner = SESSION_CLEANUP_OWNER.load(Ordering::Acquire);
        assert_ne!(session_id, 0);
        assert!(crate::task::task_state(owner).is_some());
        SESSION_CLEANUP_CLOSES.fetch_add(1, Ordering::AcqRel);
        abi::HTTP_SUBMIT_OK
    }

    extern "C" fn adapter_session_close_after_task_removed(session_id: u64) -> i32 {
        let owner = SESSION_CLEANUP_OWNER.load(Ordering::Acquire);
        assert_ne!(session_id, 0);
        assert_eq!(crate::task::task_state(owner), None);
        SESSION_CLEANUP_CLOSES.fetch_add(1, Ordering::AcqRel);
        abi::HTTP_SUBMIT_OK
    }

    extern "C" fn adapter_stream_close_counted(stream_id: u64) -> i32 {
        assert!(crate::worker::is_native_quiescent());
        assert_eq!(
            i64::try_from(stream_id).ok(),
            Some(STREAM_CLEANUP_HANDLE.load(Ordering::Acquire))
        );
        STREAM_CLEANUP_CLOSES.fetch_add(1, Ordering::AcqRel);
        abi::HTTP_SUBMIT_OK
    }

    extern "C" fn adapter_stream_close_ok(_stream_id: u64) -> i32 {
        abi::HTTP_SUBMIT_OK
    }

    unsafe extern "C" fn adapter_stream_open_never(_: *const abi::HttpSubmit) -> i32 {
        abi::HTTP_SUBMIT_PROTOCOL
    }

    extern "C" fn create_owned_stream_with_action(_payload: *mut u8) -> i32 {
        let Some(owner) = crate::worker::current_task() else {
            return TASK_STATUS_FAILURE;
        };
        let Some(session) =
            allocate_session(Some(owner), adapter_session_close_ok as *const () as usize)
        else {
            return TASK_STATUS_FAILURE;
        };
        let Some(stream) = allocate_stream(
            owner,
            session,
            adapter_stream_close_counted as *const () as usize,
        ) else {
            cleanup_owned_session(session);
            return TASK_STATUS_FAILURE;
        };
        if !crate::task::register_http_stream(owner, stream) {
            discard_reserved_stream(stream);
            cleanup_owned_session(session);
            return TASK_STATUS_FAILURE;
        }
        STREAM_CLEANUP_HANDLE.store(stream, Ordering::Release);
        STREAM_CLEANUP_SESSION.store(session, Ordering::Release);

        match STREAM_TASK_ACTION.load(Ordering::Acquire) {
            0 => TASK_STATUS_PENDING,
            1 => {
                // SAFETY: this test registered the matching adapter close
                // callback with the generation-checked stream record.
                let status = unsafe {
                    scatto_rt_http_stream_close(
                        stream,
                        adapter_stream_close_counted as *const () as usize,
                    )
                };
                if status == 0 {
                    TASK_STATUS_READY
                } else {
                    TASK_STATUS_FAILURE
                }
            }
            2 => {
                // SAFETY: the session and its matching close callback were
                // created in this active task for the test.
                if unsafe {
                    scatto_rt_http_session_close(
                        session,
                        adapter_session_close_ok as *const () as usize,
                    )
                } == 0
                {
                    TASK_STATUS_READY
                } else {
                    TASK_STATUS_FAILURE
                }
            }
            _ => TASK_STATUS_FAILURE,
        }
    }

    extern "C" fn create_stream_then_cancel_pending_pull(_payload: *mut u8) -> i32 {
        let Some(owner) = crate::worker::current_task() else {
            return TASK_STATUS_FAILURE;
        };
        let Some(session) =
            allocate_session(Some(owner), adapter_session_close_ok as *const () as usize)
        else {
            return TASK_STATUS_FAILURE;
        };
        let Some(stream) = allocate_stream(
            owner,
            session,
            adapter_stream_close_counted as *const () as usize,
        ) else {
            cleanup_owned_session(session);
            return TASK_STATUS_FAILURE;
        };
        if !crate::task::register_http_stream(owner, stream) {
            discard_reserved_stream(stream);
            cleanup_owned_session(session);
            return TASK_STATUS_FAILURE;
        }
        STREAM_CLEANUP_HANDLE.store(stream, Ordering::Release);
        STREAM_CLEANUP_SESSION.store(session, Ordering::Release);
        let Some(request_id) = allocate_request(
            RequestMode::StreamNext {
                stream,
                max_chunk_bytes: 1,
            },
            None,
        ) else {
            cleanup_owned_stream(stream);
            cleanup_owned_session(session);
            return TASK_STATUS_FAILURE;
        };
        let payload = create_stream_payload(request_id);
        let child = unsafe {
            crate::task::task_new_with_context(
                http_stream_next_poll as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                8,
                0,
                Some(crate::task::NativeTaskContext::Http(request_id)),
                true,
            )
        };
        if child == 0 {
            release_request(request_id);
            cleanup_owned_stream(stream);
            cleanup_owned_session(session);
            return TASK_STATUS_FAILURE;
        }
        attach_request(request_id, child);
        STREAM_PENDING_REQUEST.store(request_id as usize, Ordering::Release);
        if !mark_stream_open(stream, 200, ResponseMetadata::default()) {
            let _ = crate::task::scatto_rt_task_cancel(child);
            cleanup_owned_session(session);
            return TASK_STATUS_FAILURE;
        }
        if !mark_stream_pull_pending(stream, request_id) {
            let _ = crate::task::scatto_rt_task_cancel(child);
            cleanup_owned_session(session);
            return TASK_STATUS_FAILURE;
        }
        STREAM_PENDING_CHILD.store(child, Ordering::Release);
        let cancel_status = crate::task::scatto_rt_task_cancel(child);
        if cancel_status != 0 {
            return TASK_STATUS_FAILURE;
        }
        TASK_STATUS_READY
    }

    extern "C" fn create_stream_cap_failure(_payload: *mut u8) -> i32 {
        let Some(owner) = crate::worker::current_task() else {
            return TASK_STATUS_FAILURE;
        };
        let mut result = [0u64; 2];
        unsafe {
            scatto_rt_http_session_options(10, 3, 15_000, 0, result.as_mut_ptr().cast());
        }
        let (tag, options) = session_result(&mut result);
        if tag != abi::HTTP_RESULT_OK {
            return TASK_STATUS_FAILURE;
        }
        if unsafe {
            scatto_rt_http_session(
                options as i64,
                adapter_session_open_ok as *const () as usize,
                adapter_session_close_ok as *const () as usize,
                result.as_mut_ptr().cast(),
            )
        } != 0
        {
            return TASK_STATUS_FAILURE;
        }
        let (tag, session) = session_result(&mut result);
        if tag != abi::HTTP_RESULT_OK {
            return TASK_STATUS_FAILURE;
        }
        let session = session as i64;
        for _ in 0..abi::HTTP_MAX_STREAMS {
            let Some(stream) = allocate_stream(
                owner,
                session,
                adapter_stream_close_ok as *const () as usize,
            ) else {
                return TASK_STATUS_FAILURE;
            };
            if !crate::task::register_http_stream(owner, stream) {
                discard_reserved_stream(stream);
                return TASK_STATUS_FAILURE;
            }
        }
        let mut url_root = managed(b"https://example.com/") as usize;
        let _url_roots = ManagedRootGuard::new(vec![managed_root(&mut url_root)]);
        let mut options_root = scatto_rt_http_defaults() as usize;
        let _options_roots = ManagedRootGuard::new(vec![managed_root(&mut options_root)]);
        let failure = unsafe {
            scatto_rt_http_request_task(
                session,
                abi::HttpMethod::Get as u32,
                url_root as i64,
                0,
                options_root as i64,
                adapter_stream_open_never as *const () as usize,
                adapter_stream_close_ok as *const () as usize,
                0,
            )
        };
        STREAM_CAP_FAILURE_TASK.store(failure, Ordering::Release);
        if failure == 0 {
            TASK_STATUS_FAILURE
        } else {
            TASK_STATUS_READY
        }
    }

    extern "C" fn create_owned_session_then_pending(_payload: *mut u8) -> i32 {
        let mut result = [0u64; 2];
        unsafe {
            scatto_rt_http_session_options(10, 3, 15_000, 0, result.as_mut_ptr().cast());
        }
        let (tag, options) = session_result(&mut result);
        if tag != abi::HTTP_RESULT_OK {
            return TASK_STATUS_FAILURE;
        }
        if unsafe {
            scatto_rt_http_session(
                options as i64,
                adapter_session_open_ok as *const () as usize,
                adapter_session_close_after_task_removed as *const () as usize,
                result.as_mut_ptr().cast(),
            )
        } != 0
        {
            return TASK_STATUS_FAILURE;
        }
        let (tag, session) = session_result(&mut result);
        if tag != abi::HTTP_RESULT_OK {
            return TASK_STATUS_FAILURE;
        }
        SESSION_CLEANUP_HANDLE.store(session as i64, Ordering::Release);
        TASK_STATUS_PENDING
    }

    extern "C" fn create_owned_session_then_return(_payload: *mut u8) -> i32 {
        let mut result = [0u64; 2];
        unsafe {
            scatto_rt_http_session_options(10, 3, 15_000, 0, result.as_mut_ptr().cast());
        }
        let (tag, options) = session_result(&mut result);
        if tag != abi::HTTP_RESULT_OK {
            return TASK_STATUS_FAILURE;
        }
        if unsafe {
            scatto_rt_http_session(
                options as i64,
                adapter_session_open_ok as *const () as usize,
                adapter_session_close_counted as *const () as usize,
                result.as_mut_ptr().cast(),
            )
        } != 0
        {
            return TASK_STATUS_FAILURE;
        }
        let (tag, session) = session_result(&mut result);
        if tag != abi::HTTP_RESULT_OK {
            return TASK_STATUS_FAILURE;
        }
        SESSION_CLEANUP_HANDLE.store(session as i64, Ordering::Release);
        TASK_STATUS_READY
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
    fn session_handles_open_close_and_failed_open_release_exactly_once() {
        let _guard = test_lock();
        let mut result = [0u64; 2];
        unsafe {
            scatto_rt_http_session_options(10, 3, 15_000, 1, result.as_mut_ptr().cast());
        }
        let (tag, options) = session_result(&mut result);
        assert_eq!(tag, abi::HTTP_RESULT_OK);

        assert_eq!(
            unsafe {
                scatto_rt_http_session(
                    options as i64,
                    adapter_session_open_ok as *const () as usize,
                    adapter_session_close_ok as *const () as usize,
                    result.as_mut_ptr().cast(),
                )
            },
            0
        );
        let (tag, session) = session_result(&mut result);
        assert_eq!(tag, abi::HTTP_RESULT_OK);
        assert!(has_session(session as i64));
        assert_eq!(
            unsafe {
                scatto_rt_http_session_close(
                    session as i64,
                    adapter_session_close_ok as *const () as usize,
                )
            },
            0
        );
        assert!(!has_session(session as i64));
        assert_eq!(
            unsafe {
                scatto_rt_http_session_close(
                    session as i64,
                    adapter_session_close_ok as *const () as usize,
                )
            },
            1
        );

        let live_before = http_state().sessions.iter().flatten().count();
        let options = options as i64;
        assert_eq!(
            unsafe {
                scatto_rt_http_session(
                    options,
                    adapter_session_open_fail as *const () as usize,
                    adapter_session_close_ok as *const () as usize,
                    result.as_mut_ptr().cast(),
                )
            },
            0
        );
        assert_eq!(session_result(&mut result).0, abi::HTTP_RESULT_ERR);
        assert_eq!(
            session_result(&mut result).1,
            abi::HTTP_ERROR_PROTOCOL as u64
        );
        assert_eq!(http_state().sessions.iter().flatten().count(), live_before);
    }

    #[test]
    fn task_removal_closes_its_owned_session_once_after_unlocking_task_table() {
        let _guard = test_lock();
        SESSION_CLEANUP_CLOSES.store(0, Ordering::Release);
        SESSION_CLEANUP_HANDLE.store(0, Ordering::Release);
        let task = unsafe {
            scatto_rt_task_new(
                create_owned_session_then_return as *const () as usize,
                ptr::null(),
                0,
                8,
                0,
            )
        };
        assert_ne!(task, 0);
        SESSION_CLEANUP_OWNER.store(task, Ordering::Release);
        assert_eq!(
            unsafe { scatto_rt_task_await(task, ptr::null_mut(), 0, 0) },
            TASK_STATUS_READY
        );
        let session = SESSION_CLEANUP_HANDLE.load(Ordering::Acquire);
        assert_ne!(session, 0);
        assert!(!has_session(session));
        assert_eq!(SESSION_CLEANUP_CLOSES.load(Ordering::Acquire), 1);
        cleanup_owned_session(session);
        assert_eq!(SESSION_CLEANUP_CLOSES.load(Ordering::Acquire), 1);
    }

    #[test]
    fn removing_a_parked_task_closes_its_owned_session_after_task_removal() {
        let _guard = test_lock();
        SESSION_CLEANUP_CLOSES.store(0, Ordering::Release);
        SESSION_CLEANUP_HANDLE.store(0, Ordering::Release);
        let task = unsafe {
            scatto_rt_task_new(
                create_owned_session_then_pending as *const () as usize,
                ptr::null(),
                0,
                8,
                0,
            )
        };
        assert_ne!(task, 0);
        SESSION_CLEANUP_OWNER.store(task, Ordering::Release);
        assert_eq!(
            unsafe { scatto_rt_task_await(task, ptr::null_mut(), 0, 0) },
            TASK_STATUS_FAILURE
        );
        let session = SESSION_CLEANUP_HANDLE.load(Ordering::Acquire);
        assert_ne!(session, 0);
        assert!(!has_session(session));
        assert_eq!(crate::task::task_state(task), None);
        assert_eq!(SESSION_CLEANUP_CLOSES.load(Ordering::Acquire), 1);
        cleanup_owned_session(session);
        assert_eq!(SESSION_CLEANUP_CLOSES.load(Ordering::Acquire), 1);
    }

    #[test]
    fn response_stream_cleanup_is_exactly_once_on_close_session_and_task_removal() {
        let _guard = test_lock();
        STREAM_CLEANUP_CLOSES.store(0, Ordering::Release);
        STREAM_TASK_ACTION.store(1, Ordering::Release);
        let task = unsafe {
            scatto_rt_task_new(
                create_owned_stream_with_action as *const () as usize,
                ptr::null(),
                0,
                8,
                0,
            )
        };
        assert_eq!(
            unsafe { scatto_rt_task_await(task, ptr::null_mut(), 0, 0) },
            TASK_STATUS_READY
        );
        assert_eq!(STREAM_CLEANUP_CLOSES.load(Ordering::Acquire), 1);
        assert_eq!(
            unsafe {
                scatto_rt_http_stream_close(
                    STREAM_CLEANUP_HANDLE.load(Ordering::Acquire),
                    adapter_stream_close_counted as *const () as usize,
                )
            },
            0
        );
        cleanup_owned_session(STREAM_CLEANUP_SESSION.load(Ordering::Acquire));
        assert_eq!(STREAM_CLEANUP_CLOSES.load(Ordering::Acquire), 1);

        STREAM_TASK_ACTION.store(2, Ordering::Release);
        let task = unsafe {
            scatto_rt_task_new(
                create_owned_stream_with_action as *const () as usize,
                ptr::null(),
                0,
                8,
                0,
            )
        };
        assert_eq!(
            unsafe { scatto_rt_task_await(task, ptr::null_mut(), 0, 0) },
            TASK_STATUS_READY
        );
        assert_eq!(STREAM_CLEANUP_CLOSES.load(Ordering::Acquire), 2);
        cleanup_owned_session(STREAM_CLEANUP_SESSION.load(Ordering::Acquire));
        assert_eq!(STREAM_CLEANUP_CLOSES.load(Ordering::Acquire), 2);

        STREAM_TASK_ACTION.store(0, Ordering::Release);
        let task = unsafe {
            scatto_rt_task_new(
                create_owned_stream_with_action as *const () as usize,
                ptr::null(),
                0,
                8,
                0,
            )
        };
        assert_eq!(
            unsafe { scatto_rt_task_await(task, ptr::null_mut(), 0, 0) },
            TASK_STATUS_FAILURE
        );
        assert_eq!(STREAM_CLEANUP_CLOSES.load(Ordering::Acquire), 3);
        cleanup_owned_session(STREAM_CLEANUP_SESSION.load(Ordering::Acquire));
        assert_eq!(STREAM_CLEANUP_CLOSES.load(Ordering::Acquire), 3);
    }

    #[test]
    fn cancelling_a_pending_pull_closes_its_stream_and_discards_late_completion() {
        let _guard = test_lock();
        STREAM_CLEANUP_CLOSES.store(0, Ordering::Release);
        let task = unsafe {
            scatto_rt_task_new(
                create_stream_then_cancel_pending_pull as *const () as usize,
                ptr::null(),
                0,
                8,
                0,
            )
        };
        let status = unsafe { scatto_rt_task_await(task, ptr::null_mut(), 0, 0) };
        assert_eq!(status, TASK_STATUS_READY);
        let stream = STREAM_CLEANUP_HANDLE.load(Ordering::Acquire);
        let session = STREAM_CLEANUP_SESSION.load(Ordering::Acquire);
        let child = STREAM_PENDING_CHILD.load(Ordering::Acquire);
        assert_ne!(child, 0);
        assert_eq!(crate::task::task_state(child), None);
        assert!(stream_status_and_headers(stream).is_none());
        assert_eq!(STREAM_CLEANUP_CLOSES.load(Ordering::Acquire), 1);
        assert_eq!(
            scatto_rt_http_complete(
                STREAM_PENDING_REQUEST.load(Ordering::Acquire) as u64,
                abi::HTTP_ERROR_CANCELLED,
                0,
                ptr::null(),
                0,
            ),
            1,
            "a completion after request removal must be stale"
        );
        cleanup_owned_session(session);
        assert_eq!(STREAM_CLEANUP_CLOSES.load(Ordering::Acquire), 1);
    }

    #[test]
    fn response_stream_cap_returns_protocol_error_as_a_task_result() {
        let _guard = test_lock();
        STREAM_CAP_FAILURE_TASK.store(0, Ordering::Release);
        let owner = unsafe {
            scatto_rt_task_new(
                create_stream_cap_failure as *const () as usize,
                ptr::null(),
                0,
                8,
                0,
            )
        };
        assert_eq!(
            unsafe { scatto_rt_task_await(owner, ptr::null_mut(), 0, 0) },
            TASK_STATUS_READY
        );
        assert_eq!(
            http_state().streams.iter().flatten().count(),
            0,
            "owner completion must clean all admitted streams"
        );
        let failure = STREAM_CAP_FAILURE_TASK.load(Ordering::Acquire);
        assert_ne!(failure, 0);
        let mut result = [0u64; 2];
        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    failure,
                    result.as_mut_ptr().cast(),
                    0,
                    abi::HTTP_RESULT_SIZE,
                )
            },
            TASK_STATUS_READY
        );
        assert_eq!(
            session_result(&mut result),
            (abi::HTTP_RESULT_ERR, abi::HTTP_ERROR_PROTOCOL as u64)
        );
    }

    unsafe extern "C" fn adapter_session_open_fail(
        _session_id: u64,
        _options: *const u8,
        _options_len: usize,
    ) -> i32 {
        abi::HTTP_SUBMIT_LIMIT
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
