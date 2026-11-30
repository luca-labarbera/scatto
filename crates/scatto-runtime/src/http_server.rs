//! Managed values for the compiler-recognised `std.http_server` surface.

use std::collections::BTreeMap;
use std::ptr;
use std::sync::{Mutex, OnceLock};

use scatto_abi as abi;

const RESULT_OK: u32 = 1;
const RESULT_ERR: u32 = 0;
const ERROR_INVALID_OPTIONS: u32 = 0;
const ERROR_INVALID_ROUTE: u32 = 1;
const ERROR_INVALID_RESPONSE: u32 = 3;
const ERROR_DENIED: u32 = 4;
const MAX_HEADERS: usize = 64;
const MAX_HEADER_NAME_BYTES: usize = 128;
const MAX_HEADER_VALUE_BYTES: usize = 4_096;
const MAX_HEADER_TOTAL_BYTES: usize = 16 * 1024;
const MAX_PATH_BYTES: usize = 2_048;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_OPTIONS: usize = 72;

#[repr(C, align(8))]
struct ArrayBlob([u8; 96]);

const fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
    let raw = value.to_le_bytes();
    bytes[offset] = raw[0];
    bytes[offset + 1] = raw[1];
}

const fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    let raw = value.to_le_bytes();
    let mut index = 0;
    while index < raw.len() {
        bytes[offset + index] = raw[index];
        index += 1;
    }
}

const fn array_blob() -> [u8; 96] {
    let mut bytes = [0u8; 96];
    put_u32(&mut bytes, 0, abi::ROOT_DESCRIPTOR_MAGIC);
    put_u16(&mut bytes, 4, abi::ROOT_DESCRIPTOR_VERSION);
    put_u16(&mut bytes, 6, abi::ROOT_KIND_ARRAY);
    put_u32(&mut bytes, 8, 8);
    put_u32(&mut bytes, 12, 8);
    put_u32(&mut bytes, 20, 1);
    put_u32(&mut bytes, 24, abi::ROOT_HEADER_SIZE as u32);
    put_u32(&mut bytes, 36, 96);
    let child = abi::ROOT_HEADER_SIZE;
    put_u32(&mut bytes, child, abi::ROOT_DESCRIPTOR_MAGIC);
    put_u16(&mut bytes, child + 4, abi::ROOT_DESCRIPTOR_VERSION);
    put_u16(&mut bytes, child + 6, abi::ROOT_KIND_POINTER);
    put_u32(&mut bytes, child + 8, 8);
    put_u32(&mut bytes, child + 12, 8);
    put_u32(&mut bytes, child + 36, 96);
    bytes
}

static HEADER_ARRAY_BLOB: ArrayBlob = ArrayBlob(array_blob());
static STRING_ARRAY_BLOB: ArrayBlob = ArrayBlob(array_blob());

static HEADER_ARRAY_DESCRIPTOR: OnceLock<crate::ObjectDescriptor> = OnceLock::new();
static STRING_ARRAY_DESCRIPTOR: OnceLock<crate::ObjectDescriptor> = OnceLock::new();

struct StartOutcome {
    error: Option<u32>,
    port: Option<u16>,
}

struct StartRequest {
    task: i64,
    task_generation: u32,
    adapter_generation: u32,
    server_handle: i64,
    handler_timeout_ms: u64,
    outcome: Option<StartOutcome>,
}

struct StopRequest {
    task: i64,
    task_generation: u32,
    adapter_generation: u32,
    server_handle: i64,
    outcome: Option<Result<(), u32>>,
}

struct NextRequest {
    task: i64,
    task_generation: u32,
    adapter_generation: u32,
    outcome: Option<Result<Vec<u8>, u32>>,
}

struct ReplyRequest {
    task: i64,
    task_generation: u32,
    adapter_generation: u32,
    outcome: Option<Result<(), u32>>,
}

#[derive(Clone, Copy)]
pub(crate) enum TaskContext {
    Start {
        op_id: u64,
        server_handle: i64,
        generation: u32,
        adapter_submit: usize,
    },
    Stop {
        op_id: u64,
        server_handle: i64,
    },
    Next {
        op_id: u64,
        generation: u32,
        adapter_submit: usize,
    },
    Reply {
        op_id: u64,
        generation: u32,
        adapter_submit: usize,
    },
    Run {
        server_handle: i64,
        adapter_submit: usize,
    },
}

struct RootFrame {
    active: bool,
    _entries: Vec<crate::RootEntry>,
}

impl RootFrame {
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

impl Drop for RootFrame {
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

struct RunRequest {
    task: i64,
    server_handle: i64,
    handler_poll: usize,
    handler_descriptor: usize,
    handler_payload_size: usize,
    handler_payload_align: usize,
    handler_route_offset: usize,
    handler_request_offset: usize,
    handler_result_size: usize,
    next_result_descriptor: usize,
    reply_result_descriptor: usize,
    adapter_submit: usize,
    handler_timeout_ms: u64,
}

struct ServerRecord {
    generation: u32,
    port: u16,
    active: bool,
    handler_timeout_ms: u64,
}

#[derive(Default)]
struct ServerState {
    next_operation_id: u64,
    starts: std::collections::BTreeMap<u64, StartRequest>,
    stops: std::collections::BTreeMap<u64, StopRequest>,
    nexts: BTreeMap<u64, NextRequest>,
    replies: BTreeMap<u64, ReplyRequest>,
    runs: BTreeMap<u64, RunRequest>,
    servers: Vec<Option<ServerRecord>>,
    server_generations: Vec<u32>,
}

static SERVER_STATE: Mutex<ServerState> = Mutex::new(ServerState {
    next_operation_id: 1,
    starts: std::collections::BTreeMap::new(),
    stops: std::collections::BTreeMap::new(),
    nexts: BTreeMap::new(),
    replies: BTreeMap::new(),
    runs: BTreeMap::new(),
    servers: Vec::new(),
    server_generations: Vec::new(),
});

fn server_state() -> std::sync::MutexGuard<'static, ServerState> {
    SERVER_STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn split_server_handle(handle: i64) -> Option<(usize, u32)> {
    if handle <= 0 {
        return None;
    }
    let raw = handle as u64;
    let slot = u32::try_from(raw & 0xffff_ffff).ok()?;
    let generation = u32::try_from(raw >> 32).ok()?;
    (slot != 0 && generation != 0).then_some((slot as usize - 1, generation))
}

fn allocate_server_slot(state: &mut ServerState) -> Option<i64> {
    let index = state
        .servers
        .iter()
        .position(Option::is_none)
        .unwrap_or_else(|| {
            state.servers.push(None);
            state.servers.len() - 1
        });
    let generation = state
        .server_generations
        .get(index)
        .copied()
        .unwrap_or(0)
        .wrapping_add(1)
        .max(1);
    if index == state.server_generations.len() {
        state.server_generations.push(generation);
    } else {
        state.server_generations[index] = generation;
    }
    state.servers[index] = Some(ServerRecord {
        generation,
        port: 0,
        active: false,
        handler_timeout_ms: 0,
    });
    Some((i64::from(generation) << 32) | i64::from(u32::try_from(index + 1).ok()?))
}

fn release_server_slot(state: &mut ServerState, handle: i64) {
    if let Some((index, generation)) = split_server_handle(handle)
        && state
            .servers
            .get(index)
            .and_then(Option::as_ref)
            .is_some_and(|record| record.generation == generation)
    {
        state.servers[index] = None;
    }
}

fn task_generation(handle: i64) -> u32 {
    u32::try_from(handle as u64 >> 32).unwrap_or(0)
}

fn server_generation(handle: i64) -> u32 {
    task_generation(handle)
}

fn network_listen_policy_allows(
    port: u16,
    mut read: impl FnMut(&str) -> Option<std::ffi::OsString>,
) -> bool {
    let Some(raw_count) = read(abi::http_server::NETWORK_LISTEN_COUNT_ENV) else {
        return false;
    };
    let Some(count) = raw_count
        .to_str()
        .and_then(|value| value.parse::<usize>().ok())
    else {
        return false;
    };
    if count == 0 || count > abi::http_server::HTTP_SERVER_MAX_ENDPOINTS {
        return false;
    }
    let mut matches_requested_port = false;
    for index in 0..count {
        let key = format!(
            "{}{index}",
            abi::http_server::NETWORK_LISTEN_ENDPOINT_ENV_PREFIX
        );
        let Some(raw_endpoint) = read(&key) else {
            return false;
        };
        let Some(endpoint) = raw_endpoint.to_str() else {
            return false;
        };
        let Some(authorized_port) = abi::http_server::parse_loopback_endpoint(endpoint) else {
            return false;
        };
        matches_requested_port |= authorized_port == port;
    }
    matches_requested_port
}

fn next_operation(state: &mut ServerState) -> u64 {
    let id = state.next_operation_id;
    state.next_operation_id = state.next_operation_id.saturating_add(1).max(1);
    id
}

fn array_descriptor(
    slot: &'static OnceLock<crate::ObjectDescriptor>,
    blob: &'static ArrayBlob,
) -> &'static crate::ObjectDescriptor {
    slot.get_or_init(|| crate::ObjectDescriptor {
        magic: abi::OBJECT_DESCRIPTOR_MAGIC,
        version: abi::OBJECT_DESCRIPTOR_VERSION,
        kind: crate::OBJECT_KIND_ARRAY,
        align: 8,
        payload_align: 8,
        root_blob: blob as *const ArrayBlob as usize,
        root_offset: 0,
        reserved: 0,
    })
}

fn managed_bytes(value: i64, kind: u16) -> &'static [u8] {
    if value <= 0 {
        crate::runtime_failure("scatto runtime: invalid managed http_server handle\n");
    }
    crate::validate_text_object(value as usize, kind)
}

