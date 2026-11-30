//! M4.4 local HTTP server adapter ABI, version 1.
//!
//! The server adapter is optional and independent from the outbound
//! `scatto-net-adapter` ABI. These declarations describe a C boundary only;
//! they do not expose HTTP server operations to Scatto source code.

/// Optional TLS-free native server adapter archive.
pub const HTTP_SERVER_ADAPTER_ARCHIVE_BASENAME: &str = "libscatto_http_server_adapter.a";
/// Server adapter ABI version reported across the C boundary.
pub const HTTP_SERVER_ADAPTER_ABI_VERSION: u64 = 1;
pub const HTTP_SERVER_ADAPTER_ABI_SYMBOL: &str = "scatto_http_server_adapter_abi";
pub const HTTP_SERVER_ADAPTER_SUBMIT_SYMBOL: &str = "scatto_http_server_adapter_submit";
pub const HTTP_SERVER_ADAPTER_CANCEL_SYMBOL: &str = "scatto_http_server_adapter_cancel";

pub const HTTP_SERVER_OP_BIND: u32 = 1;
pub const HTTP_SERVER_OP_NEXT: u32 = 2;
pub const HTTP_SERVER_OP_REPLY: u32 = 3;
pub const HTTP_SERVER_OP_STOP: u32 = 4;

/// Submission outcomes. Rejected submissions never invoke the completion.
pub const HTTP_SERVER_SUBMIT_OK: u32 = 0;
pub const HTTP_SERVER_SUBMIT_LIMIT: u32 = 1;
pub const HTTP_SERVER_SUBMIT_INVALID: u32 = 2;
pub const HTTP_SERVER_SUBMIT_CLOSED: u32 = 3;

/// Exactly one terminal completion is emitted for each accepted submission.
pub const HTTP_SERVER_COMPLETION_OK: u32 = 0;
pub const HTTP_SERVER_COMPLETION_DENIED: u32 = 1;
pub const HTTP_SERVER_COMPLETION_BIND: u32 = 2;
pub const HTTP_SERVER_COMPLETION_LIMIT: u32 = 3;
pub const HTTP_SERVER_COMPLETION_TIMEOUT: u32 = 4;
pub const HTTP_SERVER_COMPLETION_CANCELLED: u32 = 5;
pub const HTTP_SERVER_COMPLETION_IO: u32 = 6;
pub const HTTP_SERVER_COMPLETION_PROTOCOL: u32 = 7;

pub const HTTP_SERVER_METHOD_GET: u32 = 0;
pub const HTTP_SERVER_METHOD_POST: u32 = 1;
pub const HTTP_SERVER_METHOD_PUT: u32 = 2;
pub const HTTP_SERVER_METHOD_PATCH: u32 = 3;
pub const HTTP_SERVER_METHOD_DELETE: u32 = 4;
pub const HTTP_SERVER_METHOD_HEAD: u32 = 5;
pub const HTTP_SERVER_METHOD_OPTIONS: u32 = 6;

pub const HTTP_SERVER_MIN_PORT: u16 = 1024;
pub const HTTP_SERVER_MAX_PORT: u16 = 65_535;
pub const HTTP_SERVER_MAX_ENDPOINTS: usize = 64;
pub const HTTP_SERVER_MAX_ROUTES: usize = 128;
pub const HTTP_SERVER_MAX_PATH_BYTES: usize = 2_048;
pub const HTTP_SERVER_MAX_REQUEST_HEADERS: usize = 64;
pub const HTTP_SERVER_MAX_HEADER_NAME_BYTES: usize = 128;
pub const HTTP_SERVER_MAX_HEADER_VALUE_BYTES: usize = 4_096;
pub const HTTP_SERVER_MAX_RESPONSE_HEADER_BYTES: usize = 16 * 1024;
pub const HTTP_SERVER_MAX_BODY_BYTES: usize = 1024 * 1024;
pub const HTTP_SERVER_MAX_PENDING_OPERATIONS: usize = 64;
pub const HTTP_SERVER_VALUE_OP_DEFAULTS: u32 = 1;
pub const HTTP_SERVER_VALUE_OP_OPTIONS: u32 = 2;
pub const HTTP_SERVER_VALUE_OP_ROUTE: u32 = 3;
pub const HTTP_SERVER_VALUE_OP_HEADER: u32 = 4;
pub const HTTP_SERVER_VALUE_OP_RESPONSE: u32 = 5;
pub const HTTP_SERVER_VALUE_OP_METHOD: u32 = 6;
pub const HTTP_SERVER_VALUE_OP_PATH: u32 = 7;
pub const HTTP_SERVER_VALUE_OP_QUERY: u32 = 8;
pub const HTTP_SERVER_VALUE_OP_HEADERS: u32 = 9;
pub const HTTP_SERVER_VALUE_OP_BODY: u32 = 10;
pub const HTTP_SERVER_VALUE_OP_HEADER_NAME: u32 = 11;
pub const HTTP_SERVER_VALUE_OP_HEADER_VALUE: u32 = 12;
pub const HTTP_SERVER_VALUE_OP_HEADER_VALUES: u32 = 13;
pub const HTTP_SERVER_VALUE_OP_ACTION_REPLY: u32 = 14;
pub const HTTP_SERVER_VALUE_OP_ACTION_STOP: u32 = 15;

