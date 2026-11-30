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
    trust: Trust,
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
        Self {
            trust: Trust::TestCa(pem.to_vec()),
        }
    }
}

impl Client {
    pub fn system() -> Self {
        Self {
            trust: Trust::System,
        }
    }

    pub fn get(&self, url: &str, options: RequestOptions) -> Result<Response, HttpError> {
        get_with_trust(url, options, &self.trust)
    }
}

pub fn get(url: &str, options: RequestOptions) -> Result<Response, HttpError> {
    Client::system().get(url, options)
}

fn get_with_trust(
    url: &str,
    options: RequestOptions,
    trust: &Trust,
) -> Result<Response, HttpError> {
    #[cfg(not(any(test, feature = "test-support")))]
    let _ = trust;
    validate_url(url)?;
    validate_options(&options)?;
    #[cfg(any(test, feature = "test-support"))]
    let mut builder = Agent::config_builder()
        .timeout_global(Some(Duration::from_millis(options.timeout_ms)))
        .max_redirects(options.max_redirects)
        .https_only(true)
        // docs/17: never forward credentials to a redirect target. Initial
        // request headers are still sent normally.
        .redirect_auth_headers(ureq::config::RedirectAuthHeaders::Never)
        .http_status_as_error(false);
    #[cfg(not(any(test, feature = "test-support")))]
    let builder = Agent::config_builder()
        .timeout_global(Some(Duration::from_millis(options.timeout_ms)))
        .max_redirects(options.max_redirects)
        .https_only(true)
        // docs/17: never forward credentials to a redirect target. Initial
        // request headers are still sent normally.
        .redirect_auth_headers(ureq::config::RedirectAuthHeaders::Never)
        .http_status_as_error(false);
    #[cfg(any(test, feature = "test-support"))]
    if let Trust::TestCa(pem) = trust {
        let certificates = vec![ureq::tls::Certificate::from_pem(pem).map_err(|_| HttpError::Tls)?];
        let roots = ureq::tls::RootCerts::new_with_certs(&certificates);
        builder = builder.tls_config(ureq::tls::TlsConfig::builder().root_certs(roots).build());
    }
    let config = builder.build();
    let agent: Agent = config.into();
    let mut request = agent.get(url).header("Accept", "*/*");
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