fn managed_string(value: i64) -> &'static [u8] {
    managed_bytes(value, crate::OBJECT_KIND_STRING)
}

fn managed_data(value: i64) -> &'static [u8] {
    managed_bytes(value, crate::OBJECT_KIND_BYTES)
}

fn write_u32_at(output: *mut u8, offset: usize, value: u32) {
    // SAFETY: callers allocate the documented output slot.
    unsafe { ptr::write_unaligned(output.add(offset) as *mut u32, value.to_le()) };
}

fn write_i64_at(output: *mut u8, offset: usize, value: i64) {
    // SAFETY: callers allocate the documented output slot.
    unsafe { ptr::write_unaligned(output.add(offset) as *mut i64, value.to_le()) };
}

fn write_ok(output: *mut u8, value: i64) {
    if output.is_null() {
        crate::runtime_failure("scatto runtime: null http_server result storage\n");
    }
    // SAFETY: generated callers reserve HTTP_SERVER_RESULT_SIZE bytes.
    unsafe { ptr::write_bytes(output, 0, abi::http_server::HTTP_SERVER_RESULT_SIZE) };
    write_u32_at(
        output,
        abi::http_server::HTTP_SERVER_RESULT_TAG_OFFSET,
        RESULT_OK,
    );
    write_i64_at(
        output,
        abi::http_server::HTTP_SERVER_RESULT_PAYLOAD_OFFSET,
        value,
    );
}

fn write_error(output: *mut u8, error: u32) {
    if output.is_null() {
        crate::runtime_failure("scatto runtime: null http_server result storage\n");
    }
    // SAFETY: generated callers reserve HTTP_SERVER_RESULT_SIZE bytes.
    unsafe { ptr::write_bytes(output, 0, abi::http_server::HTTP_SERVER_RESULT_SIZE) };
    write_u32_at(
        output,
        abi::http_server::HTTP_SERVER_RESULT_TAG_OFFSET,
        RESULT_ERR,
    );
    write_u32_at(
        output,
        abi::http_server::HTTP_SERVER_RESULT_PAYLOAD_OFFSET,
        error,
    );
}

fn alloc_object(payload: &[u8]) -> i64 {
    crate::alloc_text(crate::OBJECT_KIND_BYTES, payload) as i64
}

fn valid_method(method: u32) -> bool {
    method <= abi::http_server::HTTP_SERVER_METHOD_OPTIONS
}

fn valid_request_method(method: u32) -> bool {
    valid_method(method) || method == u32::MAX
}

fn valid_origin_path(path: &[u8]) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH_BYTES
        && path[0] == b'/'
        && path
            .iter()
            .all(|byte| byte.is_ascii() && !byte.is_ascii_control() && !byte.is_ascii_whitespace())
        && !path.contains(&b'?')
        && !path.contains(&b'#')
        && valid_percent_escapes(path)
}

fn valid_percent_escapes(path: &[u8]) -> bool {
    let mut index = 0;
    while index < path.len() {
        if path[index] == b'%' {
            if index + 2 >= path.len()
                || !path[index + 1].is_ascii_hexdigit()
                || !path[index + 2].is_ascii_hexdigit()
            {
                return false;
            }
            index += 3;
        } else {
            index += 1;
        }
    }
    true
}

fn valid_header_name(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= MAX_HEADER_NAME_BYTES
        && name.iter().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    *byte,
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

fn valid_header_value(value: &[u8]) -> bool {
    value.len() <= MAX_HEADER_VALUE_BYTES
        && value
            .iter()
            .all(|byte| *byte == b'\t' || (0x20..=0x7e).contains(byte))
}

fn options_payload(values: &[i64; 9]) -> Result<Vec<u8>, u32> {
    let port = u16::try_from(values[0]).map_err(|_| ERROR_INVALID_OPTIONS)?;
    if !(abi::http_server::HTTP_SERVER_MIN_PORT..=abi::http_server::HTTP_SERVER_MAX_PORT)
        .contains(&port)
        || !(1..=32).contains(&values[1])
        || !(1024..=16 * 1024).contains(&values[2])
        || !(0..=MAX_BODY_BYTES as i64).contains(&values[3])
        || !(0..=MAX_BODY_BYTES as i64).contains(&values[4])
        || !(1..=60_000).contains(&values[5])
        || !(1..=60_000).contains(&values[6])
        || !(1..=60_000).contains(&values[7])
        || !(1..=60_000).contains(&values[8])
    {
        return Err(ERROR_INVALID_OPTIONS);
    }
    let mut payload = vec![0u8; MAX_OPTIONS];
    for (index, value) in values.iter().enumerate() {
        let offset = index * 8;
        payload[offset..offset + 8].copy_from_slice(&(*value as u64).to_le_bytes());
    }
    Ok(payload)
}

fn handler_timeout_from_options(options: i64) -> u64 {
    read_u64(managed_data(options), 56).unwrap_or(0)
}

fn parse_header(value: i64) -> Option<(String, String)> {
    let payload = managed_data(value);
    if payload.len() < 8 {
        return None;
    }
    let name_len = u32::from_le_bytes(payload[0..4].try_into().ok()?) as usize;
    let value_len = u32::from_le_bytes(payload[4..8].try_into().ok()?) as usize;
    let name_end = 8usize.checked_add(name_len)?;
    let value_end = name_end.checked_add(value_len)?;
    if value_end != payload.len() {
        return None;
    }
    let name = std::str::from_utf8(&payload[8..name_end]).ok()?.to_owned();
    let value = std::str::from_utf8(&payload[name_end..value_end])
        .ok()?
        .to_owned();
    (valid_header_name(name.as_bytes()) && valid_header_value(value.as_bytes()))
        .then_some((name, value))
}

type ParsedRequest = (
    u32,
    i64,
    i64,
    Vec<u8>,
    Vec<u8>,
    Vec<(String, String)>,
    Vec<u8>,
);

type ParsedResponse = (u16, Vec<(String, String)>, Vec<u8>);

fn parse_request(value: i64) -> Option<ParsedRequest> {
    let payload = managed_data(value);
    if payload.len() < abi::http_server::HTTP_SERVER_REQUEST_HEADER_SIZE {
        return None;
    }
    let method = u32::from_le_bytes(payload[0..4].try_into().ok()?);
    let route_id = i64::from_le_bytes(payload[8..16].try_into().ok()?);
    let exchange_id = i64::from_le_bytes(payload[16..24].try_into().ok()?);
    let path_len = u32::from_le_bytes(payload[24..28].try_into().ok()?) as usize;
    let query_len = u32::from_le_bytes(payload[28..32].try_into().ok()?) as usize;
    let header_count = u32::from_le_bytes(payload[32..36].try_into().ok()?) as usize;
    let body_len = u64::from_le_bytes(payload[40..48].try_into().ok()?) as usize;
    if !valid_request_method(method) || header_count > MAX_HEADERS {
        return None;
    }
    let mut cursor = abi::http_server::HTTP_SERVER_REQUEST_HEADER_SIZE;
    let path_end = cursor.checked_add(path_len)?;
    let query_end = path_end.checked_add(query_len)?;
    if query_end > payload.len() {
        return None;
    }
    let path = payload[cursor..path_end].to_vec();
    let query = payload[path_end..query_end].to_vec();
    if !valid_origin_path(&path) {
        return None;
    }
    cursor = query_end;
    let mut headers = Vec::with_capacity(header_count);
    for _ in 0..header_count {
        let record =
            payload.get(cursor..cursor + abi::http_server::HTTP_SERVER_HEADER_RECORD_SIZE)?;
        let name_len = u32::from_le_bytes(record[0..4].try_into().ok()?) as usize;
        let value_len = u32::from_le_bytes(record[4..8].try_into().ok()?) as usize;
        cursor += abi::http_server::HTTP_SERVER_HEADER_RECORD_SIZE;
        let name_end = cursor.checked_add(name_len)?;
        let value_end = name_end.checked_add(value_len)?;
        let name = std::str::from_utf8(payload.get(cursor..name_end)?)
            .ok()?
            .to_owned();
        let header_value = std::str::from_utf8(payload.get(name_end..value_end)?)
            .ok()?
            .to_owned();
        if !valid_header_name(name.as_bytes()) || !valid_header_value(header_value.as_bytes()) {
            return None;
        }
        cursor = value_end;
        headers.push((name, header_value));
    }
    let body_end = cursor.checked_add(body_len)?;
    if body_end != payload.len() {
        return None;
    }
    Some((
        method,
        route_id,
        exchange_id,
        path,
        query,
        headers,
        payload[cursor..body_end].to_vec(),
    ))
}

fn array_headers(value: i64) -> Vec<(String, String)> {
    if value <= 0 {
        return Vec::new();
    }
    let payload = value as usize;
    let descriptor = crate::validate_object_descriptor(crate::object_header(payload).1.descriptor);
    let (header, data_offset, _, stride) = crate::array_header(payload, descriptor);
    if header.length > MAX_HEADERS {
        return Vec::new();
    }
    let mut headers = Vec::with_capacity(header.length);
    for index in 0..header.length {
        let address = payload
            .checked_add(data_offset)
            .and_then(|base| base.checked_add(index.checked_mul(stride)?))
            .unwrap_or_else(|| crate::runtime_failure("scatto runtime: server array overflow\n"));
        // SAFETY: the descriptor establishes an eight-byte managed pointer slot.
        let handle = unsafe { ptr::read_unaligned(address as *const i64) };
        if let Some(header) = parse_header(handle) {
            headers.push(header);
        } else {
            crate::runtime_failure("scatto runtime: invalid server header in array\n");
        }
    }
    headers
}

fn response_payload(status: i64, headers: i64, body: i64) -> Result<Vec<u8>, u32> {
    let status = u16::try_from(status).map_err(|_| ERROR_INVALID_RESPONSE)?;
    if !(200..=599).contains(&status) {
        return Err(ERROR_INVALID_RESPONSE);
    }
    let body = managed_data(body);
    if body.len() > MAX_BODY_BYTES || matches!(status, 204 | 304) && !body.is_empty() {
        return Err(ERROR_INVALID_RESPONSE);
    }
    let headers = array_headers(headers);
    if headers.len() > MAX_HEADERS {
        return Err(ERROR_INVALID_RESPONSE);
    }
    let mut total_headers = 0usize;
    for (name, value) in &headers {
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "connection"
                | "content-length"
                | "transfer-encoding"
                | "trailer"
                | "upgrade"
                | "keep-alive"
                | "proxy-connection"
                | "te"
                | "host"
        ) {
            return Err(ERROR_INVALID_RESPONSE);
        }
        total_headers = total_headers
            .checked_add(name.len())
            .and_then(|total| total.checked_add(value.len()))
            .ok_or(ERROR_INVALID_RESPONSE)?;
    }
    if total_headers > MAX_HEADER_TOTAL_BYTES {
        return Err(ERROR_INVALID_RESPONSE);
    }
    let mut payload = Vec::new();
    payload.extend_from_slice(&status.to_le_bytes());
    payload.extend_from_slice(&(headers.len() as u32).to_le_bytes());
    payload.extend_from_slice(&(body.len() as u64).to_le_bytes());
    for (name, value) in &headers {
        payload.extend_from_slice(&(name.len() as u32).to_le_bytes());
        payload.extend_from_slice(&(value.len() as u32).to_le_bytes());
        payload.extend_from_slice(name.as_bytes());
        payload.extend_from_slice(value.as_bytes());
    }
    payload.extend_from_slice(body);
    Ok(payload)
}

