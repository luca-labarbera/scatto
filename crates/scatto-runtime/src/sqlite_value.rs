//! Runtime entry for pure `std.sql` value codecs.
//!
//! This module deliberately has no references to the optional SQLite adapter.
//! Keeping its exported dispatcher separate lets code using only `std.sql`
//! link the base runtime without the SQLite archive.

use std::panic::{self, AssertUnwindSafe};
use std::ptr;
use std::slice;
use std::str;

use scatto_abi::sqlite as abi;

use crate::sqlite::SqliteResultWords;
use crate::{
    GC_MAX_ALLOCATION, OBJECT_KIND_BYTES, OBJECT_KIND_STRING, ObjectDescriptor, alloc_text,
    array_header, validate_text_object,
};

const DB_ERROR_LIMIT: u64 = 3;
const DB_ERROR_SQLITE: u64 = 4;
const DB_ERROR_TYPE_MISMATCH: u64 = 5;
const DB_ERROR_INVALID_UTF8: u64 = 6;
pub(crate) const SQL_VALUE_HEADER_SIZE: usize = abi::SQLITE_VALUE_RECORD_HEADER_SIZE;
// Bytes and String payload allocations have an additional usize length prefix;
// SqlValue adds its own wire header inside that managed payload.
pub(crate) const SQLITE_VALUE_MAX_PAYLOAD: usize =
    GC_MAX_ALLOCATION - std::mem::size_of::<usize>() - SQL_VALUE_HEADER_SIZE;

/// Internal output shape for `Result<Option<T>, DbError>`. The optional payload
/// is inline: `[result_tag, option_tag, value_bits]`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SqliteOptionalResultWords {
    pub(crate) result_tag: u64,
    pub(crate) option_tag: u64,
    pub(crate) value_bits: u64,
}

/// Pure SQL value operation entry point. This function must remain free of
/// calls to `scatto_sqlite_adapter_*` so the linker can omit that archive when
/// a program only constructs or decodes `SqlValue` values.
///
/// # Safety
///
/// For nonzero `argc`, `args` must point to `argc` readable u64 words. The
/// A descriptor pointer used by `VALIDATE_ROW` must point to the documented
/// static array descriptor; the other operations pass null descriptors.
/// `output` must point to two writable u64 words, or three writable words for
/// a `VALUE_AS_OPTIONAL_*` operation. Managed pointers in `args` must refer to
/// live runtime-managed objects for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_sql_value_call(
    op: i32,
    args: *const u64,
    argc: usize,
    row_descriptor: *const ObjectDescriptor,
    schema_descriptor: *const ObjectDescriptor,
    output: *mut SqliteResultWords,
) -> i32 {
    if output.is_null() || (argc > 0 && args.is_null()) || !supports_operation(op) {
        return 1;
    }

    // SAFETY: the caller guarantees `argc` readable words when the pointer is
    // non-null; a zero-length slice does not dereference the pointer.
    let args = if argc == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(args, argc) }
    };

    if is_optional_value_operation(op) {
        let result = panic::catch_unwind(AssertUnwindSafe(|| dispatch_optional_value(op, args)))
            .unwrap_or_else(|_| optional_err(DB_ERROR_SQLITE));
        // SAFETY: this operation's generated caller reserves three writable
        // u64 words; write_unaligned supports the stack slot's alignment.
        unsafe { write_optional_result(output.cast(), result) };
    } else {
        let result = panic::catch_unwind(AssertUnwindSafe(|| {
            dispatch(op, args, row_descriptor, schema_descriptor)
        }))
        .unwrap_or_else(|_| err(DB_ERROR_SQLITE));
        // SAFETY: output was checked non-null and the generated caller reserves
        // the two-word result layout used by SqliteResultWords.
        unsafe { ptr::write_unaligned(output, result) };
    }
    0
}

pub(crate) const fn is_optional_value_operation(op: i32) -> bool {
    matches!(
        op,
        abi::SQLITE_OP_VALUE_AS_OPTIONAL_INT
            | abi::SQLITE_OP_VALUE_AS_OPTIONAL_FLOAT
            | abi::SQLITE_OP_VALUE_AS_OPTIONAL_TEXT
            | abi::SQLITE_OP_VALUE_AS_OPTIONAL_BLOB
            | abi::SQLITE_OP_VALUE_AS_OPTIONAL_BOOL
    )
}