pub const HTTP_SERVER_OPTIONS_SIZE: usize = 72;
pub const HTTP_SERVER_OPTIONS_PORT_OFFSET: usize = 0;
pub const HTTP_SERVER_OPTIONS_MAX_CONNECTIONS_OFFSET: usize = 8;
pub const HTTP_SERVER_OPTIONS_MAX_HEADER_BYTES_OFFSET: usize = 16;
pub const HTTP_SERVER_OPTIONS_MAX_BODY_BYTES_OFFSET: usize = 24;
pub const HTTP_SERVER_OPTIONS_MAX_RESPONSE_BYTES_OFFSET: usize = 32;
pub const HTTP_SERVER_OPTIONS_REQUEST_TIMEOUT_OFFSET: usize = 40;
pub const HTTP_SERVER_OPTIONS_WRITE_TIMEOUT_OFFSET: usize = 48;
pub const HTTP_SERVER_OPTIONS_HANDLER_TIMEOUT_OFFSET: usize = 56;
pub const HTTP_SERVER_OPTIONS_SHUTDOWN_TIMEOUT_OFFSET: usize = 64;

pub const HTTP_SERVER_RESULT_SIZE: usize = 16;
pub const HTTP_SERVER_RESULT_TAG_OFFSET: usize = 0;
pub const HTTP_SERVER_RESULT_PAYLOAD_OFFSET: usize = 8;
pub const HTTP_SERVER_RESULT_ERR: u32 = 0;
pub const HTTP_SERVER_RESULT_OK: u32 = 1;

pub const HTTP_SERVER_ROUTE_HEADER_SIZE: usize = 16;
pub const HTTP_SERVER_RESPONSE_HEADER_SIZE: usize = 24;
pub const HTTP_SERVER_REQUEST_HEADER_SIZE: usize = 48;
pub const HTTP_SERVER_ACTION_SIZE: usize = 16;
pub const HTTP_SERVER_ACTION_TAG_OFFSET: usize = 0;
pub const HTTP_SERVER_ACTION_RESPONSE_OFFSET: usize = 8;

pub const NETWORK_LISTEN_COUNT_ENV: &str = "SCATTO_NETWORK_LISTEN_COUNT";
pub const NETWORK_LISTEN_ENDPOINT_ENV_PREFIX: &str = "SCATTO_NETWORK_LISTEN_ENDPOINT_";

/// Parses the only admitted listen authority: canonical IPv4 loopback and a
/// decimal fixed port in the documented hard range.
pub fn parse_loopback_endpoint(value: &str) -> Option<u16> {
    let port = value.strip_prefix("127.0.0.1:")?;
    if port.is_empty()
        || (port.len() > 1 && port.starts_with('0'))
        || !port.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let port = port.parse::<u16>().ok()?;
    (HTTP_SERVER_MIN_PORT..=HTTP_SERVER_MAX_PORT)
        .contains(&port)
        .then_some(port)
}

/// Native completion callback supplied by the runtime.
///
/// `data` is valid only until this callback returns. Length uses `u64` so the
/// ABI does not depend on Rust's `usize`.
pub type HttpServerCompletionFn =
    unsafe extern "C" fn(op_id: u64, generation: u32, status: u32, data: *const u8, length: u64);

/// Copies the operation synchronously. It must not retain `data`.
pub type HttpServerAdapterSubmitFn = unsafe extern "C" fn(
    op_id: u64,
    generation: u32,
    kind: u32,
    server_id: u64,
    exchange_id: u64,
    data: *const u8,
    length: u64,
    completion: Option<HttpServerCompletionFn>,
) -> u32;

pub type HttpServerAdapterCancelFn = unsafe extern "C" fn(op_id: u64, generation: u32);

/// Immutable function table supplied by generated code on the managed thread.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HttpServerAdapterV1 {
    pub abi_version: u64,
    pub submit: Option<HttpServerAdapterSubmitFn>,
    pub cancel: Option<HttpServerAdapterCancelFn>,
}