fn header_values_payload(request: i64, name: i64) -> Vec<u8> {
    let name = managed_string(name);
    if !valid_header_name(name) {
        return Vec::new();
    }
    let Some((_, _, _, _, _, headers, _)) = parse_request(request) else {
        return Vec::new();
    };
    headers
        .into_iter()
        .filter(|(candidate, _)| {
            candidate.eq_ignore_ascii_case(std::str::from_utf8(name).unwrap_or(""))
        })
        .map(|(_, value)| value)
        .collect::<Vec<_>>()
        .join("\0")
        .into_bytes()
}

fn read_u64(payload: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        payload.get(offset..offset + 8)?.try_into().ok()?,
    ))
}

fn parse_route_handle(value: i64) -> Option<(u32, Vec<u8>, i64)> {
    let payload = managed_data(value);
    if payload.len() < abi::http_server::HTTP_SERVER_ROUTE_HEADER_SIZE {
        return None;
    }
    let method = u32::from_le_bytes(payload[0..4].try_into().ok()?);
    let path_len = u32::from_le_bytes(payload[4..8].try_into().ok()?) as usize;
    let id = i64::from_le_bytes(payload[8..16].try_into().ok()?);
    let end = 16usize.checked_add(path_len)?;
    if end != payload.len() || id < 0 || !valid_method(method) {
        return None;
    }
    let path = payload[16..end].to_vec();
    valid_origin_path(&path).then_some((method, path, id))
}

fn routes_from_array(handle: i64) -> Option<Vec<(u32, Vec<u8>, i64)>> {
    if handle <= 0 {
        return None;
    }
    let payload = handle as usize;
    let descriptor = crate::validate_object_descriptor(crate::object_header(payload).1.descriptor);
    if descriptor.kind != crate::OBJECT_KIND_ARRAY {
        return None;
    }
    let (header, data_offset, _, stride) = crate::array_header(payload, descriptor);
    if header.length > abi::http_server::HTTP_SERVER_MAX_ROUTES {
        return None;
    }
    let mut routes = Vec::with_capacity(header.length);
    for index in 0..header.length {
        let address = payload
            .checked_add(data_offset)
            .and_then(|base| base.checked_add(index.checked_mul(stride)?))?;
        // SAFETY: route arrays contain managed pointers with the compiler layout.
        let route = unsafe { ptr::read_unaligned(address as *const i64) };
        routes.push(parse_route_handle(route)?);
    }
    Some(routes)
}

fn build_bind_wire(options: i64, routes: i64) -> Result<(Vec<u8>, u16), u32> {
    let options = managed_data(options);
    if options.len() != abi::http_server::HTTP_SERVER_OPTIONS_SIZE {
        return Err(ERROR_INVALID_OPTIONS);
    }
    let port = u32::try_from(read_u64(options, 0).ok_or(ERROR_INVALID_OPTIONS)?)
        .map_err(|_| ERROR_INVALID_OPTIONS)?;
    if port > u32::from(u16::MAX) {
        return Err(ERROR_INVALID_OPTIONS);
    }
    let max_connections = u32::try_from(read_u64(options, 8).ok_or(ERROR_INVALID_OPTIONS)?)
        .map_err(|_| ERROR_INVALID_OPTIONS)?;
    let routes = routes_from_array(routes).ok_or(ERROR_INVALID_ROUTE)?;
    if routes.len() > abi::http_server::HTTP_SERVER_MAX_ROUTES {
        return Err(ERROR_INVALID_ROUTE);
    }
    let mut payload = vec![0u8; abi::http_server::HTTP_SERVER_BIND_ROUTES_OFFSET];
    payload[..4].copy_from_slice(&port.to_le_bytes());
    payload[4..8].copy_from_slice(&max_connections.to_le_bytes());
    for (field, offset) in [
        (
            16,
            abi::http_server::HTTP_SERVER_BIND_MAX_HEADER_BYTES_OFFSET,
        ),
        (24, abi::http_server::HTTP_SERVER_BIND_MAX_BODY_BYTES_OFFSET),
        (
            32,
            abi::http_server::HTTP_SERVER_BIND_MAX_RESPONSE_BYTES_OFFSET,
        ),
        (
            40,
            abi::http_server::HTTP_SERVER_BIND_REQUEST_TIMEOUT_MS_OFFSET,
        ),
        (
            48,
            abi::http_server::HTTP_SERVER_BIND_WRITE_TIMEOUT_MS_OFFSET,
        ),
        (
            56,
            abi::http_server::HTTP_SERVER_BIND_HANDLER_TIMEOUT_MS_OFFSET,
        ),
        (
            64,
            abi::http_server::HTTP_SERVER_BIND_SHUTDOWN_TIMEOUT_MS_OFFSET,
        ),
    ] {
        payload[offset..offset + 8].copy_from_slice(
            &read_u64(options, field)
                .ok_or(ERROR_INVALID_OPTIONS)?
                .to_le_bytes(),
        );
    }
    payload[abi::http_server::HTTP_SERVER_BIND_ROUTE_COUNT_OFFSET
        ..abi::http_server::HTTP_SERVER_BIND_ROUTE_COUNT_OFFSET + 4]
        .copy_from_slice(&(routes.len() as u32).to_le_bytes());
    for (method, path, id) in routes {
        let mut record = vec![0u8; abi::http_server::HTTP_SERVER_ROUTE_RECORD_SIZE];
        record[..4].copy_from_slice(&method.to_le_bytes());
        record[4..8].copy_from_slice(&(path.len() as u32).to_le_bytes());
        record[8..16].copy_from_slice(&id.to_le_bytes());
        payload.extend_from_slice(&record);
        payload.extend_from_slice(&path);
    }
    let mut wire =
        Vec::with_capacity(abi::http_server::HTTP_SERVER_WIRE_HEADER_SIZE + payload.len());
    wire.extend_from_slice(
        &abi::http_server::HttpServerWireHeader {
            kind: abi::http_server::HTTP_SERVER_OP_BIND,
            payload_len: payload.len() as u64,
        }
        .encode(),
    );
    wire.extend_from_slice(&payload);
    let port = u16::try_from(port).map_err(|_| ERROR_INVALID_OPTIONS)?;
    Ok((wire, port))
}

fn completion_error(status: u32) -> u32 {
    match status {
        abi::http_server::HTTP_SERVER_COMPLETION_OK => 0,
        abi::http_server::HTTP_SERVER_COMPLETION_DENIED => 4,
        abi::http_server::HTTP_SERVER_COMPLETION_BIND => 5,
        abi::http_server::HTTP_SERVER_COMPLETION_LIMIT => 6,
        abi::http_server::HTTP_SERVER_COMPLETION_TIMEOUT => 7,
        abi::http_server::HTTP_SERVER_COMPLETION_CANCELLED => 8,
        abi::http_server::HTTP_SERVER_COMPLETION_IO => 9,
        _ => 10,
    }
}

type AdapterSubmit = unsafe extern "C" fn(u64, u32, u32, u64, u64, *const u8, u64, usize) -> u32;
type AdapterCancel = unsafe extern "C" fn(u64, u32);

fn submit_error(status: u32) -> u32 {
    match status {
        abi::http_server::HTTP_SERVER_SUBMIT_LIMIT => 6,
        abi::http_server::HTTP_SERVER_SUBMIT_INVALID => 10,
        abi::http_server::HTTP_SERVER_SUBMIT_CLOSED => 9,
        _ => 10,
    }
}

fn task_payload_with_id(op_id: u64) -> [u8; 24] {
    let mut payload = [0u8; 24];
    payload[16..24].copy_from_slice(&op_id.to_ne_bytes());
    payload
}

