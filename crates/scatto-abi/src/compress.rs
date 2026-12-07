//! Contract for the optional gzip/zlib adapter.

/// Adapter ABI version expected by the compiler's compression wrapper.
pub const COMPRESS_ADAPTER_ABI_VERSION: u64 = 1;
pub const COMPRESS_ADAPTER_ABI_SYMBOL: &str = "scatto_compress_adapter_abi_v1";
pub const COMPRESS_ADAPTER_CALL_SYMBOL: &str = "scatto_compress_v1";
pub const COMPRESS_ADAPTER_ARCHIVE_BASENAME: &str = "libscatto_compress_adapter.a";

pub const COMPRESS_GZIP: u32 = 0;
pub const DECOMPRESS_GZIP: u32 = 1;
pub const COMPRESS_ZLIB: u32 = 2;
pub const DECOMPRESS_ZLIB: u32 = 3;

pub const STATUS_OK: u32 = 0;
pub const STATUS_INVALID_ARGUMENT: u32 = 1;
pub const STATUS_INVALID_DATA: u32 = 2;
pub const STATUS_OUTPUT_LIMIT: u32 = 3;
pub const STATUS_INPUT_LIMIT: u32 = 4;
pub const STATUS_PANIC: u32 = 5;

/// Leaves room for the managed Bytes length header under the runtime's
/// 64-MiB per-object payload limit.
pub const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024 - 8;
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024 - 8;