pub const HTTP_SERVER_WIRE_MAGIC: u32 = 0x3153_4853;
pub const HTTP_SERVER_WIRE_VERSION: u16 = 1;
pub const HTTP_SERVER_WIRE_HEADER_SIZE: usize = 16;
pub const HTTP_SERVER_WIRE_MAGIC_OFFSET: usize = 0;
pub const HTTP_SERVER_WIRE_VERSION_OFFSET: usize = 4;
pub const HTTP_SERVER_WIRE_KIND_OFFSET: usize = 6;
pub const HTTP_SERVER_WIRE_PAYLOAD_LEN_OFFSET: usize = 8;

/// Decoded 16-byte little-endian wire header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpServerWireHeader {
    pub kind: u32,
    pub payload_len: u64,
}

impl HttpServerWireHeader {
    pub const fn encode(self) -> [u8; HTTP_SERVER_WIRE_HEADER_SIZE] {
        let mut bytes = [0u8; HTTP_SERVER_WIRE_HEADER_SIZE];
        write_u32(&mut bytes, 0, HTTP_SERVER_WIRE_MAGIC);
        write_u16(&mut bytes, 4, HTTP_SERVER_WIRE_VERSION);
        write_u16(&mut bytes, 6, self.kind as u16);
        write_u64(&mut bytes, 8, self.payload_len);
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != HTTP_SERVER_WIRE_HEADER_SIZE
            || u32::from_le_bytes(bytes[0..4].try_into().ok()?) != HTTP_SERVER_WIRE_MAGIC
            || u16::from_le_bytes(bytes[4..6].try_into().ok()?) != HTTP_SERVER_WIRE_VERSION
        {
            return None;
        }
        let kind = u32::from(u16::from_le_bytes(bytes[6..8].try_into().ok()?));
        if !matches!(
            kind,
            HTTP_SERVER_OP_BIND | HTTP_SERVER_OP_NEXT | HTTP_SERVER_OP_REPLY | HTTP_SERVER_OP_STOP
        ) {
            return None;
        }
        let payload_len = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
        Some(Self { kind, payload_len })
    }
}

pub const HTTP_SERVER_BIND_PORT_OFFSET: usize = 0;
pub const HTTP_SERVER_BIND_MAX_CONNECTIONS_OFFSET: usize = 4;
pub const HTTP_SERVER_BIND_MAX_HEADER_BYTES_OFFSET: usize = 8;
pub const HTTP_SERVER_BIND_MAX_BODY_BYTES_OFFSET: usize = 16;
pub const HTTP_SERVER_BIND_MAX_RESPONSE_BYTES_OFFSET: usize = 24;
pub const HTTP_SERVER_BIND_REQUEST_TIMEOUT_MS_OFFSET: usize = 32;
pub const HTTP_SERVER_BIND_WRITE_TIMEOUT_MS_OFFSET: usize = 40;
pub const HTTP_SERVER_BIND_HANDLER_TIMEOUT_MS_OFFSET: usize = 48;
pub const HTTP_SERVER_BIND_SHUTDOWN_TIMEOUT_MS_OFFSET: usize = 56;
pub const HTTP_SERVER_BIND_ROUTE_COUNT_OFFSET: usize = 64;
pub const HTTP_SERVER_BIND_RESERVED_OFFSET: usize = 68;
pub const HTTP_SERVER_BIND_ROUTES_OFFSET: usize = 72;
pub const HTTP_SERVER_BIND_RESULT_SIZE: usize = 8;

pub const HTTP_SERVER_ROUTE_RECORD_SIZE: usize = 16;
pub const HTTP_SERVER_ROUTE_METHOD_OFFSET: usize = 0;
pub const HTTP_SERVER_ROUTE_PATH_LEN_OFFSET: usize = 4;
pub const HTTP_SERVER_ROUTE_ID_OFFSET: usize = 8;

pub const HTTP_SERVER_NEXT_METHOD_OFFSET: usize = 0;
pub const HTTP_SERVER_NEXT_RESERVED_OFFSET: usize = 4;
pub const HTTP_SERVER_NEXT_ROUTE_ID_OFFSET: usize = 8;
pub const HTTP_SERVER_NEXT_EXCHANGE_ID_OFFSET: usize = 16;
pub const HTTP_SERVER_NEXT_PATH_LEN_OFFSET: usize = 24;
pub const HTTP_SERVER_NEXT_QUERY_LEN_OFFSET: usize = 28;
pub const HTTP_SERVER_NEXT_HEADER_COUNT_OFFSET: usize = 32;
pub const HTTP_SERVER_NEXT_RESERVED2_OFFSET: usize = 36;
pub const HTTP_SERVER_NEXT_BODY_LEN_OFFSET: usize = 40;
pub const HTTP_SERVER_NEXT_VARIABLE_OFFSET: usize = 48;

