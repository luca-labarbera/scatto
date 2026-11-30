//! Bounded local HTTP server transport for the M4.4 adapter.
//!
//! This crate owns wire decoding and the native listener. It does not expose a
//! Scatto source API and never accepts a managed pointer or GC object.

use std::fmt;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::time::{Duration, Instant};

use scatto_abi::http_server as abi;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    pub port: u16,
    pub max_connections: u32,
    pub max_header_bytes: u64,
    pub max_body_bytes: u64,
    pub max_response_bytes: u64,
    pub request_timeout_ms: u64,
    pub write_timeout_ms: u64,
    pub handler_timeout_ms: u64,
    pub shutdown_timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub method: u32,
    pub path: String,
    pub id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerError {
    InvalidOptions,
    InvalidRoute,
    DuplicateRoute,
    Bind,
    Limit,
    HeaderLimit,
    BodyLimit,
    Timeout,
    Io,
    Closed,
    Protocol,
    Cancelled,
}

impl ServerError {
    pub const fn completion_status(self) -> u32 {
        match self {
            Self::InvalidOptions | Self::InvalidRoute | Self::DuplicateRoute | Self::Protocol => {
                abi::HTTP_SERVER_COMPLETION_PROTOCOL
            }
            Self::Bind => abi::HTTP_SERVER_COMPLETION_BIND,
            Self::Limit | Self::HeaderLimit | Self::BodyLimit => abi::HTTP_SERVER_COMPLETION_LIMIT,
            Self::Timeout => abi::HTTP_SERVER_COMPLETION_TIMEOUT,
            Self::Cancelled => abi::HTTP_SERVER_COMPLETION_CANCELLED,
            Self::Io => abi::HTTP_SERVER_COMPLETION_IO,
            Self::Closed => abi::HTTP_SERVER_COMPLETION_IO,
        }
    }
}

impl fmt::Display for ServerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::InvalidOptions => "invalid options",
            Self::InvalidRoute => "invalid route",
            Self::DuplicateRoute => "duplicate route",
            Self::Bind => "bind failed",
            Self::Limit => "limit reached",
            Self::HeaderLimit => "header limit reached",
            Self::BodyLimit => "body limit reached",
            Self::Timeout => "timeout",
            Self::Io => "I/O failure",
            Self::Closed => "closed",
            Self::Protocol => "protocol error",
            Self::Cancelled => "cancelled",
        };
        formatter.write_str(name)
    }
}

impl std::error::Error for ServerError {}

#[derive(Debug)]
pub struct BoundServer {
    listener: TcpListener,
    config: ServerConfig,
    routes: Vec<Route>,
    connection: Option<TcpStreamState>,
    next_exchange_id: u64,
}

impl BoundServer {
    pub fn port(&self) -> u16 {
        self.config.port
    }

    pub fn config(&self) -> &ServerConfig {
        &self.config
    }

    pub fn routes(&self) -> &[Route] {
        &self.routes
    }

    pub fn local_addr(&self) -> std::io::Result<std::net::SocketAddr> {
        self.listener.local_addr()
    }

    /// Accepts and parses one request from the fixed loopback listener.
    #[expect(
        clippy::should_implement_trait,
        reason = "the transport operation is named `next` by ADR 0082"
    )]
    pub fn next(&mut self) -> Result<Request, ServerError> {
        self.next_with_cancel(|| false)
    }

    /// Accepts one request, checking the cooperative cancellation predicate
    /// while the listener is idle.
    pub fn next_with_cancel(
        &mut self,
        should_cancel: impl Fn() -> bool,
    ) -> Result<Request, ServerError> {
        if self.connection.is_some() {
            return Err(ServerError::Limit);
        }
        loop {
            let mut connection = self.accept_connection(&should_cancel)?;
            let deadline = Instant::now()
                .checked_add(Duration::from_millis(self.config.request_timeout_ms))
                .ok_or(ServerError::Timeout)?;
            let request =
                read_request(&mut connection.stream, &self.config, &self.routes, deadline);
            let mut request = match request {
                Ok(request) => request,
                Err(error) => {
                    write_rejection(&mut connection.stream, error, &self.config);
                    let _ = connection.stream.shutdown(std::net::Shutdown::Both);
                    if should_cancel() {
                        return Err(ServerError::Cancelled);
                    }
                    continue;
                }
            };
            let exchange_id = self.next_exchange_id;
            self.next_exchange_id = self.next_exchange_id.saturating_add(1).max(1);
            request.exchange_id = exchange_id;
            connection.exchange_id = exchange_id;
            connection.method = request.method;
            self.connection = Some(connection);
            return Ok(request);
        }
    }

    /// Writes one complete response and closes the connection.
    pub fn reply(&mut self, exchange_id: u64, response: &Response) -> Result<(), ServerError> {
        let Some(mut connection) = self.connection.take() else {
            return Err(ServerError::Closed);
        };
        if connection.exchange_id != exchange_id {
            self.connection = Some(connection);
            return Err(ServerError::Protocol);
        }
        let result = write_response(
            &mut connection.stream,
            connection.method,
            response,
            &self.config,
        );
        let _ = connection.stream.shutdown(std::net::Shutdown::Both);
        result
    }

    pub fn stop(self) {
        if let Some(connection) = self.connection {
            let _ = connection.stream.shutdown(std::net::Shutdown::Both);
        }
        drop(self.listener);
    }

    fn accept_connection(
        &mut self,
        should_cancel: &impl Fn() -> bool,
    ) -> Result<TcpStreamState, ServerError> {
        self.listener
            .set_nonblocking(true)
            .map_err(|_| ServerError::Io)?;
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).map_err(|_| ServerError::Io)?;
                    stream
                        .set_read_timeout(Some(Duration::from_millis(
                            self.config.request_timeout_ms,
                        )))
                        .map_err(|_| ServerError::Io)?;
                    stream
                        .set_write_timeout(Some(Duration::from_millis(
                            self.config.write_timeout_ms,
                        )))
                        .map_err(|_| ServerError::Io)?;
                    return Ok(TcpStreamState {
                        stream,
                        exchange_id: 0,
                        method: 0,
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if should_cancel() {
                        return Err(ServerError::Cancelled);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err(ServerError::Io),
            }
        }
    }
}

