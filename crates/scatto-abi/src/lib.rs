pub mod compress;
pub mod http_server;
pub mod json;
pub mod json_decode;
pub mod json_service;
pub mod process_bridge;
pub mod sqlite;

pub const ABI_VERSION: &str = "0.63.0";

/// Opt-in network adapter archive resolved beside the compiler when a checked
/// program uses the `Network` effect (ADR 0067, packaging option 2). The base
/// `libscatto_runtime.a` stays TLS-free.
pub const NET_ADAPTER_ARCHIVE_BASENAME: &str = "libscatto_net_adapter.a";
/// Adapter ABI version reported by the adapter's `scatto_net_adapter_abi`.
///
/// Adapter-owned symbols use the `scatto_net_` prefix and are deliberately
/// excluded from [`ALL_RUNTIME_SYMBOLS`], which inventories the base runtime.
pub const NET_ADAPTER_ABI_VERSION: u64 = 6;
pub const NET_ADAPTER_SUBMIT_REQUEST_SYMBOL: &str = "scatto_net_adapter_submit_request";
pub const NET_ADAPTER_SESSION_OPEN_SYMBOL: &str = "scatto_net_adapter_session_open";
pub const NET_ADAPTER_SESSION_CLOSE_SYMBOL: &str = "scatto_net_adapter_session_close";
pub const NET_ADAPTER_COOKIE_STATE_SYMBOL: &str = "scatto_net_adapter_cookie_state";
pub const NET_ADAPTER_STREAM_NEXT_SYMBOL: &str = "scatto_net_adapter_stream_next";
pub const NET_ADAPTER_STREAM_CLOSE_SYMBOL: &str = "scatto_net_adapter_stream_close";

pub const ENTRYPOINT_SYMBOL: &str = "main";
pub const RUNTIME_CONSOLE_PRINT_I64_SYMBOL: &str = "scatto_rt_console_print_i64";
pub const RUNTIME_TEST_ASSERT_EQ_I64_SYMBOL: &str = "scatto_rt_test_assert_eq_i64";
pub const RUNTIME_TEST_ASSERT_BOOL_SYMBOL: &str = "scatto_rt_test_assert_bool";
pub const RUNTIME_TRAP_SYMBOL: &str = "scatto_rt_trap";
pub const RUNTIME_INT_ADD_SYMBOL: &str = "scatto_rt_int_add";
pub const RUNTIME_INT_SUB_SYMBOL: &str = "scatto_rt_int_sub";
pub const RUNTIME_INT_MUL_SYMBOL: &str = "scatto_rt_int_mul";
pub const RUNTIME_INT_DIV_SYMBOL: &str = "scatto_rt_int_div";
pub const RUNTIME_INT_REM_SYMBOL: &str = "scatto_rt_int_rem";
pub const RUNTIME_INT_NEG_SYMBOL: &str = "scatto_rt_int_neg";
pub const RUNTIME_COPY_BYTES_SYMBOL: &str = "scatto_rt_copy_bytes";
pub const RUNTIME_ROOTS_PUSH_SYMBOL: &str = "scatto_rt_roots_push";
pub const RUNTIME_ROOTS_POP_SYMBOL: &str = "scatto_rt_roots_pop";
pub const RUNTIME_SQLITE_CALL_SYMBOL: &str = "scatto_rt_sqlite_call";
pub const RUNTIME_COMPRESS_CALL_SYMBOL: &str = "scatto_rt_compress_call";
pub const RUNTIME_SQL_VALUE_CALL_SYMBOL: &str = "scatto_rt_sql_value_call";
pub const RUNTIME_ALLOC_SYMBOL: &str = "scatto_rt_alloc";
pub const RUNTIME_STRING_NEW_SYMBOL: &str = "scatto_rt_string_new";
pub const RUNTIME_BYTES_NEW_SYMBOL: &str = "scatto_rt_bytes_new";
pub const RUNTIME_STRING_LEN_SYMBOL: &str = "scatto_rt_string_len";
pub const RUNTIME_TEXT_EQUAL_SYMBOL: &str = "scatto_rt_text_equal";
pub const RUNTIME_TEXT_CHAR_COUNT_SYMBOL: &str = "scatto_rt_text_char_count";
pub const RUNTIME_TEXT_FROM_UTF8_SYMBOL: &str = "scatto_rt_text_from_utf8";
pub const RUNTIME_TEXT_DECODE_SYMBOL: &str = "scatto_rt_text_decode";
pub const RUNTIME_TEXT_DECODE_HTTP_SYMBOL: &str = "scatto_rt_text_decode_http";
pub const RUNTIME_TEXT_DECODE_HTML_SYMBOL: &str = "scatto_rt_text_decode_html";
pub const RUNTIME_TOML_PARSE_SYMBOL: &str = "scatto_rt_toml_parse";
pub const RUNTIME_TOML_GET_SYMBOL: &str = "scatto_rt_toml_get";
pub const RUNTIME_TOML_APPLY_SCHEMA_SYMBOL: &str = "scatto_rt_toml_apply_schema";
pub const OBJECT_KIND_TOML: u16 = 8;
pub const TOML_GET_STRING: u64 = 1;
pub const TOML_GET_INT: u64 = 2;
pub const TOML_GET_BOOL: u64 = 3;
pub const TOML_ERROR_SYNTAX: u32 = 0;
pub const TOML_ERROR_LIMIT: u32 = 1;
pub const TOML_ERROR_INVALID_PATH: u32 = 2;
pub const TOML_ERROR_MISSING: u32 = 3;
pub const TOML_ERROR_WRONG_TYPE: u32 = 4;
pub const TOML_SCHEMA_ERROR_SYNTAX: u32 = 0;
pub const TOML_SCHEMA_ERROR_INVALID_SCHEMA: u32 = 1;
pub const TOML_SCHEMA_ERROR_MISSING: u32 = 2;
pub const TOML_SCHEMA_ERROR_WRONG_TYPE: u32 = 3;
pub const TOML_SCHEMA_ERROR_UNKNOWN_FIELD: u32 = 4;
pub const TOML_SCHEMA_ERROR_LIMIT: u32 = 5;
pub const CHARSET_ERROR_UNKNOWN_ENCODING: u32 = 0;
pub const CHARSET_ERROR_INVALID_SEQUENCE: u32 = 1;
pub const CHARSET_ERROR_LIMIT: u32 = 2;
pub const RUNTIME_TEXT_TO_UTF8_SYMBOL: &str = "scatto_rt_text_to_utf8";
pub const RUNTIME_TEXT_SLICE_SYMBOL: &str = "scatto_rt_text_slice";
pub const RUNTIME_CONSOLE_PRINT_STRING_SYMBOL: &str = "scatto_rt_console_print_string";
pub const RUNTIME_ARRAY_EMPTY_SYMBOL: &str = "scatto_rt_array_empty";
pub const RUNTIME_ARRAY_LEN_SYMBOL: &str = "scatto_rt_array_len";
/// Internal fast path for Release codegen with a rooted, statically typed array.
pub const RUNTIME_ARRAY_LEN_TRUSTED_SYMBOL: &str = "scatto_rt_array_len_trusted";
pub const RUNTIME_ARRAY_GET_SYMBOL: &str = "scatto_rt_array_get";
/// Internal fast path for Release codegen with a rooted, statically typed array.
pub const RUNTIME_ARRAY_GET_TRUSTED_SYMBOL: &str = "scatto_rt_array_get_trusted";
pub const RUNTIME_ARRAY_PUSH_SYMBOL: &str = "scatto_rt_array_push";
/// Internal fast path emitted only when MIR proves a fresh local scalar array
/// is appended at one loop site without observable aliases.
pub const RUNTIME_ARRAY_PUSH_UNIQUE_SYMBOL: &str = "scatto_rt_array_push_unique";
pub const RUNTIME_ARRAY_CONCAT_SYMBOL: &str = "scatto_rt_array_concat";
pub const RUNTIME_ARRAY_REVERSE_SYMBOL: &str = "scatto_rt_array_reverse";
pub const RUNTIME_ARRAY_SLICE_SYMBOL: &str = "scatto_rt_array_slice";
pub const RUNTIME_ARRAY_SET_SYMBOL: &str = "scatto_rt_array_set";
/// Internal fast path emitted only when MIR proves a fresh local array chain unique.
pub const RUNTIME_ARRAY_SET_UNIQUE_SYMBOL: &str = "scatto_rt_array_set_unique";
pub const RUNTIME_MAP_EMPTY_SYMBOL: &str = "scatto_rt_map_empty";
pub const RUNTIME_MAP_GET_SYMBOL: &str = "scatto_rt_map_get";
/// Internal fast path for Release codegen with a rooted map and unmanaged key.
pub const RUNTIME_MAP_GET_TRUSTED_SYMBOL: &str = "scatto_rt_map_get_trusted";
pub const RUNTIME_MAP_INSERT_SYMBOL: &str = "scatto_rt_map_insert";
/// Internal fast path emitted only when MIR proves the source Map is unique.
pub const RUNTIME_MAP_INSERT_UNIQUE_SYMBOL: &str = "scatto_rt_map_insert_unique";
pub const RUNTIME_MAP_LEN_SYMBOL: &str = "scatto_rt_map_len";
pub const RUNTIME_MAP_KEYS_SYMBOL: &str = "scatto_rt_map_keys";
pub const RUNTIME_MAP_VALUES_SYMBOL: &str = "scatto_rt_map_values";
pub const RUNTIME_MAP_ENTRIES_SYMBOL: &str = "scatto_rt_map_entries";
pub const RUNTIME_MAP_ENTRY_AT_SYMBOL: &str = "scatto_rt_map_entry_at";
pub const RUNTIME_MAP_REMOVE_SYMBOL: &str = "scatto_rt_map_remove";
pub const RUNTIME_FS_OPEN_SYMBOL: &str = "scatto_rt_fs_open";
pub const RUNTIME_FS_READ_SYMBOL: &str = "scatto_rt_fs_read";
pub const RUNTIME_FS_READ_CHUNK_SYMBOL: &str = "scatto_rt_fs_read_chunk";
pub const RUNTIME_FS_CLOSE_READ_SYMBOL: &str = "scatto_rt_fs_close_read";
pub const RUNTIME_FS_WRITE_ATOMIC_SYMBOL: &str = "scatto_rt_fs_write_atomic";
pub const RUNTIME_ENV_GET_SYMBOL: &str = "scatto_rt_env_get";
pub const RUNTIME_ENV_ARGS_SYMBOL: &str = "scatto_rt_env_args";
pub const RUNTIME_PATH_NORMALIZE_SYMBOL: &str = "scatto_rt_path_normalize";
pub const RUNTIME_PATH_JOIN_SYMBOL: &str = "scatto_rt_path_join";
pub const RUNTIME_PATH_PARENT_SYMBOL: &str = "scatto_rt_path_parent";
pub const RUNTIME_PATH_FILE_NAME_SYMBOL: &str = "scatto_rt_path_file_name";
pub const RUNTIME_PATH_EXTENSION_SYMBOL: &str = "scatto_rt_path_extension";
pub const RUNTIME_PATH_STEM_SYMBOL: &str = "scatto_rt_path_stem";
pub const RUNTIME_PATH_IS_ABSOLUTE_SYMBOL: &str = "scatto_rt_path_is_absolute";
pub const RUNTIME_RANDOM_SECURE_BYTES_SYMBOL: &str = "scatto_rt_random_secure_bytes";
pub const RUNTIME_REACTOR_POST_SYMBOL: &str = "scatto_rt_reactor_post";
pub const RUNTIME_REACTOR_DRAIN_SYMBOL: &str = "scatto_rt_reactor_drain";
pub const RUNTIME_HTTP_DEFAULTS_SYMBOL: &str = "scatto_rt_http_defaults";
pub const RUNTIME_HTTP_OPTIONS_SYMBOL: &str = "scatto_rt_http_options";
pub const RUNTIME_HTTP_HEADER_SYMBOL: &str = "scatto_rt_http_header";
pub const RUNTIME_HTTP_WITH_HEADER_SYMBOL: &str = "scatto_rt_http_with_header";
pub const RUNTIME_HTTP_SESSION_OPTIONS_SYMBOL: &str = "scatto_rt_http_session_options";
pub const RUNTIME_HTTP_WITH_REDIRECT_ORIGIN_SYMBOL: &str = "scatto_rt_http_with_redirect_origin";
pub const RUNTIME_HTTP_SESSION_SYMBOL: &str = "scatto_rt_http_session";
pub const RUNTIME_HTTP_REQUEST_TASK_SYMBOL: &str = "scatto_rt_http_request_task";
pub const RUNTIME_HTTP_SESSION_CLOSE_SYMBOL: &str = "scatto_rt_http_session_close";
pub const RUNTIME_HTTP_STREAM_NEXT_TASK_SYMBOL: &str = "scatto_rt_http_stream_next_task";
pub const RUNTIME_HTTP_STREAM_STATUS_SYMBOL: &str = "scatto_rt_http_stream_status";
pub const RUNTIME_HTTP_STREAM_HEADER_VALUES_SYMBOL: &str = "scatto_rt_http_stream_header_values";
pub const RUNTIME_HTTP_STREAM_CLOSE_SYMBOL: &str = "scatto_rt_http_stream_close";
pub const RUNTIME_HTTP_RESPONSE_STATUS_SYMBOL: &str = "scatto_rt_http_response_status";
pub const RUNTIME_HTTP_RESPONSE_HEADER_VALUES_SYMBOL: &str =
    "scatto_rt_http_response_header_values";
