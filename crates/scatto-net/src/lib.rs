//! Trusted bounded HTTP transport for the future `std.http` adapter.
//!
//! This crate is an internal implementation boundary. It does not expose Rust
//! types to Scatto and it is not yet wired into generated code.

use std::fmt;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cookie_store::{Cookie, CookieDomain, CookieStore, RawCookie, StoreAction};
use publicsuffix::List as PublicSuffixList;
use ureq::{Agent, http};
use url::Url;

pub use scatto_abi::HttpMethod;

pub const MAX_URL_BYTES: usize = 8 * 1024;
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
pub const MAX_TIMEOUT_MS: u64 = 300_000;
pub const DEFAULT_MAX_REDIRECTS: u32 = 5;
pub const DEFAULT_MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

pub const DEFAULT_MAX_IDLE_CONNECTIONS: usize = 10;
pub const DEFAULT_MAX_IDLE_CONNECTIONS_PER_HOST: usize = 3;
pub const DEFAULT_MAX_IDLE_AGE_MS: u64 = 15_000;
pub const MAX_IDLE_CONNECTIONS_CAP: usize = 64;
pub const MAX_IDLE_CONNECTIONS_PER_HOST_CAP: usize = 16;
pub const MIN_MAX_IDLE_AGE_MS: u64 = 1_000;
pub const MAX_MAX_IDLE_AGE_MS: u64 = 300_000;

pub const MAX_REDIRECTS: u32 = 20;
pub const MAX_REDIRECT_ORIGINS: usize = 32;
pub const MAX_ORIGIN_BYTES: usize = 2 * 1024;
pub const MAX_SESSIONS: usize = scatto_abi::HTTP_MAX_SESSIONS;
pub const MAX_SESSION_COOKIES: usize = scatto_abi::HTTP_MAX_SESSION_COOKIES;
pub const MAX_SESSION_COOKIE_BYTES: usize = scatto_abi::HTTP_MAX_SESSION_COOKIE_BYTES;
pub const MAX_RESPONSE_HEADERS: usize = 64;
pub const MAX_RESPONSE_HEADER_NAME_BYTES: usize = 128;
pub const MAX_RESPONSE_HEADER_VALUE_BYTES: usize = 4 * 1024;
pub const MAX_RESPONSE_HEADER_TOTAL_BYTES: usize = 16 * 1024;
pub const MAX_STREAM_CHUNK_BYTES: usize = 1024 * 1024;
const COOKIE_SNAPSHOT_V1: &[u8] = b"SCATTO-HTTP-COOKIES-1\n";

#[cfg(test)]
mod tls_tests;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestOptions {
    pub timeout_ms: u64,
    pub max_redirects: u32,
    pub max_body_bytes: usize,
    pub headers: Vec<(String, String)>,
}

impl Default for RequestOptions {
    fn default() -> Self {
        Self {
            timeout_ms: DEFAULT_TIMEOUT_MS,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            headers: Vec::new(),
        }
    }
}

/// Bounded idle-connection pool settings owned by a [`Client`].
///
/// The defaults mirror the documented ureq 3.5.2 defaults but are set
/// explicitly so the transport never inherits an unbounded or silently
/// changed dependency default. A zero connection count disables idle retention
/// for that dimension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolOptions {
    pub max_idle_connections: usize,
    pub max_idle_connections_per_host: usize,
    pub max_idle_age_ms: u64,
}

impl Default for PoolOptions {
    fn default() -> Self {
        Self {
            max_idle_connections: DEFAULT_MAX_IDLE_CONNECTIONS,
            max_idle_connections_per_host: DEFAULT_MAX_IDLE_CONNECTIONS_PER_HOST,
            max_idle_age_ms: DEFAULT_MAX_IDLE_AGE_MS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolOptionsError;

impl fmt::Display for PoolOptionsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("invalid bounded pool options")
    }
}

impl std::error::Error for PoolOptionsError {}

impl PoolOptions {
    pub fn validate(&self) -> Result<(), PoolOptionsError> {
        if self.max_idle_connections > MAX_IDLE_CONNECTIONS_CAP
            || self.max_idle_connections_per_host > MAX_IDLE_CONNECTIONS_PER_HOST_CAP
            || !(MIN_MAX_IDLE_AGE_MS..=MAX_MAX_IDLE_AGE_MS).contains(&self.max_idle_age_ms)
        {
            return Err(PoolOptionsError);
        }
        Ok(())
    }
}

/// One canonical HTTPS origin: lowercased host and an explicit non-default port.
///
/// Origins carry no path, query, fragment or userinfo. The default port `443`
/// is normalized away so `https://example.com` and `https://example.com:443`
/// compare equal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    host: String,
    port: Option<u16>,
}

impl Origin {
    fn from_uri(uri: &ureq::http::Uri, strict: bool) -> Result<Self, ()> {
        if uri.scheme_str() != Some("https") {
            return Err(());
        }
        let authority = uri.authority().ok_or(())?;
        if authority.as_str().contains('@') {
            return Err(());
        }
        if strict {
            let path = uri.path();
            if !path.is_empty() && path != "/" {
                return Err(());
            }
            if uri.query().is_some() {
                return Err(());
            }
        }
        let host = authority.host().to_ascii_lowercase();
        if host.is_empty() {
            return Err(());
        }
        let port = match authority.port_u16() {
            None | Some(443) => None,
            Some(port) => Some(port),
        };
        Ok(Self { host, port })
    }

    fn parse_request_url(url: &str) -> Result<Self, HttpError> {
        let uri: ureq::http::Uri = url.parse().map_err(|_| HttpError::InvalidUrl)?;
        Self::from_uri(&uri, false).map_err(|_| HttpError::InvalidUrl)
    }

