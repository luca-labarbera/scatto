//! Bounds and dispatch for the ServiceContract v1 typed JSON wire profile.

pub const DEFAULT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_DEPTH: usize = 32;
pub const MAX_NODES: usize = 1_048_576;

pub const DECODE_REQUEST: u32 = 0;
pub const DECODE_RESPONSE: u32 = 1;