pub const RUNTIME_HTTP_VALUE_SYMBOL: &str = "scatto_rt_http_value";
pub const RUNTIME_HTTP_BODY_TASK_SYMBOL: &str = "scatto_rt_http_body_task";
pub const RUNTIME_HTTP_CLOSE_SYMBOL: &str = "scatto_rt_http_close";
pub const RUNTIME_HTTP_COMPLETE_SYMBOL: &str = "scatto_rt_http_complete";
pub const RUNTIME_HTTP_SERVER_VALUE_SYMBOL: &str = "scatto_rt_http_server_value";
pub const RUNTIME_HTTP_SERVER_START_TASK_SYMBOL: &str = "scatto_rt_http_server_start_task";
pub const RUNTIME_HTTP_SERVER_STOP_TASK_SYMBOL: &str = "scatto_rt_http_server_stop_task";
pub const RUNTIME_HTTP_SERVER_RUN_TASK_SYMBOL: &str = "scatto_rt_http_server_run_task";
pub const RUNTIME_HTTP_SERVER_COMPLETE_SYMBOL: &str = "scatto_rt_http_server_complete";
pub const RUNTIME_JSON_PARSE_SYMBOL: &str = "scatto_rt_json_parse";
pub const RUNTIME_JSON_BUILD_SYMBOL: &str = "scatto_rt_json_build";
pub const RUNTIME_JSON_DECODE_SYMBOL: &str = "scatto_rt_json_decode";
pub const RUNTIME_JSON_ENCODE_SYMBOL: &str = "scatto_rt_json_encode";
pub const RUNTIME_JSON_DECODE_SERVICE_SYMBOL: &str = "scatto_rt_json_decode_service";
pub const RUNTIME_JSON_ENCODE_SERVICE_SYMBOL: &str = "scatto_rt_json_encode_service";
pub const RUNTIME_JSON_STRINGIFY_SYMBOL: &str = "scatto_rt_json_stringify";
pub const RUNTIME_JSON_FIELD_SYMBOL: &str = "scatto_rt_json_field";
pub const RUNTIME_JSON_HAS_FIELD_SYMBOL: &str = "scatto_rt_json_has_field";
pub const RUNTIME_JSON_ARRAY_LEN_SYMBOL: &str = "scatto_rt_json_array_len";
pub const RUNTIME_JSON_OBJECT_LEN_SYMBOL: &str = "scatto_rt_json_object_len";
pub const RUNTIME_JSON_OBJECT_KEYS_SYMBOL: &str = "scatto_rt_json_object_keys";
pub const RUNTIME_JSON_ARRAY_GET_SYMBOL: &str = "scatto_rt_json_array_get";
pub const RUNTIME_JSON_AS_BOOL_SYMBOL: &str = "scatto_rt_json_as_bool";
pub const RUNTIME_JSON_AS_FLOAT_SYMBOL: &str = "scatto_rt_json_as_float";
pub const RUNTIME_JSON_IS_NULL_SYMBOL: &str = "scatto_rt_json_is_null";
pub const RUNTIME_JSON_AS_STRING_SYMBOL: &str = "scatto_rt_json_as_string";
pub const RUNTIME_JSON_AS_INT_SYMBOL: &str = "scatto_rt_json_as_int";
pub const RUNTIME_HTML_PARSE_SYMBOL: &str = "scatto_rt_html_parse";
pub const RUNTIME_HTML_SELECT_SYMBOL: &str = "scatto_rt_html_select";
pub const RUNTIME_HTML_TEXT_SYMBOL: &str = "scatto_rt_html_text";
pub const RUNTIME_REGEX_COMPILE_SYMBOL: &str = "scatto_rt_regex_compile";
pub const RUNTIME_REGEX_IS_MATCH_SYMBOL: &str = "scatto_rt_regex_is_match";
pub const RUNTIME_REGEX_FIND_SYMBOL: &str = "scatto_rt_regex_find";
pub const RUNTIME_REGEX_REPLACE_ALL_SYMBOL: &str = "scatto_rt_regex_replace_all";
pub const RUNTIME_HTML_ATTRIBUTE_SYMBOL: &str = "scatto_rt_html_attribute";
pub const RUNTIME_TIME_MONOTONIC_MS_SYMBOL: &str = "scatto_rt_time_monotonic_ms";
pub const RUNTIME_TIME_UNIX_MS_SYMBOL: &str = "scatto_rt_time_unix_ms";
pub const RUNTIME_TIME_SLEEP_SYMBOL: &str = "scatto_rt_time_sleep";
pub const RUNTIME_PROCESS_CALL_SYMBOL: &str = "scatto_rt_process_call";
pub const FS_READ_ROOT_COUNT_ENV: &str = "SCATTO_FS_READ_ROOT_COUNT";
pub const FS_READ_ROOT_ENV_PREFIX: &str = "SCATTO_FS_READ_ROOT_";
pub const MAX_FS_READ_ROOTS: usize = 64;
pub const FS_WRITE_ROOT_COUNT_ENV: &str = "SCATTO_FS_WRITE_ROOT_COUNT";
pub const FS_WRITE_ROOT_ENV_PREFIX: &str = "SCATTO_FS_WRITE_ROOT_";
pub const MAX_FS_WRITE_ROOTS: usize = 64;
pub const ENV_ACCESS_COUNT_ENV: &str = "SCATTO_ENV_ACCESS_COUNT";
pub const ENV_ACCESS_NAME_ENV_PREFIX: &str = "SCATTO_ENV_ACCESS_NAME_";
pub const ENV_ACCESS_VALUE_ENV_PREFIX: &str = "SCATTO_ENV_ACCESS_VALUE_";
pub const MAX_ENV_ACCESS_ENTRIES: usize = 64;
pub const ENV_ARGS_ALLOWED_ENV: &str = "SCATTO_ENV_ARGS_ALLOWED";
pub const MAX_ENV_ARGUMENTS: usize = 4_096;
pub const MAX_ENV_ARGS_BYTES: usize = 64 * 1024 * 1024;
pub const RUNTIME_GC_COLLECT_SYMBOL: &str = "scatto_rt_gc_collect";
pub const RUNTIME_GC_STRESS_SYMBOL: &str = "scatto_rt_gc_stress";
pub const RUNTIME_GC_LIVE_BYTES_SYMBOL: &str = "scatto_rt_gc_live_bytes";
pub const RUNTIME_TASK_NEW_SYMBOL: &str = "scatto_rt_task_new";
pub const RUNTIME_TASK_AWAIT_SYMBOL: &str = "scatto_rt_task_await";
pub const RUNTIME_TASK_AWAIT_INTO_SYMBOL: &str = "scatto_rt_task_await_into";
pub const RUNTIME_TASK_CHECKPOINT_SYMBOL: &str = "scatto_rt_task_checkpoint";
pub const RUNTIME_TASK_CANCEL_SYMBOL: &str = "scatto_rt_task_cancel";
pub const RUNTIME_TASK_JOIN_SYMBOL: &str = "scatto_rt_task_join";
pub const TASK_STATUS_READY: i32 = 0;
pub const TASK_STATUS_PENDING: i32 = 1;
pub const TASK_STATUS_YIELD: i32 = 2;
pub const TASK_STATUS_FAILURE: i32 = 3;
pub const TASK_STATUS_CANCELLED: i32 = 5;
pub const TASK_CHECKPOINT_CONTINUE: i32 = 0;
pub const TASK_CHECKPOINT_YIELD: i32 = 1;
pub const TASK_CHECKPOINT_CANCELLED: i32 = 2;
pub const TASK_RESUME_DONE: u32 = u32::MAX;
pub const TASK_RESUME_REASON_AWAIT: u32 = 1;
pub const TASK_RESUME_REASON_BUDGET: u32 = 2;
pub const TASK_RESUME_REASON_CANCEL: u32 = 3;
pub const TASK_JOIN_SPEC_MAGIC: u64 = 0x5343_4154_544f_4a31;
pub const TASK_JOIN_SPEC_VERSION: u64 = 1;
pub const TASK_JOIN_MODE_JOIN2: u64 = 0;
pub const TASK_JOIN_MODE_TRY_JOIN2: u64 = 1;
pub const TASK_JOIN_MODE_TIMEOUT: u64 = 2;
pub const TASK_JOIN_READY: i32 = 0;
pub const TASK_JOIN_CANCELLED: i32 = 1;
pub const TASK_JOIN_TIMEOUT: i32 = 2;
pub const TASK_JOIN_INVALID_TIMEOUT: i32 = 3;
pub const TASK_JOIN_LIMIT: i32 = 4;
pub const TASK_JOIN_APP_ERROR: i32 = 5;
pub const TASK_JOIN_FAILURE: i32 = 6;
pub const TASK_ERROR_CANCELLED: u32 = 0;
pub const TASK_ERROR_TIMEOUT: u32 = 1;
pub const TASK_ERROR_INVALID_TIMEOUT: u32 = 2;
pub const TASK_ERROR_LIMIT: u32 = 3;
pub const RUNTIME_ARCHIVE_BASENAME: &str = "libscatto_runtime.a";