    fn parse_config(origin: &str) -> Result<Self, RedirectPolicyError> {
        if origin.len() > MAX_ORIGIN_BYTES {
            return Err(RedirectPolicyError("origin exceeds 2 KiB"));
        }
        if origin.contains('#') {
            return Err(RedirectPolicyError("origin must be an exact HTTPS origin"));
        }
        let uri: ureq::http::Uri = origin
            .parse()
            .map_err(|_| RedirectPolicyError("origin is not a valid URI"))?;
        Self::from_uri(&uri, true)
            .map_err(|_| RedirectPolicyError("origin must be an exact HTTPS origin"))
    }

    pub fn as_str(&self) -> String {
        match self.port {
            Some(port) => format!("https://{}:{}", self.host, port),
            None => format!("https://{}", self.host),
        }
    }
}

/// Bounded redirect policy for one [`Client`].
///
/// The initial request origin and same-origin hops are always admitted. Any
/// other HTTPS origin must be listed explicitly; a target is checked before the
/// next socket is opened. At most 32 origins of 2 KiB each are accepted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RedirectPolicy {
    origins: Vec<Origin>,
}

impl RedirectPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    /// Admit one exact HTTPS origin, e.g. `https://api.example.com`.
    pub fn allow_origin(mut self, origin: &str) -> Result<Self, RedirectPolicyError> {
        let parsed = Origin::parse_config(origin)?;
        if !self.origins.contains(&parsed) {
            if self.origins.len() >= MAX_REDIRECT_ORIGINS {
                return Err(RedirectPolicyError(
                    "at most 32 redirect origins are allowed",
                ));
            }
            self.origins.push(parsed);
        }
        Ok(self)
    }

    pub fn allows(&self, origin: &Origin) -> bool {
        self.origins.contains(origin)
    }

    pub fn len(&self) -> usize {
        self.origins.len()
    }

    pub fn is_empty(&self) -> bool {
        self.origins.is_empty()
    }

    pub fn origins(&self) -> Vec<String> {
        self.origins.iter().map(Origin::as_str).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RedirectPolicyError(&'static str);

impl fmt::Display for RedirectPolicyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for RedirectPolicyError {}

/// Complete client configuration: bounded pool plus redirect allowlist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientConfig {
    pub pool: PoolOptions,
    pub redirects: RedirectPolicy,
    /// Keep response cookies in a private RFC 6265 jar for this client.
    ///
    /// Disabled by default. Clones of one client share the jar; separate
    /// clients never do.
    pub cookie_jar: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpError {
    InvalidUrl,
    Denied,
    Dns,
    Connect,
    Tls,
    Timeout,
    Protocol,
    BodyLimit,
    InvalidUtf8,
    Cancelled,
}

impl HttpError {
    pub const fn name(self) -> &'static str {
        match self {
            Self::InvalidUrl => "InvalidUrl",
            Self::Denied => "Denied",
            Self::Dns => "DNS",
            Self::Connect => "Connect",
            Self::Tls => "TLS",
            Self::Timeout => "Timeout",
            Self::Protocol => "Protocol",
            Self::BodyLimit => "BodyLimit",
            Self::InvalidUtf8 => "InvalidUtf8",
            Self::Cancelled => "Cancelled",
        }
    }
}

impl fmt::Display for HttpError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

impl std::error::Error for HttpError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Client {
    agent: Agent,
    redirects: RedirectPolicy,
    cookie_jar: Option<Arc<Mutex<CookieJar>>>,
    closed: Arc<AtomicBool>,
    #[cfg(any(test, feature = "test-support"))]
    tls_error: Option<HttpError>,
}

/// A transport-only view of a client with an independent connection pool.
///
/// It shares the parent's cookie jar and redirect policy, while shutdown only
/// interrupts requests and response bodies issued through this view.
#[derive(Debug, Clone)]
pub struct StreamClient {
    agent: Agent,
    redirects: RedirectPolicy,
    cookie_jar: Option<Arc<Mutex<CookieJar>>>,
    closed: Arc<AtomicBool>,
    #[cfg(any(test, feature = "test-support"))]
    tls_error: Option<HttpError>,
}

/// Response metadata and an owned pull-based body reader.
pub struct StreamResponse {
    pub status: u16,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: StreamBody,
}

/// Owned response body that yields at most one bounded chunk per read.
pub struct StreamBody {
    reader: ureq::BodyReader<'static>,
    limit: usize,
    consumed: usize,
    eof: bool,
    terminal_error: Option<HttpError>,
    closed: Arc<AtomicBool>,
}

impl StreamBody {
    fn new(body: ureq::Body, limit: usize, closed: Arc<AtomicBool>) -> Self {
        Self {
            reader: body.into_reader(),
            limit,
            consumed: 0,
            eof: false,
            terminal_error: None,
            closed,
        }
    }

    /// Pull one chunk of `1..=MAX_STREAM_CHUNK_BYTES` bytes.
    ///
    /// The request's `max_body_bytes` is enforced cumulatively across calls.
    /// `None` is terminal and is returned for every later call.
    pub fn next_chunk(&mut self, max_bytes: usize) -> Result<Option<Vec<u8>>, HttpError> {
        if !(1..=MAX_STREAM_CHUNK_BYTES).contains(&max_bytes) {
            return Err(HttpError::Protocol);
        }
        if self.eof {
            return Ok(None);
        }
        if let Some(error) = self.terminal_error {
            return Err(error);
        }
        if self.closed.load(Ordering::Acquire) {
            self.terminal_error = Some(HttpError::Cancelled);
            return Err(HttpError::Cancelled);
        }

        let remaining = self.limit.saturating_sub(self.consumed);
        let capacity = max_bytes.min(remaining.max(1));
        let mut buffer = vec![0_u8; capacity];
        let read = match self.reader.read(&mut buffer) {
            Ok(read) => read,
            Err(error) => {
                let error = if self.closed.load(Ordering::Acquire) {
                    HttpError::Cancelled
                } else {
                    map_read_error(error)
                };
                self.terminal_error = Some(error);
                return Err(error);
            }
        };
        if read == 0 {
            self.eof = true;
            return Ok(None);
        }
        if remaining == 0 {
            self.terminal_error = Some(HttpError::BodyLimit);
            return Err(HttpError::BodyLimit);
        }
        self.consumed = self.consumed.checked_add(read).ok_or(HttpError::Protocol)?;
        buffer.truncate(read);
        Ok(Some(buffer))
    }
}

#[derive(Debug)]
struct CookieJar {
    cookies: CookieStore,
    closed: bool,
}

#[derive(Debug, Clone)]
enum Trust {
    System,
    #[cfg(any(test, feature = "test-support"))]
    TestCa(Vec<u8>),
}

#[cfg(any(test, feature = "test-support"))]
impl Client {
    pub fn test_ca(pem: &[u8]) -> Self {
        Self::from_config(Trust::TestCa(pem.to_vec()), &ClientConfig::default())
            .expect("default pool options are valid")
    }

    pub fn test_ca_with_pool(pem: &[u8], pool: PoolOptions) -> Result<Self, PoolOptionsError> {
        Self::from_config(
            Trust::TestCa(pem.to_vec()),
            &ClientConfig {
                pool,
                ..ClientConfig::default()
            },
        )
    }

    pub fn test_ca_with_config(pem: &[u8], config: ClientConfig) -> Result<Self, PoolOptionsError> {
        Self::from_config(Trust::TestCa(pem.to_vec()), &config)
    }
}

impl Client {
    pub fn system() -> Self {
        Self::from_config(Trust::System, &ClientConfig::default())
            .expect("default pool options are valid")
    }

    /// Build a client with explicitly bounded idle-pool settings.
    pub fn system_with_pool(pool: PoolOptions) -> Result<Self, PoolOptionsError> {
        Self::from_config(
            Trust::System,
            &ClientConfig {
                pool,
                ..ClientConfig::default()
            },
        )
    }

    /// Build a client from an explicit pool and redirect policy.
    pub fn with_config(config: ClientConfig) -> Result<Self, PoolOptionsError> {
        Self::from_config(Trust::System, &config)
    }

    fn from_config(trust: Trust, config: &ClientConfig) -> Result<Self, PoolOptionsError> {
        config.pool.validate()?;
        let pool = &config.pool;
        let builder = Agent::config_builder()
            .max_idle_connections(pool.max_idle_connections)
            .max_idle_connections_per_host(pool.max_idle_connections_per_host)
            .max_idle_age(Duration::from_millis(pool.max_idle_age_ms));
        #[cfg(any(test, feature = "test-support"))]
        let (builder, tls_error) = match &trust {
            Trust::System => (builder, None),
            Trust::TestCa(pem) => match ureq::tls::Certificate::from_pem(pem) {
                Ok(certificate) => {
                    let roots = ureq::tls::RootCerts::new_with_certs(&[certificate]);
                    (
                        builder
                            .tls_config(ureq::tls::TlsConfig::builder().root_certs(roots).build()),
                        None,
                    )
                }
                // Preserve the previous behavior: an unreadable test CA fails
                // the request with `Tls` instead of panicking at construction.
                Err(_) => (builder, Some(HttpError::Tls)),
            },
        };
        #[cfg(not(any(test, feature = "test-support")))]
        let _ = &trust;
        Ok(Self {
            agent: builder.build().into(),
            redirects: config.redirects.clone(),
            cookie_jar: config.cookie_jar.then(|| {
                Arc::new(Mutex::new(CookieJar {
                    cookies: CookieStore::new_with_public_suffix(Some(
                        public_suffix_list().clone(),
                    )),
                    closed: false,
                }))
            }),
            closed: Arc::new(AtomicBool::new(false)),
            #[cfg(any(test, feature = "test-support"))]
            tls_error,
        })
    }

    /// Close every connection this client holds and interrupt requests that are
    /// in flight on clones, which share the same pool. New requests fail with
    /// `HttpError::Connect`.
    pub fn shutdown(&self) {
        self.closed.store(true, Ordering::Release);
        if let Some(jar) = &self.cookie_jar {
            let mut jar = lock_cookie_jar(jar);
            jar.cookies.clear();
            jar.closed = true;
        }
        self.agent.clone().shutdown();
    }

    /// Take an explicit snapshot of an enabled cookie jar, including session
    /// cookies. Expired entries are omitted.
    pub fn cookie_snapshot(&self) -> Result<Vec<u8>, HttpError> {
        let jar = self.cookie_jar.as_ref().ok_or(HttpError::Protocol)?;
        let jar = lock_cookie_jar(jar);
        if jar.closed {
            return Err(HttpError::Cancelled);
        }
        let mut bytes = COOKIE_SNAPSHOT_V1.to_vec();
        for cookie in jar.cookies.iter_unexpired() {
            let encoded = serde_json::to_vec(cookie).map_err(|_| HttpError::Protocol)?;
            if bytes.len() + encoded.len() + 1 > scatto_abi::HTTP_MAX_COOKIE_SNAPSHOT_BYTES {
                return Err(HttpError::BodyLimit);
            }
            bytes.extend_from_slice(&encoded);
            bytes.push(b'\n');
        }
        Ok(bytes)
    }

    /// Replace the jar atomically after decoding and validating an entire
    /// snapshot. The restored store enforces the regular cookie policy.
    pub fn restore_cookies(&self, bytes: &[u8]) -> Result<(), HttpError> {
        let jar = self.cookie_jar.as_ref().ok_or(HttpError::Protocol)?;
        let cookies = decode_cookie_snapshot(bytes)?;
        let mut jar = lock_cookie_jar(jar);
        if jar.closed {
            return Err(HttpError::Cancelled);
        }
        jar.cookies = cookies;
        Ok(())
    }

    #[cfg(test)]
    fn stored_cookie_count(&self) -> usize {
        self.cookie_jar.as_ref().map_or(0, |jar| {
            lock_cookie_jar(jar).cookies.iter_unexpired().count()
        })
    }

    pub fn get(&self, url: &str, options: RequestOptions) -> Result<Response, HttpError> {
        self.request(Request::get(url), options, false, &|| true)
    }

    /// Performs a request accepted by an explicit session. If the owner closes
    /// the session before dispatch starts, the accepted operation is cancelled.
    pub fn get_session(&self, url: &str, options: RequestOptions) -> Result<Response, HttpError> {
        self.request(Request::get(url), options, true, &|| true)
    }

    /// Create a transport-only client with a separate connection pool.
    ///
    /// Cookie state and redirect policy are shared with this client. The
    /// returned view can be shut down without closing the parent client or its
    /// cookie jar.
    pub fn stream_client(&self) -> StreamClient {
        StreamClient {
            agent: self.agent.config().new_agent(),
            redirects: self.redirects.clone(),
            cookie_jar: self.cookie_jar.clone(),
            closed: Arc::new(AtomicBool::new(self.is_closed())),
            #[cfg(any(test, feature = "test-support"))]
            tls_error: self.tls_error,
        }
    }

    /// Performs a bounded HTTPS request. An accepted session operation reports
    /// cancellation if its owner closed the session before dispatch.
    pub fn request(
        &self,
        request: Request<'_>,
        options: RequestOptions,
        accepted_by_session: bool,
        is_live: &dyn Fn() -> bool,
    ) -> Result<Response, HttpError> {
        let initial_closed_error = if accepted_by_session {
            HttpError::Cancelled
        } else {
            HttpError::Connect
        };
        #[cfg(any(test, feature = "test-support"))]
        let tls_error = self.tls_error;
        #[cfg(not(any(test, feature = "test-support")))]
        let tls_error = None;
        let mut response = request_response(
            RequestContext {
                agent: &self.agent,
                redirects: &self.redirects,
                cookie_jar: &self.cookie_jar,
                closed: &self.closed,
                initial_closed_error,
                tls_error,
            },
            request,
            &options,
            is_live,
        )?;
        let body = read_bounded(&mut response.body, options.max_body_bytes)
            .map_err(|error| self.active_error(error))?;
        if self.is_closed() || !is_live() {
            return Err(HttpError::Cancelled);
        }
        Ok(Response {
            status: response.status,
            url: response.url,
            headers: response.headers,
            body,
        })
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn active_error(&self, error: HttpError) -> HttpError {
        if self.is_closed() {
            HttpError::Cancelled
        } else {
            error
        }
    }
}

impl StreamClient {
    /// Interrupt requests and body reads issued through this stream client.
    ///
    /// The parent client's pool and cookie jar are not shut down.
    pub fn shutdown(&self) {
        self.closed.store(true, Ordering::Release);
        self.agent.clone().shutdown();
    }

    /// Start a GET request without buffering its response body.
    pub fn get(&self, url: &str, options: RequestOptions) -> Result<StreamResponse, HttpError> {
        self.request(Request::get(url), options, &|| true)
    }

    /// Start a request without buffering its response body.
    pub fn request(
        &self,
        request: Request<'_>,
        options: RequestOptions,
        is_live: &dyn Fn() -> bool,
    ) -> Result<StreamResponse, HttpError> {
        #[cfg(any(test, feature = "test-support"))]
        let tls_error = self.tls_error;
        #[cfg(not(any(test, feature = "test-support")))]
        let tls_error = None;
        let response = request_response(
            RequestContext {
                agent: &self.agent,
                redirects: &self.redirects,
                cookie_jar: &self.cookie_jar,
                closed: &self.closed,
                initial_closed_error: HttpError::Cancelled,
                tls_error,
            },
            request,
            &options,
            is_live,
        )?;
        Ok(StreamResponse {
            status: response.status,
            url: response.url,
            headers: response.headers,
            body: StreamBody::new(
                response.body,
                options.max_body_bytes,
                Arc::clone(&self.closed),
            ),
        })
    }
}

struct ResponseParts {
    status: u16,
    url: String,
    headers: Vec<(String, String)>,
    body: ureq::Body,
}

#[derive(Clone, Copy)]
pub struct Request<'a> {
    pub method: HttpMethod,
    pub url: &'a str,
    pub body: &'a [u8],
}

impl<'a> Request<'a> {
    pub const fn get(url: &'a str) -> Self {
        Self {
            method: HttpMethod::Get,
            url,
            body: &[],
        }
    }
}

struct RequestContext<'a> {
    agent: &'a Agent,
    redirects: &'a RedirectPolicy,
    cookie_jar: &'a Option<Arc<Mutex<CookieJar>>>,
    closed: &'a AtomicBool,
    initial_closed_error: HttpError,
    tls_error: Option<HttpError>,
}

