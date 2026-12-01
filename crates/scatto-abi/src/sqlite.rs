//! C-compatible contract for the optional SQLite adapter.

/// SQLite adapter ABI version expected by `scatto_runtime`.
pub const SQLITE_ADAPTER_ABI_VERSION: u64 = 1;

pub const SQLITE_ADAPTER_ABI_SYMBOL: &str = "scatto_sqlite_adapter_abi";
pub const SQLITE_ADAPTER_OPEN_SYMBOL: &str = "scatto_sqlite_adapter_open";
pub const SQLITE_ADAPTER_CLOSE_SYMBOL: &str = "scatto_sqlite_adapter_close";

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

pub const SQLITE_MAX_PATH_BYTES: usize = 1024 * 1024;
pub const SQLITE_MAX_BUSY_TIMEOUT_MS: u64 = 30_000;

/// Opaque registry-scoped connection token. It is an ID, never a pointer.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct SqliteHandle {
    pub registry_id: u64,
    pub slot: u32,
    pub generation: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_has_fixed_c_layout() {
        assert_eq!(std::mem::size_of::<SqliteHandle>(), 16);
        assert_eq!(std::mem::align_of::<SqliteHandle>(), 8);
        assert_eq!(std::mem::offset_of!(SqliteHandle, slot), 8);
        assert_eq!(std::mem::offset_of!(SqliteHandle, generation), 12);
    }
}
