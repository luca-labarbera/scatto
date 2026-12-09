//! Internal ABI and launcher policy for the local process bridge.

pub const PROCESS_ALLOWLIST_ENV: &str = "SCATTO_PROCESS_ALLOWLIST_V1";
pub const MAX_PROCESS_POLICY_BYTES: usize = 32 * 1024;
pub const MAX_PROCESS_EXECUTABLE_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_PROCESS_CALLS: usize = 8;

pub const PROCESS_DENIED: u32 = 0;
pub const PROCESS_INVALID_REQUEST: u32 = 1;
pub const PROCESS_LIMIT: u32 = 2;
pub const PROCESS_TIMEOUT: u32 = 3;
pub const PROCESS_CANCELLED: u32 = 4;
pub const PROCESS_PROTOCOL: u32 = 5;
pub const PROCESS_SPAWN: u32 = 6;
pub const PROCESS_EXIT: u32 = 7;
pub const PROCESS_REMOTE: u32 = 8;

pub const PROCESS_RESULT_SIZE: usize = 32;
pub const PROCESS_RESULT_PAYLOAD_OFFSET: usize = 8;
pub const PROCESS_ERROR_STATUS_OFFSET: usize = 16;
pub const PROCESS_ERROR_DETAIL_OFFSET: usize = 24;
pub const PROCESS_TASK_CONTEXT_OFFSET: usize = PROCESS_RESULT_SIZE;
pub const PROCESS_TASK_PAYLOAD_SIZE: usize = PROCESS_TASK_CONTEXT_OFFSET + 8;