/// `RequestOptions` managed-bytes payload version 2.
pub const HTTP_OPTIONS_SIZE: usize = 32;
pub const HTTP_OPTIONS_TIMEOUT_OFFSET: usize = 0;
pub const HTTP_OPTIONS_REDIRECTS_OFFSET: usize = 8;
pub const HTTP_OPTIONS_BODY_LIMIT_OFFSET: usize = 12;
pub const HTTP_OPTIONS_FORMAT_OFFSET: usize = 16;
pub const HTTP_OPTIONS_FLAGS_OFFSET: usize = 20;
pub const HTTP_OPTIONS_HEADER_COUNT_OFFSET: usize = 24;
pub const HTTP_OPTIONS_FORMAT_VERSION: u32 = 2;
pub const HTTP_OPTIONS_VALID: u32 = 0;
pub const HTTP_OPTIONS_INVALID: u32 = 1;
/// `SessionOptions` managed-bytes payload version 1.
///
/// The header is 32 bytes; each redirect origin is stored as a little-endian
/// `u16` byte length followed by the canonical `https://host[:port]` bytes.
pub const HTTP_SESSION_OPTIONS_SIZE: usize = 32;
pub const HTTP_SESSION_OPTIONS_FORMAT_OFFSET: usize = 0;
pub const HTTP_SESSION_OPTIONS_FLAGS_OFFSET: usize = 4;
pub const HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_OFFSET: usize = 8;
pub const HTTP_SESSION_OPTIONS_MAX_IDLE_CONNECTIONS_PER_HOST_OFFSET: usize = 12;
pub const HTTP_SESSION_OPTIONS_MAX_IDLE_AGE_OFFSET: usize = 16;
pub const HTTP_SESSION_OPTIONS_COOKIE_JAR_OFFSET: usize = 20;
pub const HTTP_SESSION_OPTIONS_ORIGIN_COUNT_OFFSET: usize = 24;
pub const HTTP_SESSION_OPTIONS_RESERVED_OFFSET: usize = 28;
pub const HTTP_SESSION_OPTIONS_FORMAT_VERSION: u32 = 1;
pub const HTTP_SESSION_OPTIONS_VALID: u32 = 0;
pub const HTTP_SESSION_OPTIONS_INVALID: u32 = 1;
pub const HTTP_SESSION_DEFAULT_MAX_IDLE_CONNECTIONS: u32 = 10;
pub const HTTP_SESSION_DEFAULT_MAX_IDLE_CONNECTIONS_PER_HOST: u32 = 3;
pub const HTTP_SESSION_DEFAULT_MAX_IDLE_AGE_MS: u32 = 15_000;
pub const HTTP_SESSION_MAX_IDLE_CONNECTIONS_CAP: u32 = 64;
pub const HTTP_SESSION_MAX_IDLE_CONNECTIONS_PER_HOST_CAP: u32 = 16;
pub const HTTP_SESSION_MIN_MAX_IDLE_AGE_MS: u32 = 1_000;
pub const HTTP_SESSION_MAX_MAX_IDLE_AGE_MS: u32 = 300_000;
pub const HTTP_SESSION_MAX_REDIRECT_ORIGINS: usize = 32;
pub const HTTP_SESSION_MAX_ORIGIN_BYTES: usize = 2 * 1024;
pub const HTTP_SESSION_MAX_PAYLOAD_BYTES: usize = HTTP_SESSION_OPTIONS_SIZE
    + HTTP_SESSION_MAX_REDIRECT_ORIGINS * (2 + HTTP_SESSION_MAX_ORIGIN_BYTES);
