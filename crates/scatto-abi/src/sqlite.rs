//! C-compatible contract for the optional SQLite adapter.
//!
//! The ABI uses bounded copied parameter records. Variable values are UTF-8
//! bytes for `TEXT` and arbitrary bytes for `BLOB`; scalar payloads are LE
//! bytes. Query buffers belong to the adapter and must be released with
//! `scatto_sqlite_adapter_free_buffer` using the exact returned length.

/// SQLite adapter ABI version expected by `scatto_runtime`.
pub const SQLITE_ADAPTER_ABI_VERSION: u64 = 6;

pub const SQLITE_ADAPTER_ABI_SYMBOL: &str = "scatto_sqlite_adapter_abi";
pub const SQLITE_ADAPTER_OPEN_SYMBOL: &str = "scatto_sqlite_adapter_open";
pub const SQLITE_ADAPTER_CLOSE_SYMBOL: &str = "scatto_sqlite_adapter_close";
pub const SQLITE_ADAPTER_EXECUTE_SYMBOL: &str = "scatto_sqlite_adapter_execute";
pub const SQLITE_ADAPTER_QUERY_SYMBOL: &str = "scatto_sqlite_adapter_query";
pub const SQLITE_ADAPTER_FREE_BUFFER_SYMBOL: &str = "scatto_sqlite_adapter_free_buffer";
pub const SQLITE_ADAPTER_QUERY_INT_SYMBOL: &str = "scatto_sqlite_adapter_query_int";
pub const SQLITE_ADAPTER_QUERY_INT2_SYMBOL: &str = "scatto_sqlite_adapter_query_int2";
pub const SQLITE_ADAPTER_PREPARE_SYMBOL: &str = "scatto_sqlite_adapter_prepare";
pub const SQLITE_ADAPTER_STATEMENT_CLOSE_SYMBOL: &str = "scatto_sqlite_adapter_statement_close";
pub const SQLITE_ADAPTER_STATEMENT_EXECUTE_SYMBOL: &str = "scatto_sqlite_adapter_statement_execute";
pub const SQLITE_ADAPTER_STATEMENT_QUERY_SYMBOL: &str = "scatto_sqlite_adapter_statement_query";
pub const SQLITE_ADAPTER_STATEMENT_QUERY_INT2_SYMBOL: &str =
    "scatto_sqlite_adapter_statement_query_int2";
pub const SQLITE_ADAPTER_TRANSACTION_BEGIN_SYMBOL: &str = "scatto_sqlite_adapter_transaction_begin";
pub const SQLITE_ADAPTER_TRANSACTION_COMMIT_SYMBOL: &str =
    "scatto_sqlite_adapter_transaction_commit";
pub const SQLITE_ADAPTER_TRANSACTION_ROLLBACK_SYMBOL: &str =
    "scatto_sqlite_adapter_transaction_rollback";
pub const SQLITE_RUNTIME_CALL_SYMBOL: &str = crate::RUNTIME_SQLITE_CALL_SYMBOL;
/// Base-runtime entry for pure `std.sql` codecs; does not reference the
/// optional SQLite adapter.
pub const SQL_VALUE_RUNTIME_CALL_SYMBOL: &str = crate::RUNTIME_SQL_VALUE_CALL_SYMBOL;
pub const SQLITE_ADAPTER_ARCHIVE_BASENAME: &str = "libscatto_sqlite_adapter.a";

pub const SQLITE_OP_OPEN_READ_ONLY: i32 = 1;
pub const SQLITE_OP_OPEN_READ_WRITE: i32 = 2;
pub const SQLITE_OP_QUERY: i32 = 3;
pub const SQLITE_OP_EXECUTE: i32 = 4;
pub const SQLITE_OP_CLOSE: i32 = 5;
pub const SQLITE_OP_VALUE_NULL: i32 = 6;
pub const SQLITE_OP_VALUE_INT: i32 = 7;
pub const SQLITE_OP_VALUE_FLOAT: i32 = 8;
pub const SQLITE_OP_VALUE_TEXT: i32 = 9;
pub const SQLITE_OP_VALUE_BLOB: i32 = 10;
pub const SQLITE_OP_VALUE_BOOL: i32 = 11;
pub const SQLITE_OP_VALUE_AS_INT: i32 = 12;
pub const SQLITE_OP_VALUE_AS_FLOAT: i32 = 13;
pub const SQLITE_OP_VALUE_AS_TEXT: i32 = 14;
pub const SQLITE_OP_VALUE_AS_BLOB: i32 = 15;
pub const SQLITE_OP_VALUE_AS_BOOL: i32 = 16;
pub const SQLITE_OP_VALUE_IS_NULL: i32 = 17;
pub const SQLITE_OP_QUERY_INT: i32 = 18;
pub const SQLITE_OP_QUERY_INT2: i32 = 19;
pub const SQLITE_OP_KIND_NULL: i32 = 20;
pub const SQLITE_OP_KIND_INT: i32 = 21;
pub const SQLITE_OP_KIND_FLOAT: i32 = 22;
pub const SQLITE_OP_KIND_TEXT: i32 = 23;
pub const SQLITE_OP_KIND_BLOB: i32 = 24;
pub const SQLITE_OP_KIND_BOOL: i32 = 25;
pub const SQLITE_OP_VALIDATE_ROW: i32 = 26;
pub const SQLITE_OP_PREPARE: i32 = 27;
pub const SQLITE_OP_STATEMENT_QUERY: i32 = 28;
pub const SQLITE_OP_STATEMENT_EXECUTE: i32 = 29;
pub const SQLITE_OP_STATEMENT_CLOSE: i32 = 30;
pub const SQLITE_OP_TRANSACTION_BEGIN: i32 = 31;
pub const SQLITE_OP_TRANSACTION_COMMIT: i32 = 32;
pub const SQLITE_OP_TRANSACTION_ROLLBACK: i32 = 33;
pub const SQLITE_OP_STATEMENT_QUERY_INT2: i32 = 34;
pub const SQLITE_OP_KIND_NULLABLE: i32 = 35;
pub const SQLITE_OP_VALUE_AS_OPTIONAL_INT: i32 = 36;
pub const SQLITE_OP_VALUE_AS_OPTIONAL_FLOAT: i32 = 37;
pub const SQLITE_OP_VALUE_AS_OPTIONAL_TEXT: i32 = 38;
pub const SQLITE_OP_VALUE_AS_OPTIONAL_BLOB: i32 = 39;
pub const SQLITE_OP_VALUE_AS_OPTIONAL_BOOL: i32 = 40;

