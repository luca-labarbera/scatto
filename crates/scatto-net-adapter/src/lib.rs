//! Opt-in native network adapter for `std.http` (M4.3a, packaging option 2).
//!
//! The builder links this static library only when a checked program uses the
//! `Network` effect, so the default `libscatto_runtime.a` stays TLS-free
//! (ADR 0066). Adapter-owned symbols use the `scatto_net_` prefix and are not
//! part of the base runtime ABI inventory.
//!
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use scatto_abi as abi;

use scatto_net::{
    Client, ClientConfig, HttpError, HttpMethod, PoolOptions, RedirectPolicy, Request,
    RequestOptions, Response, StreamBody, StreamClient,
};

const REACTOR_QUEUE_CAPACITY: usize = 256;

type Complete = abi::HttpComplete;

static PENDING_UPLOAD_BYTES: AtomicUsize = AtomicUsize::new(0);

struct Upload(Vec<u8>);

impl Upload {
    fn new(bytes: &[u8]) -> Result<Self, i32> {
        PENDING_UPLOAD_BYTES
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |total| {
                total
                    .checked_add(bytes.len())
                    .filter(|&next| next <= abi::HTTP_MAX_PENDING_UPLOAD_BYTES)
            })
            .map_err(|_| abi::HTTP_SUBMIT_BODY_LIMIT)?;
        Ok(Self(bytes.to_vec()))
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        PENDING_UPLOAD_BYTES.fetch_sub(self.0.len(), Ordering::AcqRel);
    }
}

struct PendingRequest {
    request_id: u64,
    method: HttpMethod,
    url: String,
    body: Upload,
    options: RequestOptions,
    enqueued: Instant,
    complete: Complete,
    is_live: abi::HttpRequestLive,
}

impl PendingRequest {
    fn transport(&mut self) -> Result<(Request<'_>, RequestOptions), HttpError> {
        if !(self.is_live)(self.request_id) {
            return Err(HttpError::Cancelled);
        }
        let remaining =
            Duration::from_millis(self.options.timeout_ms).saturating_sub(self.enqueued.elapsed());
        if remaining.is_zero() {
            return Err(HttpError::Timeout);
        }
        self.options.timeout_ms = remaining.as_millis().max(1) as u64;
        Ok((
            Request {
                method: self.method,
                url: &self.url,
                body: &self.body.0,
            },
            std::mem::take(&mut self.options),
        ))
    }
}

struct Job {
    request: PendingRequest,
    client: Client,
    session_scoped: bool,
}

enum StreamCommand {
    Pull {
        request_id: u64,
        max_chunk_bytes: usize,
    },
    Stop,
}

struct StreamWorker {
    session_id: u64,
    client: StreamClient,
    sender: SyncSender<StreamCommand>,
    pending: Arc<AtomicBool>,
    completed: Arc<AtomicBool>,
    complete: Complete,
    thread: JoinHandle<()>,
}

struct StreamJob {
    request: PendingRequest,
    client: StreamClient,
    receiver: Receiver<StreamCommand>,
    pending: Arc<AtomicBool>,
    completed: Arc<AtomicBool>,
}

const MAX_SESSIONS: usize = scatto_net::MAX_SESSIONS;

static SESSIONS: OnceLock<Mutex<BTreeMap<u64, Client>>> = OnceLock::new();
static IDLE_STREAM_CLIENTS: OnceLock<Mutex<BTreeMap<u64, StreamClient>>> = OnceLock::new();
static STREAMS: OnceLock<Mutex<BTreeMap<u64, StreamWorker>>> = OnceLock::new();
static STREAM_LIFECYCLE: OnceLock<Mutex<()>> = OnceLock::new();

fn sessions() -> std::sync::MutexGuard<'static, BTreeMap<u64, Client>> {
    SESSIONS
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn idle_stream_clients() -> std::sync::MutexGuard<'static, BTreeMap<u64, StreamClient>> {
    IDLE_STREAM_CLIENTS
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn streams() -> std::sync::MutexGuard<'static, BTreeMap<u64, StreamWorker>> {
    STREAMS
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn stream_lifecycle() -> std::sync::MutexGuard<'static, ()> {
    STREAM_LIFECYCLE
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn stream_admission_available(total: usize, in_session: usize) -> bool {
    total < scatto_abi::HTTP_MAX_STREAMS && in_session < scatto_abi::HTTP_MAX_STREAMS_PER_SESSION
}

fn queue_stream_pull(
    sender: &SyncSender<StreamCommand>,
    pending: &AtomicBool,
    request_id: u64,
    max_chunk_bytes: usize,
) -> Result<(), i32> {
    if request_id == 0 || !(1..=scatto_abi::HTTP_MAX_STREAM_CHUNK_BYTES).contains(&max_chunk_bytes)
    {
        return Err(scatto_abi::HTTP_SUBMIT_PROTOCOL);
    }
    if pending
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err(scatto_abi::HTTP_SUBMIT_PROTOCOL);
    }
    match sender.try_send(StreamCommand::Pull {
        request_id,
        max_chunk_bytes,
    }) {
        Ok(()) => Ok(()),
        Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
            pending.store(false, Ordering::Release);
            Err(scatto_abi::HTTP_SUBMIT_LIMIT)
        }
    }
}

fn reactor_sender() -> Result<SyncSender<Job>, ()> {
    static SENDER: OnceLock<Mutex<Option<SyncSender<Job>>>> = OnceLock::new();
    let slot = SENDER.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(sender) = guard.as_ref() {
        return Ok(sender.clone());
    }
    let (sender, receiver) = sync_channel::<Job>(REACTOR_QUEUE_CAPACITY);
    std::thread::Builder::new()
        .name("scatto-http-reactor".to_owned())
        .spawn(move || {
            while let Ok(job) = receiver.recv() {
                run(job);
            }
        })
        .map_err(|_| ())?;
    *guard = Some(sender.clone());
    Ok(sender)
}

fn run(job: Job) {
    let Job {
        mut request,
        client,
        session_scoped,
    } = job;
    let id = request.request_id;
    let complete = request.complete;
    let is_live = request.is_live;
    let result = request
        .transport()
        .and_then(|(req, options)| client.request(req, options, session_scoped, &|| is_live(id)));
    drop(request);
    match result {
        Ok(response) => {
            if !publish_metadata(id, complete, &response.url, &response.headers) {
                return;
            }
            // SAFETY: the completion callback borrows the response bytes
            // synchronously and copies them before returning.
            unsafe {
                complete(
                    id,
                    abi::HTTP_COMPLETION_OK,
                    u32::from(response.status),
                    response.body.as_ptr(),
                    response.body.len(),
                );
            }
        }
        Err(error) => publish_error(id, complete, error),
    }
}

fn run_stream(job: StreamJob) {
    let StreamJob {
        mut request,
        client,
        receiver,
        pending,
        completed,
    } = job;
    let id = request.request_id;
    let complete = request.complete;
    let is_live = request.is_live;
    let result = request
        .transport()
        .and_then(|(req, options)| client.request(req, options, &|| is_live(id)));
    drop(request);
    let response = match result {
        Ok(response) => response,
        Err(error) => {
            publish_error(id, complete, error);
            return;
        }
    };
    if !publish_metadata(id, complete, &response.url, &response.headers) {
        client.shutdown();
        return;
    }
    // SAFETY: the callback copies the status and the null body has length zero.
    let open_status = unsafe {
        complete(
            id,
            abi::HTTP_COMPLETION_STREAM_OPEN,
            u32::from(response.status),
            std::ptr::null(),
            0,
        )
    };
    if open_status != 0 {
        client.shutdown();
        return;
    }
    run_stream_pulls(response.body, receiver, pending, completed, complete);
}

fn publish_error(id: u64, complete: Complete, error: HttpError) {
    // SAFETY: the supplied callback accepts a null, zero-length error payload.
    unsafe { complete(id, error_tag(error), 0, std::ptr::null(), 0) };
}

fn publish_metadata(id: u64, complete: Complete, url: &str, headers: &[(String, String)]) -> bool {
    let records = match bounded_response_header_records(headers) {
        Ok(records) => records,
        Err(error) => {
            publish_error(id, complete, error);
            return false;
        }
    };
    if url.is_empty() || url.len() > abi::HTTP_MAX_URL_BYTES {
        publish_error(id, complete, HttpError::Protocol);
        return false;
    }
    let mut metadata = Vec::with_capacity(4 + url.len() + records.len());
    metadata.extend_from_slice(&(url.len() as u32).to_le_bytes());
    metadata.extend_from_slice(url.as_bytes());
    metadata.extend_from_slice(&records);
    // SAFETY: metadata remains readable for the synchronous callback.
    unsafe {
        complete(
            id,
            abi::HTTP_COMPLETION_METADATA,
            0,
            metadata.as_ptr(),
            metadata.len(),
        ) == 0
    }
}