/// Bound for simultaneously live affine HTTP session handles in one process.
pub const HTTP_MAX_SESSIONS: usize = 4_096;
/// Total live streams across all sessions in one process (D141).
pub const HTTP_MAX_STREAMS: usize = 64;
/// Live streams admitted in one HTTP session (ADR 0090/D126).
pub const HTTP_MAX_STREAMS_PER_SESSION: usize = 64;
pub const HTTP_MAX_STREAM_CHUNK_BYTES: usize = 1024 * 1024;
pub const HTTP_MAX_SESSION_COOKIES: usize = 300;
pub const HTTP_MAX_SESSION_COOKIE_BYTES: usize = 256 * 1024;
pub const HTTP_MAX_COOKIE_SNAPSHOT_BYTES: usize = 512 * 1024;
pub const HTTP_MAX_SESSION_COOKIE_HEADER_BYTES: usize = 8 * 1024;
pub const HTTP_MAX_REQUEST_HEADERS: usize = 64;
pub const HTTP_MAX_HEADER_NAME_BYTES: usize = 128;
pub const HTTP_MAX_HEADER_VALUE_BYTES: usize = 4_096;
pub const HTTP_MAX_HEADER_TOTAL_BYTES: usize = 16 * 1024;
pub const HTTP_MAX_RESPONSE_HEADERS: usize = HTTP_MAX_REQUEST_HEADERS;
pub const HTTP_MAX_RESPONSE_HEADER_NAME_BYTES: usize = HTTP_MAX_HEADER_NAME_BYTES;
pub const HTTP_MAX_RESPONSE_HEADER_VALUE_BYTES: usize = HTTP_MAX_HEADER_VALUE_BYTES;
pub const HTTP_MAX_RESPONSE_HEADER_TOTAL_BYTES: usize = HTTP_MAX_HEADER_TOTAL_BYTES;
pub const HTTP_DEFAULT_TIMEOUT_MS: u64 = 30_000;
pub const HTTP_DEFAULT_MAX_REDIRECTS: u32 = 5;
pub const HTTP_DEFAULT_MAX_BODY_BYTES: u32 = 8 * 1024 * 1024;
pub const HTTP_MAX_URL_BYTES: usize = 8 * 1024;
pub const HTTP_MAX_BODY_BYTES: usize = 64 * 1024 * 1024;
pub const HTTP_MAX_UPLOAD_BYTES: usize = 1024 * 1024;
pub const HTTP_MAX_PENDING_UPLOAD_BYTES: usize = 16 * HTTP_MAX_UPLOAD_BYTES;
pub const HTTP_MAX_FORM_FIELDS: usize = 256;

pub const HTTP_VALUE_RESPONSE_URL: u32 = 1;
pub const HTTP_VALUE_STREAM_URL: u32 = 2;
pub const HTTP_VALUE_RESOLVE_URL: u32 = 3;
pub const HTTP_VALUE_FORM_ENCODE: u32 = 4;
pub const HTTP_VALUE_WITH_QUERY: u32 = 5;
pub const HTTP_VALUE_COOKIE_SNAPSHOT: u32 = 6;
pub const HTTP_VALUE_RESTORE_COOKIES: u32 = 7;

/// Method tags shared by the client and the local HTTP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum HttpMethod {
    Get = http_server::HTTP_SERVER_METHOD_GET,
    Post = http_server::HTTP_SERVER_METHOD_POST,
    Put = http_server::HTTP_SERVER_METHOD_PUT,
    Patch = http_server::HTTP_SERVER_METHOD_PATCH,
    Delete = http_server::HTTP_SERVER_METHOD_DELETE,
    Head = http_server::HTTP_SERVER_METHOD_HEAD,
    Options = http_server::HTTP_SERVER_METHOD_OPTIONS,
}

impl HttpMethod {
    pub const fn from_tag(tag: u32) -> Option<Self> {
        match tag {
            http_server::HTTP_SERVER_METHOD_GET => Some(Self::Get),
            http_server::HTTP_SERVER_METHOD_POST => Some(Self::Post),
            http_server::HTTP_SERVER_METHOD_PUT => Some(Self::Put),
            http_server::HTTP_SERVER_METHOD_PATCH => Some(Self::Patch),
            http_server::HTTP_SERVER_METHOD_DELETE => Some(Self::Delete),
            http_server::HTTP_SERVER_METHOD_HEAD => Some(Self::Head),
            http_server::HTTP_SERVER_METHOD_OPTIONS => Some(Self::Options),
            _ => None,
        }
    }

    pub const fn accepts_body(self) -> bool {
        !matches!(self, Self::Get | Self::Head)
    }

    pub const fn is_safe(self) -> bool {
        matches!(self, Self::Get | Self::Head | Self::Options)
    }
}