fn request_response(
    context: RequestContext<'_>,
    request: Request<'_>,
    options: &RequestOptions,
    is_live: &dyn Fn() -> bool,
) -> Result<ResponseParts, HttpError> {
    let RequestContext {
        agent,
        redirects,
        cookie_jar,
        closed,
        initial_closed_error,
        tls_error,
    } = context;
    if closed.load(Ordering::Acquire) {
        return Err(initial_closed_error);
    }
    if let Some(error) = tls_error {
        return Err(error);
    }
    let Request {
        mut method,
        url,
        mut body,
    } = request;
    if body.len() > scatto_abi::HTTP_MAX_UPLOAD_BYTES {
        return Err(HttpError::BodyLimit);
    }
    if !body.is_empty() && !method.accepts_body() {
        return Err(HttpError::Protocol);
    }
    validate_url(url)?;
    validate_options(options)?;
    // The whole chain shares one global timeout budget, matching the
    // documented single-request timeout.
    let deadline = Instant::now() + Duration::from_millis(options.timeout_ms);
    let initial_origin = Origin::parse_request_url(url)?;
    let mut current_url = url.split_once('#').map_or(url, |(url, _)| url).to_owned();
    let mut current_origin = initial_origin.clone();
    let mut followed = 0_u32;
    let mut discarded_body = false;
    loop {
        if closed.load(Ordering::Acquire) || !is_live() {
            return Err(HttpError::Cancelled);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(HttpError::Timeout);
        }
        // Caller headers belong to the original origin. A cross-origin hop
        // carries transport defaults plus only jar cookies whose RFC 6265
        // domain/path/secure scope matches the target.
        let forward_caller_headers = current_origin == initial_origin;
        // Per-request config only: the agent's bounded pool settings stay
        // fixed for the lifetime of the client. Redirects are followed
        // manually so every target can be checked before any socket opens.
        let http_method = match method {
            HttpMethod::Get => http::Method::GET,
            HttpMethod::Post => http::Method::POST,
            HttpMethod::Put => http::Method::PUT,
            HttpMethod::Patch => http::Method::PATCH,
            HttpMethod::Delete => http::Method::DELETE,
            HttpMethod::Head => http::Method::HEAD,
            HttpMethod::Options => http::Method::OPTIONS,
        };
        let mut request = http::Request::builder()
            .method(http_method)
            .uri(current_url.as_str());
        let mut explicit_cookies = Vec::new();
        let mut header_bytes = 0;
        if forward_caller_headers {
            for (name, value) in &options.headers {
                if discarded_body && is_body_header(name) {
                    continue;
                }
                if name.eq_ignore_ascii_case("cookie") {
                    explicit_cookies.push(value.as_str());
                } else {
                    header_bytes += 8 + name.len() + value.len();
                    request = request.header(name.as_str(), value.as_str());
                }
            }
        }
        let jar_cookie = cookie_header_for_request(cookie_jar, &current_url)?;
        if let Some(cookie_header) =
            combine_cookie_headers(&explicit_cookies, jar_cookie.as_deref())?
        {
            if header_bytes + 8 + "Cookie".len() + cookie_header.len()
                > scatto_abi::HTTP_MAX_HEADER_TOTAL_BYTES
            {
                return Err(HttpError::Protocol);
            }
            request = request.header("Cookie", cookie_header);
        }
        let cancelled = || closed.load(Ordering::Acquire) || !is_live();
        if cancelled() {
            return Err(HttpError::Cancelled);
        }
        let has_body = !body.is_empty()
            || matches!(
                method,
                HttpMethod::Post | HttpMethod::Put | HttpMethod::Patch
            );
        let response = if has_body {
            send_request(agent, request, body, remaining)
        } else {
            send_request(agent, request, (), remaining)
        };
        if cancelled() {
            return Err(HttpError::Cancelled);
        }
        let mut response = response?;
        store_response_cookies(cookie_jar, &current_url, &response).map_err(|error| {
            if closed.load(Ordering::Acquire) {
                HttpError::Cancelled
            } else {
                error
            }
        })?;
        let status = response.status().as_u16();
        if !is_redirect_status(status) || options.max_redirects == 0 {
            let headers = collect_response_headers(&response)?;
            return Ok(ResponseParts {
                status,
                url: current_url,
                headers,
                body: response.into_body(),
            });
        }
        if followed >= options.max_redirects {
            return Err(HttpError::Protocol);
        }
        let location = single_location(&response)?;
        let next_url = resolve_location(&current_url, &location)?;
        let next_origin = Origin::parse_request_url(&next_url)?;
        // The initial origin and same-origin hops are implicit; any other
        // origin must be allowlisted explicitly.
        if !redirect_target_is_admitted(redirects, &initial_origin, &current_origin, &next_origin) {
            return Err(HttpError::Denied);
        }
        if (matches!(status, 301 | 302) && method == HttpMethod::Post)
            || (status == 303 && method != HttpMethod::Head)
        {
            method = HttpMethod::Get;
            body = &[];
            discarded_body = true;
        }
        // Never replay an upload or a state-changing method at another origin,
        // even when that origin is allowed to receive a redirected GET.
        if next_origin != current_origin && (!method.is_safe() || !body.is_empty()) {
            return Err(HttpError::Denied);
        }
        // Discard the redirect body under the same body limit and deadline.
        // An error here (timeout, cancellation, oversized body) is not a
        // success: it surfaces instead of allowing another hop.
        let _discarded =
            read_bounded(response.body_mut(), options.max_body_bytes).map_err(|error| {
                if closed.load(Ordering::Acquire) {
                    HttpError::Cancelled
                } else {
                    error
                }
            })?;
        followed += 1;
        current_url = next_url;
        current_origin = next_origin;
    }
}

