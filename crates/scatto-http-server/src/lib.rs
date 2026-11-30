//! Bounded local HTTP server transport for the M4.4 adapter.
//!
//! This crate owns wire decoding and the native listener. It does not expose a
//! Scatto source API and never accepts a managed pointer or GC object.

use std::fmt;
use std::net::{Ipv4Addr, TcpListener};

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
    Closed,
    Protocol,
}

impl ServerError {
    pub const fn completion_status(self) -> u32 {
        match self {
            Self::InvalidOptions | Self::InvalidRoute | Self::DuplicateRoute | Self::Protocol => {
                abi::HTTP_SERVER_COMPLETION_PROTOCOL
            }
            Self::Bind => abi::HTTP_SERVER_COMPLETION_BIND,
            Self::Limit => abi::HTTP_SERVER_COMPLETION_LIMIT,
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
            Self::Closed => "closed",
            Self::Protocol => "protocol error",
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

    pub fn stop(self) {}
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
}