fn write_rejection(stream: &mut std::net::TcpStream, error: ServerError, config: &ServerConfig) {
    let status = match error {
        ServerError::HeaderLimit => 431,
        ServerError::BodyLimit => 413,
        ServerError::Timeout => 408,
        ServerError::Protocol => 400,
        ServerError::Limit => 503,
        ServerError::Io | ServerError::Closed | ServerError::Cancelled => return,
        ServerError::InvalidOptions
        | ServerError::InvalidRoute
        | ServerError::DuplicateRoute
        | ServerError::Bind => return,
    };
    let reason = status_reason(status);
    let body = match status {
        400 => b"bad request".as_slice(),
        408 => b"request timeout".as_slice(),
        413 => b"body too large".as_slice(),
        431 => b"headers too large".as_slice(),
        _ => b"service unavailable".as_slice(),
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.set_write_timeout(Some(Duration::from_millis(config.write_timeout_ms)));
    if stream.write_all(response.as_bytes()).is_ok() {
        let _ = stream.write_all(body);
    }
}

#[derive(Debug)]
struct TcpStreamState {
    stream: std::net::TcpStream,
    exchange_id: u64,
    method: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub exchange_id: u64,
    pub method: u32,
    pub route_id: u64,
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Parses a complete bind envelope and binds the fixed IPv4 loopback port.
pub fn bind_from_wire(data: &[u8]) -> Result<BoundServer, ServerError> {
    let (config, routes) = parse_bind_wire(data)?;
    bind(config, routes)
}

pub fn bind(config: ServerConfig, routes: Vec<Route>) -> Result<BoundServer, ServerError> {
    validate_config(&config)?;
    validate_routes(&routes)?;
    let listener =
        TcpListener::bind((Ipv4Addr::LOCALHOST, config.port)).map_err(|_| ServerError::Bind)?;
    let local = listener.local_addr().map_err(|_| ServerError::Bind)?;
    if local.port() != config.port {
        return Err(ServerError::Bind);
    }
    Ok(BoundServer {
        listener,
        config,
        routes,
        connection: None,
        next_exchange_id: 1,
    })
}

pub fn parse_bind_wire(data: &[u8]) -> Result<(ServerConfig, Vec<Route>), ServerError> {
    let payload = decode_envelope(data, abi::HTTP_SERVER_OP_BIND)?;
    if payload.len() < abi::HTTP_SERVER_BIND_ROUTES_OFFSET {
        return Err(ServerError::Protocol);
    }
    let port = read_u32(payload, abi::HTTP_SERVER_BIND_PORT_OFFSET)?;
    let port = u16::try_from(port).map_err(|_| ServerError::InvalidOptions)?;
    let config = ServerConfig {
        port,
        max_connections: read_u32(payload, abi::HTTP_SERVER_BIND_MAX_CONNECTIONS_OFFSET)?,
        max_header_bytes: read_u64(payload, abi::HTTP_SERVER_BIND_MAX_HEADER_BYTES_OFFSET)?,
        max_body_bytes: read_u64(payload, abi::HTTP_SERVER_BIND_MAX_BODY_BYTES_OFFSET)?,
        max_response_bytes: read_u64(payload, abi::HTTP_SERVER_BIND_MAX_RESPONSE_BYTES_OFFSET)?,
        request_timeout_ms: read_u64(payload, abi::HTTP_SERVER_BIND_REQUEST_TIMEOUT_MS_OFFSET)?,
        write_timeout_ms: read_u64(payload, abi::HTTP_SERVER_BIND_WRITE_TIMEOUT_MS_OFFSET)?,
        handler_timeout_ms: read_u64(payload, abi::HTTP_SERVER_BIND_HANDLER_TIMEOUT_MS_OFFSET)?,
        shutdown_timeout_ms: read_u64(payload, abi::HTTP_SERVER_BIND_SHUTDOWN_TIMEOUT_MS_OFFSET)?,
    };
    validate_config(&config)?;
    let route_count = read_u32(payload, abi::HTTP_SERVER_BIND_ROUTE_COUNT_OFFSET)? as usize;
    if route_count > abi::HTTP_SERVER_MAX_ROUTES {
        return Err(ServerError::Limit);
    }
    if read_u32(payload, abi::HTTP_SERVER_BIND_RESERVED_OFFSET)? != 0 {
        return Err(ServerError::Protocol);
    }

    let mut cursor = abi::HTTP_SERVER_BIND_ROUTES_OFFSET;
    let mut routes = Vec::with_capacity(route_count);
    for _ in 0..route_count {
        let header = payload
            .get(cursor..cursor + abi::HTTP_SERVER_ROUTE_RECORD_SIZE)
            .ok_or(ServerError::Protocol)?;
        let method = read_u32(header, abi::HTTP_SERVER_ROUTE_METHOD_OFFSET)?;
        let path_len = read_u32(header, abi::HTTP_SERVER_ROUTE_PATH_LEN_OFFSET)? as usize;
        let id = read_u64(header, abi::HTTP_SERVER_ROUTE_ID_OFFSET)?;
        if path_len == 0 || path_len > abi::HTTP_SERVER_MAX_PATH_BYTES {
            return Err(ServerError::InvalidRoute);
        }
        cursor += abi::HTTP_SERVER_ROUTE_RECORD_SIZE;
        let path_bytes = payload
            .get(cursor..cursor + path_len)
            .ok_or(ServerError::Protocol)?;
        cursor += path_len;
        let path = std::str::from_utf8(path_bytes)
            .map_err(|_| ServerError::InvalidRoute)?
            .to_owned();
        if !valid_method(method) || !valid_origin_path(&path) {
            return Err(ServerError::InvalidRoute);
        }
        routes.push(Route { method, path, id });
    }
    if cursor != payload.len() {
        return Err(ServerError::Protocol);
    }
    validate_routes(&routes)?;
    Ok((config, routes))
}

pub fn parse_stop_wire(data: &[u8]) -> Result<(), ServerError> {
    let payload = decode_envelope(data, abi::HTTP_SERVER_OP_STOP)?;
    if payload.is_empty() {
        Ok(())
    } else {
        Err(ServerError::Protocol)
    }
}

pub fn encode_next_result(request: &Request) -> Vec<u8> {
    let mut payload = vec![0u8; abi::HTTP_SERVER_NEXT_VARIABLE_OFFSET];
    payload[abi::HTTP_SERVER_NEXT_METHOD_OFFSET..abi::HTTP_SERVER_NEXT_METHOD_OFFSET + 4]
        .copy_from_slice(&request.method.to_le_bytes());
    payload[abi::HTTP_SERVER_NEXT_ROUTE_ID_OFFSET..abi::HTTP_SERVER_NEXT_ROUTE_ID_OFFSET + 8]
        .copy_from_slice(&request.route_id.to_le_bytes());
    payload[abi::HTTP_SERVER_NEXT_EXCHANGE_ID_OFFSET..abi::HTTP_SERVER_NEXT_EXCHANGE_ID_OFFSET + 8]
        .copy_from_slice(&request.exchange_id.to_le_bytes());
    payload[abi::HTTP_SERVER_NEXT_PATH_LEN_OFFSET..abi::HTTP_SERVER_NEXT_PATH_LEN_OFFSET + 4]
        .copy_from_slice(&(request.path.len() as u32).to_le_bytes());
    payload[abi::HTTP_SERVER_NEXT_QUERY_LEN_OFFSET..abi::HTTP_SERVER_NEXT_QUERY_LEN_OFFSET + 4]
        .copy_from_slice(&(request.query.len() as u32).to_le_bytes());
    payload
        [abi::HTTP_SERVER_NEXT_HEADER_COUNT_OFFSET..abi::HTTP_SERVER_NEXT_HEADER_COUNT_OFFSET + 4]
        .copy_from_slice(&(request.headers.len() as u32).to_le_bytes());
    payload[abi::HTTP_SERVER_NEXT_BODY_LEN_OFFSET..abi::HTTP_SERVER_NEXT_BODY_LEN_OFFSET + 8]
        .copy_from_slice(&(request.body.len() as u64).to_le_bytes());
    payload.extend_from_slice(request.path.as_bytes());
    payload.extend_from_slice(request.query.as_bytes());
    for (name, value) in &request.headers {
        payload.extend_from_slice(&(name.len() as u32).to_le_bytes());
        payload.extend_from_slice(&(value.len() as u32).to_le_bytes());
        payload.extend_from_slice(name.as_bytes());
        payload.extend_from_slice(value.as_bytes());
    }
    payload.extend_from_slice(&request.body);
    let mut wire = Vec::with_capacity(abi::HTTP_SERVER_WIRE_HEADER_SIZE + payload.len());
    wire.extend_from_slice(
        &abi::HttpServerWireHeader {
            kind: abi::HTTP_SERVER_OP_NEXT,
            payload_len: payload.len() as u64,
        }
        .encode(),
    );
    wire.extend_from_slice(&payload);
    wire
}

pub fn encode_reply_request(exchange_id: u64, response: &Response) -> Vec<u8> {
    let mut payload = vec![0u8; abi::HTTP_SERVER_REPLY_VARIABLE_OFFSET];
    payload
        [abi::HTTP_SERVER_REPLY_EXCHANGE_ID_OFFSET..abi::HTTP_SERVER_REPLY_EXCHANGE_ID_OFFSET + 8]
        .copy_from_slice(&exchange_id.to_le_bytes());
    payload[abi::HTTP_SERVER_REPLY_STATUS_OFFSET..abi::HTTP_SERVER_REPLY_STATUS_OFFSET + 2]
        .copy_from_slice(&response.status.to_le_bytes());
    payload[abi::HTTP_SERVER_REPLY_HEADER_COUNT_OFFSET
        ..abi::HTTP_SERVER_REPLY_HEADER_COUNT_OFFSET + 4]
        .copy_from_slice(&(response.headers.len() as u32).to_le_bytes());
    payload[abi::HTTP_SERVER_REPLY_BODY_LEN_OFFSET..abi::HTTP_SERVER_REPLY_BODY_LEN_OFFSET + 8]
        .copy_from_slice(&(response.body.len() as u64).to_le_bytes());
    for (name, value) in &response.headers {
        payload.extend_from_slice(&(name.len() as u32).to_le_bytes());
        payload.extend_from_slice(&(value.len() as u32).to_le_bytes());
        payload.extend_from_slice(name.as_bytes());
        payload.extend_from_slice(value.as_bytes());
    }
    payload.extend_from_slice(&response.body);
    let mut wire = Vec::with_capacity(abi::HTTP_SERVER_WIRE_HEADER_SIZE + payload.len());
    wire.extend_from_slice(
        &abi::HttpServerWireHeader {
            kind: abi::HTTP_SERVER_OP_REPLY,
            payload_len: payload.len() as u64,
        }
        .encode(),
    );
    wire.extend_from_slice(&payload);
    wire
}

fn read_request(
    stream: &mut std::net::TcpStream,
    config: &ServerConfig,
    routes: &[Route],
    deadline: Instant,
) -> Result<Request, ServerError> {
    let max_headers = usize::try_from(config.max_header_bytes).map_err(|_| ServerError::Limit)?;
    let max_body = usize::try_from(config.max_body_bytes).map_err(|_| ServerError::Limit)?;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if Instant::now() >= deadline {
            return Err(ServerError::Timeout);
        }
        let read = stream
            .read(&mut chunk)
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                    ServerError::Timeout
                }
                _ => ServerError::Io,
            })?;
        if read == 0 {
            return Err(ServerError::Protocol);
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(index) = find_header_end(&buffer) {
            if index + 4 > max_headers {
                return Err(ServerError::HeaderLimit);
            }
            break index + 4;
        }
        if buffer.len() > max_headers {
            return Err(ServerError::HeaderLimit);
        }
    };

    let (method, path, query, copied_headers, content_length) = {
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut parsed = httparse::Request::new(&mut headers);
        let consumed = match parsed.parse(&buffer[..header_end]) {
            Ok(httparse::Status::Complete(consumed)) => consumed,
            _ => return Err(ServerError::Protocol),
        };
        if consumed != header_end || parsed.version != Some(1) || parsed.method.is_none() {
            return Err(ServerError::Protocol);
        }
        let method = method_tag(parsed.method.unwrap_or_default());
        let target = parsed.path.ok_or(ServerError::Protocol)?;
        if !target.starts_with('/') || target.len() > abi::HTTP_SERVER_MAX_PATH_BYTES {
            return Err(ServerError::Protocol);
        }
        let (path, query) = target
            .split_once('?')
            .map_or((target, ""), |(path, query)| (path, query));
        if !valid_request_path(path) || !valid_percent_escapes(query) {
            return Err(ServerError::Protocol);
        }
        let mut host = false;
        let mut content_length = 0usize;
        let mut saw_content_length = false;
        let mut copied_headers = Vec::with_capacity(parsed.headers.len());
        for header in parsed.headers.iter() {
            let name = header.name.to_ascii_lowercase();
            let value = std::str::from_utf8(header.value)
                .map_err(|_| ServerError::Protocol)?
                .trim_matches([' ', '\t'])
                .to_owned();
            if name == "host" {
                host = !value.is_empty();
            }
            if name == "transfer-encoding" || name == "upgrade" {
                return Err(ServerError::Protocol);
            }
            if name == "content-length" {
                if saw_content_length {
                    return Err(ServerError::Protocol);
                }
                saw_content_length = true;
                content_length = value.parse().map_err(|_| ServerError::Protocol)?;
                if content_length > max_body {
                    return Err(ServerError::BodyLimit);
                }
            }
            copied_headers.push((header.name.to_owned(), value));
        }
        if !host {
            return Err(ServerError::Protocol);
        }
        (
            method,
            path.to_owned(),
            query.to_owned(),
            copied_headers,
            content_length,
        )
    };
    let required = header_end
        .checked_add(content_length)
        .ok_or(ServerError::BodyLimit)?;
    while buffer.len() < required {
        if Instant::now() >= deadline {
            return Err(ServerError::Timeout);
        }
        let read = stream
            .read(&mut chunk)
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                    ServerError::Timeout
                }
                _ => ServerError::Io,
            })?;
        if read == 0 {
            return Err(ServerError::Protocol);
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > max_headers + max_body {
            return Err(ServerError::BodyLimit);
        }
    }
    let body = buffer[header_end..required].to_vec();
    let route = routes
        .iter()
        .find(|route| route.method == method && route.path == path)
        .map(|route| route.id);
    let route_id = if method == u32::MAX {
        u64::MAX - 2
    } else {
        match route {
            Some(route_id) => route_id,
            None if routes.iter().any(|route| route.path == path) => u64::MAX - 1,
            None => u64::MAX,
        }
    };
    Ok(Request {
        exchange_id: 0,
        method,
        route_id,
        path,
        query,
        headers: copied_headers,
        body,
    })
}