pub const HTTP_SERVER_HEADER_RECORD_SIZE: usize = 8;
pub const HTTP_SERVER_HEADER_NAME_LEN_OFFSET: usize = 0;
pub const HTTP_SERVER_HEADER_VALUE_LEN_OFFSET: usize = 4;

pub const HTTP_SERVER_REPLY_EXCHANGE_ID_OFFSET: usize = 0;
pub const HTTP_SERVER_REPLY_STATUS_OFFSET: usize = 8;
pub const HTTP_SERVER_REPLY_RESERVED_OFFSET: usize = 10;
pub const HTTP_SERVER_REPLY_HEADER_COUNT_OFFSET: usize = 12;
pub const HTTP_SERVER_REPLY_BODY_LEN_OFFSET: usize = 16;
pub const HTTP_SERVER_REPLY_VARIABLE_OFFSET: usize = 24;

const fn write_u16(bytes: &mut [u8], offset: usize, value: u16) {
    let encoded = value.to_le_bytes();
    bytes[offset] = encoded[0];
    bytes[offset + 1] = encoded[1];
}

const fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
    let encoded = value.to_le_bytes();
    let mut index = 0;
    while index < encoded.len() {
        bytes[offset + index] = encoded[index];
        index += 1;
    }
}

const fn write_u64(bytes: &mut [u8], offset: usize, value: u64) {
    let encoded = value.to_le_bytes();
    let mut index = 0;
    while index < encoded.len() {
        bytes[offset + index] = encoded[index];
        index += 1;
    }
}

#[cfg(test)]
mod tests {
    use std::mem::{align_of, offset_of, size_of};

    use super::*;

    #[test]
    fn adapter_table_is_a_stable_c_layout() {
        assert_eq!(size_of::<HttpServerAdapterV1>(), 24);
        assert_eq!(align_of::<HttpServerAdapterV1>(), 8);
        assert_eq!(offset_of!(HttpServerAdapterV1, abi_version), 0);
        assert_eq!(offset_of!(HttpServerAdapterV1, submit), 8);
        assert_eq!(offset_of!(HttpServerAdapterV1, cancel), 16);
    }

    #[test]
    fn wire_header_has_a_golden_little_endian_fixture() {
        let header = HttpServerWireHeader {
            kind: HTTP_SERVER_OP_NEXT,
            payload_len: 0x0102_0304_0506_0708,
        };
        let bytes = header.encode();

        assert_eq!(
            bytes,
            [
                0x53, 0x48, 0x53, 0x31, 0x01, 0x00, 0x02, 0x00, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03,
                0x02, 0x01,
            ]
        );
        assert_eq!(HttpServerWireHeader::decode(&bytes), Some(header));
    }

    #[test]
    fn wire_header_rejects_wrong_magic_version_kind_and_length() {
        let valid = HttpServerWireHeader {
            kind: HTTP_SERVER_OP_BIND,
            payload_len: 72,
        }
        .encode();

        let mut wrong_magic = valid;
        wrong_magic[0] ^= 0xff;
        assert_eq!(HttpServerWireHeader::decode(&wrong_magic), None);

        let mut wrong_version = valid;
        wrong_version[4] = 2;
        assert_eq!(HttpServerWireHeader::decode(&wrong_version), None);

        let mut wrong_kind = valid;
        wrong_kind[6] = 0xff;
        assert_eq!(HttpServerWireHeader::decode(&wrong_kind), None);

        assert_eq!(HttpServerWireHeader::decode(&valid[..15]), None);
    }

    #[test]
    fn listen_endpoint_parser_accepts_only_canonical_loopback_ports() {
        assert_eq!(parse_loopback_endpoint("127.0.0.1:1024"), Some(1024));
        assert_eq!(parse_loopback_endpoint("127.0.0.1:65535"), Some(65_535));
        for invalid in [
            "localhost:8080",
            "0.0.0.0:8080",
            "127.0.0.1:80",
            "127.0.0.1:01024",
            "127.0.0.1:65536",
            "127.0.0.1:-1",
            "127.0.0.1:8080/path",
            " 127.0.0.1:8080",
        ] {
            assert_eq!(parse_loopback_endpoint(invalid), None, "{invalid}");
        }
    }
}
