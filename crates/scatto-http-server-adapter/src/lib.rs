//! Optional TLS-free native server adapter for the M4.4 local HTTP server.
//!
//! The adapter owns a bounded operation queue and runs all listener work on its
//! own native thread. It never receives a GC pointer: completed native payloads
//! are copied into the callback and released immediately afterwards.

use std::collections::BTreeMap;
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, OnceLock};

use scatto_abi::http_server as abi;
use scatto_http_server::{BoundServer, Route, ServerConfig};

const MAX_SUBMISSION_BYTES: usize = 2 * 1024 * 1024;

type Completion = abi::HttpServerCompletionFn;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Queued,
    Running,
    Completed,
}

struct OpControl {
    phase: Phase,
    cancel: bool,
}

impl OpControl {
    fn queued() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            phase: Phase::Queued,
            cancel: false,
        }))
    }
}

struct StoredServer {
    generation: u32,
    server: BoundServer,
}

struct Inner {
    operations: BTreeMap<(u64, u32), Arc<Mutex<OpControl>>>,
    servers: BTreeMap<u64, StoredServer>,
}

impl Inner {
    fn new() -> Self {
        Self {
            operations: BTreeMap::new(),
            servers: BTreeMap::new(),
        }
    }
}

enum JobPayload {
    Bind(ServerConfig, Vec<Route>),
    Next,
    Reply(u64, scatto_http_server::Response),
    Stop,
}

struct Job {
    op_id: u64,
    generation: u32,
    server_id: u64,
    payload: JobPayload,
    completion: Completion,
    control: Arc<Mutex<OpControl>>,
}

struct Adapter {
    sender: SyncSender<Job>,
    inner: Arc<Mutex<Inner>>,
}

static ADAPTER: OnceLock<Result<Adapter, ()>> = OnceLock::new();

fn adapter() -> Result<&'static Adapter, ()> {
    ADAPTER
        .get_or_init(|| {
            let (sender, receiver) = sync_channel::<Job>(abi::HTTP_SERVER_MAX_PENDING_OPERATIONS);
            let inner = Arc::new(Mutex::new(Inner::new()));
            let worker_inner = Arc::clone(&inner);
            std::thread::Builder::new()
                .name("scatto-http-server-adapter".to_owned())
                .spawn(move || worker_loop(receiver, worker_inner))
                .map_err(|_| ())?;
            Ok(Adapter { sender, inner })
        })
        .as_ref()
        .map_err(|_| ())
}

fn worker_loop(receiver: std::sync::mpsc::Receiver<Job>, inner: Arc<Mutex<Inner>>) {
    while let Ok(job) = receiver.recv() {
        run_job(job, &inner);
    }
}