fn write_response(
    stream: &mut std::net::TcpStream,
    method: u32,
    response: &Response,
    config: &ServerConfig,
) -> Result<(), ServerError> {
    if !(200..=599).contains(&response.status)
        || response.headers.len() > abi::HTTP_SERVER_MAX_REQUEST_HEADERS
        || response.body.len()
            > usize::try_from(config.max_response_bytes).map_err(|_| ServerError::Limit)?
    {
        return Err(ServerError::Protocol);
    }
    if matches!(response.status, 204 | 304) && !response.body.is_empty() {
        return Err(ServerError::Protocol);
    }
    let mut total_headers = 0usize;
    for (name, value) in &response.headers {
        if !valid_header_name(name.as_bytes())
            || !valid_header_value(value.as_bytes())
            || name.eq_ignore_ascii_case("content-length")
            || name.eq_ignore_ascii_case("transfer-encoding")
            || name.eq_ignore_ascii_case("connection")
            || name.eq_ignore_ascii_case("keep-alive")
            || name.eq_ignore_ascii_case("upgrade")
            || name.eq_ignore_ascii_case("trailer")
        {
            return Err(ServerError::Protocol);
        }
        total_headers = total_headers
            .checked_add(name.len() + value.len() + 4)
            .ok_or(ServerError::Limit)?;
    }
    if total_headers > abi::HTTP_SERVER_MAX_RESPONSE_HEADER_BYTES {
        return Err(ServerError::Limit);
    }
    let reason = status_reason(response.status);
    let mut wire = format!("HTTP/1.1 {} {reason}\r\n", response.status).into_bytes();
    for (name, value) in &response.headers {
        wire.extend_from_slice(name.as_bytes());
        wire.extend_from_slice(b": ");
        wire.extend_from_slice(value.as_bytes());
        wire.extend_from_slice(b"\r\n");
    }
    if !matches!(response.status, 204 | 304) {
        wire.extend_from_slice(format!("Content-Length: {}\r\n", response.body.len()).as_bytes());
    }
    wire.extend_from_slice(b"Connection: close\r\n\r\n");
    if method != abi::HTTP_SERVER_METHOD_HEAD {
        wire.extend_from_slice(&response.body);
    }
    stream.write_all(&wire).map_err(|error| match error.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => ServerError::Timeout,
        _ => ServerError::Io,
    })
}