fn send_request(
    agent: &Agent,
    request: http::request::Builder,
    body: impl ureq::AsSendBody,
    remaining: Duration,
) -> Result<http::Response<ureq::Body>, HttpError> {
    let request = request.body(body).map_err(|_| HttpError::Protocol)?;
    let request = agent
        .configure_request(request)
        .timeout_global(Some(remaining))
        .max_redirects(0)
        .https_only(true)
        .redirect_auth_headers(ureq::config::RedirectAuthHeaders::Never)
        .http_status_as_error(false)
        .build();
    agent.run(request).map_err(map_ureq_error)
}

fn is_body_header(name: &str) -> bool {
    [
        "content-encoding",
        "content-language",
        "content-location",
        "content-type",
        "expect",
    ]
    .iter()
    .any(|header| name.eq_ignore_ascii_case(header))
}

fn lock_cookie_jar(jar: &Arc<Mutex<CookieJar>>) -> std::sync::MutexGuard<'_, CookieJar> {
    jar.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn public_suffix_list() -> &'static PublicSuffixList {
    static LIST: OnceLock<PublicSuffixList> = OnceLock::new();
    LIST.get_or_init(|| {
        PublicSuffixList::from_bytes(include_bytes!("../data/public_suffix_list.dat"))
            .expect("vendored public suffix list must parse")
    })
}

