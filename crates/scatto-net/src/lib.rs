//! Trusted bounded HTTP transport for the future `std.http` adapter.
//!
//! This crate is an internal implementation boundary. It does not expose Rust
//! types to Scatto and it is not yet wired into generated code.

use std::fmt;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cookie_store::{CookieStore, RawCookie};
use publicsuffix::List as PublicSuffixList;
use ureq::Agent;
use url::Url;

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
    pub body: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Client {
    agent: Agent,
    redirects: RedirectPolicy,
    cookie_jar: Option<Arc<Mutex<CookieJar>>>,
    #[cfg(any(test, feature = "test-support"))]
    tls_error: Option<HttpError>,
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
            #[cfg(any(test, feature = "test-support"))]
            tls_error,
        })
    }

    /// Close every connection this client holds and interrupt requests that are
    /// in flight on clones, which share the same pool. New requests fail with
    /// `HttpError::Connect`.
    pub fn shutdown(&self) {
        if let Some(jar) = &self.cookie_jar {
            let mut jar = lock_cookie_jar(jar);
            jar.cookies.clear();
            jar.closed = true;
        }
        self.agent.clone().shutdown();
    }

    #[cfg(test)]
    fn stored_cookie_count(&self) -> usize {
        self.cookie_jar.as_ref().map_or(0, |jar| {
            lock_cookie_jar(jar).cookies.iter_unexpired().count()
        })
    }

    pub fn get(&self, url: &str, options: RequestOptions) -> Result<Response, HttpError> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(error) = self.tls_error {
            return Err(error);
        }
        validate_url(url)?;
        validate_options(&options)?;
        // The whole chain shares one global timeout budget, matching the
        // documented single-request timeout.
        let deadline = Instant::now() + Duration::from_millis(options.timeout_ms);
        let initial_origin = Origin::parse_request_url(url)?;
        let mut current_url = url.to_owned();
        let mut current_origin = initial_origin.clone();
        let mut followed = 0_u32;
        loop {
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
            let request = self
                .agent
                .get(&current_url)
                .config()
                .timeout_global(Some(remaining))
                .max_redirects(0)
                .https_only(true)
                .redirect_auth_headers(ureq::config::RedirectAuthHeaders::Never)
                .http_status_as_error(false)
                .build();
            let mut request = request.header("Accept", "*/*");
            let mut explicit_cookies = Vec::new();
            if forward_caller_headers {
                for (name, value) in &options.headers {
                    if name.eq_ignore_ascii_case("cookie") {
                        explicit_cookies.push(value.as_str());
                    } else {
                        request = request.header(name, value);
                    }
                }
            }
            let jar_cookie = cookie_header_for_request(&self.cookie_jar, &current_url);
            let mut cookie_header = String::new();
            for value in explicit_cookies
                .iter()
                .copied()
                .chain(jar_cookie.as_deref())
            {
                if !cookie_header.is_empty() {
                    cookie_header.push_str("; ");
                }
                cookie_header.push_str(value);
            }
            if !cookie_header.is_empty() {
                request = request.header("Cookie", cookie_header);
            }
            let mut response = request.call().map_err(map_ureq_error)?;
            store_response_cookies(&self.cookie_jar, &current_url, &response);
            let status = response.status().as_u16();
            if !is_redirect_status(status) || options.max_redirects == 0 {
                let body = read_bounded(&mut response, options.max_body_bytes)?;
                return Ok(Response { status, body });
            }
            if followed >= options.max_redirects {
                return Err(HttpError::Protocol);
            }
            let location = single_location(&response)?;
            let next_url = resolve_location(&current_url, &location)?;
            let next_origin = Origin::parse_request_url(&next_url)?;
            // The initial origin and same-origin hops are implicit; any other
            // origin must be allowlisted explicitly.
            if !redirect_target_is_admitted(
                &self.redirects,
                &initial_origin,
                &current_origin,
                &next_origin,
            ) {
                return Err(HttpError::Denied);
            }
            // Discard the redirect body under the same body limit and deadline.
            // An error here (timeout, cancellation, oversized body) is not a
            // success: it surfaces instead of allowing another hop.
            let _discarded = read_bounded(&mut response, options.max_body_bytes)?;
            followed += 1;
            current_url = next_url;
            current_origin = next_origin;
        }
    }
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
) -> Option<String> {
    let jar = jar.as_ref()?;
    let request_url = Url::parse(request_url).ok()?;
    let jar = lock_cookie_jar(jar);
    if jar.closed {
        return None;
    }
    let mut pairs = jar
        .cookies
        .get_request_values(&request_url)
        .map(|(name, value)| format!("{name}={value}"));
    let first = pairs.next()?;
    Some(pairs.fold(first, |mut header, pair| {
        header.push_str("; ");
        header.push_str(&pair);
        header
    }))
}

fn store_response_cookies(
    jar: &Option<Arc<Mutex<CookieJar>>>,
    request_url: &str,
    response: &ureq::http::Response<ureq::Body>,
) {
    let Some(jar) = jar else {
        return;
    };
    let Ok(request_url) = Url::parse(request_url) else {
        return;
    };
    let cookies = response
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter_map(|value| RawCookie::parse(value.to_owned()).ok())
        .collect::<Vec<_>>();
    if cookies.is_empty() {
        return;
    }
    let mut jar = lock_cookie_jar(jar);
    if !jar.closed {
        jar.cookies
            .store_response_cookies(cookies.into_iter(), &request_url);
    }
}

pub fn get(url: &str, options: RequestOptions) -> Result<Response, HttpError> {
    Client::system().get(url, options)
}

fn read_bounded(
    response: &mut ureq::http::Response<ureq::Body>,
    limit: usize,
) -> Result<Vec<u8>, HttpError> {
    response
        .body_mut()
        .with_config()
        .limit(limit as u64)
        .read_to_vec()
        .map_err(|error| match error {
            ureq::Error::BodyExceedsLimit(_) => HttpError::BodyLimit,
            other => map_ureq_error(other),
        })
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