fn run_stream_pulls(
    mut body: StreamBody,
    receiver: Receiver<StreamCommand>,
    pending: Arc<AtomicBool>,
    completed: Arc<AtomicBool>,
    complete: Complete,
) {
    while let Ok(command) = receiver.recv() {
        match command {
            StreamCommand::Stop => return,
            StreamCommand::Pull {
                request_id,
                max_chunk_bytes,
            } => {
                let pending_guard = PendingPullGuard(Arc::clone(&pending));
                let chunk = body.next_chunk(max_chunk_bytes);
                // The runtime has already consumed this request before it
                // posts its wake. Clear admission first so a resumed task can
                // queue the next pull without racing this callback's return.
                drop(pending_guard);
                match chunk {
                    Ok(Some(bytes)) => {
                        // SAFETY: the body chunk is bounded by the validated
                        // pull size and is copied by the runtime callback.
                        let status = unsafe {
                            (complete)(
                                request_id,
                                scatto_abi::HTTP_COMPLETION_OK,
                                0,
                                bytes.as_ptr(),
                                bytes.len(),
                            )
                        };
                        if status != 0 {
                            return;
                        }
                    }
                    Ok(None) => {
                        // EOF is stable: later pulls receive the same tag.
                        // The body is fully drained now, so a close racing
                        // this callback may preserve the connection safely.
                        completed.store(true, Ordering::Release);
                        // SAFETY: no body pointer is exposed for EOF.
                        let status = unsafe {
                            (complete)(
                                request_id,
                                scatto_abi::HTTP_COMPLETION_STREAM_EOF,
                                0,
                                std::ptr::null(),
                                0,
                            )
                        };
                        if status != 0 {
                            return;
                        }
                    }
                    Err(error) => {
                        // SAFETY: no body pointer is exposed for errors.
                        unsafe {
                            (complete)(request_id, error_tag(error), 0, std::ptr::null(), 0);
                        }
                    }
                }
            }
        }
    }
}

struct PendingPullGuard(Arc<AtomicBool>);

impl Drop for PendingPullGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn bounded_response_header_records(headers: &[(String, String)]) -> Result<Vec<u8>, HttpError> {
    if headers.len() > scatto_abi::HTTP_MAX_RESPONSE_HEADERS {
        return Err(HttpError::Protocol);
    }
    let mut total = 0usize;
    for (name, value) in headers {
        if name.is_empty()
            || name.len() > scatto_abi::HTTP_MAX_RESPONSE_HEADER_NAME_BYTES
            || value.len() > scatto_abi::HTTP_MAX_RESPONSE_HEADER_VALUE_BYTES
        {
            return Err(HttpError::Protocol);
        }
        total = total
            .checked_add(8)
            .and_then(|total| total.checked_add(name.len()))
            .and_then(|total| total.checked_add(value.len()))
            .ok_or(HttpError::Protocol)?;
        if total > scatto_abi::HTTP_MAX_RESPONSE_HEADER_TOTAL_BYTES {
            return Err(HttpError::Protocol);
        }
    }
    Ok(response_header_records(headers))
}

fn close_stream_worker(stream: StreamWorker) {
    let StreamWorker {
        session_id,
        client,
        sender,
        completed,
        thread,
        ..
    } = stream;
    let can_reuse = completed.load(Ordering::Acquire);
    // A partial stream must interrupt its own transport. A drained response
    // has no active read, so its independent pool can serve a later request.
    if !can_reuse {
        client.shutdown();
    }
    let _ = sender.try_send(StreamCommand::Stop);
    drop(sender);
    let _ = thread.join();

    // Retain at most one idle streaming client for each live session. Active
    // sibling streams keep independent agents, so cancelling one never closes
    // another stream's connection or the buffered session pool.
    if can_reuse && sessions().contains_key(&session_id) {
        let mut idle = idle_stream_clients();
        if let std::collections::btree_map::Entry::Vacant(slot) = idle.entry(session_id) {
            slot.insert(client);
            return;
        }
    }
    client.shutdown();
}

fn response_header_records(headers: &[(String, String)]) -> Vec<u8> {
    let total = headers.iter().fold(0usize, |total, (name, value)| {
        total
            .saturating_add(8)
            .saturating_add(name.len())
            .saturating_add(value.len())
    });
    let mut records = Vec::with_capacity(total);
    for (name, value) in headers {
        records.extend_from_slice(&(name.len() as u32).to_le_bytes());
        records.extend_from_slice(&(value.len() as u32).to_le_bytes());
        records.extend_from_slice(name.as_bytes());
        records.extend_from_slice(value.as_bytes());
    }
    records
}

fn error_tag(error: HttpError) -> u32 {
    match error {
        HttpError::InvalidUrl => scatto_abi::HTTP_ERROR_INVALID_URL,
        HttpError::Denied => scatto_abi::HTTP_ERROR_DENIED,
        HttpError::Dns => scatto_abi::HTTP_ERROR_DNS,
        HttpError::Connect => scatto_abi::HTTP_ERROR_CONNECT,
        HttpError::Tls => scatto_abi::HTTP_ERROR_TLS,
        HttpError::Timeout => scatto_abi::HTTP_ERROR_TIMEOUT,
        HttpError::Protocol => scatto_abi::HTTP_ERROR_PROTOCOL,
        HttpError::BodyLimit => scatto_abi::HTTP_ERROR_BODY_LIMIT,
        HttpError::InvalidUtf8 => scatto_abi::HTTP_ERROR_INVALID_UTF8,
        HttpError::Cancelled => scatto_abi::HTTP_ERROR_CANCELLED,
    }
}

/// Adapter ABI version understood by the builder/runtime handshake.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_net_adapter_abi() -> u64 {
    scatto_abi::NET_ADAPTER_ABI_VERSION
}

/// Maximum accepted URL length, delegating to the transport constant.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_net_adapter_max_url_bytes() -> usize {
    scatto_net::MAX_URL_BYTES
}

fn client() -> Client {
    client_with_config(ClientConfig::default()).expect("default HTTP client config is valid")
}

fn client_with_config(config: ClientConfig) -> Result<Client, scatto_net::PoolOptionsError> {
    #[cfg(feature = "test-support")]
    if let Some(path) = std::env::var_os("SCATTO_NET_TEST_CA") {
        let pem = std::fs::read(path).unwrap_or_default();
        return Client::test_ca_with_config(&pem, config);
    }
    Client::with_config(config)
}

#[cfg(feature = "test-support")]
fn test_timeout_override() -> Option<u64> {
    let value = std::env::var("SCATTO_NET_TEST_TIMEOUT_MS").ok()?;
    let timeout = value.parse::<u64>().ok()?;
    (1..=scatto_abi::HTTP_DEFAULT_TIMEOUT_MS)
        .contains(&timeout)
        .then_some(timeout)
}

/// Performs one bounded HTTPS GET through the verified transport.
pub fn get(url: &str, options: RequestOptions) -> Result<Response, HttpError> {
    client().get(url, options)
}

fn parse_headers(bytes: &[u8]) -> Result<Vec<(String, String)>, i32> {
    let mut headers = Vec::new();
    let mut cursor = 0usize;
    let mut total = 0usize;
    while cursor < bytes.len() {
        if headers.len() >= scatto_abi::HTTP_MAX_REQUEST_HEADERS {
            return Err(scatto_abi::HTTP_SUBMIT_PROTOCOL);
        }
        let name_len = u32::from_le_bytes(
            bytes
                .get(cursor..cursor + 4)
                .ok_or(scatto_abi::HTTP_SUBMIT_PROTOCOL)?
                .try_into()
                .map_err(|_| scatto_abi::HTTP_SUBMIT_PROTOCOL)?,
        ) as usize;
        let value_len = u32::from_le_bytes(
            bytes
                .get(cursor + 4..cursor + 8)
                .ok_or(scatto_abi::HTTP_SUBMIT_PROTOCOL)?
                .try_into()
                .map_err(|_| scatto_abi::HTTP_SUBMIT_PROTOCOL)?,
        ) as usize;
        let name_start = cursor
            .checked_add(8)
            .ok_or(scatto_abi::HTTP_SUBMIT_PROTOCOL)?;
        let value_start = name_start
            .checked_add(name_len)
            .ok_or(scatto_abi::HTTP_SUBMIT_PROTOCOL)?;
        let next = value_start
            .checked_add(value_len)
            .ok_or(scatto_abi::HTTP_SUBMIT_PROTOCOL)?;
        let name = bytes
            .get(name_start..value_start)
            .ok_or(scatto_abi::HTTP_SUBMIT_PROTOCOL)?;
        let value = bytes
            .get(value_start..next)
            .ok_or(scatto_abi::HTTP_SUBMIT_PROTOCOL)?;
        if name.is_empty()
            || name.len() > scatto_abi::HTTP_MAX_HEADER_NAME_BYTES
            || value.len() > scatto_abi::HTTP_MAX_HEADER_VALUE_BYTES
        {
            return Err(scatto_abi::HTTP_SUBMIT_PROTOCOL);
        }
        total = total
            .checked_add(name.len())
            .and_then(|total| total.checked_add(value.len()))
            .ok_or(scatto_abi::HTTP_SUBMIT_PROTOCOL)?;
        if total > scatto_abi::HTTP_MAX_HEADER_TOTAL_BYTES {
            return Err(scatto_abi::HTTP_SUBMIT_PROTOCOL);
        }
        let name = std::str::from_utf8(name).map_err(|_| scatto_abi::HTTP_SUBMIT_PROTOCOL)?;
        let value = std::str::from_utf8(value).map_err(|_| scatto_abi::HTTP_SUBMIT_PROTOCOL)?;
        if !scatto_net::request_header_is_valid(name, value) {
            return Err(scatto_abi::HTTP_SUBMIT_PROTOCOL);
        }
        let name = name.to_owned();
        let value = value.to_owned();
        headers.push((name, value));
        cursor = next;
    }
    Ok(headers)
}