pub type HttpComplete = unsafe extern "C" fn(u64, u32, u32, *const u8, usize) -> i32;
pub type HttpRequestLive = extern "C" fn(u64) -> bool;

/// Borrowed submission. The adapter copies the byte ranges before returning.
/// A zero session denotes a one-shot request. A nonzero stream requires a
/// session and opens an isolated response reader instead of buffering it.
#[repr(C)]
pub struct HttpSubmit {
    pub session: u64,
    pub stream: u64,
    pub request: u64,
    pub method: u32,
    pub url: *const u8,
    pub url_len: usize,
    pub body: *const u8,
    pub body_len: usize,
    pub timeout_ms: u64,
    pub max_redirects: u32,
    pub max_body_bytes: usize,
    pub headers: *const u8,
    pub headers_len: usize,
    pub complete: HttpComplete,
    pub is_live: HttpRequestLive,
}

pub type HttpSubmitCallback = unsafe extern "C" fn(*const HttpSubmit) -> i32;
/// A cookie snapshot is either written to the output buffer or read from the
/// input buffer. Return its byte count, zero on restore, or a negative submit
/// error code. Buffers belong to the runtime and are never retained.
pub type HttpCookieStateCallback =
    unsafe extern "C" fn(u64, *const u8, usize, *mut u8, usize) -> i32;

/// Result and task payload layout for `std.http`.
pub const HTTP_RESULT_SIZE: usize = 16;
pub const HTTP_RESULT_TAG_OFFSET: usize = 0;
pub const HTTP_RESULT_PAYLOAD_OFFSET: usize = 8;
pub const HTTP_TASK_PAYLOAD_SIZE: usize = 24;
pub const HTTP_TASK_REQUEST_ID_OFFSET: usize = 16;
/// Result layout for Task<Result<Option<Bytes>, HttpError>> stream pulls.
pub const HTTP_STREAM_NEXT_RESULT_SIZE: usize = 24;
pub const HTTP_STREAM_TASK_PAYLOAD_SIZE: usize = 32;
pub const HTTP_STREAM_TASK_REQUEST_ID_OFFSET: usize = 24;
pub const HTTP_STREAM_NEXT_OPTION_TAG_OFFSET: usize = 8;
pub const HTTP_STREAM_NEXT_BYTES_OFFSET: usize = 16;
pub const HTTP_OPTION_NONE: u32 = 0;
pub const HTTP_OPTION_SOME: u32 = 1;
pub const HTTP_RESULT_ERR: u32 = 0;
pub const HTTP_RESULT_OK: u32 = 1;

/// Closed `HttpError` tags. These values are the runtime completion contract.
pub const HTTP_ERROR_INVALID_URL: u32 = 0;
pub const HTTP_ERROR_DENIED: u32 = 1;
pub const HTTP_ERROR_DNS: u32 = 2;
pub const HTTP_ERROR_CONNECT: u32 = 3;
pub const HTTP_ERROR_TLS: u32 = 4;
pub const HTTP_ERROR_TIMEOUT: u32 = 5;
pub const HTTP_ERROR_PROTOCOL: u32 = 6;
pub const HTTP_ERROR_BODY_LIMIT: u32 = 7;
pub const HTTP_ERROR_INVALID_UTF8: u32 = 8;
pub const HTTP_ERROR_CANCELLED: u32 = 9;
pub const HTTP_COMPLETION_OK: u32 = u32::MAX;
/// Stores the final URL (u32 length and UTF-8 bytes) followed by the bounded
/// response header records, before the terminal completion.
pub const HTTP_COMPLETION_METADATA: u32 = u32::MAX - 1;
/// A session stream has opened; the body remains owned by the adapter.
pub const HTTP_COMPLETION_STREAM_OPEN: u32 = u32::MAX - 2;
/// The current pull reached stable EOF.
pub const HTTP_COMPLETION_STREAM_EOF: u32 = u32::MAX - 3;

/// Adapter submit outcomes. `HTTP_SUBMIT_OK` means the reactor thread owns the
/// request; every other value completes the task immediately with the mapped
/// `HttpError`.
pub const HTTP_SUBMIT_OK: i32 = 0;
pub const HTTP_SUBMIT_INVALID_URL: i32 = 1;
pub const HTTP_SUBMIT_DENIED: i32 = 2;
pub const HTTP_SUBMIT_DNS: i32 = 3;
pub const HTTP_SUBMIT_CONNECT: i32 = 4;
pub const HTTP_SUBMIT_TLS: i32 = 5;
pub const HTTP_SUBMIT_TIMEOUT: i32 = 6;
pub const HTTP_SUBMIT_PROTOCOL: i32 = 7;
pub const HTTP_SUBMIT_BODY_LIMIT: i32 = 8;
pub const HTTP_SUBMIT_INVALID_UTF8: i32 = 9;
pub const HTTP_SUBMIT_CANCELLED: i32 = 10;
pub const HTTP_SUBMIT_LIMIT: i32 = 11;

pub const HTTP_BODY_MODE_BYTES: u32 = 0;
pub const HTTP_BODY_MODE_TEXT: u32 = 1;

/// Internal descriptor for `scatto_rt_task_join`.
///
/// The compiler writes this structure into native stack storage. The runtime
/// copies and validates it before touching the parent frame. All offsets are
/// relative to the parent task payload; result-inner offsets are relative to
/// the outer Result payload.
#[repr(C)]
pub struct TaskJoinSpec {
    pub magic: u64,
    pub version: u64,
    pub mode: u64,
    pub flags: u64,
    pub timeout_ms: i64,
    pub result_offset: u64,
    pub result_size: u64,
    pub outer_payload_offset: u64,
    pub inner_payload_offset: u64,
    pub first_field_offset: u64,
    pub first_field_size: u64,
    pub second_field_offset: u64,
    pub second_field_size: u64,
    pub first_ok_offset: u64,
    pub first_ok_size: u64,
    pub first_err_offset: u64,
    pub first_err_size: u64,
    pub second_ok_offset: u64,
    pub second_ok_size: u64,
    pub second_err_offset: u64,
    pub second_err_size: u64,
    pub first_output_offset: u64,
    pub first_output_size: u64,
    pub second_output_offset: u64,
    pub second_output_size: u64,
    pub error_output_offset: u64,
    pub error_output_size: u64,
}