/// Bit marking a `SqlKind` descriptor that also accepts SQL NULL.
pub const SQLITE_KIND_NULLABLE_FLAG: u64 = 1 << 8;

pub const SQLITE_MAX_SQL_BYTES: usize = 1024 * 1024;
pub const SQLITE_MAX_PARAMETERS: usize = 256;
pub const SQLITE_MAX_ROWS: usize = 10_000;
pub const SQLITE_MAX_COLUMNS: usize = 256;
pub const SQLITE_MAX_CELL_BYTES: usize = 64 * 1024 * 1024;
pub const SQLITE_MAX_TRANSFER_BYTES: usize = 64 * 1024 * 1024;

/// Input/output value tags in the adapter's copied value wire format.
pub const SQLITE_VALUE_NULL: u32 = 0;
pub const SQLITE_VALUE_INT: u32 = 1;
pub const SQLITE_VALUE_FLOAT: u32 = 2;
pub const SQLITE_VALUE_TEXT: u32 = 3;
pub const SQLITE_VALUE_BLOB: u32 = 4;
pub const SQLITE_VALUE_BOOL: u32 = 5;
/// Each record is `tag:u32 LE, payload_len:u32 LE, payload:[u8]`.
pub const SQLITE_VALUE_RECORD_HEADER_SIZE: usize = 8;
/// Query result starts `columns:u32 LE, rows:u32 LE`, then column-name records
/// (`length:u32 LE, utf8 bytes`) followed by row-major value records.
pub const SQLITE_QUERY_RESULT_HEADER_SIZE: usize = 8;

pub const SQLITE_OPEN_READ_ONLY: u32 = 0;
pub const SQLITE_OPEN_READ_WRITE: u32 = 1;
pub const SQLITE_OPEN_CREATE: u32 = 2;

pub const SQLITE_STATUS_OK: u32 = 0;
pub const SQLITE_STATUS_INVALID_ARGUMENT: u32 = 1;
pub const SQLITE_STATUS_INVALID_HANDLE: u32 = 2;
pub const SQLITE_STATUS_LIMIT: u32 = 3;
pub const SQLITE_STATUS_SQLITE: u32 = 4;
pub const SQLITE_STATUS_TYPE: u32 = 5;
pub const SQLITE_STATUS_INVALID_UTF8: u32 = 6;
pub const SQLITE_STATUS_PANIC: u32 = 7;
pub const SQLITE_STATUS_NOT_FOUND: u32 = 8;
/// A well-formed handle that referred to a resource which has been closed.
pub const SQLITE_STATUS_CLOSED: u32 = 9;

pub const SQLITE_MAX_PATH_BYTES: usize = 1024 * 1024;
pub const SQLITE_MAX_BUSY_TIMEOUT_MS: u64 = 30_000;

/// Opaque connection token for the singleton process-lifetime adapter registry.
/// It packs a one-based slot index in the low word and a nonzero generation in
/// the high word. Zero is reserved as invalid; this is never a pointer. The
/// adapter exposes one process-lifetime registry, so registry identity is
/// checked internally and need not be transported in the token.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct SqliteHandle(pub u64);

/// Opaque generation-checked token for one prepared statement resource.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct SqliteStatementHandle(pub u64);

/// Opaque generation-checked token for one connection-owned transaction.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct SqliteTransactionHandle(pub u64);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_has_fixed_c_layout() {
        assert_eq!(std::mem::size_of::<SqliteHandle>(), 8);
        assert_eq!(std::mem::align_of::<SqliteHandle>(), 8);
    }

    #[test]
    fn statement_handle_has_fixed_c_layout() {
        assert_eq!(std::mem::size_of::<SqliteStatementHandle>(), 8);
        assert_eq!(std::mem::align_of::<SqliteStatementHandle>(), 8);
    }

    #[test]
    fn transaction_handle_has_fixed_c_layout() {
        assert_eq!(std::mem::size_of::<SqliteTransactionHandle>(), 8);
        assert_eq!(std::mem::align_of::<SqliteTransactionHandle>(), 8);
    }
}
