//! Trusted bounded HTTP transport for the future `std.http` adapter.
//!
//! This crate is an internal implementation boundary. It does not expose Rust
//! types to Scatto and it is not yet wired into generated code.

use std::fmt;
use std::time::Duration;

use ureq::Agent;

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
    pub body: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Client {
    agent: Agent,
    #[cfg(any(test, feature = "test-support"))]
    tls_error: Option<HttpError>,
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
        Self::from_trust(Trust::TestCa(pem.to_vec()), &PoolOptions::default())
            .expect("default pool options are valid")
    }

    pub fn test_ca_with_pool(pem: &[u8], pool: PoolOptions) -> Result<Self, PoolOptionsError> {
        Self::from_trust(Trust::TestCa(pem.to_vec()), &pool)
    }
}

impl Client {
    pub fn system() -> Self {
        Self::from_trust(Trust::System, &PoolOptions::default())
            .expect("default pool options are valid")
    }

    /// Build a client with explicitly bounded idle-pool settings.
    pub fn system_with_pool(pool: PoolOptions) -> Result<Self, PoolOptionsError> {
        Self::from_trust(Trust::System, &pool)
    }

    fn from_trust(trust: Trust, pool: &PoolOptions) -> Result<Self, PoolOptionsError> {
        pool.validate()?;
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
            #[cfg(any(test, feature = "test-support"))]
            tls_error,
        })
    }

    /// Close every connection this client holds and interrupt requests that are
    /// in flight on clones, which share the same pool. New requests fail with
    /// `HttpError::Connect`.
    pub fn shutdown(&self) {
        self.agent.clone().shutdown();
    }

    pub fn get(&self, url: &str, options: RequestOptions) -> Result<Response, HttpError> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(error) = self.tls_error {
            return Err(error);
        }
        validate_url(url)?;
        validate_options(&options)?;
        // Per-request config only: the agent's bounded pool settings stay fixed
        // for the lifetime of the client.
        let request = self
            .agent
            .get(url)
            .config()
            .timeout_global(Some(Duration::from_millis(options.timeout_ms)))
            .max_redirects(options.max_redirects)
            .https_only(true)
            // docs/17: never forward credentials to a redirect target. Initial
            // request headers are still sent normally.
            .redirect_auth_headers(ureq::config::RedirectAuthHeaders::Never)
            .http_status_as_error(false)
            .build();
        let mut request = request.header("Accept", "*/*");
        for (name, value) in &options.headers {
            request = request.header(name, value);
        }
        let mut response = request.call().map_err(map_ureq_error)?;
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .with_config()
            .limit(options.max_body_bytes as u64)
            .read_to_vec()
            .map_err(|error| match error {
                ureq::Error::BodyExceedsLimit(_) => HttpError::BodyLimit,
                other => map_ureq_error(other),
            })?;
        Ok(Response { status, body })
    }
}

pub fn get(url: &str, options: RequestOptions) -> Result<Response, HttpError> {
    Client::system().get(url, options)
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
    if options.headers.len() > 64 {
        return Err(HttpError::Protocol);
    }
    let mut total = 0usize;
    for (name, value) in &options.headers {
        if !valid_header_name(name.as_bytes()) || !valid_header_value(value.as_bytes()) {
            return Err(HttpError::Protocol);
        }
        total = total
            .checked_add(name.len())
            .and_then(|total| total.checked_add(value.len()))
            .ok_or(HttpError::Protocol)?;
        if total > 16 * 1024 {
            return Err(HttpError::Protocol);
        }
    }
    Ok(())
}

fn valid_header_name(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= 128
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