/// Complete native runtime entry-point inventory for ABI `0.63.0`.
///
/// This list is checked against `docs/22-native-adapter-inventory.md`. It
/// intentionally covers internal and test-only symbols too; generated code may
/// call them even though they are not public Scatto APIs.
pub const ALL_RUNTIME_SYMBOLS: &[&str] = &[
    RUNTIME_ALLOC_SYMBOL,
    RUNTIME_ARRAY_EMPTY_SYMBOL,
    RUNTIME_ARRAY_GET_SYMBOL,
    RUNTIME_ARRAY_GET_TRUSTED_SYMBOL,
    RUNTIME_ARRAY_LEN_SYMBOL,
    RUNTIME_ARRAY_LEN_TRUSTED_SYMBOL,
    RUNTIME_ARRAY_PUSH_SYMBOL,
    RUNTIME_ARRAY_PUSH_UNIQUE_SYMBOL,
    RUNTIME_ARRAY_SET_SYMBOL,
    RUNTIME_ARRAY_SLICE_SYMBOL,
    RUNTIME_ARRAY_REVERSE_SYMBOL,
    RUNTIME_ARRAY_CONCAT_SYMBOL,
    RUNTIME_ARRAY_SET_UNIQUE_SYMBOL,
    RUNTIME_BYTES_NEW_SYMBOL,
    RUNTIME_CONSOLE_PRINT_I64_SYMBOL,
    RUNTIME_CONSOLE_PRINT_STRING_SYMBOL,
    RUNTIME_COPY_BYTES_SYMBOL,
    RUNTIME_COMPRESS_CALL_SYMBOL,
    RUNTIME_ENV_ARGS_SYMBOL,
    RUNTIME_ENV_GET_SYMBOL,
    RUNTIME_FS_CLOSE_READ_SYMBOL,
    RUNTIME_FS_OPEN_SYMBOL,
    RUNTIME_FS_READ_CHUNK_SYMBOL,
    RUNTIME_FS_READ_SYMBOL,
    RUNTIME_FS_WRITE_ATOMIC_SYMBOL,
    RUNTIME_GC_COLLECT_SYMBOL,
    RUNTIME_GC_LIVE_BYTES_SYMBOL,
    RUNTIME_GC_STRESS_SYMBOL,
    RUNTIME_HTTP_BODY_TASK_SYMBOL,
    RUNTIME_HTTP_CLOSE_SYMBOL,
    RUNTIME_HTTP_COMPLETE_SYMBOL,
    RUNTIME_HTTP_DEFAULTS_SYMBOL,
    RUNTIME_HTTP_HEADER_SYMBOL,
    RUNTIME_HTTP_OPTIONS_SYMBOL,
    RUNTIME_HTTP_SESSION_OPTIONS_SYMBOL,
    RUNTIME_HTTP_SESSION_SYMBOL,
    RUNTIME_HTTP_SESSION_CLOSE_SYMBOL,
    RUNTIME_HTTP_REQUEST_TASK_SYMBOL,
    RUNTIME_HTTP_VALUE_SYMBOL,
    RUNTIME_HTTP_RESPONSE_HEADER_VALUES_SYMBOL,
    RUNTIME_HTTP_RESPONSE_STATUS_SYMBOL,
    RUNTIME_HTTP_STREAM_CLOSE_SYMBOL,
    RUNTIME_HTTP_STREAM_HEADER_VALUES_SYMBOL,
    RUNTIME_HTTP_STREAM_NEXT_TASK_SYMBOL,
    RUNTIME_HTTP_STREAM_STATUS_SYMBOL,
    RUNTIME_HTTP_WITH_HEADER_SYMBOL,
    RUNTIME_HTTP_WITH_REDIRECT_ORIGIN_SYMBOL,
    RUNTIME_HTTP_SERVER_COMPLETE_SYMBOL,
    RUNTIME_HTTP_SERVER_START_TASK_SYMBOL,
    RUNTIME_HTTP_SERVER_STOP_TASK_SYMBOL,
    RUNTIME_HTTP_SERVER_RUN_TASK_SYMBOL,
    RUNTIME_HTTP_SERVER_VALUE_SYMBOL,
    RUNTIME_INT_ADD_SYMBOL,
    RUNTIME_INT_DIV_SYMBOL,
    RUNTIME_INT_MUL_SYMBOL,
    RUNTIME_INT_NEG_SYMBOL,
    RUNTIME_INT_REM_SYMBOL,
    RUNTIME_INT_SUB_SYMBOL,
    RUNTIME_HTML_ATTRIBUTE_SYMBOL,
    RUNTIME_HTML_PARSE_SYMBOL,
    RUNTIME_HTML_SELECT_SYMBOL,
    RUNTIME_HTML_TEXT_SYMBOL,
    RUNTIME_REGEX_COMPILE_SYMBOL,
    RUNTIME_REGEX_IS_MATCH_SYMBOL,
    RUNTIME_REGEX_FIND_SYMBOL,
    RUNTIME_REGEX_REPLACE_ALL_SYMBOL,
    RUNTIME_JSON_ARRAY_GET_SYMBOL,
    RUNTIME_JSON_ARRAY_LEN_SYMBOL,
    RUNTIME_JSON_OBJECT_LEN_SYMBOL,
    RUNTIME_JSON_OBJECT_KEYS_SYMBOL,
    RUNTIME_JSON_AS_BOOL_SYMBOL,
    RUNTIME_JSON_AS_FLOAT_SYMBOL,
    RUNTIME_JSON_AS_INT_SYMBOL,
    RUNTIME_JSON_AS_STRING_SYMBOL,
    RUNTIME_JSON_FIELD_SYMBOL,
    RUNTIME_JSON_HAS_FIELD_SYMBOL,
    RUNTIME_JSON_IS_NULL_SYMBOL,
    RUNTIME_JSON_PARSE_SYMBOL,
    RUNTIME_JSON_BUILD_SYMBOL,
    RUNTIME_JSON_DECODE_SYMBOL,
    RUNTIME_JSON_ENCODE_SYMBOL,
    RUNTIME_JSON_DECODE_SERVICE_SYMBOL,
    RUNTIME_JSON_ENCODE_SERVICE_SYMBOL,
    RUNTIME_JSON_STRINGIFY_SYMBOL,
    RUNTIME_MAP_EMPTY_SYMBOL,
    RUNTIME_MAP_GET_SYMBOL,
    RUNTIME_MAP_GET_TRUSTED_SYMBOL,
    RUNTIME_MAP_INSERT_SYMBOL,
    RUNTIME_MAP_INSERT_UNIQUE_SYMBOL,
    RUNTIME_MAP_LEN_SYMBOL,
    RUNTIME_MAP_KEYS_SYMBOL,
    RUNTIME_MAP_VALUES_SYMBOL,
    RUNTIME_MAP_ENTRIES_SYMBOL,
    RUNTIME_MAP_ENTRY_AT_SYMBOL,
    RUNTIME_MAP_REMOVE_SYMBOL,
    RUNTIME_PATH_EXTENSION_SYMBOL,
    RUNTIME_PATH_FILE_NAME_SYMBOL,
    RUNTIME_PATH_IS_ABSOLUTE_SYMBOL,
    RUNTIME_PATH_JOIN_SYMBOL,
    RUNTIME_PATH_NORMALIZE_SYMBOL,
    RUNTIME_PATH_PARENT_SYMBOL,
    RUNTIME_PATH_STEM_SYMBOL,
    RUNTIME_RANDOM_SECURE_BYTES_SYMBOL,
    RUNTIME_REACTOR_DRAIN_SYMBOL,
    RUNTIME_REACTOR_POST_SYMBOL,
    RUNTIME_ROOTS_POP_SYMBOL,
    RUNTIME_ROOTS_PUSH_SYMBOL,
    RUNTIME_SQL_VALUE_CALL_SYMBOL,
    RUNTIME_SQLITE_CALL_SYMBOL,
    RUNTIME_STRING_LEN_SYMBOL,
    RUNTIME_STRING_NEW_SYMBOL,
    RUNTIME_TASK_AWAIT_SYMBOL,
    RUNTIME_TASK_AWAIT_INTO_SYMBOL,
    RUNTIME_TASK_CHECKPOINT_SYMBOL,
    RUNTIME_TASK_CANCEL_SYMBOL,
    RUNTIME_TASK_JOIN_SYMBOL,
    RUNTIME_TASK_NEW_SYMBOL,
    RUNTIME_TEST_ASSERT_BOOL_SYMBOL,
    RUNTIME_TEST_ASSERT_EQ_I64_SYMBOL,
    RUNTIME_TEXT_CHAR_COUNT_SYMBOL,
    RUNTIME_TEXT_EQUAL_SYMBOL,
    RUNTIME_TEXT_FROM_UTF8_SYMBOL,
    RUNTIME_TEXT_DECODE_SYMBOL,
    RUNTIME_TEXT_DECODE_HTTP_SYMBOL,
    RUNTIME_TEXT_DECODE_HTML_SYMBOL,
    RUNTIME_TOML_PARSE_SYMBOL,
    RUNTIME_TOML_GET_SYMBOL,
    RUNTIME_TOML_APPLY_SCHEMA_SYMBOL,
    RUNTIME_TEXT_SLICE_SYMBOL,
    RUNTIME_TEXT_TO_UTF8_SYMBOL,
    RUNTIME_TIME_MONOTONIC_MS_SYMBOL,
    RUNTIME_TIME_UNIX_MS_SYMBOL,
    RUNTIME_TIME_SLEEP_SYMBOL,
    RUNTIME_PROCESS_CALL_SYMBOL,
    RUNTIME_TRAP_SYMBOL,
];