fn post_task(task: i64, generation: u32) {
    match crate::task::scatto_rt_reactor_post(task, generation, 0) {
        0 => {}
        1 => crate::runtime_failure("scatto runtime: reactor inbox is full\n"),
        2 => crate::runtime_failure("scatto runtime: reactor wake target is invalid\n"),
        _ => crate::runtime_failure("scatto runtime: reactor wake failed\n"),
    }
}

extern "C" fn server_start_poll(payload: *mut u8) -> i32 {
    if payload.is_null() {
        return abi::TASK_STATUS_FAILURE;
    }
    // SAFETY: the task payload has the documented 24-byte server layout.
    let op_id = unsafe { ptr::read_unaligned(payload.add(16) as *const u64) };
    let request = server_state().starts.remove(&op_id);
    let Some(request) = request else {
        return abi::TASK_STATUS_FAILURE;
    };
    let Some(outcome) = request.outcome else {
        server_state().starts.insert(op_id, request);
        return abi::TASK_STATUS_PENDING;
    };
    if let Some(port) = outcome.port {
        let mut state = server_state();
        if let Some((slot, generation)) = split_server_handle(request.server_handle)
            && let Some(record) = state.servers.get_mut(slot).and_then(Option::as_mut)
            && record.generation == generation
        {
            record.port = port;
            record.active = true;
            record.handler_timeout_ms = request.handler_timeout_ms;
        }
        write_ok(payload, request.server_handle);
    } else {
        release_server_slot(&mut server_state(), request.server_handle);
        write_error(payload, outcome.error.unwrap_or(10));
    }
    crate::task::clear_http_server_context(request.task);
    abi::TASK_STATUS_READY
}

extern "C" fn server_stop_poll(payload: *mut u8) -> i32 {
    if payload.is_null() {
        return abi::TASK_STATUS_FAILURE;
    }
    // SAFETY: the task payload has the documented 24-byte server layout.
    let op_id = unsafe { ptr::read_unaligned(payload.add(16) as *const u64) };
    let request = server_state().stops.remove(&op_id);
    let Some(request) = request else {
        return abi::TASK_STATUS_FAILURE;
    };
    let Some(outcome) = request.outcome else {
        server_state().stops.insert(op_id, request);
        return abi::TASK_STATUS_PENDING;
    };
    match outcome {
        Ok(()) => {
            release_server_slot(&mut server_state(), request.server_handle);
            write_ok(payload, 0);
        }
        Err(error) => write_error(payload, error),
    }
    crate::task::clear_http_server_context(request.task);
    abi::TASK_STATUS_READY
}

extern "C" fn server_next_poll(payload: *mut u8) -> i32 {
    if payload.is_null() {
        return abi::TASK_STATUS_FAILURE;
    }
    let op_id = unsafe { ptr::read_unaligned(payload.add(16) as *const u64) };
    let request = server_state().nexts.remove(&op_id);
    let Some(request) = request else {
        return abi::TASK_STATUS_FAILURE;
    };
    let Some(outcome) = request.outcome else {
        server_state().nexts.insert(op_id, request);
        return abi::TASK_STATUS_PENDING;
    };
    match outcome {
        Ok(bytes) => write_ok(payload, alloc_object(&bytes)),
        Err(error) => write_error(payload, error),
    }
    crate::task::clear_http_server_context(request.task);
    abi::TASK_STATUS_READY
}

extern "C" fn server_reply_poll(payload: *mut u8) -> i32 {
    if payload.is_null() {
        return abi::TASK_STATUS_FAILURE;
    }
    let op_id = unsafe { ptr::read_unaligned(payload.add(16) as *const u64) };
    let request = server_state().replies.remove(&op_id);
    let Some(request) = request else {
        return abi::TASK_STATUS_FAILURE;
    };
    let Some(outcome) = request.outcome else {
        server_state().replies.insert(op_id, request);
        return abi::TASK_STATUS_PENDING;
    };
    match outcome {
        Ok(()) => write_ok(payload, 0),
        Err(error) => write_error(payload, error),
    }
    crate::task::clear_http_server_context(request.task);
    abi::TASK_STATUS_READY
}

fn create_next_task(server: i64, descriptor: usize, adapter_submit: usize) -> i64 {
    let mut state = server_state();
    if !server_active(&state, server) {
        return 0;
    }
    let op_id = next_operation(&mut state);
    let adapter_generation = server_generation(server);
    let payload = task_payload_with_id(op_id);
    let task = unsafe {
        crate::task::task_new_with_context(
            server_next_poll as *const () as usize,
            payload.as_ptr(),
            payload.len(),
            8,
            descriptor,
            None,
            true,
        )
    };
    if task == 0 {
        return 0;
    }
    let task_generation = task_generation(task);
    state.nexts.insert(
        op_id,
        NextRequest {
            task,
            task_generation,
            adapter_generation,
            outcome: None,
        },
    );
    drop(state);
    crate::task::set_http_server_context(
        task,
        TaskContext::Next {
            op_id,
            generation: adapter_generation,
            adapter_submit,
        },
    );
    let wire = abi::http_server::HttpServerWireHeader {
        kind: abi::http_server::HTTP_SERVER_OP_NEXT,
        payload_len: 0,
    }
    .encode();
    submit_operation(
        adapter_submit,
        op_id,
        adapter_generation,
        abi::http_server::HTTP_SERVER_OP_NEXT,
        server as u64,
        &wire,
        |status| {
            if let Some(request) = server_state().nexts.get_mut(&op_id) {
                request.outcome = Some(Err(submit_error(status)));
            }
        },
    );
    task
}

fn create_reply_task(
    server: i64,
    exchange_id: u64,
    response: i64,
    descriptor: usize,
    adapter_submit: usize,
) -> i64 {
    let Some((status, headers, body)) = parse_response(response) else {
        return 0;
    };
    let mut state = server_state();
    if !server_active(&state, server) {
        return 0;
    }
    let op_id = next_operation(&mut state);
    let adapter_generation = server_generation(server);
    let payload = task_payload_with_id(op_id);
    let task = unsafe {
        crate::task::task_new_with_context(
            server_reply_poll as *const () as usize,
            payload.as_ptr(),
            payload.len(),
            8,
            descriptor,
            None,
            true,
        )
    };
    if task == 0 {
        return 0;
    }
    state.replies.insert(
        op_id,
        ReplyRequest {
            task,
            task_generation: task_generation(task),
            adapter_generation,
            outcome: None,
        },
    );
    drop(state);
    crate::task::set_http_server_context(
        task,
        TaskContext::Reply {
            op_id,
            generation: adapter_generation,
            adapter_submit,
        },
    );
    let wire = reply_wire(exchange_id, status, &headers, &body);
    submit_operation(
        adapter_submit,
        op_id,
        adapter_generation,
        abi::http_server::HTTP_SERVER_OP_REPLY,
        server as u64,
        &wire,
        |status| {
            if let Some(request) = server_state().replies.get_mut(&op_id) {
                request.outcome = Some(Err(submit_error(status)));
            }
        },
    );
    task
}

fn submit_operation(
    adapter_submit: usize,
    op_id: u64,
    generation: u32,
    kind: u32,
    server_id: u64,
    wire: &[u8],
    rejected: impl FnOnce(u32),
) {
    if adapter_submit == 0 {
        rejected(abi::http_server::HTTP_SERVER_SUBMIT_CLOSED);
        return;
    }
    let submit: AdapterSubmit = unsafe { std::mem::transmute(adapter_submit) };
    let status = unsafe {
        submit(
            op_id,
            generation,
            kind,
            server_id,
            0,
            wire.as_ptr(),
            wire.len() as u64,
            scatto_rt_http_server_complete as *const () as usize,
        )
    };
    if status != abi::http_server::HTTP_SERVER_SUBMIT_OK {
        rejected(status);
    }
}

fn cancel_adapter(adapter_submit: usize, op_id: u64, generation: u32) {
    if adapter_submit == 0 {
        return;
    }
    let cancel: AdapterCancel = unsafe { std::mem::transmute(adapter_submit) };
    unsafe { cancel(op_id, generation) };
}

fn schedule_detached_stop(server_handle: i64, adapter_submit: usize) {
    let mut state = server_state();
    if state
        .stops
        .values()
        .any(|request| request.server_handle == server_handle && request.task == 0)
    {
        return;
    }
    let op_id = next_operation(&mut state);
    state.stops.insert(
        op_id,
        StopRequest {
            task: 0,
            task_generation: 0,
            adapter_generation: server_generation(server_handle),
            server_handle,
            outcome: None,
        },
    );
    drop(state);
    if adapter_submit == 0 {
        let mut state = server_state();
        state.stops.remove(&op_id);
        release_server_slot(&mut state, server_handle);
        return;
    }
    let wire = abi::http_server::HttpServerWireHeader {
        kind: abi::http_server::HTTP_SERVER_OP_STOP,
        payload_len: 0,
    }
    .encode();
    let submit: AdapterSubmit = unsafe { std::mem::transmute(adapter_submit) };
    let status = unsafe {
        submit(
            op_id,
            server_generation(server_handle),
            abi::http_server::HTTP_SERVER_OP_STOP,
            server_handle as u64,
            0,
            wire.as_ptr(),
            wire.len() as u64,
            scatto_rt_http_server_complete as *const () as usize,
        )
    };
    if status != abi::http_server::HTTP_SERVER_SUBMIT_OK {
        let mut state = server_state();
        state.stops.remove(&op_id);
        release_server_slot(&mut state, server_handle);
        crate::runtime_failure("scatto runtime: server cleanup stop was rejected\n");
    }
}