fn cookie_header_for_request(
    jar: &Option<Arc<Mutex<CookieJar>>>,
    request_url: &str,
) -> Result<Option<String>, HttpError> {
    let Some(jar) = jar else {
        return Ok(None);
    };
    let request_url = Url::parse(request_url).map_err(|_| HttpError::InvalidUrl)?;
    let jar = lock_cookie_jar(jar);
    if jar.closed {
        return Err(HttpError::Cancelled);
    }
    let mut header = String::new();
    for (name, value) in jar.cookies.get_request_values(&request_url) {
        let separator = if header.is_empty() { "" } else { "; " };
        let next = header.len() + separator.len() + name.len() + 1 + value.len();
        if next > scatto_abi::HTTP_MAX_SESSION_COOKIE_HEADER_BYTES {
            return Err(HttpError::Protocol);
        }
        header.push_str(separator);
        header.push_str(name);
        header.push('=');
        header.push_str(value);
    }
    Ok((!header.is_empty()).then_some(header))
}

fn combine_cookie_headers(
    explicit_cookies: &[&str],
    jar_cookie: Option<&str>,
) -> Result<Option<String>, HttpError> {
    let mut header = String::new();
    for value in explicit_cookies.iter().copied().chain(jar_cookie) {
        let separator_len = if header.is_empty() { 0 } else { 2 };
        let combined_len = header
            .len()
            .checked_add(separator_len)
            .and_then(|length| length.checked_add(value.len()))
            .ok_or(HttpError::Protocol)?;
        if combined_len > scatto_abi::HTTP_MAX_SESSION_COOKIE_HEADER_BYTES {
            return Err(HttpError::Protocol);
        }
        if !header.is_empty() {
            header.push_str("; ");
        }
        header.push_str(value);
    }
    Ok((!header.is_empty()).then_some(header))
}