#[unsafe(no_mangle)]
/// Copies a typed request and queues it for buffered I/O or a response stream.
///
/// # Safety
///
/// The pointer must reference a readable, aligned ABI-6 descriptor. Its
/// nonempty byte ranges must be readable through this call. The callbacks
/// must follow the runtime ABI and remain callable until completion.
pub unsafe extern "C" fn scatto_net_adapter_submit_request(
    submission: *const abi::HttpSubmit,
) -> i32 {
    // SAFETY: the trusted caller supplies the ABI descriptor for this call.
    let Some(submission) = (unsafe { submission.as_ref() }) else {
        return abi::HTTP_SUBMIT_PROTOCOL;
    };
    // SAFETY: the asserted pointer and length contract is passed through.
    let request = match unsafe { copy_request(submission) } {
        Ok(request) => request,
        Err(status) => return status,
    };
    if submission.stream != 0 {
        if submission.session == 0 {
            return abi::HTTP_SUBMIT_PROTOCOL;
        }
        return open_stream(submission.session, submission.stream, request);
    }
    let session_scoped = submission.session != 0;
    let client = if session_scoped {
        let Some(client) = sessions().get(&submission.session).cloned() else {
            return abi::HTTP_SUBMIT_PROTOCOL;
        };
        client
    } else {
        client()
    };
    let Ok(sender) = reactor_sender() else {
        return abi::HTTP_SUBMIT_LIMIT;
    };
    let job = Job {
        request,
        client,
        session_scoped,
    };
    match sender.try_send(job) {
        Ok(()) => abi::HTTP_SUBMIT_OK,
        Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => abi::HTTP_SUBMIT_LIMIT,
    }
}