pub(crate) fn cleanup_task_context(context: TaskContext) {
    match context {
        TaskContext::Start {
            op_id,
            server_handle,
            generation,
            adapter_submit,
        } => {
            let removed = server_state().starts.remove(&op_id).is_some();
            cancel_adapter(adapter_submit, op_id, generation);
            if removed {
                schedule_detached_stop(server_handle, adapter_submit);
            } else {
                release_server_slot(&mut server_state(), server_handle);
            }
        }
        TaskContext::Stop {
            op_id,
            server_handle,
            ..
        } => {
            let mut state = server_state();
            if let Some(request) = state.stops.get_mut(&op_id) {
                request.task = 0;
                request.task_generation = 0;
            } else {
                release_server_slot(&mut state, server_handle);
            }
        }
        TaskContext::Next {
            op_id,
            generation,
            adapter_submit,
        } => {
            server_state().nexts.remove(&op_id);
            cancel_adapter(adapter_submit, op_id, generation);
        }
        TaskContext::Reply {
            op_id,
            generation,
            adapter_submit,
        } => {
            server_state().replies.remove(&op_id);
            cancel_adapter(adapter_submit, op_id, generation);
        }
        TaskContext::Run {
            server_handle,
            adapter_submit,
        } => {
            server_state()
                .runs
                .retain(|_, request| request.server_handle != server_handle);
            schedule_detached_stop(server_handle, adapter_submit);
        }
    }
}

fn server_active(state: &ServerState, server: i64) -> bool {
    split_server_handle(server).is_some_and(|(slot, generation)| {
        state
            .servers
            .get(slot)
            .and_then(Option::as_ref)
            .is_some_and(|record| record.generation == generation && record.active)
    })
}

/// Creates the lazy `std.http_server.start` task.
///
/// # Safety
///
/// The caller supplies the checked options/routes handles, a verified task root
/// descriptor, and the address of the server adapter submit function.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_http_server_start_task(
    options: i64,
    routes: i64,
    root_descriptor: usize,
    adapter_submit: usize,
) -> i64 {
    crate::worker::claim_managed_thread();
    let mut state = server_state();
    let op_id = next_operation(&mut state);
    let Some(server_handle) = allocate_server_slot(&mut state) else {
        return 0;
    };
    drop(state);
    let payload = task_payload_with_id(op_id);
    // SAFETY: the generated descriptor describes the 24-byte payload.
    let task = unsafe {
        crate::task::task_new_with_context(
            server_start_poll as *const () as usize,
            payload.as_ptr(),
            payload.len(),
            8,
            root_descriptor,
            None,
            true,
        )
    };
    if task == 0 {
        release_server_slot(&mut server_state(), server_handle);
        return 0;
    }
    server_state().starts.insert(
        op_id,
        StartRequest {
            task,
            task_generation: task_generation(task),
            adapter_generation: server_generation(server_handle),
            server_handle,
            handler_timeout_ms: handler_timeout_from_options(options),
            outcome: None,
        },
    );
    crate::task::set_http_server_context(
        task,
        TaskContext::Start {
            op_id,
            server_handle,
            generation: server_generation(server_handle),
            adapter_submit,
        },
    );
    let (wire, port) = match build_bind_wire(options, routes) {
        Ok(bind) => bind,
        Err(error) => {
            if let Some(request) = server_state().starts.get_mut(&op_id) {
                request.outcome = Some(StartOutcome {
                    error: Some(error),
                    port: None,
                });
            }
            return task;
        }
    };
    if !network_listen_policy_allows(port, |key| std::env::var_os(key)) {
        if let Some(request) = server_state().starts.get_mut(&op_id) {
            request.outcome = Some(StartOutcome {
                error: Some(ERROR_DENIED),
                port: None,
            });
        }
        return task;
    }
    if adapter_submit == 0 {
        if let Some(request) = server_state().starts.get_mut(&op_id) {
            request.outcome = Some(StartOutcome {
                error: Some(9),
                port: None,
            });
        }
        return task;
    }
    // SAFETY: the adapter pointer and callback follow the checked adapter ABI.
    let submit: AdapterSubmit = unsafe { std::mem::transmute(adapter_submit) };
    let status = unsafe {
        submit(
            op_id,
            server_generation(server_handle),
            abi::http_server::HTTP_SERVER_OP_BIND,
            server_handle as u64,
            0,
            wire.as_ptr(),
            wire.len() as u64,
            scatto_rt_http_server_complete as *const () as usize,
        )
    };
    if status != abi::http_server::HTTP_SERVER_SUBMIT_OK
        && let Some(request) = server_state().starts.get_mut(&op_id)
    {
        request.outcome = Some(StartOutcome {
            error: Some(submit_error(status)),
            port: None,
        });
    }
    task
}

/// Creates the lazy `std.http_server.stop` task.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_http_server_stop_task(
    server: i64,
    root_descriptor: usize,
    adapter_submit: usize,
) -> i64 {
    crate::worker::claim_managed_thread();
    let mut state = server_state();
    let op_id = next_operation(&mut state);
    let valid = split_server_handle(server).is_some_and(|(slot, generation)| {
        state
            .servers
            .get(slot)
            .and_then(Option::as_ref)
            .is_some_and(|record| record.generation == generation && record.active)
    });
    let payload = task_payload_with_id(op_id);
    let task = unsafe {
        crate::task::task_new_with_context(
            server_stop_poll as *const () as usize,
            payload.as_ptr(),
            payload.len(),
            8,
            root_descriptor,
            None,
            true,
        )
    };
    if task == 0 {
        return 0;
    }
    state.stops.insert(
        op_id,
        StopRequest {
            task,
            task_generation: task_generation(task),
            adapter_generation: server_generation(server),
            server_handle: server,
            outcome: if valid { None } else { Some(Err(4)) },
        },
    );
    drop(state);
    crate::task::set_http_server_context(
        task,
        TaskContext::Stop {
            op_id,
            server_handle: server,
        },
    );
    if !valid {
        return task;
    }
    let wire = abi::http_server::HttpServerWireHeader {
        kind: abi::http_server::HTTP_SERVER_OP_STOP,
        payload_len: 0,
    }
    .encode();
    if adapter_submit == 0 {
        if let Some(request) = server_state().stops.get_mut(&op_id) {
            request.outcome = Some(Err(9));
        }
        return task;
    }
    let submit: AdapterSubmit = unsafe { std::mem::transmute(adapter_submit) };
    let status = unsafe {
        submit(
            op_id,
            server_generation(server),
            abi::http_server::HTTP_SERVER_OP_STOP,
            server as u64,
            0,
            wire.as_ptr(),
            wire.len() as u64,
            scatto_rt_http_server_complete as *const () as usize,
        )
    };
    if status != abi::http_server::HTTP_SERVER_SUBMIT_OK
        && let Some(request) = server_state().stops.get_mut(&op_id)
    {
        request.outcome = Some(Err(submit_error(status)));
    }
    task
}

/// Creates the compiler-owned structured `std.http_server.run` driver task.
///
/// # Safety
///
/// The handler poll and frame descriptor are compiler-generated for the exact
/// validated async handler signature. The adapter pointer follows server ABI 1.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn scatto_rt_http_server_run_task(
    server: i64,
    handler_poll: usize,
    handler_descriptor: usize,
    handler_payload_size: usize,
    handler_payload_align: usize,
    handler_route_offset: usize,
    handler_request_offset: usize,
    handler_result_size: usize,
    next_result_descriptor: usize,
    reply_result_descriptor: usize,
    adapter_submit: usize,
) -> i64 {
    crate::worker::claim_managed_thread();
    let mut state = server_state();
    if !server_active(&state, server)
        || handler_poll == 0
        || handler_descriptor == 0
        || handler_payload_size == 0
        || handler_result_size == 0
        || adapter_submit == 0
    {
        return 0;
    }
    let handler_timeout_ms = split_server_handle(server)
        .and_then(|(slot, generation)| {
            state
                .servers
                .get(slot)
                .and_then(Option::as_ref)
                .filter(|record| record.generation == generation)
                .map(|record| record.handler_timeout_ms)
        })
        .unwrap_or(0);
    let op_id = next_operation(&mut state);
    let payload = task_payload_with_id(op_id);
    let task = unsafe {
        crate::task::task_new_with_context(
            server_run_poll as *const () as usize,
            payload.as_ptr(),
            payload.len(),
            8,
            0,
            None,
            false,
        )
    };
    if task == 0 {
        return 0;
    }
    state.runs.insert(
        op_id,
        RunRequest {
            task,
            server_handle: server,
            handler_poll,
            handler_descriptor,
            handler_payload_size,
            handler_payload_align,
            handler_route_offset,
            handler_request_offset,
            handler_result_size,
            next_result_descriptor,
            reply_result_descriptor,
            adapter_submit,
            handler_timeout_ms,
        },
    );
    drop(state);
    crate::task::set_http_server_context(
        task,
        TaskContext::Run {
            server_handle: server,
            adapter_submit,
        },
    );
    task
}

extern "C" fn server_run_poll(payload: *mut u8) -> i32 {
    if payload.is_null() {
        return abi::TASK_STATUS_FAILURE;
    }
    let op_id = unsafe { ptr::read_unaligned(payload.add(16) as *const u64) };
    let request = server_state().runs.remove(&op_id);
    let Some(request) = request else {
        return abi::TASK_STATUS_FAILURE;
    };
    match run_server(&request) {
        Ok(()) => write_ok(payload, 0),
        Err(error) => {
            best_effort_stop(&request);
            write_error(payload, error);
        }
    }
    crate::task::clear_http_server_context(request.task);
    abi::TASK_STATUS_READY
}