pub const ROOT_DESCRIPTOR_MAGIC: u32 = 0x5343_5452;
pub const ROOT_DESCRIPTOR_VERSION: u16 = 1;
pub const ROOT_HEADER_SIZE: usize = 48;
pub const ROOT_FIELD_RECORD_SIZE: usize = 16;
pub const ROOT_VARIANT_RECORD_SIZE: usize = 16;
pub const ROOT_DESCRIPTOR_MAX_DEPTH: usize = 128;

pub const ROOT_KIND_POINTER: u16 = 1;
pub const ROOT_KIND_STRUCT: u16 = 2;
pub const ROOT_KIND_ENUM: u16 = 3;

pub const OBJECT_DESCRIPTOR_MAGIC: u32 = 0x5343_4f42;
pub const OBJECT_DESCRIPTOR_VERSION: u16 = 1;
pub const OBJECT_DESCRIPTOR_SIZE: usize = 32;
pub const OBJECT_KIND_STRING: u16 = 1;
pub const OBJECT_KIND_BYTES: u16 = 2;
pub const OBJECT_KIND_ARRAY: u16 = 3;
pub const OBJECT_KIND_MAP: u16 = 4;

pub const ROOT_KIND_SCALAR: u16 = 4;
pub const ROOT_KIND_ARRAY: u16 = 5;
pub const ROOT_KIND_MAP: u16 = 6;

pub const ARRAY_HEADER_SIZE: usize = 16;
pub const MAP_HEADER_SIZE: usize = 48;
pub const MAP_ENTRY_HEADER_SIZE: usize = 24;

/// Result layout shared by `Result<ReadFile, FsError>` and
/// `Result<Bytes, FsError>`.
pub const FS_RESULT_SIZE: usize = 16;
pub const FS_RESULT_TAG_OFFSET: usize = 0;
pub const FS_RESULT_PAYLOAD_OFFSET: usize = 8;
/// `FsError` is a tag-only enum stored at the Result payload offset.
pub const FS_ERROR_TAG_OFFSET: usize = FS_RESULT_PAYLOAD_OFFSET;
/// `Result<Unit, FsError>` uses the normal tagged-result layout, not the
/// pointer-bearing 16-byte filesystem result slot.
pub const FS_UNIT_RESULT_SIZE: usize = 8;
pub const FS_UNIT_RESULT_TAG_OFFSET: usize = 0;
pub const FS_UNIT_RESULT_ERROR_OFFSET: usize = 4;

pub const KEY_KIND_BOOL: u32 = 1;
pub const KEY_KIND_I8: u32 = 2;
pub const KEY_KIND_I16: u32 = 3;
pub const KEY_KIND_I32: u32 = 4;
pub const KEY_KIND_I64: u32 = 5;
pub const KEY_KIND_U8: u32 = 6;
pub const KEY_KIND_U16: u32 = 7;
pub const KEY_KIND_U32: u32 = 8;
pub const KEY_KIND_U64: u32 = 9;
pub const KEY_KIND_STRING: u32 = 10;
pub const KEY_KIND_BYTES: u32 = 11;

pub const GC_DEFAULT_THRESHOLD: usize = 4 * 1024 * 1024;
pub const GC_MAX_ALLOCATION: usize = 64 * 1024 * 1024;

pub const TRAP_EXIT_CODE: i32 = 70;
pub const TRAP_INTEGER_OVERFLOW: u32 = 1;
pub const TRAP_DIVIDE_BY_ZERO: u32 = 2;
pub const TRAP_MIN_DIV_NEG_ONE: u32 = 3;
pub const TEST_FAILURE_EXIT_CODE: i32 = 1;