fn store_response_cookies(
    jar: &Option<Arc<Mutex<CookieJar>>>,
    request_url: &str,
    response: &ureq::http::Response<ureq::Body>,
) -> Result<(), HttpError> {
    let Some(jar_ref) = jar else {
        return Ok(());
    };
    let request_url = Url::parse(request_url).map_err(|_| HttpError::InvalidUrl)?;
    let cookies = response
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter_map(|value| RawCookie::parse(value.to_owned()).ok())
        .collect::<Vec<_>>();
    store_cookie_values(jar_ref, &request_url, cookies)
}

fn store_cookie_values(
    jar_ref: &Arc<Mutex<CookieJar>>,
    request_url: &Url,
    cookies: Vec<RawCookie<'static>>,
) -> Result<(), HttpError> {
    let mut jar = lock_cookie_jar(jar_ref);
    if jar.closed {
        return Err(HttpError::Cancelled);
    }
    let active_cookies = jar
        .cookies
        .iter_unexpired()
        .cloned()
        .map(Ok::<_, std::convert::Infallible>);
    jar.cookies = CookieStore::from_cookies(active_cookies, false)
        .expect("infallible cookie iterator")
        .with_suffix_list(public_suffix_list().clone());
    let previous = jar.cookies.clone();
    jar.cookies
        .store_response_cookies(cookies.into_iter(), request_url);
    let (count, bytes) = cookie_store_usage(&jar.cookies);
    if count > MAX_SESSION_COOKIES || bytes > MAX_SESSION_COOKIE_BYTES {
        jar.cookies = previous;
        return Err(HttpError::Protocol);
    }
    Ok(())
}

fn cookie_store_usage(store: &CookieStore) -> (usize, usize) {
    store
        .iter_any()
        .fold((0usize, 0usize), |(count, bytes), cookie| {
            let weight = cookie.to_string().len().saturating_add(128);
            (count.saturating_add(1), bytes.saturating_add(weight))
        })
}