fn run_server(request: &RunRequest) -> Result<(), u32> {
    loop {
        let next = create_next_task(
            request.server_handle,
            request.next_result_descriptor,
            request.adapter_submit,
        );
        if next == 0 {
            return Err(10);
        }
        let next_result = await_task(next, 16)?;
        if read_u32(&next_result, 0).ok_or(10u32)? == RESULT_ERR {
            return Err(read_u32(&next_result, 8).unwrap_or(10));
        }
        let request_handle = read_i64(&next_result, 8).ok_or(10u32)?;
        let Some((_method, route_id, exchange_id, _, _, _, _)) = parse_request(request_handle)
        else {
            return Err(10);
        };
        let status = match route_id {
            -3 => Some((501, b"not implemented".as_slice())),
            -2 => Some((405, b"method not allowed".as_slice())),
            -1 => Some((404, b"not found".as_slice())),
            _ => None,
        };
        if let Some((status, body)) = status {
            let response = simple_response(status, body)?;
            let reply = create_reply_task(
                request.server_handle,
                exchange_id as u64,
                response,
                request.reply_result_descriptor,
                request.adapter_submit,
            );
            if reply == 0 {
                return Err(10);
            }
            let reply_result = await_task(reply, 16)?;
            if let Some(error) = result_error(&reply_result) {
                return Err(error);
            }
            continue;
        }

        let mut handler_payload = vec![0u8; request.handler_payload_size];
        write_i64(&mut handler_payload, request.handler_route_offset, route_id)?;
        write_i64(
            &mut handler_payload,
            request.handler_request_offset,
            request_handle,
        )?;
        let mut request_root = request_handle as usize;
        let _request_roots =
            (request_handle > 0).then(|| RootFrame::new(vec![managed_root(&mut request_root)]));
        let handler = unsafe {
            crate::task::task_new_with_context(
                request.handler_poll,
                handler_payload.as_ptr(),
                handler_payload.len(),
                request.handler_payload_align,
                request.handler_descriptor,
                None,
                false,
            )
        };
        if handler == 0 {
            return Err(10);
        }
        if request.handler_timeout_ms != 0
            && !crate::task::arm_task_deadline(handler, request.handler_timeout_ms)
        {
            return Err(10);
        }
        let handler_result = match await_task_status(handler, request.handler_result_size) {
            Ok(result) => result,
            Err(abi::TASK_STATUS_CANCELLED) => return Err(7),
            Err(_) => return Err(10),
        };
        if read_u32(&handler_result, 0).ok_or(10u32)? == RESULT_ERR {
            return Err(read_u32(&handler_result, 8).unwrap_or(10));
        }
        let action = read_i64(&handler_result, 8).ok_or(10u32)?;
        let action_payload = managed_data(action);
        if action_payload.len() < abi::http_server::HTTP_SERVER_ACTION_SIZE {
            return Err(10);
        }
        let action_tag = u32::from_le_bytes(action_payload[0..4].try_into().unwrap_or([0; 4]));
        if action_tag > 1 {
            return Err(10);
        }
        let response = i64::from_le_bytes(action_payload[8..16].try_into().map_err(|_| 10u32)?);
        let reply = create_reply_task(
            request.server_handle,
            exchange_id as u64,
            response,
            request.reply_result_descriptor,
            request.adapter_submit,
        );
        if reply == 0 {
            return Err(10);
        }
        let reply_result = await_task(reply, 16)?;
        if let Some(error) = result_error(&reply_result) {
            return Err(error);
        }
        if action_tag == 1 {
            await_stop(request)?;
            return Ok(());
        }
    }
}

fn await_task(task: i64, result_size: usize) -> Result<Vec<u8>, u32> {
    await_task_status(task, result_size).map_err(|_| 10)
}

fn await_task_status(task: i64, result_size: usize) -> Result<Vec<u8>, i32> {
    let mut output = vec![0u8; result_size];
    let status =
        unsafe { crate::task::scatto_rt_task_await(task, output.as_mut_ptr(), 0, result_size) };
    if status == 0 { Ok(output) } else { Err(status) }
}