fn run_job(job: Job, inner: &Arc<Mutex<Inner>>) {
    let should_run = {
        let mut control = lock(&job.control);
        if control.cancel {
            control.phase = Phase::Completed;
            false
        } else {
            control.phase = Phase::Running;
            true
        }
    };
    if !should_run {
        invoke(
            job.completion,
            job.op_id,
            job.generation,
            abi::HTTP_SERVER_COMPLETION_CANCELLED,
            &[],
        );
        remove_operation(inner, job.op_id, job.generation);
        return;
    }

    match &job.payload {
        JobPayload::Bind(config, routes) => {
            match scatto_http_server::bind(config.clone(), routes.clone()) {
                Ok(server) => {
                    let cancelled = lock(&job.control).cancel;
                    if cancelled {
                        server.stop();
                        finish(&job, inner, abi::HTTP_SERVER_COMPLETION_CANCELLED, &[]);
                        return;
                    }
                    let port = server.port();
                    let inserted = {
                        let mut state = lock(inner);
                        if state.servers.is_empty() {
                            state.servers.insert(
                                job.server_id,
                                StoredServer {
                                    generation: job.generation,
                                    server,
                                },
                            );
                            true
                        } else {
                            false
                        }
                    };
                    if !inserted {
                        finish(&job, inner, abi::HTTP_SERVER_COMPLETION_LIMIT, &[]);
                    } else {
                        let result = scatto_http_server::encode_bind_result(port);
                        finish(&job, inner, abi::HTTP_SERVER_COMPLETION_OK, &result);
                    }
                }
                Err(error) => {
                    finish(&job, inner, error.completion_status(), &[]);
                }
            }
        }
        JobPayload::Next => {
            let mut stored = {
                let mut state = lock(inner);
                state.servers.remove(&job.server_id)
            };
            let Some(stored_server) = stored.as_mut() else {
                finish(&job, inner, abi::HTTP_SERVER_COMPLETION_IO, &[]);
                return;
            };
            match stored_server
                .server
                .next_with_cancel(|| lock(&job.control).cancel)
            {
                Ok(request) => {
                    let data = scatto_http_server::encode_next_result(&request);
                    reinsert_server(inner, job.server_id, stored.take());
                    finish(&job, inner, abi::HTTP_SERVER_COMPLETION_OK, &data);
                }
                Err(error) => {
                    reinsert_server(inner, job.server_id, stored.take());
                    finish(&job, inner, error.completion_status(), &[]);
                }
            }
        }
        JobPayload::Reply(exchange_id, response) => {
            let mut stored = {
                let mut state = lock(inner);
                state.servers.remove(&job.server_id)
            };
            let Some(stored_server) = stored.as_mut() else {
                finish(&job, inner, abi::HTTP_SERVER_COMPLETION_IO, &[]);
                return;
            };
            let result = stored_server.server.reply(*exchange_id, response);
            reinsert_server(inner, job.server_id, stored.take());
            match result {
                Ok(()) => finish(&job, inner, abi::HTTP_SERVER_COMPLETION_OK, &[]),
                Err(error) => finish(&job, inner, error.completion_status(), &[]),
            }
        }
        JobPayload::Stop => {
            let result = {
                let mut state = lock(inner);
                match state.servers.remove(&job.server_id) {
                    Some(stored) if stored.generation != job.generation => {
                        state.servers.insert(job.server_id, stored);
                        Err(abi::HTTP_SERVER_COMPLETION_DENIED)
                    }
                    Some(stored) => {
                        stored.server.stop();
                        Ok(())
                    }
                    None => Err(abi::HTTP_SERVER_COMPLETION_IO),
                }
            };
            match result {
                Ok(()) => finish(&job, inner, abi::HTTP_SERVER_COMPLETION_OK, &[]),
                Err(status) => finish(&job, inner, status, &[]),
            }
        }
    }
}

fn reinsert_server(inner: &Arc<Mutex<Inner>>, server_id: u64, server: Option<StoredServer>) {
    if let Some(server) = server {
        let mut state = lock(inner);
        state.servers.entry(server_id).or_insert(server);
    }
}

fn finish(job: &Job, inner: &Arc<Mutex<Inner>>, status: u32, data: &[u8]) {
    {
        let mut control = lock(&job.control);
        control.phase = Phase::Completed;
    }
    invoke(job.completion, job.op_id, job.generation, status, data);
    remove_operation(inner, job.op_id, job.generation);
}

fn remove_operation(inner: &Arc<Mutex<Inner>>, op_id: u64, generation: u32) {
    lock(inner).operations.remove(&(op_id, generation));
}