pub const BOOTSTRAP_RUNTIME_SYMBOLS: &[&str] = &[RUNTIME_CONSOLE_PRINT_I64_SYMBOL];
pub const M1_RUNTIME_SYMBOLS: &[&str] = &[
    RUNTIME_CONSOLE_PRINT_I64_SYMBOL,
    RUNTIME_TEST_ASSERT_EQ_I64_SYMBOL,
    RUNTIME_TEST_ASSERT_BOOL_SYMBOL,
    RUNTIME_TRAP_SYMBOL,
    RUNTIME_INT_ADD_SYMBOL,
    RUNTIME_INT_SUB_SYMBOL,
    RUNTIME_INT_MUL_SYMBOL,
    RUNTIME_INT_DIV_SYMBOL,
    RUNTIME_INT_REM_SYMBOL,
    RUNTIME_INT_NEG_SYMBOL,
];
pub const M2_RUNTIME_SYMBOLS: &[&str] = &[
    RUNTIME_CONSOLE_PRINT_I64_SYMBOL,
    RUNTIME_TEST_ASSERT_EQ_I64_SYMBOL,
    RUNTIME_TEST_ASSERT_BOOL_SYMBOL,
    RUNTIME_TRAP_SYMBOL,
    RUNTIME_INT_ADD_SYMBOL,
    RUNTIME_INT_SUB_SYMBOL,
    RUNTIME_INT_MUL_SYMBOL,
    RUNTIME_INT_DIV_SYMBOL,
    RUNTIME_INT_REM_SYMBOL,
    RUNTIME_INT_NEG_SYMBOL,
    RUNTIME_COPY_BYTES_SYMBOL,
];
pub const M3_RUNTIME_SYMBOLS: &[&str] = &[
    RUNTIME_CONSOLE_PRINT_I64_SYMBOL,
    RUNTIME_TEST_ASSERT_EQ_I64_SYMBOL,
    RUNTIME_TEST_ASSERT_BOOL_SYMBOL,
    RUNTIME_TRAP_SYMBOL,
    RUNTIME_INT_ADD_SYMBOL,
    RUNTIME_INT_SUB_SYMBOL,
    RUNTIME_INT_MUL_SYMBOL,
    RUNTIME_INT_DIV_SYMBOL,
    RUNTIME_INT_REM_SYMBOL,
    RUNTIME_INT_NEG_SYMBOL,
    RUNTIME_COPY_BYTES_SYMBOL,
    RUNTIME_ROOTS_PUSH_SYMBOL,
    RUNTIME_ROOTS_POP_SYMBOL,
    RUNTIME_ALLOC_SYMBOL,
    RUNTIME_STRING_NEW_SYMBOL,
    RUNTIME_BYTES_NEW_SYMBOL,
    RUNTIME_STRING_LEN_SYMBOL,
    RUNTIME_TEXT_EQUAL_SYMBOL,
    RUNTIME_TEXT_CHAR_COUNT_SYMBOL,
    RUNTIME_TEXT_FROM_UTF8_SYMBOL,
    RUNTIME_TEXT_DECODE_SYMBOL,
    RUNTIME_TEXT_DECODE_HTTP_SYMBOL,
    RUNTIME_TEXT_DECODE_HTML_SYMBOL,
    RUNTIME_TOML_PARSE_SYMBOL,
    RUNTIME_TOML_GET_SYMBOL,
    RUNTIME_TOML_APPLY_SCHEMA_SYMBOL,
    RUNTIME_TEXT_TO_UTF8_SYMBOL,
    RUNTIME_TEXT_SLICE_SYMBOL,
    RUNTIME_CONSOLE_PRINT_STRING_SYMBOL,
    RUNTIME_ARRAY_EMPTY_SYMBOL,
    RUNTIME_ARRAY_LEN_SYMBOL,
    RUNTIME_ARRAY_LEN_TRUSTED_SYMBOL,
    RUNTIME_ARRAY_GET_SYMBOL,
    RUNTIME_ARRAY_GET_TRUSTED_SYMBOL,
    RUNTIME_ARRAY_PUSH_SYMBOL,
    RUNTIME_ARRAY_SET_SYMBOL,
    RUNTIME_ARRAY_SLICE_SYMBOL,
    RUNTIME_ARRAY_REVERSE_SYMBOL,
    RUNTIME_ARRAY_CONCAT_SYMBOL,
    RUNTIME_MAP_EMPTY_SYMBOL,
    RUNTIME_MAP_GET_SYMBOL,
    RUNTIME_MAP_GET_TRUSTED_SYMBOL,
    RUNTIME_MAP_INSERT_SYMBOL,
    RUNTIME_MAP_INSERT_UNIQUE_SYMBOL,
    RUNTIME_MAP_LEN_SYMBOL,
    RUNTIME_MAP_KEYS_SYMBOL,
    RUNTIME_MAP_VALUES_SYMBOL,
    RUNTIME_MAP_ENTRIES_SYMBOL,
    RUNTIME_MAP_ENTRY_AT_SYMBOL,
    RUNTIME_MAP_REMOVE_SYMBOL,
    RUNTIME_FS_OPEN_SYMBOL,
    RUNTIME_FS_READ_SYMBOL,
    RUNTIME_FS_READ_CHUNK_SYMBOL,
    RUNTIME_FS_CLOSE_READ_SYMBOL,
    RUNTIME_FS_WRITE_ATOMIC_SYMBOL,
    RUNTIME_ENV_GET_SYMBOL,
    RUNTIME_ENV_ARGS_SYMBOL,
    RUNTIME_PATH_NORMALIZE_SYMBOL,
    RUNTIME_PATH_JOIN_SYMBOL,
    RUNTIME_PATH_PARENT_SYMBOL,
    RUNTIME_PATH_FILE_NAME_SYMBOL,
    RUNTIME_PATH_EXTENSION_SYMBOL,
    RUNTIME_PATH_STEM_SYMBOL,
    RUNTIME_PATH_IS_ABSOLUTE_SYMBOL,
    RUNTIME_RANDOM_SECURE_BYTES_SYMBOL,
    RUNTIME_JSON_PARSE_SYMBOL,
    RUNTIME_JSON_BUILD_SYMBOL,
    RUNTIME_JSON_DECODE_SYMBOL,
    RUNTIME_JSON_ENCODE_SYMBOL,
    RUNTIME_JSON_DECODE_SERVICE_SYMBOL,
    RUNTIME_JSON_ENCODE_SERVICE_SYMBOL,
    RUNTIME_JSON_STRINGIFY_SYMBOL,
    RUNTIME_JSON_FIELD_SYMBOL,
    RUNTIME_JSON_HAS_FIELD_SYMBOL,
    RUNTIME_JSON_ARRAY_LEN_SYMBOL,
    RUNTIME_JSON_OBJECT_LEN_SYMBOL,
    RUNTIME_JSON_OBJECT_KEYS_SYMBOL,
    RUNTIME_JSON_ARRAY_GET_SYMBOL,
    RUNTIME_JSON_AS_STRING_SYMBOL,
    RUNTIME_JSON_AS_INT_SYMBOL,
    RUNTIME_JSON_AS_BOOL_SYMBOL,
    RUNTIME_JSON_AS_FLOAT_SYMBOL,
    RUNTIME_JSON_IS_NULL_SYMBOL,
    RUNTIME_HTML_PARSE_SYMBOL,
    RUNTIME_HTML_SELECT_SYMBOL,
    RUNTIME_HTML_TEXT_SYMBOL,
    RUNTIME_REGEX_COMPILE_SYMBOL,
    RUNTIME_REGEX_IS_MATCH_SYMBOL,
    RUNTIME_REGEX_FIND_SYMBOL,
    RUNTIME_REGEX_REPLACE_ALL_SYMBOL,
    RUNTIME_HTML_ATTRIBUTE_SYMBOL,
    RUNTIME_TIME_MONOTONIC_MS_SYMBOL,
    RUNTIME_TIME_UNIX_MS_SYMBOL,
    RUNTIME_TIME_SLEEP_SYMBOL,
    RUNTIME_GC_COLLECT_SYMBOL,
    RUNTIME_GC_STRESS_SYMBOL,
    RUNTIME_GC_LIVE_BYTES_SYMBOL,
];

pub const M4_RUNTIME_SYMBOLS: &[&str] = &[
    RUNTIME_PROCESS_CALL_SYMBOL,
    RUNTIME_TASK_NEW_SYMBOL,
    RUNTIME_TASK_AWAIT_SYMBOL,
    RUNTIME_TASK_AWAIT_INTO_SYMBOL,
    RUNTIME_TASK_CHECKPOINT_SYMBOL,
    RUNTIME_TASK_CANCEL_SYMBOL,
    RUNTIME_TASK_JOIN_SYMBOL,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_symbols_are_ascii_and_unique() {
        let mut symbols = M3_RUNTIME_SYMBOLS.to_vec();
        symbols.sort_unstable();
        symbols.dedup();

        assert_eq!(symbols.len(), M3_RUNTIME_SYMBOLS.len());
        assert!(
            M3_RUNTIME_SYMBOLS
                .iter()
                .all(|symbol| symbol.is_ascii() && !symbol.is_empty())
        );
        assert!(ENTRYPOINT_SYMBOL.is_ascii());
        assert!(M3_RUNTIME_SYMBOLS.contains(&RUNTIME_COPY_BYTES_SYMBOL));
        assert!(M3_RUNTIME_SYMBOLS.contains(&RUNTIME_ROOTS_PUSH_SYMBOL));
        assert_eq!(
            M4_RUNTIME_SYMBOLS,
            [
                RUNTIME_TASK_NEW_SYMBOL,
                RUNTIME_TASK_AWAIT_SYMBOL,
                RUNTIME_TASK_AWAIT_INTO_SYMBOL,
                RUNTIME_TASK_CHECKPOINT_SYMBOL,
                RUNTIME_TASK_CANCEL_SYMBOL,
                RUNTIME_TASK_JOIN_SYMBOL,
            ]
        );
        assert_eq!(TASK_STATUS_READY, 0);
        assert_eq!(TASK_STATUS_PENDING, 1);
        assert_eq!(TASK_STATUS_YIELD, 2);
        assert_eq!(TASK_STATUS_FAILURE, 3);
        assert_eq!(TASK_STATUS_CANCELLED, 5);
        assert_eq!(TASK_CHECKPOINT_CONTINUE, 0);
        assert_eq!(TASK_CHECKPOINT_YIELD, 1);
        assert_eq!(TASK_CHECKPOINT_CANCELLED, 2);
        assert_eq!(TASK_RESUME_DONE, u32::MAX);
        assert_eq!(TASK_RESUME_REASON_CANCEL, 3);
        assert_eq!(TRAP_EXIT_CODE, 70);
    }

    #[test]
    fn runtime_symbol_inventory_matches_docs_22() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/22-native-adapter-inventory.md");
        let inventory = std::fs::read_to_string(path).expect("read native adapter inventory");
        let documented = inventory
            .split('`')
            .filter(|token| token.starts_with("scatto_rt_") && !token.contains('*'))
            .collect::<std::collections::BTreeSet<_>>();

        assert_eq!(documented.len(), ALL_RUNTIME_SYMBOLS.len());
        for symbol in ALL_RUNTIME_SYMBOLS {
            assert!(
                documented.contains(symbol),
                "missing inventory row for {symbol}"
            );
            assert!(symbol.starts_with("scatto_rt_"));
        }
    }
}