pub(crate) const fn supports_operation(op: i32) -> bool {
    is_optional_value_operation(op)
        || matches!(
            op,
            abi::SQLITE_OP_KIND_NULL
                | abi::SQLITE_OP_KIND_INT
                | abi::SQLITE_OP_KIND_FLOAT
                | abi::SQLITE_OP_KIND_TEXT
                | abi::SQLITE_OP_KIND_BLOB
                | abi::SQLITE_OP_KIND_BOOL
                | abi::SQLITE_OP_KIND_NULLABLE
                | abi::SQLITE_OP_VALIDATE_ROW
                | abi::SQLITE_OP_VALUE_NULL
                | abi::SQLITE_OP_VALUE_INT
                | abi::SQLITE_OP_VALUE_FLOAT
                | abi::SQLITE_OP_VALUE_TEXT
                | abi::SQLITE_OP_VALUE_BLOB
                | abi::SQLITE_OP_VALUE_BOOL
                | abi::SQLITE_OP_VALUE_AS_INT
                | abi::SQLITE_OP_VALUE_AS_FLOAT
                | abi::SQLITE_OP_VALUE_AS_TEXT
                | abi::SQLITE_OP_VALUE_AS_BLOB
                | abi::SQLITE_OP_VALUE_AS_BOOL
                | abi::SQLITE_OP_VALUE_IS_NULL
        )
}

pub(crate) fn dispatch_optional_value(op: i32, args: &[u64]) -> SqliteOptionalResultWords {
    let (tag, text_kind) = match op {
        abi::SQLITE_OP_VALUE_AS_OPTIONAL_INT => (abi::SQLITE_VALUE_INT, None),
        abi::SQLITE_OP_VALUE_AS_OPTIONAL_FLOAT => (abi::SQLITE_VALUE_FLOAT, None),
        abi::SQLITE_OP_VALUE_AS_OPTIONAL_TEXT => (abi::SQLITE_VALUE_TEXT, Some(OBJECT_KIND_STRING)),
        abi::SQLITE_OP_VALUE_AS_OPTIONAL_BLOB => (abi::SQLITE_VALUE_BLOB, Some(OBJECT_KIND_BYTES)),
        abi::SQLITE_OP_VALUE_AS_OPTIONAL_BOOL => (abi::SQLITE_VALUE_BOOL, None),
        _ => return optional_err(DB_ERROR_TYPE_MISMATCH),
    };
    if args.len() != 1 {
        return optional_err(DB_ERROR_TYPE_MISMATCH);
    }
    let Ok((actual_tag, _)) = value_record(args[0]) else {
        return optional_err(DB_ERROR_TYPE_MISMATCH);
    };
    if actual_tag == abi::SQLITE_VALUE_NULL {
        return optional_none();
    }
    if actual_tag != tag {
        return optional_err(DB_ERROR_TYPE_MISMATCH);
    }
    let decoded = if let Some(output_kind) = text_kind {
        as_text(args, tag, output_kind)
    } else {
        as_scalar(args, tag, DB_ERROR_TYPE_MISMATCH)
    };
    optional_from_result(decoded)
}

pub(crate) fn dispatch(
    op: i32,
    args: &[u64],
    row_descriptor: *const ObjectDescriptor,
    schema_descriptor: *const ObjectDescriptor,
) -> SqliteResultWords {
    match op {
        abi::SQLITE_OP_KIND_NULL => kind_value(args, abi::SQLITE_VALUE_NULL),
        abi::SQLITE_OP_KIND_INT => kind_value(args, abi::SQLITE_VALUE_INT),
        abi::SQLITE_OP_KIND_FLOAT => kind_value(args, abi::SQLITE_VALUE_FLOAT),
        abi::SQLITE_OP_KIND_TEXT => kind_value(args, abi::SQLITE_VALUE_TEXT),
        abi::SQLITE_OP_KIND_BLOB => kind_value(args, abi::SQLITE_VALUE_BLOB),
        abi::SQLITE_OP_KIND_BOOL => kind_value(args, abi::SQLITE_VALUE_BOOL),
        abi::SQLITE_OP_KIND_NULLABLE => nullable_kind(args),
        abi::SQLITE_OP_VALIDATE_ROW => validate_row(args, row_descriptor, schema_descriptor),
        abi::SQLITE_OP_VALUE_NULL => make_value(args, abi::SQLITE_VALUE_NULL, &[]),
        abi::SQLITE_OP_VALUE_INT => make_scalar_value(args, abi::SQLITE_VALUE_INT, true),
        abi::SQLITE_OP_VALUE_FLOAT => make_scalar_value(args, abi::SQLITE_VALUE_FLOAT, true),
        abi::SQLITE_OP_VALUE_TEXT => {
            make_text_value(args, abi::SQLITE_VALUE_TEXT, OBJECT_KIND_STRING)
        }
        abi::SQLITE_OP_VALUE_BLOB => {
            make_text_value(args, abi::SQLITE_VALUE_BLOB, OBJECT_KIND_BYTES)
        }
        abi::SQLITE_OP_VALUE_BOOL => make_scalar_value(args, abi::SQLITE_VALUE_BOOL, false),
        abi::SQLITE_OP_VALUE_AS_INT => {
            as_scalar(args, abi::SQLITE_VALUE_INT, DB_ERROR_TYPE_MISMATCH)
        }
        abi::SQLITE_OP_VALUE_AS_FLOAT => {
            as_scalar(args, abi::SQLITE_VALUE_FLOAT, DB_ERROR_TYPE_MISMATCH)
        }
        abi::SQLITE_OP_VALUE_AS_TEXT => as_text(args, abi::SQLITE_VALUE_TEXT, OBJECT_KIND_STRING),
        abi::SQLITE_OP_VALUE_AS_BLOB => as_text(args, abi::SQLITE_VALUE_BLOB, OBJECT_KIND_BYTES),
        abi::SQLITE_OP_VALUE_AS_BOOL => {
            as_scalar(args, abi::SQLITE_VALUE_BOOL, DB_ERROR_TYPE_MISMATCH)
        }
        abi::SQLITE_OP_VALUE_IS_NULL => is_null(args),
        _ => err(DB_ERROR_TYPE_MISMATCH),
    }
}