fn invoke(completion: Completion, op_id: u64, generation: u32, status: u32, data: &[u8]) {
    let pointer = if data.is_empty() {
        std::ptr::null()
    } else {
        data.as_ptr()
    };
    // SAFETY: `completion` was validated as non-null at submission, and `data`
    // remains alive until the callback returns.
    unsafe {
        completion(op_id, generation, status, pointer, data.len() as u64);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[unsafe(no_mangle)]
pub extern "C" fn scatto_http_server_adapter_abi() -> u64 {
    abi::HTTP_SERVER_ADAPTER_ABI_VERSION
}

/// Copies one server operation and enqueues it on the adapter thread.
///
/// # Safety
///
/// For `length > 0`, `data` must point to `length` readable bytes. `completion`
/// must be a valid callback or null; a null callback is rejected. This function
/// copies `data` before returning and never retains the input pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_http_server_adapter_submit(
    op_id: u64,
    generation: u32,
    kind: u32,
    server_id: u64,
    _exchange_id: u64,
    data: *const u8,
    length: u64,
    completion: Option<Completion>,
) -> u32 {
    let Some(completion) = completion else {
        return abi::HTTP_SERVER_SUBMIT_INVALID;
    };
    if op_id == 0
        || generation == 0
        || server_id == 0
        || length == 0
        || length > MAX_SUBMISSION_BYTES as u64
        || data.is_null()
    {
        return abi::HTTP_SERVER_SUBMIT_INVALID;
    }
    let Ok(length) = usize::try_from(length) else {
        return abi::HTTP_SERVER_SUBMIT_INVALID;
    };
    // SAFETY: the caller promises `length` readable bytes. The bytes are copied
    // immediately into an owned Vec before parsing or enqueueing.
    let wire = unsafe { std::slice::from_raw_parts(data, length) }.to_vec();
    let payload = match kind {
        abi::HTTP_SERVER_OP_BIND => match scatto_http_server::parse_bind_wire(&wire) {
            Ok((config, routes)) => JobPayload::Bind(config, routes),
            Err(_) => return abi::HTTP_SERVER_SUBMIT_INVALID,
        },
        abi::HTTP_SERVER_OP_NEXT => match scatto_http_server::parse_next_wire(&wire) {
            Ok(()) => JobPayload::Next,
            Err(_) => return abi::HTTP_SERVER_SUBMIT_INVALID,
        },
        abi::HTTP_SERVER_OP_REPLY => match scatto_http_server::parse_reply_wire(&wire) {
            Ok((exchange_id, response)) => JobPayload::Reply(exchange_id, response),
            Err(_) => return abi::HTTP_SERVER_SUBMIT_INVALID,
        },
        abi::HTTP_SERVER_OP_STOP => {
            if scatto_http_server::parse_stop_wire(&wire).is_err() {
                return abi::HTTP_SERVER_SUBMIT_INVALID;
            }
            JobPayload::Stop
        }
        _ => return abi::HTTP_SERVER_SUBMIT_INVALID,
    };
    let Ok(adapter) = adapter() else {
        return abi::HTTP_SERVER_SUBMIT_CLOSED;
    };
    let control = OpControl::queued();
    {
        let mut state = lock(&adapter.inner);
        if state.operations.contains_key(&(op_id, generation)) {
            return abi::HTTP_SERVER_SUBMIT_INVALID;
        }
        state
            .operations
            .insert((op_id, generation), Arc::clone(&control));
    }
    let job = Job {
        op_id,
        generation,
        server_id,
        payload,
        completion,
        control,
    };
    match adapter.sender.try_send(job) {
        Ok(()) => abi::HTTP_SERVER_SUBMIT_OK,
        Err(TrySendError::Full(_)) => {
            remove_operation(&adapter.inner, op_id, generation);
            abi::HTTP_SERVER_SUBMIT_LIMIT
        }
        Err(TrySendError::Disconnected(_)) => {
            remove_operation(&adapter.inner, op_id, generation);
            abi::HTTP_SERVER_SUBMIT_CLOSED
        }
    }
}

/// Requests cancellation of one queued or running operation.
///
/// Cancellation is cooperative: queued work completes as cancelled, while a
/// running bind closes any listener it created before reporting cancellation.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_http_server_adapter_cancel(op_id: u64, generation: u32) {
    let Some(Ok(adapter)) = ADAPTER.get() else {
        return;
    };
    let control = {
        let state = lock(&adapter.inner);
        state.operations.get(&(op_id, generation)).map(Arc::clone)
    };
    if let Some(control) = control {
        let mut control = lock(&control);
        if control.phase != Phase::Completed {
            control.cancel = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::sync::OnceLock;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::Duration;

    use super::*;

    struct CompletionRecord {
        op_id: u64,
        generation: u32,
        status: u32,
        data: Vec<u8>,
    }

    static COMPLETIONS: OnceLock<Mutex<Option<Sender<CompletionRecord>>>> = OnceLock::new();
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    unsafe extern "C" fn capture(
        op_id: u64,
        generation: u32,
        status: u32,
        data: *const u8,
        length: u64,
    ) {
        let bytes = if length == 0 {
            Vec::new()
        } else {
            // SAFETY: the adapter contract keeps `data` valid for this callback.
            unsafe { std::slice::from_raw_parts(data, length as usize) }.to_vec()
        };
        let record = CompletionRecord {
            op_id,
            generation,
            status,
            data: bytes,
        };
        if let Some(sender) = COMPLETIONS
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            let _ = sender.send(record);
        }
    }

    fn channel() -> (Sender<CompletionRecord>, Receiver<CompletionRecord>) {
        let (sender, receiver) = mpsc::channel();
        *COMPLETIONS
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sender.clone());
        (sender, receiver)
    }

    fn config(port: u16) -> ServerConfig {
        ServerConfig {
            port,
            max_connections: 16,
            max_header_bytes: 8192,
            max_body_bytes: 262_144,
            max_response_bytes: 262_144,
            request_timeout_ms: 5000,
            write_timeout_ms: 5000,
            handler_timeout_ms: 10_000,
            shutdown_timeout_ms: 2000,
        }
    }

    fn free_port() -> u16 {
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    fn submit(kind: u32, op_id: u64, generation: u32, server_id: u64, wire: &[u8]) -> u32 {
        // SAFETY: the test owns `wire` for the call and supplies a valid callback.
        unsafe {
            scatto_http_server_adapter_submit(
                op_id,
                generation,
                kind,
                server_id,
                0,
                wire.as_ptr(),
                wire.len() as u64,
                Some(capture),
            )
        }
    }

    #[test]
    fn bind_accepts_loopback_traffic_and_stop_allows_rebind() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (_sender, receiver) = channel();
        let port = free_port();
        let wire = scatto_http_server::encode_bind_request(
            &config(port),
            &[Route {
                method: abi::HTTP_SERVER_METHOD_GET,
                path: "/health".to_owned(),
                id: 7,
            }],
        )
        .unwrap();

        assert_eq!(
            submit(abi::HTTP_SERVER_OP_BIND, 1, 1, 100, &wire),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        let bind = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(bind.op_id, 1);
        assert_eq!(bind.generation, 1);
        assert_eq!(bind.status, abi::HTTP_SERVER_COMPLETION_OK);
        assert_eq!(bind.data.len(), 24);
        TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();

        let stop = scatto_http_server::encode_stop_request();
        assert_eq!(
            submit(abi::HTTP_SERVER_OP_STOP, 2, 1, 100, &stop),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        let stopped = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(stopped.status, abi::HTTP_SERVER_COMPLETION_OK);

        assert_eq!(
            submit(abi::HTTP_SERVER_OP_BIND, 3, 1, 100, &wire),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        let rebound = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(rebound.status, abi::HTTP_SERVER_COMPLETION_OK);
        assert_eq!(
            submit(abi::HTTP_SERVER_OP_STOP, 4, 1, 100, &stop),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .status,
            abi::HTTP_SERVER_COMPLETION_OK
        );
    }

    #[test]
    fn occupied_port_is_reported_as_a_bind_failure() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (_sender, receiver) = channel();
        let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = occupied.local_addr().unwrap().port();
        let wire = scatto_http_server::encode_bind_request(&config(port), &[]).unwrap();

        assert_eq!(
            submit(abi::HTTP_SERVER_OP_BIND, 10, 2, 200, &wire),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        let completion = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(completion.status, abi::HTTP_SERVER_COMPLETION_BIND);
        assert!(completion.data.is_empty());
    }

    #[test]
    fn stale_stop_generation_is_denied_without_removing_the_listener() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (_sender, receiver) = channel();
        let port = free_port();
        let bind = scatto_http_server::encode_bind_request(&config(port), &[]).unwrap();
        assert_eq!(
            submit(abi::HTTP_SERVER_OP_BIND, 20, 3, 300, &bind),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .status,
            abi::HTTP_SERVER_COMPLETION_OK
        );

        let stop = scatto_http_server::encode_stop_request();
        assert_eq!(
            submit(abi::HTTP_SERVER_OP_STOP, 21, 4, 300, &stop),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .status,
            abi::HTTP_SERVER_COMPLETION_DENIED
        );
        TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();

        assert_eq!(
            submit(abi::HTTP_SERVER_OP_STOP, 22, 3, 300, &stop),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .status,
            abi::HTTP_SERVER_COMPLETION_OK
        );
    }

    #[test]
    fn malformed_wire_is_rejected_before_completion() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (_sender, receiver) = channel();
        assert_eq!(
            submit(abi::HTTP_SERVER_OP_BIND, 30, 5, 400, b"bad"),
            abi::HTTP_SERVER_SUBMIT_INVALID
        );
        assert!(receiver.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn a_second_live_server_is_rejected() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (_sender, receiver) = channel();
        let first_port = free_port();
        let second_port = loop {
            let candidate = free_port();
            if candidate != first_port {
                break candidate;
            }
        };
        let first = scatto_http_server::encode_bind_request(&config(first_port), &[]).unwrap();
        let second = scatto_http_server::encode_bind_request(&config(second_port), &[]).unwrap();

        assert_eq!(
            submit(abi::HTTP_SERVER_OP_BIND, 40, 6, 500, &first),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .status,
            abi::HTTP_SERVER_COMPLETION_OK
        );
        assert_eq!(
            submit(abi::HTTP_SERVER_OP_BIND, 41, 6, 501, &second),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .status,
            abi::HTTP_SERVER_COMPLETION_LIMIT
        );

        let stop = scatto_http_server::encode_stop_request();
        assert_eq!(
            submit(abi::HTTP_SERVER_OP_STOP, 42, 6, 500, &stop),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .status,
            abi::HTTP_SERVER_COMPLETION_OK
        );
    }

    #[test]
    fn next_is_cancellable_and_malformed_reply_is_rejected() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (_sender, receiver) = channel();
        let port = free_port();
        let bind = scatto_http_server::encode_bind_request(
            &config(port),
            &[Route {
                method: abi::HTTP_SERVER_METHOD_GET,
                path: "/health".to_owned(),
                id: 7,
            }],
        )
        .unwrap();
        assert_eq!(
            submit(abi::HTTP_SERVER_OP_BIND, 49, 1, 100, &bind),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .status,
            abi::HTTP_SERVER_COMPLETION_OK
        );

        let next = abi::HttpServerWireHeader {
            kind: abi::HTTP_SERVER_OP_NEXT,
            payload_len: 0,
        }
        .encode();
        assert_eq!(
            submit(abi::HTTP_SERVER_OP_NEXT, 50, 1, 100, &next),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        let malformed_reply = abi::HttpServerWireHeader {
            kind: abi::HTTP_SERVER_OP_REPLY,
            payload_len: 0,
        }
        .encode();
        assert_eq!(
            submit(abi::HTTP_SERVER_OP_REPLY, 51, 1, 100, &malformed_reply),
            abi::HTTP_SERVER_SUBMIT_INVALID
        );
        scatto_http_server_adapter_cancel(50, 1);
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .status,
            abi::HTTP_SERVER_COMPLETION_CANCELLED
        );
        let stop = scatto_http_server::encode_stop_request();
        assert_eq!(
            submit(abi::HTTP_SERVER_OP_STOP, 52, 1, 100, &stop),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .status,
            abi::HTTP_SERVER_COMPLETION_OK
        );
    }

    #[test]
    fn operation_queue_saturation_is_bounded_and_rejected_cleanly() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (_sender, receiver) = channel();
        let port = free_port();
        let bind = scatto_http_server::encode_bind_request(&config(port), &[]).unwrap();
        assert_eq!(
            submit(abi::HTTP_SERVER_OP_BIND, 600, 1, 100, &bind),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .status,
            abi::HTTP_SERVER_COMPLETION_OK
        );

        let next = abi::HttpServerWireHeader {
            kind: abi::HTTP_SERVER_OP_NEXT,
            payload_len: 0,
        }
        .encode();
        assert_eq!(
            submit(abi::HTTP_SERVER_OP_NEXT, 601, 1, 100, &next),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        std::thread::sleep(Duration::from_millis(50));

        let mut accepted = vec![601];
        let mut rejected = 0;
        for operation in 0..96 {
            match submit(abi::HTTP_SERVER_OP_NEXT, 700 + operation, 1, 100, &next) {
                abi::HTTP_SERVER_SUBMIT_OK => accepted.push(700 + operation),
                abi::HTTP_SERVER_SUBMIT_LIMIT => {
                    rejected += 1;
                    break;
                }
                status => panic!("unexpected saturation status {status}"),
            }
        }
        assert_eq!(rejected, 1, "queue saturation must be reported");

        for operation in &accepted {
            scatto_http_server_adapter_cancel(*operation, 1);
        }
        let mut cancelled = 0;
        while cancelled < accepted.len() {
            let completion = receiver
                .recv_timeout(Duration::from_secs(2))
                .expect("cancelled saturation completion");
            if accepted.contains(&completion.op_id) {
                assert_eq!(completion.status, abi::HTTP_SERVER_COMPLETION_CANCELLED);
                cancelled += 1;
            }
        }

        let stop = scatto_http_server::encode_stop_request();
        assert_eq!(
            submit(abi::HTTP_SERVER_OP_STOP, 900, 1, 100, &stop),
            abi::HTTP_SERVER_SUBMIT_OK
        );
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .status,
            abi::HTTP_SERVER_COMPLETION_OK
        );
    }

    #[test]
    fn handshake_reports_the_server_adapter_abi() {
        assert_eq!(
            scatto_http_server_adapter_abi(),
            abi::HTTP_SERVER_ADAPTER_ABI_VERSION
        );
    }
}