fn find_header_end(bytes: &[u8]) -> Option<usize> {
    bytes.windows(4).position(|window| window == b"\r\n\r\n")
}

fn method_tag(method: &str) -> u32 {
    match method {
        "GET" => abi::HTTP_SERVER_METHOD_GET,
        "POST" => abi::HTTP_SERVER_METHOD_POST,
        "PUT" => abi::HTTP_SERVER_METHOD_PUT,
        "PATCH" => abi::HTTP_SERVER_METHOD_PATCH,
        "DELETE" => abi::HTTP_SERVER_METHOD_DELETE,
        "HEAD" => abi::HTTP_SERVER_METHOD_HEAD,
        "OPTIONS" => abi::HTTP_SERVER_METHOD_OPTIONS,
        _ => u32::MAX,
    }
}

fn valid_request_path(path: &str) -> bool {
    path.starts_with('/')
        && path.is_ascii()
        && !path.contains('#')
        && !path
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte == b' ')
        && valid_percent_escapes(path)
}

fn status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

fn valid_header_name(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= abi::HTTP_SERVER_MAX_HEADER_NAME_BYTES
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

fn valid_header_value(value: &[u8]) -> bool {
    value.len() <= abi::HTTP_SERVER_MAX_HEADER_VALUE_BYTES
        && value
            .iter()
            .all(|byte| *byte == b'\t' || (0x20..=0x7e).contains(byte))
}

pub fn encode_bind_result(
    port: u16,
) -> [u8; abi::HTTP_SERVER_WIRE_HEADER_SIZE + abi::HTTP_SERVER_BIND_RESULT_SIZE] {
    let mut bytes = [0u8; abi::HTTP_SERVER_WIRE_HEADER_SIZE + abi::HTTP_SERVER_BIND_RESULT_SIZE];
    bytes[..abi::HTTP_SERVER_WIRE_HEADER_SIZE].copy_from_slice(
        &abi::HttpServerWireHeader {
            kind: abi::HTTP_SERVER_OP_BIND,
            payload_len: abi::HTTP_SERVER_BIND_RESULT_SIZE as u64,
        }
        .encode(),
    );
    bytes[abi::HTTP_SERVER_WIRE_HEADER_SIZE..abi::HTTP_SERVER_WIRE_HEADER_SIZE + 4]
        .copy_from_slice(&(u32::from(port)).to_le_bytes());
    bytes
}

pub fn encode_bind_request(
    config: &ServerConfig,
    routes: &[Route],
) -> Result<Vec<u8>, ServerError> {
    validate_config(config)?;
    validate_routes(routes)?;
    let mut payload = vec![0u8; abi::HTTP_SERVER_BIND_ROUTES_OFFSET];
    payload[abi::HTTP_SERVER_BIND_PORT_OFFSET..abi::HTTP_SERVER_BIND_PORT_OFFSET + 4]
        .copy_from_slice(&u32::from(config.port).to_le_bytes());
    payload[abi::HTTP_SERVER_BIND_MAX_CONNECTIONS_OFFSET
        ..abi::HTTP_SERVER_BIND_MAX_CONNECTIONS_OFFSET + 4]
        .copy_from_slice(&config.max_connections.to_le_bytes());
    for (offset, value) in [
        (
            abi::HTTP_SERVER_BIND_MAX_HEADER_BYTES_OFFSET,
            config.max_header_bytes,
        ),
        (
            abi::HTTP_SERVER_BIND_MAX_BODY_BYTES_OFFSET,
            config.max_body_bytes,
        ),
        (
            abi::HTTP_SERVER_BIND_MAX_RESPONSE_BYTES_OFFSET,
            config.max_response_bytes,
        ),
        (
            abi::HTTP_SERVER_BIND_REQUEST_TIMEOUT_MS_OFFSET,
            config.request_timeout_ms,
        ),
        (
            abi::HTTP_SERVER_BIND_WRITE_TIMEOUT_MS_OFFSET,
            config.write_timeout_ms,
        ),
        (
            abi::HTTP_SERVER_BIND_HANDLER_TIMEOUT_MS_OFFSET,
            config.handler_timeout_ms,
        ),
        (
            abi::HTTP_SERVER_BIND_SHUTDOWN_TIMEOUT_MS_OFFSET,
            config.shutdown_timeout_ms,
        ),
    ] {
        payload[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
    payload[abi::HTTP_SERVER_BIND_ROUTE_COUNT_OFFSET..abi::HTTP_SERVER_BIND_ROUTE_COUNT_OFFSET + 4]
        .copy_from_slice(&(routes.len() as u32).to_le_bytes());
    for route in routes {
        let mut record = [0u8; abi::HTTP_SERVER_ROUTE_RECORD_SIZE];
        record[abi::HTTP_SERVER_ROUTE_METHOD_OFFSET..abi::HTTP_SERVER_ROUTE_METHOD_OFFSET + 4]
            .copy_from_slice(&route.method.to_le_bytes());
        record[abi::HTTP_SERVER_ROUTE_PATH_LEN_OFFSET..abi::HTTP_SERVER_ROUTE_PATH_LEN_OFFSET + 4]
            .copy_from_slice(&(route.path.len() as u32).to_le_bytes());
        record[abi::HTTP_SERVER_ROUTE_ID_OFFSET..abi::HTTP_SERVER_ROUTE_ID_OFFSET + 8]
            .copy_from_slice(&route.id.to_le_bytes());
        payload.extend_from_slice(&record);
        payload.extend_from_slice(route.path.as_bytes());
    }
    let mut wire = Vec::with_capacity(abi::HTTP_SERVER_WIRE_HEADER_SIZE + payload.len());
    wire.extend_from_slice(
        &abi::HttpServerWireHeader {
            kind: abi::HTTP_SERVER_OP_BIND,
            payload_len: payload.len() as u64,
        }
        .encode(),
    );
    wire.extend_from_slice(&payload);
    Ok(wire)
}

pub fn encode_stop_request() -> [u8; abi::HTTP_SERVER_WIRE_HEADER_SIZE] {
    abi::HttpServerWireHeader {
        kind: abi::HTTP_SERVER_OP_STOP,
        payload_len: 0,
    }
    .encode()
}

pub fn decode_envelope(data: &[u8], expected_kind: u32) -> Result<&[u8], ServerError> {
    if data.len() < abi::HTTP_SERVER_WIRE_HEADER_SIZE {
        return Err(ServerError::Protocol);
    }
    let header = abi::HttpServerWireHeader::decode(&data[..abi::HTTP_SERVER_WIRE_HEADER_SIZE])
        .ok_or(ServerError::Protocol)?;
    if header.kind != expected_kind {
        return Err(ServerError::Protocol);
    }
    let payload_len = usize::try_from(header.payload_len).map_err(|_| ServerError::Protocol)?;
    let expected_len = abi::HTTP_SERVER_WIRE_HEADER_SIZE
        .checked_add(payload_len)
        .ok_or(ServerError::Protocol)?;
    if expected_len != data.len() {
        return Err(ServerError::Protocol);
    }
    Ok(&data[abi::HTTP_SERVER_WIRE_HEADER_SIZE..])
}

pub fn parse_next_wire(data: &[u8]) -> Result<(), ServerError> {
    if decode_envelope(data, abi::HTTP_SERVER_OP_NEXT)?.is_empty() {
        Ok(())
    } else {
        Err(ServerError::Protocol)
    }
}

pub fn parse_reply_wire(data: &[u8]) -> Result<(u64, Response), ServerError> {
    let payload = decode_envelope(data, abi::HTTP_SERVER_OP_REPLY)?;
    if payload.len() < abi::HTTP_SERVER_REPLY_VARIABLE_OFFSET {
        return Err(ServerError::Protocol);
    }
    let exchange_id = read_u64(payload, abi::HTTP_SERVER_REPLY_EXCHANGE_ID_OFFSET)?;
    let status = read_u16(payload, abi::HTTP_SERVER_REPLY_STATUS_OFFSET)?;
    if read_u16(payload, abi::HTTP_SERVER_REPLY_RESERVED_OFFSET)? != 0 {
        return Err(ServerError::Protocol);
    }
    let header_count = read_u32(payload, abi::HTTP_SERVER_REPLY_HEADER_COUNT_OFFSET)? as usize;
    let body_length = usize::try_from(read_u64(payload, abi::HTTP_SERVER_REPLY_BODY_LEN_OFFSET)?)
        .map_err(|_| ServerError::Protocol)?;
    if header_count > abi::HTTP_SERVER_MAX_REQUEST_HEADERS
        || body_length > abi::HTTP_SERVER_MAX_BODY_BYTES
    {
        return Err(ServerError::Limit);
    }
    let mut cursor = abi::HTTP_SERVER_REPLY_VARIABLE_OFFSET;
    let mut headers = Vec::with_capacity(header_count);
    for _ in 0..header_count {
        let name_len = read_u32(payload, cursor)? as usize;
        let value_len = read_u32(payload, cursor + 4)? as usize;
        cursor = cursor.checked_add(8).ok_or(ServerError::Protocol)?;
        if name_len > abi::HTTP_SERVER_MAX_HEADER_NAME_BYTES
            || value_len > abi::HTTP_SERVER_MAX_HEADER_VALUE_BYTES
        {
            return Err(ServerError::Limit);
        }
        let name = payload
            .get(cursor..cursor + name_len)
            .ok_or(ServerError::Protocol)?;
        cursor += name_len;
        let value = payload
            .get(cursor..cursor + value_len)
            .ok_or(ServerError::Protocol)?;
        cursor += value_len;
        if !valid_header_name(name) || !valid_header_value(value) {
            return Err(ServerError::Protocol);
        }
        headers.push((
            std::str::from_utf8(name)
                .map_err(|_| ServerError::Protocol)?
                .to_owned(),
            std::str::from_utf8(value)
                .map_err(|_| ServerError::Protocol)?
                .to_owned(),
        ));
    }
    let body = payload
        .get(cursor..cursor + body_length)
        .ok_or(ServerError::Protocol)?
        .to_vec();
    if cursor + body_length != payload.len() {
        return Err(ServerError::Protocol);
    }
    Ok((
        exchange_id,
        Response {
            status,
            headers,
            body,
        },
    ))
}

fn validate_config(config: &ServerConfig) -> Result<(), ServerError> {
    if !(abi::HTTP_SERVER_MIN_PORT..=abi::HTTP_SERVER_MAX_PORT).contains(&config.port)
        || !(1..=32).contains(&config.max_connections)
        || !(1024..=16 * 1024).contains(&config.max_header_bytes)
        || config.max_body_bytes > abi::HTTP_SERVER_MAX_BODY_BYTES as u64
        || config.max_response_bytes > abi::HTTP_SERVER_MAX_BODY_BYTES as u64
        || !(1..=60_000).contains(&config.request_timeout_ms)
        || !(1..=60_000).contains(&config.write_timeout_ms)
        || !(1..=60_000).contains(&config.handler_timeout_ms)
        || !(1..=60_000).contains(&config.shutdown_timeout_ms)
    {
        return Err(ServerError::InvalidOptions);
    }
    Ok(())
}

fn validate_routes(routes: &[Route]) -> Result<(), ServerError> {
    if routes.len() > abi::HTTP_SERVER_MAX_ROUTES {
        return Err(ServerError::Limit);
    }
    let mut route_keys = std::collections::BTreeSet::new();
    let mut route_ids = std::collections::BTreeSet::new();
    for route in routes {
        if !valid_method(route.method)
            || !valid_origin_path(&route.path)
            || !route_keys.insert((route.method, route.path.as_str()))
            || !route_ids.insert(route.id)
        {
            return Err(
                if route_keys.contains(&(route.method, route.path.as_str()))
                    || route_ids.contains(&route.id)
                {
                    ServerError::DuplicateRoute
                } else {
                    ServerError::InvalidRoute
                },
            );
        }
    }
    Ok(())
}

fn valid_method(method: u32) -> bool {
    matches!(
        method,
        abi::HTTP_SERVER_METHOD_GET
            | abi::HTTP_SERVER_METHOD_POST
            | abi::HTTP_SERVER_METHOD_PUT
            | abi::HTTP_SERVER_METHOD_PATCH
            | abi::HTTP_SERVER_METHOD_DELETE
            | abi::HTTP_SERVER_METHOD_HEAD
            | abi::HTTP_SERVER_METHOD_OPTIONS
    )
}

fn valid_origin_path(path: &str) -> bool {
    path.starts_with('/')
        && path.is_ascii()
        && !path
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
        && !path.contains('?')
        && !path.contains('#')
        && valid_percent_escapes(path)
}

fn valid_percent_escapes(path: &str) -> bool {
    let bytes = path.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len()
                || !bytes[index + 1].is_ascii_hexdigit()
                || !bytes[index + 2].is_ascii_hexdigit()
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

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, ServerError> {
    let end = offset.checked_add(4).ok_or(ServerError::Protocol)?;
    let slice = bytes.get(offset..end).ok_or(ServerError::Protocol)?;
    Ok(u32::from_le_bytes(
        slice.try_into().map_err(|_| ServerError::Protocol)?,
    ))
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, ServerError> {
    let end = offset.checked_add(2).ok_or(ServerError::Protocol)?;
    let slice = bytes.get(offset..end).ok_or(ServerError::Protocol)?;
    Ok(u16::from_le_bytes(
        slice.try_into().map_err(|_| ServerError::Protocol)?,
    ))
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, ServerError> {
    let end = offset.checked_add(8).ok_or(ServerError::Protocol)?;
    let slice = bytes.get(offset..end).ok_or(ServerError::Protocol)?;
    Ok(u64::from_le_bytes(
        slice.try_into().map_err(|_| ServerError::Protocol)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::os::unix::io::AsRawFd;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    fn bind_wire(port: u16, path: &str) -> Vec<u8> {
        let mut payload = vec![0u8; abi::HTTP_SERVER_BIND_ROUTES_OFFSET];
        payload[abi::HTTP_SERVER_BIND_PORT_OFFSET..abi::HTTP_SERVER_BIND_PORT_OFFSET + 4]
            .copy_from_slice(&(u32::from(port)).to_le_bytes());
        payload[abi::HTTP_SERVER_BIND_MAX_CONNECTIONS_OFFSET
            ..abi::HTTP_SERVER_BIND_MAX_CONNECTIONS_OFFSET + 4]
            .copy_from_slice(&16u32.to_le_bytes());
        for (offset, value) in [
            (abi::HTTP_SERVER_BIND_MAX_HEADER_BYTES_OFFSET, 8192u64),
            (abi::HTTP_SERVER_BIND_MAX_BODY_BYTES_OFFSET, 262_144u64),
            (abi::HTTP_SERVER_BIND_MAX_RESPONSE_BYTES_OFFSET, 262_144u64),
            (abi::HTTP_SERVER_BIND_REQUEST_TIMEOUT_MS_OFFSET, 5000u64),
            (abi::HTTP_SERVER_BIND_WRITE_TIMEOUT_MS_OFFSET, 5000u64),
            (abi::HTTP_SERVER_BIND_HANDLER_TIMEOUT_MS_OFFSET, 10_000u64),
            (abi::HTTP_SERVER_BIND_SHUTDOWN_TIMEOUT_MS_OFFSET, 2000u64),
        ] {
            payload[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
        }
        payload[abi::HTTP_SERVER_BIND_ROUTE_COUNT_OFFSET
            ..abi::HTTP_SERVER_BIND_ROUTE_COUNT_OFFSET + 4]
            .copy_from_slice(&1u32.to_le_bytes());
        let mut route = vec![0u8; abi::HTTP_SERVER_ROUTE_RECORD_SIZE];
        route[abi::HTTP_SERVER_ROUTE_METHOD_OFFSET..abi::HTTP_SERVER_ROUTE_METHOD_OFFSET + 4]
            .copy_from_slice(&abi::HTTP_SERVER_METHOD_GET.to_le_bytes());
        route[abi::HTTP_SERVER_ROUTE_PATH_LEN_OFFSET..abi::HTTP_SERVER_ROUTE_PATH_LEN_OFFSET + 4]
            .copy_from_slice(&(path.len() as u32).to_le_bytes());
        route[abi::HTTP_SERVER_ROUTE_ID_OFFSET..abi::HTTP_SERVER_ROUTE_ID_OFFSET + 8]
            .copy_from_slice(&7u64.to_le_bytes());
        payload.extend_from_slice(&route);
        payload.extend_from_slice(path.as_bytes());
        let mut wire = Vec::with_capacity(abi::HTTP_SERVER_WIRE_HEADER_SIZE + payload.len());
        wire.extend_from_slice(
            &abi::HttpServerWireHeader {
                kind: abi::HTTP_SERVER_OP_BIND,
                payload_len: payload.len() as u64,
            }
            .encode(),
        );
        wire.extend_from_slice(&payload);
        wire
    }

    fn free_loopback_port() -> u16 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.local_addr().unwrap().port()
    }

    fn bind_wire_with_request_timeout(port: u16, path: &str, timeout_ms: u64) -> Vec<u8> {
        let mut wire = bind_wire(port, path);
        let offset =
            abi::HTTP_SERVER_WIRE_HEADER_SIZE + abi::HTTP_SERVER_BIND_REQUEST_TIMEOUT_MS_OFFSET;
        wire[offset..offset + 8].copy_from_slice(&timeout_ms.to_le_bytes());
        wire
    }

    #[test]
    fn bind_listener_accepts_a_real_loopback_connection_and_can_stop() {
        let port = free_loopback_port();
        let server = bind_from_wire(&bind_wire(port, "/health")).unwrap();
        assert_eq!(server.port(), port);
        assert_eq!(server.routes()[0].path, "/health");

        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        stream.write_all(b"GET /health HTTP/1.1\r\n\r\n").unwrap();
        let mut one = [0u8; 1];
        let _ = stream.read(&mut one);
        server.stop();
    }

    #[test]
    fn malformed_bind_route_is_rejected_before_binding() {
        let port = free_loopback_port();
        let error = bind_from_wire(&bind_wire(port, "/bad?query")).unwrap_err();
        assert_eq!(error, ServerError::InvalidRoute);
    }

    #[test]
    fn bind_result_has_the_fixed_eight_byte_payload() {
        let bytes = encode_bind_result(8080);
        assert_eq!(bytes.len(), 24);
        assert_eq!(
            abi::HttpServerWireHeader::decode(&bytes[..16]).unwrap(),
            abi::HttpServerWireHeader {
                kind: abi::HTTP_SERVER_OP_BIND,
                payload_len: 8,
            }
        );
        assert_eq!(&bytes[16..20], &8080u32.to_le_bytes());
        assert_eq!(&bytes[20..24], &[0, 0, 0, 0]);
    }

    #[test]
    fn next_and_reply_serve_a_real_keep_alive_free_request() {
        let port = free_loopback_port();
        let server = bind_from_wire(&bind_wire(port, "/health")).unwrap();
        let server_thread = std::thread::spawn(move || {
            let mut server = server;
            let request = server.next().expect("request");
            assert_eq!(request.method, abi::HTTP_SERVER_METHOD_GET);
            assert_eq!(request.path, "/health");
            assert_eq!(request.route_id, 7);
            assert_eq!(request.body, b"request-body");
            server
                .reply(
                    request.exchange_id,
                    &Response {
                        status: 200,
                        headers: vec![("X-Test".to_owned(), "yes".to_owned())],
                        body: b"response-body".to_vec(),
                    },
                )
                .expect("reply");
            server.stop();
        });

        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .write_all(
                b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 12\r\n\r\nrequest-body",
            )
            .unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        let response = String::from_utf8(response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(response.contains("X-Test: yes\r\n"));
        assert!(response.ends_with("response-body"));
        server_thread.join().unwrap();
    }

    #[test]
    fn idle_accept_does_not_consume_the_request_timeout() {
        let port = free_loopback_port();
        let mut server =
            bind_from_wire(&bind_wire_with_request_timeout(port, "/health", 50)).unwrap();
        let server_thread =
            std::thread::spawn(move || server.next().expect("idle accept must remain blocked"));

        std::thread::sleep(Duration::from_millis(150));
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let request = server_thread.join().unwrap();
        assert_eq!(request.path, "/health");
    }

    #[test]
    fn idle_accept_observes_cooperative_cancellation() {
        let port = free_loopback_port();
        let mut server = bind_from_wire(&bind_wire(port, "/health")).unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&cancelled);
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            signal.store(true, Ordering::Release);
        });
        let error = server
            .next_with_cancel(|| cancelled.load(Ordering::Acquire))
            .unwrap_err();
        assert_eq!(error, ServerError::Cancelled);
        worker.join().unwrap();
    }

    fn reply_ok(server: &mut BoundServer, exchange_id: u64) {
        server
            .reply(
                exchange_id,
                &Response {
                    status: 200,
                    headers: Vec::new(),
                    body: b"ok".to_vec(),
                },
            )
            .unwrap();
    }

    fn read_response(stream: &mut TcpStream) -> String {
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    fn abortive_close(stream: TcpStream) {
        let linger = libc::linger {
            l_onoff: 1,
            l_linger: 0,
        };
        let status = unsafe {
            libc::setsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_LINGER,
                &linger as *const _ as *const libc::c_void,
                std::mem::size_of::<libc::linger>() as libc::socklen_t,
            )
        };
        assert_eq!(status, 0, "set SO_LINGER");
        drop(stream);
    }

    #[test]
    fn malformed_request_receives_400_and_the_server_continues() {
        let port = free_loopback_port();
        let mut server = bind_from_wire(&bind_wire(port, "/health")).unwrap();
        let worker = std::thread::spawn(move || {
            let request = server.next().expect("valid request after malformed");
            assert_eq!(request.path, "/health");
            reply_ok(&mut server, request.exchange_id);
            server.stop();
        });

        let mut malformed = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        malformed.write_all(b"BROKEN\r\n\r\n").unwrap();
        let response = read_response(&mut malformed);
        assert!(
            response.starts_with("HTTP/1.1 400 Bad Request\r\n"),
            "{response}"
        );

        let mut valid = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        valid
            .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let response = read_response(&mut valid);
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        assert!(response.ends_with("ok"), "{response}");
        worker.join().unwrap();
    }

    #[test]
    fn oversized_headers_receive_431_and_the_server_continues() {
        let port = free_loopback_port();
        let mut wire = bind_wire(port, "/health");
        let header_offset =
            abi::HTTP_SERVER_WIRE_HEADER_SIZE + abi::HTTP_SERVER_BIND_MAX_HEADER_BYTES_OFFSET;
        wire[header_offset..header_offset + 8].copy_from_slice(&1024u64.to_le_bytes());
        let mut server = bind_from_wire(&wire).unwrap();
        let worker = std::thread::spawn(move || {
            let request = server
                .next()
                .expect("valid request after oversized headers");
            reply_ok(&mut server, request.exchange_id);
            server.stop();
        });

        let mut oversized = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        oversized
            .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Fill: ")
            .unwrap();
        oversized.write_all(&vec![b'a'; 4096]).unwrap();
        oversized.write_all(b"\r\n\r\n").unwrap();
        let response = read_response(&mut oversized);
        assert!(
            response.starts_with("HTTP/1.1 431 Request Header Fields Too Large\r\n"),
            "{response}"
        );

        let mut valid = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        valid
            .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let response = read_response(&mut valid);
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        worker.join().unwrap();
    }

    #[test]
    fn oversized_body_receives_413_and_the_server_continues() {
        let port = free_loopback_port();
        let mut wire = bind_wire(port, "/health");
        let body_offset =
            abi::HTTP_SERVER_WIRE_HEADER_SIZE + abi::HTTP_SERVER_BIND_MAX_BODY_BYTES_OFFSET;
        wire[body_offset..body_offset + 8].copy_from_slice(&8u64.to_le_bytes());
        let mut server = bind_from_wire(&wire).unwrap();
        let worker = std::thread::spawn(move || {
            let request = server.next().expect("valid request after oversized body");
            reply_ok(&mut server, request.exchange_id);
            server.stop();
        });

        let mut oversized = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        oversized
            .write_all(
                b"POST /health HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 9\r\n\r\n123456789",
            )
            .unwrap();
        let response = read_response(&mut oversized);
        assert!(
            response.starts_with("HTTP/1.1 413 Payload Too Large\r\n"),
            "{response}"
        );

        let mut valid = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        valid
            .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let response = read_response(&mut valid);
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        worker.join().unwrap();
    }

    #[test]
    fn slow_headers_receive_408_and_the_server_continues() {
        let port = free_loopback_port();
        let mut server =
            bind_from_wire(&bind_wire_with_request_timeout(port, "/health", 50)).unwrap();
        let worker = std::thread::spawn(move || {
            let request = server.next().expect("valid request after slow headers");
            reply_ok(&mut server, request.exchange_id);
            server.stop();
        });

        let mut slow = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        slow.write_all(b"GET /hea").unwrap();
        std::thread::sleep(Duration::from_millis(150));
        let response = read_response(&mut slow);
        assert!(
            response.starts_with("HTTP/1.1 408 Request Timeout\r\n"),
            "{response}"
        );

        let mut valid = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        valid
            .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let response = read_response(&mut valid);
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        worker.join().unwrap();
    }

    #[test]
    fn disconnect_during_the_handler_window_is_reported_and_the_listener_continues() {
        let port = free_loopback_port();
        let mut server = bind_from_wire(&bind_wire(port, "/health")).unwrap();

        let mut aborted = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        aborted
            .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let request = server.next().expect("first request");
        abortive_close(aborted);
        std::thread::sleep(Duration::from_millis(50));
        let error = server
            .reply(
                request.exchange_id,
                &Response {
                    status: 200,
                    headers: Vec::new(),
                    body: b"ok".to_vec(),
                },
            )
            .expect_err("aborted client must reject the reply");
        assert!(matches!(error, ServerError::Io | ServerError::Timeout));

        let worker = std::thread::spawn(move || {
            let request = server.next().expect("listener continues after disconnect");
            reply_ok(&mut server, request.exchange_id);
            server.stop();
        });
        let mut valid = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        valid
            .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let response = read_response(&mut valid);
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        worker.join().unwrap();
    }
}
