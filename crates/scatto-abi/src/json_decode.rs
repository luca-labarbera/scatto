//! Versioned little-endian graph shared by the typed JSON codec.
//!
//! Header bytes 16..40 are the decoder's result layout. They are unused by
//! the encoder and zero in descriptors emitted for encode-only types.

pub const MAGIC: u32 = 0x4a44_4543;
pub const VERSION: u16 = 1;
pub const MAX_SIZE: usize = 1_048_576;
// Leave space for the result, optional async frame and Value GC wrapper.
pub const MAX_TARGET_DEPTH: usize = 124;
pub const HEADER_SIZE: usize = 40;
pub const NODE_SIZE: usize = 32;
pub const FIELD_SIZE: usize = 16;
pub const VARIANT_SIZE: usize = 16;
pub const CONSTRAINT_SIZE: usize = 40;

pub const UNIT: u8 = 0;
pub const BOOL: u8 = 1;
pub const SIGNED: u8 = 2;
pub const UNSIGNED: u8 = 3;
pub const FLOAT: u8 = 4;
pub const STRING: u8 = 5;
pub const BYTES: u8 = 6;
pub const VALUE: u8 = 7;
pub const ARRAY: u8 = 8;
pub const MAP: u8 = 9;
pub const TUPLE: u8 = 10;
pub const RECORD: u8 = 11;
pub const OPTION: u8 = 12;
pub const ENUM: u8 = 13;
pub const RESULT: u8 = 14;
pub const REFINED: u8 = 15;

pub const LESS: u8 = 0;
pub const LESS_EQUAL: u8 = 1;
pub const GREATER: u8 = 2;
pub const GREATER_EQUAL: u8 = 3;
pub const EQUAL: u8 = 4;
pub const NOT_EQUAL: u8 = 5;
pub const IN_RANGE: u8 = 6;