fn decode_cookie_snapshot(bytes: &[u8]) -> Result<CookieStore, HttpError> {
    if bytes.len() > scatto_abi::HTTP_MAX_COOKIE_SNAPSHOT_BYTES {
        return Err(HttpError::BodyLimit);
    }
    let rows = bytes
        .strip_prefix(COOKIE_SNAPSHOT_V1)
        .ok_or(HttpError::Protocol)?;
    let text = std::str::from_utf8(rows).map_err(|_| HttpError::Protocol)?;
    let psl = public_suffix_list();
    let mut store = CookieStore::new_with_public_suffix(Some(psl.clone()));
    for (index, row) in text.lines().enumerate() {
        if index >= MAX_SESSION_COOKIES {
            return Err(HttpError::BodyLimit);
        }
        let cookie: Cookie<'static> = serde_json::from_str(row).map_err(|_| HttpError::Protocol)?;
        let domain = cookie.domain.as_cow().ok_or(HttpError::Protocol)?;
        if domain.len() > MAX_ORIGIN_BYTES
            || (matches!(cookie.domain, CookieDomain::Suffix(_))
                && cookie.domain.is_public_suffix(psl))
            || !cookie.path.starts_with('/')
            || cookie.path.len() > MAX_URL_BYTES
            || cookie.path.bytes().any(|byte| byte.is_ascii_control())
            || !valid_response_header_name(cookie.name().as_bytes())
            || !valid_header_value(cookie.value().as_bytes())
        {
            return Err(HttpError::Protocol);
        }
        let origin = Url::parse(&format!("https://{domain}/")).map_err(|_| HttpError::Protocol)?;
        if origin.host_str() != Some(&*domain)
            || origin.port().is_some()
            || origin.path() != "/"
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.query().is_some()
            || origin.fragment().is_some()
        {
            return Err(HttpError::Protocol);
        }
        if !cookie.is_expired() {
            match store.insert(cookie, &origin) {
                Ok(StoreAction::Inserted) | Err(cookie_store::CookieError::Expired) => {}
                _ => return Err(HttpError::Protocol),
            }
        }
    }
    if cookie_store_usage(&store).1 > MAX_SESSION_COOKIE_BYTES {
        return Err(HttpError::BodyLimit);
    }
    Ok(store)
}

pub fn get(url: &str, options: RequestOptions) -> Result<Response, HttpError> {
    Client::system().get(url, options)
}

fn read_bounded(body: &mut ureq::Body, limit: usize) -> Result<Vec<u8>, HttpError> {
    body.with_config()
        .limit(limit as u64)
        .read_to_vec()
        .map_err(|error| match error {
            ureq::Error::BodyExceedsLimit(_) => HttpError::BodyLimit,
            other => map_ureq_error(other),
        })
}

fn map_read_error(error: io::Error) -> HttpError {
    map_ureq_error(ureq::Error::from(error))
}

fn collect_response_headers(
    response: &ureq::http::Response<ureq::Body>,
) -> Result<Vec<(String, String)>, HttpError> {
    let mut headers = Vec::new();
    let mut total_bytes = 0usize;
    for (name, value) in response.headers().iter() {
        let name = name.as_str();
        if headers.len() >= MAX_RESPONSE_HEADERS
            || name.is_empty()
            || name.len() > MAX_RESPONSE_HEADER_NAME_BYTES
            || !valid_response_header_name(name.as_bytes())
        {
            return Err(HttpError::Protocol);
        }
        let value = value.to_str().map_err(|_| HttpError::Protocol)?;
        if value.len() > MAX_RESPONSE_HEADER_VALUE_BYTES {
            return Err(HttpError::Protocol);
        }
        total_bytes = total_bytes
            .checked_add(8)
            .and_then(|total| total.checked_add(name.len()))
            .and_then(|total| total.checked_add(value.len()))
            .ok_or(HttpError::Protocol)?;
        if total_bytes > MAX_RESPONSE_HEADER_TOTAL_BYTES {
            return Err(HttpError::Protocol);
        }
        headers.push((name.to_owned(), value.to_owned()));
    }
    Ok(headers)
}

/// Redirect statuses are the five HTTP redirect codes this transport follows.
/// Other 3xx responses (300, 304, 305, 306) are returned as final responses.
fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// The initial origin and same-origin hops are always admitted; every other
/// origin needs an explicit allowlist entry.
fn redirect_target_is_admitted(
    policy: &RedirectPolicy,
    initial: &Origin,
    current: &Origin,
    next: &Origin,
) -> bool {
    next == initial || next == current || policy.allows(next)
}

/// A redirect must carry exactly one usable `Location` value. Duplicate headers
/// are ambiguous and rejected rather than silently taking the first one.
fn single_location(response: &ureq::http::Response<ureq::Body>) -> Result<String, HttpError> {
    let mut values = response.headers().get_all("location").iter();
    let value = values.next().ok_or(HttpError::Protocol)?;
    if values.next().is_some() {
        return Err(HttpError::Protocol);
    }
    value
        .to_str()
        .map(str::to_owned)
        .map_err(|_| HttpError::Protocol)
}