fn make_value(args: &[u64], tag: u32, payload: &[u8]) -> SqliteResultWords {
    if !args.is_empty() {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    encode_value(tag, payload)
}

fn make_scalar_value(args: &[u64], tag: u32, eight_bytes: bool) -> SqliteResultWords {
    if args.len() != 1 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let word = args[0];
    if tag == abi::SQLITE_VALUE_BOOL && word > 1 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let payload = if eight_bytes {
        word.to_le_bytes().to_vec()
    } else {
        vec![u8::from(word != 0)]
    };
    encode_value(tag, &payload)
}

fn make_text_value(args: &[u64], tag: u32, kind: u16) -> SqliteResultWords {
    if args.len() != 1 || args[0] == 0 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let payload = validate_text_object(args[0] as usize, kind);
    if payload.len() > SQLITE_VALUE_MAX_PAYLOAD {
        return err(DB_ERROR_LIMIT);
    }
    if tag == abi::SQLITE_VALUE_TEXT && str::from_utf8(payload).is_err() {
        return err(DB_ERROR_INVALID_UTF8);
    }
    encode_value(tag, payload)
}

fn encode_value(tag: u32, payload: &[u8]) -> SqliteResultWords {
    if payload.len() > SQLITE_VALUE_MAX_PAYLOAD {
        return err(DB_ERROR_LIMIT);
    }
    let Ok(length) = u32::try_from(payload.len()) else {
        return err(DB_ERROR_LIMIT);
    };
    let mut value = Vec::with_capacity(SQL_VALUE_HEADER_SIZE + payload.len());
    value.extend_from_slice(&tag.to_le_bytes());
    value.extend_from_slice(&length.to_le_bytes());
    value.extend_from_slice(payload);
    ok(alloc_text(OBJECT_KIND_BYTES, &value) as u64)
}

pub(crate) fn value_record(pointer: u64) -> Result<(u32, &'static [u8]), u64> {
    if pointer == 0 {
        return Err(DB_ERROR_TYPE_MISMATCH);
    }
    let record = validate_text_object(pointer as usize, OBJECT_KIND_BYTES);
    let mut cursor = 0;
    let tag = read_u32(record, &mut cursor).ok_or(DB_ERROR_TYPE_MISMATCH)?;
    let length = read_u32(record, &mut cursor).ok_or(DB_ERROR_TYPE_MISMATCH)? as usize;
    let payload = take(record, &mut cursor, length).ok_or(DB_ERROR_TYPE_MISMATCH)?;
    if cursor != record.len() {
        return Err(DB_ERROR_TYPE_MISMATCH);
    }
    validate_value_record(tag, payload)?;
    Ok((tag, payload))
}

fn as_scalar(args: &[u64], expected_tag: u32, failure: u64) -> SqliteResultWords {
    if args.len() != 1 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let Ok((tag, payload)) = value_record(args[0]) else {
        return err(failure);
    };
    if tag != expected_tag {
        return err(failure);
    }
    let bits = if expected_tag == abi::SQLITE_VALUE_BOOL {
        u64::from(payload[0])
    } else {
        u64::from_le_bytes(payload.try_into().map_err(|_| failure).unwrap_or([0; 8]))
    };
    ok(bits)
}

fn as_text(args: &[u64], expected_tag: u32, output_kind: u16) -> SqliteResultWords {
    if args.len() != 1 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let Ok((tag, payload)) = value_record(args[0]) else {
        return err(DB_ERROR_TYPE_MISMATCH);
    };
    if tag != expected_tag {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    if output_kind == OBJECT_KIND_STRING && str::from_utf8(payload).is_err() {
        return err(DB_ERROR_INVALID_UTF8);
    }
    ok(alloc_text(output_kind, payload) as u64)
}

fn is_null(args: &[u64]) -> SqliteResultWords {
    if args.len() != 1 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let is_null = value_record(args[0]).is_ok_and(|(tag, _)| tag == abi::SQLITE_VALUE_NULL);
    ok(u64::from(is_null))
}

fn kind_value(args: &[u64], kind: u32) -> SqliteResultWords {
    if !args.is_empty() {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    ok(u64::from(kind))
}

pub(crate) fn nullable_kind(args: &[u64]) -> SqliteResultWords {
    if args.len() != 1 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let kind = args[0];
    let allowed_bits = abi::SQLITE_KIND_NULLABLE_FLAG | 0xff;
    if kind & !allowed_bits != 0 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let base_kind = kind & 0xff;
    if base_kind > u64::from(abi::SQLITE_VALUE_BOOL) {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    if base_kind == u64::from(abi::SQLITE_VALUE_NULL) {
        return ok(base_kind);
    }
    ok(kind | abi::SQLITE_KIND_NULLABLE_FLAG)
}

fn validate_row(
    args: &[u64],
    row_descriptor: *const ObjectDescriptor,
    schema_descriptor: *const ObjectDescriptor,
) -> SqliteResultWords {
    if args.len() != 2 || args.contains(&0) {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    if row_descriptor.is_null() || schema_descriptor.is_null() {
        return err(DB_ERROR_TYPE_MISMATCH);
    }

    // SAFETY: the FFI contract requires both static descriptors to be valid.
    let row_descriptor = unsafe { &*row_descriptor };
    // SAFETY: the FFI contract requires both static descriptors to be valid.
    let schema_descriptor = unsafe { &*schema_descriptor };
    let (row_header, row_data_offset, row_element_size, row_stride) =
        array_header(args[0] as usize, row_descriptor);
    let (schema_header, schema_data_offset, schema_element_size, schema_stride) =
        array_header(args[1] as usize, schema_descriptor);
    if row_header.length > abi::SQLITE_MAX_COLUMNS || schema_header.length > abi::SQLITE_MAX_COLUMNS
    {
        return err(DB_ERROR_LIMIT);
    }
    if row_header.length != schema_header.length
        || row_element_size != std::mem::size_of::<usize>()
        || schema_element_size != std::mem::size_of::<u64>()
    {
        return err(DB_ERROR_TYPE_MISMATCH);
    }

    for index in 0..row_header.length {
        let Some(row_offset) = (args[0] as usize)
            .checked_add(row_data_offset)
            .and_then(|base| {
                index
                    .checked_mul(row_stride)
                    .and_then(|offset| base.checked_add(offset))
            })
        else {
            return err(DB_ERROR_LIMIT);
        };
        let Some(schema_offset) =
            (args[1] as usize)
                .checked_add(schema_data_offset)
                .and_then(|base| {
                    index
                        .checked_mul(schema_stride)
                        .and_then(|offset| base.checked_add(offset))
                })
        else {
            return err(DB_ERROR_LIMIT);
        };
        // SAFETY: `array_header` validated each object extent and element
        // layout; indices are bounded by the validated array lengths.
        let (row_value, kind) = unsafe {
            (
                ptr::read_unaligned(row_offset as *const usize),
                ptr::read_unaligned(schema_offset as *const u64),
            )
        };
        let allowed_bits = abi::SQLITE_KIND_NULLABLE_FLAG | 0xff;
        if row_value == 0 || kind & !allowed_bits != 0 {
            return err(DB_ERROR_TYPE_MISMATCH);
        }
        let nullable = kind & abi::SQLITE_KIND_NULLABLE_FLAG != 0;
        let expected_kind = kind & 0xff;
        if expected_kind > u64::from(abi::SQLITE_VALUE_BOOL) {
            return err(DB_ERROR_TYPE_MISMATCH);
        }
        let Ok((actual_kind, _)) = value_record(row_value as u64) else {
            return err(DB_ERROR_TYPE_MISMATCH);
        };
        let expected_matches = expected_kind == u64::from(actual_kind);
        let nullable_null_matches = nullable && actual_kind == abi::SQLITE_VALUE_NULL;
        if !expected_matches && !nullable_null_matches {
            return err(DB_ERROR_TYPE_MISMATCH);
        }
    }
    ok(0)
}

pub(crate) fn validate_value_record(tag: u32, payload: &[u8]) -> Result<(), u64> {
    if payload.len() > SQLITE_VALUE_MAX_PAYLOAD {
        return Err(DB_ERROR_LIMIT);
    }
    match tag {
        abi::SQLITE_VALUE_NULL if payload.is_empty() => Ok(()),
        abi::SQLITE_VALUE_INT | abi::SQLITE_VALUE_FLOAT if payload.len() == 8 => Ok(()),
        abi::SQLITE_VALUE_TEXT if str::from_utf8(payload).is_ok() => Ok(()),
        abi::SQLITE_VALUE_BLOB => Ok(()),
        abi::SQLITE_VALUE_BOOL if payload.len() == 1 && payload[0] <= 1 => Ok(()),
        abi::SQLITE_VALUE_NULL
        | abi::SQLITE_VALUE_INT
        | abi::SQLITE_VALUE_FLOAT
        | abi::SQLITE_VALUE_TEXT
        | abi::SQLITE_VALUE_BOOL => Err(DB_ERROR_TYPE_MISMATCH),
        _ => Err(DB_ERROR_TYPE_MISMATCH),
    }
}

pub(crate) fn optional_none() -> SqliteOptionalResultWords {
    SqliteOptionalResultWords {
        result_tag: 1,
        option_tag: 0,
        value_bits: 0,
    }
}

pub(crate) fn optional_some(value_bits: u64) -> SqliteOptionalResultWords {
    SqliteOptionalResultWords {
        result_tag: 1,
        option_tag: 1,
        value_bits,
    }
}

pub(crate) fn optional_err(error_tag: u64) -> SqliteOptionalResultWords {
    SqliteOptionalResultWords {
        result_tag: 0,
        option_tag: error_tag,
        value_bits: 0,
    }
}

pub(crate) fn optional_from_result(result: SqliteResultWords) -> SqliteOptionalResultWords {
    if result.tag == 0 {
        optional_err(result.payload)
    } else {
        optional_some(result.payload)
    }
}

pub(crate) unsafe fn write_optional_result(
    output: *mut SqliteOptionalResultWords,
    result: SqliteOptionalResultWords,
) {
    // SAFETY: caller provides three writable u64 words; write is unaligned-safe.
    unsafe { ptr::write_unaligned(output, result) };
}

pub(crate) fn read_u32(bytes: &[u8], cursor: &mut usize) -> Option<u32> {
    let end = cursor.checked_add(4)?;
    let value = u32::from_le_bytes(bytes.get(*cursor..end)?.try_into().ok()?);
    *cursor = end;
    Some(value)
}

pub(crate) fn take<'a>(bytes: &'a [u8], cursor: &mut usize, length: usize) -> Option<&'a [u8]> {
    let end = cursor.checked_add(length)?;
    let value = bytes.get(*cursor..end)?;
    *cursor = end;
    Some(value)
}

fn ok(payload: u64) -> SqliteResultWords {
    SqliteResultWords { tag: 1, payload }
}

fn err(payload: u64) -> SqliteResultWords {
    SqliteResultWords { tag: 0, payload }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pure_dispatcher_rejects_database_operations_without_touching_adapter() {
        assert!(!supports_operation(abi::SQLITE_OP_OPEN_READ_ONLY));
        assert!(!supports_operation(abi::SQLITE_OP_QUERY));
        assert!(supports_operation(abi::SQLITE_OP_VALUE_INT));
        assert!(supports_operation(abi::SQLITE_OP_KIND_NULLABLE));
        assert!(supports_operation(abi::SQLITE_OP_VALIDATE_ROW));
        assert!(supports_operation(abi::SQLITE_OP_VALUE_AS_OPTIONAL_INT));
    }

    #[test]
    fn optional_result_layout_matches_nested_result_option() {
        assert_eq!(std::mem::size_of::<SqliteOptionalResultWords>(), 24);
        assert_eq!(std::mem::align_of::<SqliteOptionalResultWords>(), 8);
    }
}