fn await_stop(request: &RunRequest) -> Result<(), u32> {
    let stop = unsafe {
        scatto_rt_http_server_stop_task(request.server_handle, 0, request.adapter_submit)
    };
    if stop == 0 {
        return Err(10);
    }
    let result = await_task(stop, 16)?;
    match result_error(&result) {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn best_effort_stop(request: &RunRequest) {
    let _ = await_stop(request);
}

fn simple_response(status: u16, body: &[u8]) -> Result<i64, u32> {
    let descriptor = array_descriptor(&HEADER_ARRAY_DESCRIPTOR, &HEADER_ARRAY_BLOB);
    let headers = crate::allocate_array(descriptor, 0) as i64;
    let mut headers_root = headers as usize;
    let _headers_roots = RootFrame::new(vec![managed_root(&mut headers_root)]);
    let body = crate::alloc_text(crate::OBJECT_KIND_BYTES, body) as i64;
    let mut body_root = body as usize;
    let _body_roots = RootFrame::new(vec![managed_root(&mut body_root)]);
    let payload = response_payload(i64::from(status), headers, body)?;
    Ok(alloc_object(&payload))
}

fn parse_response(value: i64) -> Option<ParsedResponse> {
    let payload = managed_data(value);
    if payload.len() < 14 {
        return None;
    }
    let status = u16::from_le_bytes(payload[0..2].try_into().ok()?);
    let count = u32::from_le_bytes(payload[2..6].try_into().ok()?) as usize;
    let body_len = u64::from_le_bytes(payload[6..14].try_into().ok()?) as usize;
    if count > MAX_HEADERS || body_len > MAX_BODY_BYTES {
        return None;
    }
    let mut cursor = 14usize;
    let mut headers = Vec::with_capacity(count);
    for _ in 0..count {
        let name_len =
            u32::from_le_bytes(payload.get(cursor..cursor + 4)?.try_into().ok()?) as usize;
        let value_len =
            u32::from_le_bytes(payload.get(cursor + 4..cursor + 8)?.try_into().ok()?) as usize;
        cursor += 8;
        let name = std::str::from_utf8(payload.get(cursor..cursor + name_len)?)
            .ok()?
            .to_owned();
        cursor += name_len;
        let value = std::str::from_utf8(payload.get(cursor..cursor + value_len)?)
            .ok()?
            .to_owned();
        cursor += value_len;
        if !valid_header_name(name.as_bytes()) || !valid_header_value(value.as_bytes()) {
            return None;
        }
        headers.push((name, value));
    }
    let body = payload.get(cursor..cursor + body_len)?.to_vec();
    if cursor + body_len != payload.len() || !(200..=599).contains(&status) {
        return None;
    }
    Some((status, headers, body))
}

fn reply_wire(exchange_id: u64, status: u16, headers: &[(String, String)], body: &[u8]) -> Vec<u8> {
    let mut payload = vec![0u8; abi::http_server::HTTP_SERVER_REPLY_VARIABLE_OFFSET];
    payload[abi::http_server::HTTP_SERVER_REPLY_EXCHANGE_ID_OFFSET
        ..abi::http_server::HTTP_SERVER_REPLY_EXCHANGE_ID_OFFSET + 8]
        .copy_from_slice(&exchange_id.to_le_bytes());
    payload[abi::http_server::HTTP_SERVER_REPLY_STATUS_OFFSET
        ..abi::http_server::HTTP_SERVER_REPLY_STATUS_OFFSET + 2]
        .copy_from_slice(&status.to_le_bytes());
    payload[abi::http_server::HTTP_SERVER_REPLY_HEADER_COUNT_OFFSET
        ..abi::http_server::HTTP_SERVER_REPLY_HEADER_COUNT_OFFSET + 4]
        .copy_from_slice(&(headers.len() as u32).to_le_bytes());
    payload[abi::http_server::HTTP_SERVER_REPLY_BODY_LEN_OFFSET
        ..abi::http_server::HTTP_SERVER_REPLY_BODY_LEN_OFFSET + 8]
        .copy_from_slice(&(body.len() as u64).to_le_bytes());
    for (name, value) in headers {
        payload.extend_from_slice(&(name.len() as u32).to_le_bytes());
        payload.extend_from_slice(&(value.len() as u32).to_le_bytes());
        payload.extend_from_slice(name.as_bytes());
        payload.extend_from_slice(value.as_bytes());
    }
    payload.extend_from_slice(body);
    let mut wire =
        Vec::with_capacity(abi::http_server::HTTP_SERVER_WIRE_HEADER_SIZE + payload.len());
    wire.extend_from_slice(
        &abi::http_server::HttpServerWireHeader {
            kind: abi::http_server::HTTP_SERVER_OP_REPLY,
            payload_len: payload.len() as u64,
        }
        .encode(),
    );
    wire.extend_from_slice(&payload);
    wire
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes
        .get(offset..offset + 4)?
        .try_into()
        .ok()
        .map(u32::from_le_bytes)
}

fn read_i64(bytes: &[u8], offset: usize) -> Option<i64> {
    bytes
        .get(offset..offset + 8)?
        .try_into()
        .ok()
        .map(i64::from_le_bytes)
}

fn result_error(bytes: &[u8]) -> Option<u32> {
    (read_u32(bytes, abi::http_server::HTTP_SERVER_RESULT_TAG_OFFSET)? == RESULT_ERR)
        .then(|| read_u32(bytes, abi::http_server::HTTP_SERVER_RESULT_PAYLOAD_OFFSET).unwrap_or(10))
}

fn write_i64(bytes: &mut [u8], offset: usize, value: i64) -> Result<(), u32> {
    let destination = bytes.get_mut(offset..offset + 8).ok_or(10u32)?;
    destination.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

/// Adapter completion callback for start/stop operations.
///
/// # Safety
///
/// `data` is readable for `length` bytes and remains valid for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_http_server_complete(
    op_id: u64,
    generation: u32,
    status: u32,
    data: *const u8,
    length: u64,
) {
    if length > (2 * 1024 * 1024 + abi::http_server::HTTP_SERVER_WIRE_HEADER_SIZE) as u64
        || (length != 0 && data.is_null())
    {
        return;
    }
    let data = if length == 0 {
        Vec::new()
    } else {
        // SAFETY: the adapter promises a readable buffer for `length` bytes.
        unsafe { std::slice::from_raw_parts(data, length as usize) }.to_vec()
    };
    let mut state = server_state();
    if let Some(request) = state.starts.get_mut(&op_id) {
        if request.adapter_generation != generation {
            return;
        }
        let outcome = if status == abi::http_server::HTTP_SERVER_COMPLETION_OK {
            let port = abi::http_server::HttpServerWireHeader::decode(
                data.get(..abi::http_server::HTTP_SERVER_WIRE_HEADER_SIZE)
                    .unwrap_or_default(),
            )
            .filter(|header| {
                header.kind == abi::http_server::HTTP_SERVER_OP_BIND
                    && header.payload_len == abi::http_server::HTTP_SERVER_BIND_RESULT_SIZE as u64
                    && data.len()
                        == abi::http_server::HTTP_SERVER_WIRE_HEADER_SIZE
                            + abi::http_server::HTTP_SERVER_BIND_RESULT_SIZE
            })
            .and_then(|_| {
                data.get(
                    abi::http_server::HTTP_SERVER_WIRE_HEADER_SIZE
                        ..abi::http_server::HTTP_SERVER_WIRE_HEADER_SIZE + 4,
                )
            })
            .and_then(|bytes| u16::try_from(u32::from_le_bytes(bytes.try_into().ok()?)).ok());
            StartOutcome {
                error: port.is_none().then_some(10),
                port,
            }
        } else {
            StartOutcome {
                error: Some(completion_error(status)),
                port: None,
            }
        };
        request.outcome = Some(outcome);
        let task = request.task;
        let task_generation = request.task_generation;
        drop(state);
        post_task(task, task_generation);
        return;
    }
    if let Some(request) = state.nexts.get_mut(&op_id) {
        if request.adapter_generation != generation {
            return;
        }
        let outcome = if status == abi::http_server::HTTP_SERVER_COMPLETION_OK {
            let header = abi::http_server::HttpServerWireHeader::decode(
                data.get(..abi::http_server::HTTP_SERVER_WIRE_HEADER_SIZE)
                    .unwrap_or_default(),
            );
            let payload = header
                .filter(|header| {
                    header.kind == abi::http_server::HTTP_SERVER_OP_NEXT
                        && usize::try_from(header.payload_len).ok().and_then(|length| {
                            abi::http_server::HTTP_SERVER_WIRE_HEADER_SIZE.checked_add(length)
                        }) == Some(data.len())
                })
                .and_then(|_| {
                    data.get(abi::http_server::HTTP_SERVER_WIRE_HEADER_SIZE..)
                        .map(<[u8]>::to_vec)
                });
            payload.ok_or(10)
        } else {
            Err(completion_error(status))
        };
        request.outcome = Some(outcome);
        let task = request.task;
        let task_generation = request.task_generation;
        drop(state);
        post_task(task, task_generation);
        return;
    }
    if let Some(request) = state.replies.get_mut(&op_id) {
        if request.adapter_generation != generation {
            return;
        }
        request.outcome = Some(if status == abi::http_server::HTTP_SERVER_COMPLETION_OK {
            Ok(())
        } else {
            Err(completion_error(status))
        });
        let task = request.task;
        let task_generation = request.task_generation;
        drop(state);
        post_task(task, task_generation);
        return;
    }
    if let Some(request) = state.stops.get_mut(&op_id) {
        if request.adapter_generation != generation {
            return;
        }
        request.outcome = Some(if status == abi::http_server::HTTP_SERVER_COMPLETION_OK {
            Ok(())
        } else {
            Err(completion_error(status))
        });
        let task = request.task;
        let task_generation = request.task_generation;
        let server_handle = request.server_handle;
        drop(state);
        if task == 0 {
            let mut state = server_state();
            state.stops.remove(&op_id);
            release_server_slot(&mut state, server_handle);
            return;
        }
        post_task(task, task_generation);
    }
}

/// Runtime dispatch for the pure `std.http_server` value operations.
///
/// # Safety
///
/// `output` points to storage for the operation's declared result. All managed
/// handles are checked by the runtime before access.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_http_server_value(
    op: u32,
    a0: i64,
    a1: i64,
    a2: i64,
    a3: i64,
    a4: i64,
    a5: i64,
    a6: i64,
    a7: i64,
    a8: i64,
    output: *mut u8,
) -> i32 {
    crate::worker::claim_managed_thread();
    let args = [a0, a1, a2, a3, a4, a5, a6, a7, a8];
    match op {
        abi::http_server::HTTP_SERVER_VALUE_OP_DEFAULTS => {
            let values = [
                args[0], 16, 8192, 262_144, 262_144, 5000, 5000, 10_000, 2000,
            ];
            match options_payload(&values) {
                Ok(payload) => write_ok(output, alloc_object(&payload)),
                Err(error) => write_error(output, error),
            }
        }
        abi::http_server::HTTP_SERVER_VALUE_OP_OPTIONS => match options_payload(&[
            args[0], args[1], args[2], args[3], args[4], args[5], args[6], args[7], args[8],
        ]) {
            Ok(payload) => write_ok(output, alloc_object(&payload)),
            Err(error) => write_error(output, error),
        },
        abi::http_server::HTTP_SERVER_VALUE_OP_ROUTE => {
            let method = u32::try_from(args[0])
                .ok()
                .filter(|method| valid_method(*method));
            let path = managed_string(args[1]);
            let id = args[2];
            if let Some(method) = method.filter(|_| id >= 0 && valid_origin_path(path)) {
                let mut payload = Vec::new();
                payload.extend_from_slice(&method.to_le_bytes());
                payload.extend_from_slice(&(path.len() as u32).to_le_bytes());
                payload.extend_from_slice(&id.to_le_bytes());
                payload.extend_from_slice(path);
                write_ok(output, alloc_object(&payload));
            } else {
                write_error(output, ERROR_INVALID_ROUTE);
            }
        }
        abi::http_server::HTTP_SERVER_VALUE_OP_HEADER => {
            let name = managed_string(args[0]);
            let value = managed_string(args[1]);
            if !valid_header_name(name) || !valid_header_value(value) {
                write_error(output, ERROR_INVALID_RESPONSE);
            } else {
                let mut payload = Vec::new();
                payload.extend_from_slice(&(name.len() as u32).to_le_bytes());
                payload.extend_from_slice(&(value.len() as u32).to_le_bytes());
                payload.extend_from_slice(name);
                payload.extend_from_slice(value);
                write_ok(output, alloc_object(&payload));
            }
        }
        abi::http_server::HTTP_SERVER_VALUE_OP_RESPONSE => {
            match response_payload(args[0], args[1], args[2]) {
                Ok(payload) => write_ok(output, alloc_object(&payload)),
                Err(error) => write_error(output, error),
            }
        }
        abi::http_server::HTTP_SERVER_VALUE_OP_METHOD => {
            let Some((method, _, _, _, _, _, _)) = parse_request(args[0]) else {
                crate::runtime_failure("scatto runtime: invalid ServerRequest");
            };
            write_i64_at(output, 0, i64::from(method));
        }
        abi::http_server::HTTP_SERVER_VALUE_OP_PATH
        | abi::http_server::HTTP_SERVER_VALUE_OP_QUERY => {
            let Some((_, _, _, path, query, _, _)) = parse_request(args[0]) else {
                crate::runtime_failure("scatto runtime: invalid ServerRequest");
            };
            let bytes = if op == abi::http_server::HTTP_SERVER_VALUE_OP_PATH {
                path
            } else {
                query
            };
            write_i64_at(
                output,
                0,
                crate::alloc_text(crate::OBJECT_KIND_STRING, &bytes) as i64,
            );
        }
        abi::http_server::HTTP_SERVER_VALUE_OP_HEADERS => {
            let Some((_, _, _, _, _, headers, _)) = parse_request(args[0]) else {
                crate::runtime_failure("scatto runtime: invalid ServerRequest");
            };
            let descriptor = array_descriptor(&HEADER_ARRAY_DESCRIPTOR, &HEADER_ARRAY_BLOB);
            let (data_offset, _, _, stride) = crate::array_layout(descriptor);
            let array = crate::allocate_array(descriptor, headers.len());
            let mut array_root = array;
            let _roots = RootFrame::new(vec![managed_root(&mut array_root)]);
            for (index, (name, value)) in headers.into_iter().enumerate() {
                let mut payload = Vec::new();
                payload.extend_from_slice(&(name.len() as u32).to_le_bytes());
                payload.extend_from_slice(&(value.len() as u32).to_le_bytes());
                payload.extend_from_slice(name.as_bytes());
                payload.extend_from_slice(value.as_bytes());
                let handle = alloc_object(&payload) as usize;
                let address = array
                    .checked_add(data_offset)
                    .and_then(|base| base.checked_add(index.checked_mul(stride)?))
                    .unwrap_or_else(|| {
                        crate::runtime_failure("scatto runtime: server array overflow\n")
                    });
                // SAFETY: the array descriptor reserves one eight-byte
                // managed-pointer slot for this element.
                unsafe { ptr::write_unaligned(address as *mut usize, handle) };
            }
            write_i64_at(output, 0, array as i64);
        }
        abi::http_server::HTTP_SERVER_VALUE_OP_BODY => {
            let Some((_, _, _, _, _, _, body)) = parse_request(args[0]) else {
                crate::runtime_failure("scatto runtime: invalid ServerRequest");
            };
            write_i64_at(
                output,
                0,
                crate::alloc_text(crate::OBJECT_KIND_BYTES, &body) as i64,
            );
        }
        abi::http_server::HTTP_SERVER_VALUE_OP_HEADER_NAME
        | abi::http_server::HTTP_SERVER_VALUE_OP_HEADER_VALUE => {
            let Some((name, value)) = parse_header(args[0]) else {
                crate::runtime_failure("scatto runtime: invalid ServerHeader");
            };
            let value = if op == abi::http_server::HTTP_SERVER_VALUE_OP_HEADER_NAME {
                name
            } else {
                value
            };
            write_i64_at(
                output,
                0,
                crate::alloc_text(crate::OBJECT_KIND_STRING, value.as_bytes()) as i64,
            );
        }
        abi::http_server::HTTP_SERVER_VALUE_OP_HEADER_VALUES => {
            let values = header_values_payload(args[0], args[1]);
            let count = if values.is_empty() {
                0
            } else {
                values.split(|b| *b == 0).count()
            };
            let descriptor = array_descriptor(&STRING_ARRAY_DESCRIPTOR, &STRING_ARRAY_BLOB);
            let (data_offset, _, _, stride) = crate::array_layout(descriptor);
            let array = crate::allocate_array(descriptor, count);
            let mut array_root = array;
            let _roots = RootFrame::new(vec![managed_root(&mut array_root)]);
            for (index, value) in values.split(|b| *b == 0).enumerate() {
                let handle = crate::alloc_text(crate::OBJECT_KIND_STRING, value);
                let address = array
                    .checked_add(data_offset)
                    .and_then(|base| base.checked_add(index.checked_mul(stride)?))
                    .unwrap_or_else(|| {
                        crate::runtime_failure("scatto runtime: server array overflow\n")
                    });
                // SAFETY: the array descriptor reserves one eight-byte
                // managed-pointer slot for this element.
                unsafe { ptr::write_unaligned(address as *mut usize, handle) };
            }
            write_i64_at(output, 0, array as i64);
        }
        abi::http_server::HTTP_SERVER_VALUE_OP_ACTION_REPLY
        | abi::http_server::HTTP_SERVER_VALUE_OP_ACTION_STOP => {
            let tag = if op == abi::http_server::HTTP_SERVER_VALUE_OP_ACTION_REPLY {
                0u32
            } else {
                1u32
            };
            let mut payload = vec![0u8; abi::http_server::HTTP_SERVER_ACTION_SIZE];
            payload[..4].copy_from_slice(&tag.to_le_bytes());
            payload[8..16].copy_from_slice(&args[0].to_le_bytes());
            let mut response_root = args[0] as usize;
            let _roots =
                (args[0] > 0).then(|| RootFrame::new(vec![managed_root(&mut response_root)]));
            write_i64_at(output, 0, alloc_object(&payload));
        }
        _ => crate::runtime_failure("scatto runtime: unknown http_server value operation\n"),
    }
    0
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::OsString;

    use super::*;
    use scatto_abi::http_server;

    extern "C" fn ready_poll(_payload: *mut u8) -> i32 {
        0
    }

    fn policy(entries: &[(&str, &str)]) -> BTreeMap<String, OsString> {
        entries
            .iter()
            .map(|(key, value)| ((*key).to_owned(), OsString::from(value)))
            .collect()
    }

    fn allows(map: &BTreeMap<String, OsString>, port: u16) -> bool {
        network_listen_policy_allows(port, |key| map.get(key).cloned())
    }

    #[test]
    fn network_listen_policy_requires_an_exact_endpoint() {
        let map = policy(&[
            (http_server::NETWORK_LISTEN_COUNT_ENV, "2"),
            ("SCATTO_NETWORK_LISTEN_ENDPOINT_0", "127.0.0.1:18080"),
            ("SCATTO_NETWORK_LISTEN_ENDPOINT_1", "127.0.0.1:18081"),
        ]);
        assert!(allows(&map, 18080));
        assert!(allows(&map, 18081));
        assert!(!allows(&map, 18082));
    }

    #[test]
    fn network_listen_policy_rejects_missing_malformed_and_oversized_counts() {
        assert!(!allows(&policy(&[]), 18081));
        assert!(!allows(
            &policy(&[(http_server::NETWORK_LISTEN_COUNT_ENV, "0")]),
            18081
        ));
        assert!(!allows(
            &policy(&[
                (http_server::NETWORK_LISTEN_COUNT_ENV, "1"),
                ("SCATTO_NETWORK_LISTEN_ENDPOINT_0", "0.0.0.0:18081"),
            ]),
            18081
        ));
        assert!(!allows(
            &policy(&[
                (http_server::NETWORK_LISTEN_COUNT_ENV, "2"),
                ("SCATTO_NETWORK_LISTEN_ENDPOINT_0", "127.0.0.1:18081"),
            ]),
            18081
        ));
        assert!(!allows(
            &policy(&[(http_server::NETWORK_LISTEN_COUNT_ENV, "65")]),
            18081
        ));
    }

    #[test]
    fn cleanup_of_an_unpolled_start_releases_its_slot() {
        let _guard = crate::tests::test_lock();
        let mut state = server_state();
        let op_id = next_operation(&mut state);
        let server_handle = allocate_server_slot(&mut state).expect("server slot");
        state.starts.insert(
            op_id,
            StartRequest {
                task: 1,
                task_generation: 1,
                adapter_generation: server_generation(server_handle),
                server_handle,
                handler_timeout_ms: 0,
                outcome: None,
            },
        );
        drop(state);

        cleanup_task_context(TaskContext::Start {
            op_id,
            server_handle,
            generation: server_generation(server_handle),
            adapter_submit: 0,
        });

        let state = server_state();
        assert!(!state.starts.contains_key(&op_id));
        assert!(split_server_handle(server_handle).is_some_and(|(slot, _)| {
            state.servers.get(slot).and_then(Option::as_ref).is_none()
        }));
    }

    #[test]
    fn cleanup_of_an_unpolled_next_removes_the_operation() {
        let _guard = crate::tests::test_lock();
        let mut state = server_state();
        let op_id = next_operation(&mut state);
        state.nexts.insert(
            op_id,
            NextRequest {
                task: 1,
                task_generation: 1,
                adapter_generation: 1,
                outcome: None,
            },
        );
        drop(state);

        cleanup_task_context(TaskContext::Next {
            op_id,
            generation: 1,
            adapter_submit: 0,
        });

        assert!(!server_state().nexts.contains_key(&op_id));
    }

    #[test]
    fn cancelling_a_task_cleans_its_server_operation() {
        let _guard = crate::tests::test_lock();
        let mut state = server_state();
        let op_id = next_operation(&mut state);
        state.nexts.insert(
            op_id,
            NextRequest {
                task: 1,
                task_generation: 1,
                adapter_generation: 1,
                outcome: None,
            },
        );
        drop(state);

        let payload = [0u8; 8];
        let task = unsafe {
            crate::task::scatto_rt_task_new(
                ready_poll as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                8,
                0,
            )
        };
        assert_ne!(task, 0);
        crate::task::set_http_server_context(
            task,
            TaskContext::Next {
                op_id,
                generation: 1,
                adapter_submit: 0,
            },
        );
        assert_eq!(crate::task::scatto_rt_task_cancel(task), 0);
        assert!(!server_state().nexts.contains_key(&op_id));
    }

    #[test]
    fn cleanup_of_a_cancelled_stop_retains_completion_cleanup() {
        let _guard = crate::tests::test_lock();
        let mut state = server_state();
        let op_id = next_operation(&mut state);
        let server_handle = allocate_server_slot(&mut state).expect("server slot");
        state.stops.insert(
            op_id,
            StopRequest {
                task: 1,
                task_generation: 1,
                adapter_generation: server_generation(server_handle),
                server_handle,
                outcome: None,
            },
        );
        drop(state);

        cleanup_task_context(TaskContext::Stop {
            op_id,
            server_handle,
        });
        {
            let state = server_state();
            let request = state.stops.get(&op_id).expect("detached stop");
            assert_eq!(request.task, 0);
        }
        unsafe {
            scatto_rt_http_server_complete(
                op_id,
                server_generation(server_handle),
                http_server::HTTP_SERVER_COMPLETION_OK,
                std::ptr::null(),
                0,
            );
        }
        let state = server_state();
        assert!(!state.stops.contains_key(&op_id));
        assert!(split_server_handle(server_handle).is_some_and(|(slot, _)| {
            state.servers.get(slot).and_then(Option::as_ref).is_none()
        }));
    }

    #[test]
    fn failed_stop_does_not_release_the_live_server_slot() {
        let _guard = crate::tests::test_lock();
        let mut state = server_state();
        let op_id = next_operation(&mut state);
        let server_handle = allocate_server_slot(&mut state).expect("server slot");
        let (slot, _) = split_server_handle(server_handle).expect("server handle");
        if let Some(record) = state.servers.get_mut(slot).and_then(Option::as_mut) {
            record.active = true;
        }
        state.stops.insert(
            op_id,
            StopRequest {
                task: 1,
                task_generation: 1,
                adapter_generation: server_generation(server_handle),
                server_handle,
                outcome: Some(Err(9)),
            },
        );
        drop(state);

        let mut payload = [0u8; 24];
        payload[16..24].copy_from_slice(&op_id.to_ne_bytes());
        assert_eq!(
            server_stop_poll(payload.as_mut_ptr()),
            scatto_abi::TASK_STATUS_READY
        );
        let state = server_state();
        assert!(split_server_handle(server_handle).is_some_and(|(slot, _)| {
            state.servers.get(slot).and_then(Option::as_ref).is_some()
        }));
        drop(state);
        release_server_slot(&mut server_state(), server_handle);
    }
}