/// Resolve a `Location` reference against the current absolute URL and return a
/// canonical HTTPS URL with dot segments removed. Fragments are never sent.
///
/// ureq exposes no per-origin redirect hook, so the transport follows hops
/// itself; this function is the RFC 3986 subset needed for that.
fn resolve_location(base: &str, location: &str) -> Result<String, HttpError> {
    let location = location.split('#').next().unwrap_or("");
    if location.len() > MAX_URL_BYTES {
        return Err(HttpError::InvalidUrl);
    }
    let base_uri: ureq::http::Uri = base.parse().map_err(|_| HttpError::InvalidUrl)?;
    let scheme = base_uri.scheme_str().ok_or(HttpError::InvalidUrl)?;
    let authority = base_uri.authority().ok_or(HttpError::InvalidUrl)?;
    let joined = if location.is_empty() {
        let mut out = format!("{scheme}://{authority}{}", base_uri.path());
        if let Some(query) = base_uri.query() {
            out.push('?');
            out.push_str(query);
        }
        out
    } else if let Some(rest) = location.strip_prefix("//") {
        format!("{scheme}://{rest}")
    } else if location.starts_with('/') {
        format!("{scheme}://{authority}{location}")
    } else if location.starts_with('?') {
        format!("{scheme}://{authority}{}{location}", base_uri.path())
    } else if has_uri_scheme(location) {
        // Absolute reference; validation below rejects anything but HTTPS.
        location.to_owned()
    } else {
        let path = base_uri.path();
        let directory = match path.rfind('/') {
            Some(index) => &path[..=index],
            None => "/",
        };
        format!("{scheme}://{authority}{directory}{location}")
    };
    let joined: ureq::http::Uri = joined.parse().map_err(|_| HttpError::Protocol)?;
    if joined.scheme_str() != Some("https") {
        return Err(HttpError::Protocol);
    }
    let authority = joined.authority().ok_or(HttpError::Protocol)?;
    if authority.as_str().contains('@') {
        return Err(HttpError::Protocol);
    }
    let normalized = remove_dot_segments(joined.path());
    let mut out = format!(
        "{}://{authority}{normalized}",
        joined.scheme_str().unwrap_or("https")
    );
    if let Some(query) = joined.query() {
        out.push('?');
        out.push_str(query);
    }
    validate_url(&out)?;
    Ok(out)
}

fn has_uri_scheme(reference: &str) -> bool {
    let Some((candidate, _)) = reference.split_once(':') else {
        return false;
    };
    let mut chars = candidate.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
}

fn remove_dot_segments(path: &str) -> String {
    let absolute = path.starts_with('/');
    let trailing = path.ends_with('/') || path.ends_with("/.") || path.ends_with("/..");
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let mut result = String::new();
    if absolute {
        result.push('/');
    }
    result.push_str(&segments.join("/"));
    if trailing && !result.ends_with('/') {
        result.push('/');
    }
    result
}

pub fn body_text(response: &Response) -> Result<String, HttpError> {
    String::from_utf8(response.body.clone()).map_err(|_| HttpError::InvalidUtf8)
}

fn validate_options(options: &RequestOptions) -> Result<(), HttpError> {
    if options.timeout_ms == 0 || options.timeout_ms > MAX_TIMEOUT_MS {
        return Err(HttpError::InvalidUrl);
    }
    if options.max_body_bytes > MAX_BODY_BYTES {
        return Err(HttpError::BodyLimit);
    }
    if options.max_redirects > MAX_REDIRECTS {
        return Err(HttpError::InvalidUrl);
    }
    if options.headers.len() > 64 {
        return Err(HttpError::Protocol);
    }
    let mut total = 0usize;
    for (name, value) in &options.headers {
        if !valid_header_name(name.as_bytes()) || !valid_header_value(value.as_bytes()) {
            return Err(HttpError::Protocol);
        }
        total = total
            .checked_add(8)
            .and_then(|total| total.checked_add(name.len()))
            .and_then(|total| total.checked_add(value.len()))
            .ok_or(HttpError::Protocol)?;
        if total > scatto_abi::HTTP_MAX_HEADER_TOTAL_BYTES {
            return Err(HttpError::Protocol);
        }
    }
    Ok(())
}

fn valid_header_name(name: &[u8]) -> bool {
    valid_response_header_name(name) && !is_forbidden_header_name(name)
}

fn valid_response_header_name(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= MAX_RESPONSE_HEADER_NAME_BYTES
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

#[doc(hidden)]
pub fn request_header_is_valid(name: &str, value: &str) -> bool {
    valid_header_name(name.as_bytes()) && valid_header_value(value.as_bytes())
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
    value.len() <= 4096
        && value
            .iter()
            .all(|byte| *byte == b'\t' || (0x20..=0x7e).contains(byte))
}

fn validate_url(url: &str) -> Result<(), HttpError> {
    if url.is_empty() || url.len() > MAX_URL_BYTES || url.chars().any(char::is_whitespace) {
        return Err(HttpError::InvalidUrl);
    }
    if !url.starts_with("https://") {
        return Err(HttpError::InvalidUrl);
    }
    let authority = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?']).next())
        .unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return Err(HttpError::InvalidUrl);
    }
    Ok(())
}

fn map_ureq_error(error: ureq::Error) -> HttpError {
    match error {
        ureq::Error::Timeout(_) => HttpError::Timeout,
        ureq::Error::Io(error) if error.kind() == std::io::ErrorKind::TimedOut => {
            HttpError::Timeout
        }
        ureq::Error::Io(error) => {
            if error
                .get_ref()
                .is_some_and(|source| source.downcast_ref::<rustls::Error>().is_some())
            {
                return HttpError::Tls;
            }
            match error.kind() {
                std::io::ErrorKind::ConnectionRefused
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::NotConnected
                | std::io::ErrorKind::AddrNotAvailable => HttpError::Connect,
                _ => HttpError::Protocol,
            }
        }
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => HttpError::Tls,
        ureq::Error::ConnectionFailed => HttpError::Connect,
        ureq::Error::HostNotFound => HttpError::Dns,
        ureq::Error::RedirectFailed => HttpError::Protocol,
        ureq::Error::StatusCode(_) => HttpError::Protocol,
        ureq::Error::TooManyRedirects => HttpError::Protocol,
        ureq::Error::BadUri(_) => HttpError::InvalidUrl,
        _ => HttpError::Protocol,
    }
}
