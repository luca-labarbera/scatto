//! Opt-in native network adapter for `std.http` (M4.3a, packaging option 2).
//!
//! The builder links this static library only when a checked program uses the
//! `Network` effect, so the default `libscatto_runtime.a` stays TLS-free
//! (ADR 0066). Adapter-owned symbols use the `scatto_net_` prefix and are not
//! part of the base runtime ABI inventory.
//!
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Mutex, OnceLock};

use scatto_net::{Client, HttpError, RequestOptions, Response};

const REACTOR_QUEUE_CAPACITY: usize = 256;

type Complete = unsafe extern "C" fn(u64, u32, u32, *const u8, usize) -> i32;

struct Job {
    request_id: u64,
    url: String,
    options: RequestOptions,
    complete: Complete,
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
    match get(&job.url, job.options) {
        Ok(response) => {
            // SAFETY: `complete` is the runtime callback supplied through the
            // adapter ABI. The body remains valid until the callback returns.
            unsafe {
                (job.complete)(
                    job.request_id,
                    scatto_abi::HTTP_COMPLETION_OK,
                    u32::from(response.status),
                    response.body.as_ptr(),
                    response.body.len(),
                );
            }
        }
        Err(error) => {
            // SAFETY: see the success branch; no body is passed on error.
            unsafe {
                (job.complete)(job.request_id, error_tag(error), 0, std::ptr::null(), 0);
            }
        }
    }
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
    #[cfg(feature = "test-support")]
    if let Some(path) = std::env::var_os("SCATTO_NET_TEST_CA") {
        let pem = std::fs::read(path).unwrap_or_default();
        return Client::test_ca(&pem);
    }
    Client::system()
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
/// Copies the request and returns after enqueueing it on the adapter reactor.
///
/// # Safety
///
/// For a non-zero `url_len`, `url` must point to that many readable bytes.
/// `complete` must be a valid runtime completion callback.
pub unsafe extern "C" fn scatto_net_adapter_submit(
    request_id: u64,
    url: *const u8,
    url_len: usize,
    timeout_ms: u64,
    max_redirects: u32,
    max_body_bytes: usize,
    headers: *const u8,
    headers_len: usize,
    complete: usize,
) -> i32 {
    if request_id == 0
        || complete == 0
        || url_len == 0
        || url_len > scatto_abi::HTTP_MAX_URL_BYTES
        || url.is_null()
    {
        return scatto_abi::HTTP_SUBMIT_INVALID_URL;
    }
    // SAFETY: the caller promises `url_len` readable bytes. The URL is copied
    // before this function returns.
    let url = unsafe { std::slice::from_raw_parts(url, url_len) };
    let Ok(url) = std::str::from_utf8(url) else {
        return scatto_abi::HTTP_SUBMIT_INVALID_URL;
    };
    if max_body_bytes > scatto_abi::HTTP_MAX_BODY_BYTES {
        return scatto_abi::HTTP_SUBMIT_BODY_LIMIT;
    }
    let headers = if headers_len == 0 {
        Vec::new()
    } else {
        if headers.is_null() || headers_len > scatto_abi::HTTP_MAX_HEADER_TOTAL_BYTES {
            return scatto_abi::HTTP_SUBMIT_PROTOCOL;
        }
        // SAFETY: the caller promises `headers_len` readable bytes.
        let bytes = unsafe { std::slice::from_raw_parts(headers, headers_len) };
        match parse_headers(bytes) {
            Ok(headers) => headers,
            Err(status) => return status,
        }
    };
    #[cfg(feature = "test-support")]
    let timeout_ms = test_timeout_override().unwrap_or(timeout_ms);
    // SAFETY: the nonzero callback address was supplied through the adapter
    // ABI as a C function pointer.
    let complete: Complete = unsafe { std::mem::transmute(complete) };
    let job = Job {
        request_id,
        url: url.to_owned(),
        options: RequestOptions {
            timeout_ms,
            max_redirects,
            max_body_bytes,
            headers,
        },
        complete,
    };
    let Ok(sender) = reactor_sender() else {
        return scatto_abi::HTTP_SUBMIT_LIMIT;
    };
    match sender.try_send(job) {
        Ok(()) => scatto_abi::HTTP_SUBMIT_OK,
        Err(TrySendError::Full(_)) => scatto_abi::HTTP_SUBMIT_LIMIT,
        Err(TrySendError::Disconnected(_)) => scatto_abi::HTTP_SUBMIT_LIMIT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header_record(name: &[u8], value: &[u8]) -> Vec<u8> {
        let mut record = Vec::new();
        record.extend_from_slice(&(name.len() as u32).to_le_bytes());
        record.extend_from_slice(&(value.len() as u32).to_le_bytes());
        record.extend_from_slice(name);
        record.extend_from_slice(value);
        record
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
        let status = unsafe {
            scatto_net_adapter_submit(
                9,
                url.as_ptr(),
                url.len(),
                1_000,
                1,
                1024,
                std::ptr::null(),
                0,
                complete as *const () as usize,
            )
        };
        assert_eq!(status, scatto_abi::HTTP_SUBMIT_OK);
        let (request_id, error, status) = receiver
            .recv_timeout(Duration::from_secs(3))
            .expect("reactor completion");
        assert_eq!(request_id, 9);
        assert_eq!(error, scatto_abi::HTTP_ERROR_INVALID_URL);
        assert_eq!(status, 0);
    }
}