/// # Safety
///
/// Each nonempty byte range in the ABI descriptor must be readable.
unsafe fn copy_request(submit: &abi::HttpSubmit) -> Result<PendingRequest, i32> {
    let enqueued = Instant::now();
    if submit.request == 0 {
        return Err(abi::HTTP_SUBMIT_PROTOCOL);
    }
    if submit.url.is_null() || !(1..=abi::HTTP_MAX_URL_BYTES).contains(&submit.url_len) {
        return Err(abi::HTTP_SUBMIT_INVALID_URL);
    }
    let method = HttpMethod::from_tag(submit.method).ok_or(abi::HTTP_SUBMIT_PROTOCOL)?;
    if submit.max_body_bytes > abi::HTTP_MAX_BODY_BYTES
        || submit.body_len > abi::HTTP_MAX_UPLOAD_BYTES
    {
        return Err(abi::HTTP_SUBMIT_BODY_LIMIT);
    }
    if submit.body_len != 0 && (submit.body.is_null() || !method.accepts_body()) {
        return Err(abi::HTTP_SUBMIT_PROTOCOL);
    }
    if submit.headers_len > abi::HTTP_MAX_HEADER_TOTAL_BYTES
        || (submit.headers_len != 0 && submit.headers.is_null())
    {
        return Err(abi::HTTP_SUBMIT_PROTOCOL);
    }
    if !(1..=scatto_net::MAX_TIMEOUT_MS).contains(&submit.timeout_ms)
        || submit.max_redirects > scatto_net::MAX_REDIRECTS
    {
        return Err(abi::HTTP_SUBMIT_INVALID_URL);
    }

    // SAFETY: all nonempty ranges have been bounded and the caller keeps them
    // readable for the duration of this call. Nothing borrows them on return.
    let (url, body, headers) = unsafe {
        let url = std::slice::from_raw_parts(submit.url, submit.url_len);
        let body = if submit.body_len == 0 {
            &[]
        } else {
            std::slice::from_raw_parts(submit.body, submit.body_len)
        };
        let headers = if submit.headers_len == 0 {
            &[]
        } else {
            std::slice::from_raw_parts(submit.headers, submit.headers_len)
        };
        (url, body, headers)
    };
    let url = std::str::from_utf8(url).map_err(|_| abi::HTTP_SUBMIT_INVALID_URL)?;
    let headers = parse_headers(headers)?;
    let timeout_ms = submit.timeout_ms;
    #[cfg(feature = "test-support")]
    let timeout_ms = test_timeout_override().unwrap_or(timeout_ms);
    Ok(PendingRequest {
        request_id: submit.request,
        method,
        url: url.to_owned(),
        body: Upload::new(body)?,
        options: RequestOptions {
            timeout_ms,
            max_redirects: submit.max_redirects,
            max_body_bytes: submit.max_body_bytes,
            headers,
        },
        enqueued,
        complete: submit.complete,
        is_live: submit.is_live,
    })
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn session_client(bytes: &[u8]) -> Result<ClientConfig, i32> {
    use scatto_abi as abi;

    if bytes.len() < abi::HTTP_SESSION_OPTIONS_SIZE
        || bytes.len() > abi::HTTP_SESSION_MAX_PAYLOAD_BYTES
        || read_u32(bytes, abi::HTTP_SESSION_OPTIONS_FORMAT_OFFSET)
            != Some(abi::HTTP_SESSION_OPTIONS_FORMAT_VERSION)
        || read_u32(bytes, abi::HTTP_SESSION_OPTIONS_FLAGS_OFFSET) != Some(0)
        || read_u32(bytes, abi::HTTP_SESSION_OPTIONS_RESERVED_OFFSET) != Some(0)
    {
        return Err(abi::HTTP_SUBMIT_PROTOCOL);
    }
    let max_idle_connections =
        read_u32(bytes, abi::HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_OFFSET)
            .ok_or(abi::HTTP_SUBMIT_PROTOCOL)? as usize;
    let max_idle_connections_per_host = read_u32(
        bytes,
        abi::HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_PER_HOST_OFFSET,
    )
    .ok_or(abi::HTTP_SUBMIT_PROTOCOL)? as usize;
    let max_idle_age_ms = read_u32(bytes, abi::HTTP_SESSION_OPTIONS_MAX_IDLE_AGE_OFFSET)
        .ok_or(abi::HTTP_SUBMIT_PROTOCOL)? as u64;
    let cookie_jar = match read_u32(bytes, abi::HTTP_SESSION_OPTIONS_COOKIE_JAR_OFFSET) {
        Some(0) => false,
        Some(1) => true,
        _ => return Err(abi::HTTP_SUBMIT_PROTOCOL),
    };
    let origin_count = read_u32(bytes, abi::HTTP_SESSION_OPTIONS_ORIGIN_COUNT_OFFSET)
        .ok_or(abi::HTTP_SUBMIT_PROTOCOL)? as usize;
    if origin_count > abi::HTTP_SESSION_MAX_REDIRECT_ORIGINS
        || max_idle_connections > scatto_net::MAX_IDLE_CONNECTIONS_CAP
        || max_idle_connections_per_host > scatto_net::MAX_IDLE_CONNECTIONS_PER_HOST_CAP
        || !(scatto_net::MIN_MAX_IDLE_AGE_MS..=scatto_net::MAX_MAX_IDLE_AGE_MS)
            .contains(&max_idle_age_ms)
    {
        return Err(abi::HTTP_SUBMIT_PROTOCOL);
    }
    let mut redirects = RedirectPolicy::new();
    let mut cursor = abi::HTTP_SESSION_OPTIONS_SIZE;
    for _ in 0..origin_count {
        let length = u16::from_le_bytes(
            bytes
                .get(cursor..cursor + 2)
                .ok_or(abi::HTTP_SUBMIT_PROTOCOL)?
                .try_into()
                .map_err(|_| abi::HTTP_SUBMIT_PROTOCOL)?,
        ) as usize;
        cursor = cursor.checked_add(2).ok_or(abi::HTTP_SUBMIT_PROTOCOL)?;
        if length == 0 || length > abi::HTTP_SESSION_MAX_ORIGIN_BYTES {
            return Err(abi::HTTP_SUBMIT_PROTOCOL);
        }
        let origin = std::str::from_utf8(
            bytes
                .get(cursor..cursor + length)
                .ok_or(abi::HTTP_SUBMIT_PROTOCOL)?,
        )
        .map_err(|_| abi::HTTP_SUBMIT_PROTOCOL)?;
        redirects = redirects
            .allow_origin(origin)
            .map_err(|_| abi::HTTP_SUBMIT_PROTOCOL)?;
        cursor = cursor
            .checked_add(length)
            .ok_or(abi::HTTP_SUBMIT_PROTOCOL)?;
    }
    if cursor != bytes.len() {
        return Err(abi::HTTP_SUBMIT_PROTOCOL);
    }
    Ok(ClientConfig {
        pool: PoolOptions {
            max_idle_connections,
            max_idle_connections_per_host,
            max_idle_age_ms,
        },
        redirects,
        cookie_jar,
    })
}

#[unsafe(no_mangle)]
/// Creates one isolated, bounded HTTP client session from a versioned options payload.
///
/// # Safety
///
/// For non-zero `options_len`, `options` must point to that many readable bytes.
pub unsafe extern "C" fn scatto_net_adapter_session_open(
    session_id: u64,
    options: *const u8,
    options_len: usize,
) -> i32 {
    if session_id == 0 || options.is_null() || options_len == 0 {
        return scatto_abi::HTTP_SUBMIT_PROTOCOL;
    }
    // SAFETY: the ABI caller promises the options buffer is readable for its length.
    let bytes = unsafe { std::slice::from_raw_parts(options, options_len) };
    let config = match session_client(bytes) {
        Ok(config) => config,
        Err(status) => return status,
    };
    let client = match client_with_config(config) {
        Ok(client) => client,
        Err(_) => return scatto_abi::HTTP_SUBMIT_PROTOCOL,
    };
    let mut sessions = sessions();
    if sessions.contains_key(&session_id) {
        return scatto_abi::HTTP_SUBMIT_PROTOCOL;
    }
    if sessions.len() >= MAX_SESSIONS {
        return scatto_abi::HTTP_SUBMIT_LIMIT;
    }
    sessions.insert(session_id, client);
    scatto_abi::HTTP_SUBMIT_OK
}

#[unsafe(no_mangle)]
/// Closes a session, cancelling active requests and releasing its pool and cookie jar.
pub extern "C" fn scatto_net_adapter_session_close(session_id: u64) -> i32 {
    // Serialize all close operations so session close also waits for a stream
    // removed by a concurrent explicit close to finish cancellation and join.
    let _lifecycle = stream_lifecycle();
    let (client, idle_stream_client, owned_streams) = {
        // Keep the lock order sessions -> streams consistent with stream
        // admission. This makes close atomic with a concurrent stream open.
        let mut session_map = sessions();
        let Some(client) = session_map.remove(&session_id) else {
            return scatto_abi::HTTP_SUBMIT_PROTOCOL;
        };
        let mut stream_map = streams();
        let ids = stream_map
            .iter()
            .filter_map(|(id, stream)| (stream.session_id == session_id).then_some(*id))
            .collect::<Vec<_>>();
        let owned_streams = ids
            .into_iter()
            .filter_map(|id| stream_map.remove(&id))
            .collect::<Vec<_>>();
        let idle_stream_client = idle_stream_clients().remove(&session_id);
        (client, idle_stream_client, owned_streams)
    };
    for stream in owned_streams {
        close_stream_worker(stream);
    }
    if let Some(idle_stream_client) = idle_stream_client {
        idle_stream_client.shutdown();
    }
    client.shutdown();
    scatto_abi::HTTP_SUBMIT_OK
}

fn open_stream(session_id: u64, stream_id: u64, request: PendingRequest) -> i32 {
    // Serialize reservation/open with stream_close and session_close.
    let _lifecycle = stream_lifecycle();
    let complete = request.complete;
    let session_map = sessions();
    let Some(parent_client) = session_map.get(&session_id) else {
        return scatto_abi::HTTP_SUBMIT_PROTOCOL;
    };
    let mut stream_map = streams();
    if stream_map.contains_key(&stream_id) {
        return scatto_abi::HTTP_SUBMIT_PROTOCOL;
    }
    let in_session = stream_map
        .values()
        .filter(|stream| stream.session_id == session_id)
        .count();
    if !stream_admission_available(stream_map.len(), in_session) {
        return scatto_abi::HTTP_SUBMIT_LIMIT;
    }

    let client = idle_stream_clients()
        .remove(&session_id)
        .unwrap_or_else(|| parent_client.stream_client());
    let (sender, receiver) = sync_channel(1);
    let pending = Arc::new(AtomicBool::new(false));
    let completed = Arc::new(AtomicBool::new(false));
    let worker_job = StreamJob {
        request,
        client: client.clone(),
        receiver,
        pending: Arc::clone(&pending),
        completed: Arc::clone(&completed),
    };
    let thread = match std::thread::Builder::new()
        .name(format!("scatto-http-stream-{stream_id}"))
        .spawn(move || run_stream(worker_job))
    {
        Ok(thread) => thread,
        Err(_) => {
            client.shutdown();
            return scatto_abi::HTTP_SUBMIT_LIMIT;
        }
    };
    stream_map.insert(
        stream_id,
        StreamWorker {
            session_id,
            client,
            sender,
            pending,
            completed,
            complete,
            thread,
        },
    );
    // Explicitly drop locks before the caller can react to the open callback.
    drop(stream_map);
    drop(session_map);
    scatto_abi::HTTP_SUBMIT_OK
}

#[unsafe(no_mangle)]
/// Snapshots or restores one session's cookie store without performing I/O.
///
/// # Safety
///
/// Exactly one buffer must be supplied. The input range must be readable, or
/// the output range writable, for the indicated length. No pointer is retained.
pub unsafe extern "C" fn scatto_net_adapter_cookie_state(
    session_id: u64,
    input: *const u8,
    input_len: usize,
    output: *mut u8,
    output_len: usize,
) -> i32 {
    if input_len > abi::HTTP_MAX_COOKIE_SNAPSHOT_BYTES
        || output_len > abi::HTTP_MAX_COOKIE_SNAPSHOT_BYTES
    {
        return -abi::HTTP_SUBMIT_BODY_LIMIT;
    }
    let Some(client) = sessions().get(&session_id).cloned() else {
        return -abi::HTTP_SUBMIT_PROTOCOL;
    };
    match (input.is_null(), output.is_null()) {
        (false, true) if output_len == 0 => {
            // SAFETY: the caller keeps the bounded snapshot readable through the call.
            let bytes = unsafe { std::slice::from_raw_parts(input, input_len) };
            client
                .restore_cookies(bytes)
                .map_or_else(cookie_state_error, |()| 0)
        }
        (true, false) if input_len == 0 => {
            let snapshot = match client.cookie_snapshot() {
                Ok(snapshot) => snapshot,
                Err(error) => return cookie_state_error(error),
            };
            if snapshot.len() > output_len {
                return -abi::HTTP_SUBMIT_BODY_LIMIT;
            }
            // SAFETY: the output is caller-owned and has room for the snapshot.
            // The snapshot is a separate owned allocation.
            unsafe { std::ptr::copy_nonoverlapping(snapshot.as_ptr(), output, snapshot.len()) };
            snapshot.len() as i32
        }
        _ => -abi::HTTP_SUBMIT_PROTOCOL,
    }
}

fn cookie_state_error(error: HttpError) -> i32 {
    match error {
        HttpError::BodyLimit => -abi::HTTP_SUBMIT_BODY_LIMIT,
        HttpError::Cancelled => -abi::HTTP_SUBMIT_CANCELLED,
        _ => -abi::HTTP_SUBMIT_PROTOCOL,
    }
}

#[unsafe(no_mangle)]
/// Queues exactly one bounded pull for an open stream.
///
/// # Safety
///
/// `complete` must be the same valid runtime callback supplied at stream open.
pub unsafe extern "C" fn scatto_net_adapter_stream_next(
    stream_id: u64,
    request_id: u64,
    max_chunk_bytes: usize,
    complete: usize,
) -> i32 {
    if stream_id == 0 || request_id == 0 || complete == 0 {
        return scatto_abi::HTTP_SUBMIT_PROTOCOL;
    }
    let stream_map = streams();
    let Some(stream) = stream_map.get(&stream_id) else {
        return scatto_abi::HTTP_SUBMIT_PROTOCOL;
    };
    if stream.complete as usize != complete {
        return scatto_abi::HTTP_SUBMIT_PROTOCOL;
    }
    queue_stream_pull(&stream.sender, &stream.pending, request_id, max_chunk_bytes)
        .map_or_else(|status| status, |_| scatto_abi::HTTP_SUBMIT_OK)
}

#[unsafe(no_mangle)]
/// Cancels one stream, interrupts a blocked read, and joins its worker.
pub extern "C" fn scatto_net_adapter_stream_close(stream_id: u64) -> i32 {
    let _lifecycle = stream_lifecycle();
    let stream = streams().remove(&stream_id);
    match stream {
        Some(stream) => {
            close_stream_worker(stream);
            scatto_abi::HTTP_SUBMIT_OK
        }
        // The runtime may close a task-owned stream after open admission
        // failed before the adapter created its worker. Repeated close is a
        // no-op after the first caller has taken ownership of cleanup.
        None => scatto_abi::HTTP_SUBMIT_OK,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options_payload(origins: &[&str], cookie_jar: bool) -> Vec<u8> {
        let mut bytes = vec![0_u8; scatto_abi::HTTP_SESSION_OPTIONS_SIZE];
        bytes[scatto_abi::HTTP_SESSION_OPTIONS_FORMAT_OFFSET
            ..scatto_abi::HTTP_SESSION_OPTIONS_FORMAT_OFFSET + 4]
            .copy_from_slice(&scatto_abi::HTTP_SESSION_OPTIONS_FORMAT_VERSION.to_le_bytes());
        bytes[scatto_abi::HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_OFFSET
            ..scatto_abi::HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_OFFSET + 4]
            .copy_from_slice(&10_u32.to_le_bytes());
        bytes[scatto_abi::HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_PER_HOST_OFFSET
            ..scatto_abi::HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_PER_HOST_OFFSET + 4]
            .copy_from_slice(&3_u32.to_le_bytes());
        bytes[scatto_abi::HTTP_SESSION_OPTIONS_MAX_IDLE_AGE_OFFSET
            ..scatto_abi::HTTP_SESSION_OPTIONS_MAX_IDLE_AGE_OFFSET + 4]
            .copy_from_slice(&15_000_u32.to_le_bytes());
        bytes[scatto_abi::HTTP_SESSION_OPTIONS_COOKIE_JAR_OFFSET
            ..scatto_abi::HTTP_SESSION_OPTIONS_COOKIE_JAR_OFFSET + 4]
            .copy_from_slice(&u32::from(cookie_jar).to_le_bytes());
        bytes[scatto_abi::HTTP_SESSION_OPTIONS_ORIGIN_COUNT_OFFSET
            ..scatto_abi::HTTP_SESSION_OPTIONS_ORIGIN_COUNT_OFFSET + 4]
            .copy_from_slice(&(origins.len() as u32).to_le_bytes());
        for origin in origins {
            bytes.extend_from_slice(&(origin.len() as u16).to_le_bytes());
            bytes.extend_from_slice(origin.as_bytes());
        }
        bytes
    }

    fn header_record(name: &[u8], value: &[u8]) -> Vec<u8> {
        let mut record = Vec::new();
        record.extend_from_slice(&(name.len() as u32).to_le_bytes());
        record.extend_from_slice(&(value.len() as u32).to_le_bytes());
        record.extend_from_slice(name);
        record.extend_from_slice(value);
        record
    }

    extern "C" fn always_live(_: u64) -> bool {
        true
    }

    fn get_submission(
        session: u64,
        stream: u64,
        request: u64,
        url: &[u8],
        complete: Complete,
    ) -> abi::HttpSubmit {
        abi::HttpSubmit {
            session,
            stream,
            request,
            method: HttpMethod::Get as u32,
            url: url.as_ptr(),
            url_len: url.len(),
            body: std::ptr::null(),
            body_len: 0,
            timeout_ms: 5_000,
            max_redirects: 0,
            max_body_bytes: 64,
            headers: std::ptr::null(),
            headers_len: 0,
            complete,
            is_live: always_live,
        }
    }

    #[test]
    fn handshake_reports_the_adapter_abi_and_limits() {
        assert_eq!(
            scatto_net_adapter_abi(),
            scatto_abi::NET_ADAPTER_ABI_VERSION
        );
        assert_eq!(
            scatto_net_adapter_max_url_bytes(),
            scatto_net::MAX_URL_BYTES
        );
    }

    #[test]
    fn rejects_a_non_https_url_before_network_access() {
        assert_eq!(
            get("http://example.com/", RequestOptions::default()),
            Err(HttpError::InvalidUrl)
        );
    }

    #[test]
    fn header_records_reject_framing_and_injection_fields() {
        assert_eq!(
            parse_headers(&header_record(b"X-Agent", b"scatto")),
            Ok(vec![("X-Agent".to_owned(), "scatto".to_owned())])
        );
        assert_eq!(
            parse_headers(&header_record(b"Content-Length", b"10")),
            Err(scatto_abi::HTTP_SUBMIT_PROTOCOL)
        );
        assert_eq!(
            parse_headers(&header_record(b"X-Agent", b"line\r\nInjected: yes")),
            Err(scatto_abi::HTTP_SUBMIT_PROTOCOL)
        );
    }

    #[test]
    fn session_options_are_revalidated_before_constructing_a_client() {
        let config = session_client(&options_payload(
            &["https://example.com", "https://api.example.net"],
            true,
        ))
        .expect("canonical bounded options");
        assert_eq!(config.pool.max_idle_connections, 10);
        assert_eq!(config.pool.max_idle_connections_per_host, 3);
        assert_eq!(config.pool.max_idle_age_ms, 15_000);
        assert!(config.cookie_jar);
        assert_eq!(config.redirects.len(), 2);

        let mut invalid_origin = options_payload(&["http://example.com"], false);
        assert_eq!(
            session_client(&invalid_origin),
            Err(scatto_abi::HTTP_SUBMIT_PROTOCOL)
        );
        invalid_origin = options_payload(&[], false);
        invalid_origin.push(0);
        assert_eq!(
            session_client(&invalid_origin),
            Err(scatto_abi::HTTP_SUBMIT_PROTOCOL)
        );
    }

    #[test]
    fn response_header_records_preserve_duplicate_fields() {
        let encoded = response_header_records(&[
            ("Set-Cookie".to_owned(), "one=1".to_owned()),
            ("Set-Cookie".to_owned(), "two=2".to_owned()),
        ]);
        let parsed = {
            let mut cursor = 0usize;
            let mut result = Vec::new();
            while cursor < encoded.len() {
                let name_len = u32::from_le_bytes(
                    encoded[cursor..cursor + 4].try_into().expect("name length"),
                ) as usize;
                let value_len = u32::from_le_bytes(
                    encoded[cursor + 4..cursor + 8]
                        .try_into()
                        .expect("value length"),
                ) as usize;
                let name_start = cursor + 8;
                let value_start = name_start + name_len;
                let next = value_start + value_len;
                result.push((
                    String::from_utf8(encoded[name_start..value_start].to_vec()).unwrap(),
                    String::from_utf8(encoded[value_start..next].to_vec()).unwrap(),
                ));
                cursor = next;
            }
            result
        };
        assert_eq!(
            parsed,
            [
                ("Set-Cookie".to_owned(), "one=1".to_owned()),
                ("Set-Cookie".to_owned(), "two=2".to_owned()),
            ]
        );
    }

    #[test]
    fn sessions_are_isolated_and_close_exactly_once() {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_SESSION: AtomicU64 = AtomicU64::new(1_u64 << 63);
        let first = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        let second = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        let first_options = options_payload(&[], true);
        let second_options = options_payload(&[], false);
        // SAFETY: the options vectors remain alive for each synchronous call.
        assert_eq!(
            unsafe {
                scatto_net_adapter_session_open(first, first_options.as_ptr(), first_options.len())
            },
            scatto_abi::HTTP_SUBMIT_OK
        );
        // SAFETY: as above.
        assert_eq!(
            unsafe {
                scatto_net_adapter_session_open(
                    second,
                    second_options.as_ptr(),
                    second_options.len(),
                )
            },
            scatto_abi::HTTP_SUBMIT_OK
        );
        assert!(sessions().contains_key(&first));
        assert!(sessions().contains_key(&second));
        assert_eq!(
            scatto_net_adapter_session_close(first),
            scatto_abi::HTTP_SUBMIT_OK
        );
        assert_eq!(
            scatto_net_adapter_session_close(first),
            scatto_abi::HTTP_SUBMIT_PROTOCOL
        );
        assert_eq!(
            scatto_net_adapter_session_close(second),
            scatto_abi::HTTP_SUBMIT_OK
        );
    }

    #[test]
    fn session_submit_uses_the_registered_session_client() {
        use std::sync::mpsc;
        use std::time::Duration;

        type CompletionSignal = mpsc::Sender<(u64, u32, u32)>;
        static TX: OnceLock<Mutex<Option<CompletionSignal>>> = OnceLock::new();
        unsafe extern "C" fn complete(
            request_id: u64,
            error: u32,
            status: u32,
            _body: *const u8,
            _body_len: usize,
        ) -> i32 {
            if let Some(sender) = TX
                .get()
                .and_then(|slot| slot.lock().ok())
                .and_then(|guard| guard.as_ref().cloned())
            {
                let _ = sender.send((request_id, error, status));
            }
            0
        }

        static NEXT_SESSION: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(1_u64 << 62);
        let session_id = NEXT_SESSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let options = options_payload(&[], false);
        // SAFETY: options remains readable for the synchronous open call.
        assert_eq!(
            unsafe { scatto_net_adapter_session_open(session_id, options.as_ptr(), options.len()) },
            scatto_abi::HTTP_SUBMIT_OK
        );

        let (sender, receiver) = mpsc::channel();
        *TX.get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sender);
        let url = b"http://example.com/";
        // SAFETY: the URL and callback are valid for the call; the adapter
        // copies the URL before queuing the operation.
        let status = unsafe {
            scatto_net_adapter_submit_request(&get_submission(session_id, 0, 17, url, complete))
        };
        assert_eq!(status, scatto_abi::HTTP_SUBMIT_OK);
        let (request_id, error, status) = receiver
            .recv_timeout(Duration::from_secs(3))
            .expect("session request callback");
        assert_eq!(request_id, 17);
        assert_eq!(error, scatto_abi::HTTP_ERROR_INVALID_URL);
        assert_eq!(status, 0);
        assert_eq!(
            scatto_net_adapter_session_close(session_id),
            scatto_abi::HTTP_SUBMIT_OK
        );
    }

    #[test]
    fn submit_is_nonblocking_and_reports_invalid_urls_through_the_callback() {
        use std::sync::mpsc;
        use std::time::Duration;

        type CompletionSignal = mpsc::Sender<(u64, u32, u32)>;

        static TX: OnceLock<Mutex<Option<CompletionSignal>>> = OnceLock::new();
        unsafe extern "C" fn complete(
            request_id: u64,
            error: u32,
            status: u32,
            _body: *const u8,
            _body_len: usize,
        ) -> i32 {
            if let Some(sender) = TX
                .get()
                .and_then(|slot| slot.lock().ok())
                .and_then(|guard| guard.as_ref().cloned())
            {
                let _ = sender.send((request_id, error, status));
            }
            0
        }

        let (sender, receiver) = mpsc::channel();
        *TX.get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(sender);
        let url = b"http://example.com/";
        let status =
            unsafe { scatto_net_adapter_submit_request(&get_submission(0, 0, 9, url, complete)) };
        assert_eq!(status, scatto_abi::HTTP_SUBMIT_OK);
        let (request_id, error, status) = receiver
            .recv_timeout(Duration::from_secs(3))
            .expect("reactor completion");
        assert_eq!(request_id, 9);
        assert_eq!(error, scatto_abi::HTTP_ERROR_INVALID_URL);
        assert_eq!(status, 0);
    }

    #[test]
    fn stream_admission_enforces_global_and_per_session_caps() {
        assert!(stream_admission_available(0, 0));
        assert!(stream_admission_available(
            scatto_abi::HTTP_MAX_STREAMS - 1,
            scatto_abi::HTTP_MAX_STREAMS_PER_SESSION - 1
        ));
        assert!(!stream_admission_available(scatto_abi::HTTP_MAX_STREAMS, 0));
        assert!(!stream_admission_available(
            0,
            scatto_abi::HTTP_MAX_STREAMS_PER_SESSION
        ));
    }

    #[test]
    fn stream_close_is_idempotent_for_a_reserved_stream_without_a_worker() {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_STREAM: AtomicU64 = AtomicU64::new(1_u64 << 61);
        let stream_id = NEXT_STREAM.fetch_add(1, Ordering::Relaxed);
        assert_eq!(
            scatto_net_adapter_stream_close(stream_id),
            scatto_abi::HTTP_SUBMIT_OK
        );
        assert_eq!(
            scatto_net_adapter_stream_close(stream_id),
            scatto_abi::HTTP_SUBMIT_OK
        );
    }

    #[test]
    fn stream_rejects_a_second_pending_pull_and_invalid_chunk_sizes() {
        use std::sync::atomic::AtomicBool;

        let (sender, receiver) = sync_channel(1);
        let pending = Arc::new(AtomicBool::new(false));
        assert_eq!(queue_stream_pull(&sender, &pending, 1, 4), Ok(()));
        assert!(pending.load(Ordering::Acquire));
        assert_eq!(
            queue_stream_pull(&sender, &pending, 2, 4),
            Err(scatto_abi::HTTP_SUBMIT_PROTOCOL)
        );
        assert_eq!(
            queue_stream_pull(&sender, &pending, 3, 0),
            Err(scatto_abi::HTTP_SUBMIT_PROTOCOL)
        );
        assert_eq!(
            queue_stream_pull(
                &sender,
                &pending,
                4,
                scatto_abi::HTTP_MAX_STREAM_CHUNK_BYTES + 1
            ),
            Err(scatto_abi::HTTP_SUBMIT_PROTOCOL)
        );
        assert!(matches!(
            receiver.try_recv(),
            Ok(StreamCommand::Pull {
                request_id: 1,
                max_chunk_bytes: 4
            })
        ));
        drop(PendingPullGuard(Arc::clone(&pending)));
        assert!(!pending.load(Ordering::Acquire));

        let (full_sender, _full_receiver) = sync_channel(1);
        full_sender.try_send(StreamCommand::Stop).unwrap();
        let full_pending = AtomicBool::new(false);
        assert_eq!(
            queue_stream_pull(&full_sender, &full_pending, 5, 4),
            Err(scatto_abi::HTTP_SUBMIT_LIMIT)
        );
        assert!(!full_pending.load(Ordering::Acquire));
    }

    #[cfg(feature = "test-support")]
    mod streaming_tls_tests {
        use super::*;
        use std::io::{self, Read, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::mpsc::{self, Receiver, Sender};
        use std::thread::{self, JoinHandle};
        use std::time::{Duration, Instant};

        use rcgen::{CertifiedKey, generate_simple_self_signed};
        use rustls::pki_types::PrivateKeyDer;
        use rustls::{ServerConfig, ServerConnection, StreamOwned};

        const DEADLINE: Duration = Duration::from_secs(5);
        const CANCEL_DEADLINE: Duration = Duration::from_secs(1);

        #[derive(Debug, PartialEq, Eq)]
        struct Event {
            request_id: u64,
            tag: u32,
            status: u32,
            body: Vec<u8>,
        }

        static NEXT_ID: AtomicU64 = AtomicU64::new(1_u64 << 48);
        static COMPLETIONS: OnceLock<Mutex<BTreeMap<u64, Sender<Event>>>> = OnceLock::new();
        static CHECK_PENDING_STREAM_ID: AtomicU64 = AtomicU64::new(0);
        static CHECK_PENDING_REQUEST_ID: AtomicU64 = AtomicU64::new(0);

        fn next_id() -> u64 {
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        }

        fn register_request(request_id: u64) -> Receiver<Event> {
            let (sender, receiver) = mpsc::channel();
            let previous = COMPLETIONS
                .get_or_init(|| Mutex::new(BTreeMap::new()))
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(request_id, sender);
            assert!(previous.is_none());
            receiver
        }

        unsafe extern "C" fn complete(
            request_id: u64,
            tag: u32,
            status: u32,
            body: *const u8,
            body_len: usize,
        ) -> i32 {
            if request_id == CHECK_PENDING_REQUEST_ID.load(Ordering::Acquire) {
                let stream_id = CHECK_PENDING_STREAM_ID.load(Ordering::Acquire);
                let pending = streams()
                    .get(&stream_id)
                    .is_some_and(|stream| stream.pending.load(Ordering::Acquire));
                assert!(
                    !pending,
                    "pull admission must clear before publishing its wake"
                );
            }
            if body_len != 0 && body.is_null() {
                return 2;
            }
            // SAFETY: the adapter promises the callback body buffer is valid
            // for the duration of this call.
            let body = if body_len == 0 {
                Vec::new()
            } else {
                unsafe { std::slice::from_raw_parts(body, body_len) }.to_vec()
            };
            let sender = {
                let mut completions = COMPLETIONS
                    .get_or_init(|| Mutex::new(BTreeMap::new()))
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if tag == scatto_abi::HTTP_COMPLETION_METADATA {
                    completions.get(&request_id).cloned()
                } else {
                    completions.remove(&request_id)
                }
            };
            let Some(sender) = sender else {
                return 1;
            };
            let _ = sender.send(Event {
                request_id,
                tag,
                status,
                body,
            });
            0
        }

        fn receive(receiver: &Receiver<Event>) -> Event {
            receiver
                .recv_timeout(DEADLINE)
                .expect("adapter completion before deadline")
        }

        struct TestPki {
            cert: rustls::pki_types::CertificateDer<'static>,
            key: PrivateKeyDer<'static>,
            ca_pem: Vec<u8>,
        }

        impl TestPki {
            fn generate() -> Self {
                let CertifiedKey { cert, signing_key } =
                    generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
                Self {
                    cert: cert.der().clone(),
                    key: PrivateKeyDer::Pkcs8(signing_key.serialize_der().into()),
                    ca_pem: cert.pem().into_bytes(),
                }
            }

            fn server_config(&self) -> Arc<ServerConfig> {
                Arc::new(
                    ServerConfig::builder()
                        .with_no_client_auth()
                        .with_single_cert(vec![self.cert.clone()], self.key.clone_key())
                        .unwrap(),
                )
            }

            fn client(&self) -> Client {
                Client::test_ca_with_config(&self.ca_pem, ClientConfig::default()).unwrap()
            }
        }

        struct OneShotServer {
            url: String,
            port: u16,
            handle: Option<JoinHandle<String>>,
        }

        impl OneShotServer {
            fn start(pki: &TestPki, reply: &'static [u8]) -> Self {
                let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                let port = listener.local_addr().unwrap().port();
                let server_config = pki.server_config();
                let handle = thread::spawn(move || {
                    let (stream, _) = listener.accept().unwrap();
                    stream.set_read_timeout(Some(DEADLINE)).unwrap();
                    stream.set_write_timeout(Some(DEADLINE)).unwrap();
                    let mut tls =
                        StreamOwned::new(ServerConnection::new(server_config).unwrap(), stream);
                    let request = read_request_head(&mut tls).unwrap();
                    tls.write_all(reply).unwrap();
                    tls.flush().unwrap();
                    request
                });
                Self {
                    url: format!("https://localhost:{port}/stream"),
                    port,
                    handle: Some(handle),
                }
            }

            fn finish(&mut self) -> String {
                self.handle
                    .take()
                    .expect("server already joined")
                    .join()
                    .unwrap()
            }
        }

        impl Drop for OneShotServer {
            fn drop(&mut self) {
                if let Some(handle) = self.handle.take() {
                    let _ = TcpStream::connect(("127.0.0.1", self.port));
                    let _ = handle.join();
                }
            }
        }

        struct SequentialKeepAliveServer {
            url: String,
            port: u16,
            handle: Option<JoinHandle<Vec<String>>>,
        }

        impl SequentialKeepAliveServer {
            fn start(pki: &TestPki, replies: &'static [&'static [u8]]) -> Self {
                let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                let port = listener.local_addr().unwrap().port();
                let server_config = pki.server_config();
                let handle = thread::spawn(move || {
                    let (stream, _) = listener.accept().unwrap();
                    stream.set_read_timeout(Some(DEADLINE)).unwrap();
                    stream.set_write_timeout(Some(DEADLINE)).unwrap();
                    let mut tls =
                        StreamOwned::new(ServerConnection::new(server_config).unwrap(), stream);
                    let mut requests = Vec::with_capacity(replies.len());
                    for reply in replies {
                        requests.push(read_request_head(&mut tls).expect("keep-alive request"));
                        tls.write_all(reply).expect("write keep-alive response");
                        tls.flush().expect("flush keep-alive response");
                    }
                    requests
                });
                Self {
                    url: format!("https://localhost:{port}/stream"),
                    port,
                    handle: Some(handle),
                }
            }

            fn finish(&mut self) -> Vec<String> {
                self.handle
                    .take()
                    .expect("server already joined")
                    .join()
                    .unwrap()
            }
        }

        impl Drop for SequentialKeepAliveServer {
            fn drop(&mut self) {
                if let Some(handle) = self.handle.take() {
                    let _ = TcpStream::connect(("127.0.0.1", self.port));
                    let _ = handle.join();
                }
            }
        }

        struct BlockingServer {
            url: String,
            port: u16,
            handle: Option<JoinHandle<Vec<String>>>,
        }

        impl BlockingServer {
            fn start(pki: &TestPki, expect_parent_request: bool) -> Self {
                let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                let port = listener.local_addr().unwrap().port();
                let server_config = pki.server_config();
                let handle = thread::spawn(move || {
                    let (stream, _) = listener.accept().unwrap();
                    stream.set_read_timeout(Some(DEADLINE)).unwrap();
                    stream.set_write_timeout(Some(DEADLINE)).unwrap();
                    let mut stalled = StreamOwned::new(
                        ServerConnection::new(Arc::clone(&server_config)).unwrap(),
                        stream,
                    );
                    let first_request = read_request_head(&mut stalled).unwrap();
                    stalled
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nX-Stream: stalled\r\nConnection: close\r\n\r\na",
                        )
                        .unwrap();
                    stalled.flush().unwrap();
                    stalled.get_ref().set_nonblocking(true).unwrap();
                    let close_probe = stalled.get_ref().try_clone().unwrap();
                    let peer_close = thread::spawn(move || wait_for_peer_close(&close_probe));

                    if !expect_parent_request {
                        peer_close.join().expect("peer-close probe");
                        drop(stalled);
                        return vec![first_request];
                    }

                    let (stream, _) = listener.accept().unwrap();
                    stream.set_read_timeout(Some(DEADLINE)).unwrap();
                    stream.set_write_timeout(Some(DEADLINE)).unwrap();
                    let mut parent =
                        StreamOwned::new(ServerConnection::new(server_config).unwrap(), stream);
                    let second_request = read_request_head(&mut parent).unwrap();
                    parent
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nX-Stream: sibling\r\nConnection: close\r\n\r\nparent-ok",
                        )
                        .unwrap();
                    parent.flush().unwrap();
                    peer_close.join().expect("peer-close probe");
                    drop(stalled);
                    vec![first_request, second_request]
                });
                Self {
                    url: format!("https://localhost:{port}/stream"),
                    port,
                    handle: Some(handle),
                }
            }

            fn finish(&mut self) -> Vec<String> {
                self.handle
                    .take()
                    .expect("server already joined")
                    .join()
                    .unwrap()
            }
        }

        impl Drop for BlockingServer {
            fn drop(&mut self) {
                if let Some(handle) = self.handle.take() {
                    let _ = TcpStream::connect(("127.0.0.1", self.port));
                    let _ = handle.join();
                }
            }
        }

        fn read_request_head(
            tls: &mut StreamOwned<ServerConnection, TcpStream>,
        ) -> io::Result<String> {
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    return Ok(String::from_utf8_lossy(&request).into_owned());
                }
                let read = tls.read(&mut buffer)?;
                if read == 0 {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
                }
                request.extend_from_slice(&buffer[..read]);
            }
        }

        fn wait_for_peer_close(mut stream: &TcpStream) {
            let started = Instant::now();
            let mut byte = [0_u8; 1];
            loop {
                assert!(started.elapsed() < DEADLINE, "stream peer did not close");
                match stream.read(&mut byte) {
                    Ok(0) => return,
                    Ok(_) => panic!("client sent unexpected bytes after request"),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::ConnectionAborted
                                | io::ErrorKind::ConnectionReset
                                | io::ErrorKind::BrokenPipe
                        ) =>
                    {
                        return;
                    }
                    Err(error) => panic!("unexpected peer-close error: {error}"),
                }
            }
        }

        fn open_session(client: Client, session_id: u64) {
            let previous = sessions().insert(session_id, client);
            assert!(previous.is_none());
        }

        fn open_stream(session_id: u64, stream_id: u64, request_id: u64, url: &str) -> i32 {
            // SAFETY: URL bytes live through the synchronous adapter call and
            // the adapter copies them before spawning its worker.
            unsafe {
                scatto_net_adapter_submit_request(&get_submission(
                    session_id,
                    stream_id,
                    request_id,
                    url.as_bytes(),
                    complete,
                ))
            }
        }

        fn pull(stream_id: u64, request_id: u64, max_chunk_bytes: usize) -> i32 {
            // SAFETY: `complete` is the same local callback used at stream
            // open and the adapter retains no caller pointer.
            unsafe {
                scatto_net_adapter_stream_next(
                    stream_id,
                    request_id,
                    max_chunk_bytes,
                    complete as *const () as usize,
                )
            }
        }

        fn open_events(request_id: u64, receiver: &Receiver<Event>) -> Event {
            let headers = receive(receiver);
            assert_eq!(headers.request_id, request_id);
            assert_eq!(headers.tag, scatto_abi::HTTP_COMPLETION_METADATA);
            assert!(
                headers
                    .body
                    .windows(8)
                    .any(|window| window.eq_ignore_ascii_case(b"x-stream"))
            );
            let opened = receive(receiver);
            assert_eq!(opened.request_id, request_id);
            assert_eq!(opened.tag, scatto_abi::HTTP_COMPLETION_STREAM_OPEN);
            assert_eq!(opened.status, 200);
            opened
        }

        #[test]
        fn stream_open_emits_headers_chunks_and_stable_eof() {
            let pki = TestPki::generate();
            let mut server = OneShotServer::start(
                &pki,
                b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nX-Stream: yes\r\nConnection: close\r\n\r\nabcdefgh",
            );
            let session_id = next_id();
            let stream_id = next_id();
            let open_request_id = next_id();
            let parent = pki.client();
            open_session(parent, session_id);

            let open_receiver = register_request(open_request_id);
            assert_eq!(
                open_stream(session_id, stream_id, open_request_id, &server.url),
                scatto_abi::HTTP_SUBMIT_OK
            );
            open_events(open_request_id, &open_receiver);

            for expected in [b"abcd".as_slice(), b"efgh".as_slice()] {
                let request_id = next_id();
                let receiver = register_request(request_id);
                assert_eq!(
                    pull(stream_id, request_id, expected.len()),
                    scatto_abi::HTTP_SUBMIT_OK
                );
                let event = receive(&receiver);
                assert_eq!(event.tag, scatto_abi::HTTP_COMPLETION_OK);
                assert_eq!(event.body, expected);
            }
            for _ in 0..2 {
                let request_id = next_id();
                let receiver = register_request(request_id);
                assert_eq!(pull(stream_id, request_id, 4), scatto_abi::HTTP_SUBMIT_OK);
                assert_eq!(
                    receive(&receiver).tag,
                    scatto_abi::HTTP_COMPLETION_STREAM_EOF
                );
            }
            assert_eq!(
                scatto_net_adapter_stream_close(stream_id),
                scatto_abi::HTTP_SUBMIT_OK
            );
            assert_eq!(
                scatto_net_adapter_session_close(session_id),
                scatto_abi::HTTP_SUBMIT_OK
            );
            assert!(server.finish().starts_with("GET /stream HTTP/1.1"));
        }

        #[test]
        fn completed_session_stream_reuses_connection_and_session_close_drains_idle_pool() {
            const REPLIES: [&[u8]; 2] = [
                b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nX-Stream: yes\r\nConnection: keep-alive\r\n\r\na",
                b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nX-Stream: yes\r\nConnection: close\r\n\r\nb",
            ];
            let pki = TestPki::generate();
            let mut server = SequentialKeepAliveServer::start(&pki, &REPLIES);
            let session_id = next_id();
            open_session(pki.client(), session_id);

            for (stream_id, open_request_id, byte) in
                [(next_id(), next_id(), b'a'), (next_id(), next_id(), b'b')]
            {
                let open_receiver = register_request(open_request_id);
                assert_eq!(
                    open_stream(session_id, stream_id, open_request_id, &server.url),
                    scatto_abi::HTTP_SUBMIT_OK
                );
                open_events(open_request_id, &open_receiver);

                let chunk_id = next_id();
                let chunk_receiver = register_request(chunk_id);
                assert_eq!(pull(stream_id, chunk_id, 1), scatto_abi::HTTP_SUBMIT_OK);
                let chunk = receive(&chunk_receiver);
                assert_eq!(chunk.tag, scatto_abi::HTTP_COMPLETION_OK);
                assert_eq!(chunk.body, [byte]);

                let eof_id = next_id();
                let eof_receiver = register_request(eof_id);
                assert_eq!(pull(stream_id, eof_id, 1), scatto_abi::HTTP_SUBMIT_OK);
                assert_eq!(
                    receive(&eof_receiver).tag,
                    scatto_abi::HTTP_COMPLETION_STREAM_EOF
                );
                assert_eq!(
                    scatto_net_adapter_stream_close(stream_id),
                    scatto_abi::HTTP_SUBMIT_OK
                );
            }

            assert!(idle_stream_clients().contains_key(&session_id));
            assert_eq!(
                scatto_net_adapter_session_close(session_id),
                scatto_abi::HTTP_SUBMIT_OK
            );
            assert!(!idle_stream_clients().contains_key(&session_id));
            let requests = server.finish();
            assert_eq!(requests.len(), 2);
            assert!(
                requests
                    .iter()
                    .all(|request| request.starts_with("GET /stream HTTP/1.1"))
            );
        }

        #[test]
        fn next_pull_admission_is_released_before_completion_callback() {
            let pki = TestPki::generate();
            let mut server = OneShotServer::start(
                &pki,
                b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nX-Stream: yes\r\nConnection: close\r\n\r\nx",
            );
            let session_id = next_id();
            let stream_id = next_id();
            let open_request_id = next_id();
            open_session(pki.client(), session_id);
            let open_receiver = register_request(open_request_id);
            assert_eq!(
                open_stream(session_id, stream_id, open_request_id, &server.url),
                scatto_abi::HTTP_SUBMIT_OK
            );
            open_events(open_request_id, &open_receiver);

            let request_id = next_id();
            let receiver = register_request(request_id);
            CHECK_PENDING_STREAM_ID.store(stream_id, Ordering::Release);
            CHECK_PENDING_REQUEST_ID.store(request_id, Ordering::Release);
            assert_eq!(pull(stream_id, request_id, 1), scatto_abi::HTTP_SUBMIT_OK);
            let event = receive(&receiver);
            CHECK_PENDING_REQUEST_ID.store(0, Ordering::Release);
            assert_eq!(event.tag, scatto_abi::HTTP_COMPLETION_OK);
            assert_eq!(event.body, b"x");
            assert_eq!(
                scatto_net_adapter_stream_close(stream_id),
                scatto_abi::HTTP_SUBMIT_OK
            );
            assert!(!idle_stream_clients().contains_key(&session_id));
            assert_eq!(
                scatto_net_adapter_session_close(session_id),
                scatto_abi::HTTP_SUBMIT_OK
            );
            assert!(server.finish().starts_with("GET /stream HTTP/1.1"));
        }

        #[test]
        fn stream_close_cancels_one_read_without_blocking_a_sibling_stream() {
            let pki = TestPki::generate();
            let mut server = BlockingServer::start(&pki, true);
            let session_id = next_id();
            let stream_id = next_id();
            let open_request_id = next_id();
            let parent = pki.client();
            open_session(parent.clone(), session_id);

            let open_receiver = register_request(open_request_id);
            assert_eq!(
                open_stream(session_id, stream_id, open_request_id, &server.url),
                scatto_abi::HTTP_SUBMIT_OK
            );
            open_events(open_request_id, &open_receiver);

            let first_pull = next_id();
            let first_receiver = register_request(first_pull);
            assert_eq!(pull(stream_id, first_pull, 1), scatto_abi::HTTP_SUBMIT_OK);
            assert_eq!(receive(&first_receiver).body, b"a");

            let sibling_stream = next_id();
            let sibling_open_request = next_id();
            let sibling_open_receiver = register_request(sibling_open_request);
            assert_eq!(
                open_stream(
                    session_id,
                    sibling_stream,
                    sibling_open_request,
                    &server.url,
                ),
                scatto_abi::HTTP_SUBMIT_OK
            );
            open_events(sibling_open_request, &sibling_open_receiver);
            let sibling_first_pull = next_id();
            let sibling_first_receiver = register_request(sibling_first_pull);
            assert_eq!(
                pull(sibling_stream, sibling_first_pull, 1),
                scatto_abi::HTTP_SUBMIT_OK
            );
            assert_eq!(receive(&sibling_first_receiver).body, b"p");

            let stalled_pull = next_id();
            let stalled_receiver = register_request(stalled_pull);
            assert_eq!(
                pull(stream_id, stalled_pull, 1024),
                scatto_abi::HTTP_SUBMIT_OK
            );
            thread::sleep(Duration::from_millis(30));
            let started = Instant::now();
            assert_eq!(
                scatto_net_adapter_stream_close(stream_id),
                scatto_abi::HTTP_SUBMIT_OK
            );
            assert!(!idle_stream_clients().contains_key(&session_id));
            assert!(started.elapsed() < CANCEL_DEADLINE);
            let cancelled = receive(&stalled_receiver);
            assert_eq!(cancelled.request_id, stalled_pull);
            assert_eq!(cancelled.tag, scatto_abi::HTTP_ERROR_CANCELLED);

            let sibling_second_pull = next_id();
            let sibling_second_receiver = register_request(sibling_second_pull);
            assert_eq!(
                pull(sibling_stream, sibling_second_pull, 8),
                scatto_abi::HTTP_SUBMIT_OK
            );
            assert_eq!(receive(&sibling_second_receiver).body, b"arent-ok");
            assert_eq!(
                scatto_net_adapter_stream_close(sibling_stream),
                scatto_abi::HTTP_SUBMIT_OK
            );
            assert_eq!(
                scatto_net_adapter_session_close(session_id),
                scatto_abi::HTTP_SUBMIT_OK
            );
            assert!(!idle_stream_clients().contains_key(&session_id));
            let requests = server.finish();
            assert_eq!(requests.len(), 2);
        }

        #[test]
        fn session_close_cleans_stream_and_cancels_its_pending_pull() {
            let pki = TestPki::generate();
            let mut server = BlockingServer::start(&pki, false);
            let session_id = next_id();
            let stream_id = next_id();
            let open_request_id = next_id();
            open_session(pki.client(), session_id);

            let open_receiver = register_request(open_request_id);
            assert_eq!(
                open_stream(session_id, stream_id, open_request_id, &server.url),
                scatto_abi::HTTP_SUBMIT_OK
            );
            open_events(open_request_id, &open_receiver);

            let first_pull = next_id();
            let first_receiver = register_request(first_pull);
            assert_eq!(pull(stream_id, first_pull, 1), scatto_abi::HTTP_SUBMIT_OK);
            assert_eq!(receive(&first_receiver).body, b"a");

            let stalled_pull = next_id();
            let stalled_receiver = register_request(stalled_pull);
            assert_eq!(pull(stream_id, stalled_pull, 1), scatto_abi::HTTP_SUBMIT_OK);
            thread::sleep(Duration::from_millis(30));
            let started = Instant::now();
            assert_eq!(
                scatto_net_adapter_session_close(session_id),
                scatto_abi::HTTP_SUBMIT_OK
            );
            assert!(started.elapsed() < CANCEL_DEADLINE);
            assert!(!streams().contains_key(&stream_id));
            assert_eq!(
                scatto_net_adapter_stream_close(stream_id),
                scatto_abi::HTTP_SUBMIT_OK
            );
            assert!(!idle_stream_clients().contains_key(&session_id));
            let cancelled = receive(&stalled_receiver);
            assert_eq!(cancelled.request_id, stalled_pull);
            assert_eq!(cancelled.tag, scatto_abi::HTTP_ERROR_CANCELLED);
            assert_eq!(server.finish().len(), 1);
        }
    }
}
