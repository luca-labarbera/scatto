//! Managed values and FFI for the compiler-recognised `std.toml` surface.

use std::mem::size_of;
use std::ptr;
use std::slice;
use std::str;

use scatto_abi::{
    TOML_ERROR_INVALID_PATH, TOML_ERROR_LIMIT, TOML_ERROR_MISSING, TOML_ERROR_SYNTAX,
    TOML_ERROR_WRONG_TYPE, TOML_GET_BOOL, TOML_GET_INT, TOML_GET_STRING,
    TOML_SCHEMA_ERROR_INVALID_SCHEMA, TOML_SCHEMA_ERROR_LIMIT, TOML_SCHEMA_ERROR_MISSING,
    TOML_SCHEMA_ERROR_SYNTAX, TOML_SCHEMA_ERROR_UNKNOWN_FIELD, TOML_SCHEMA_ERROR_WRONG_TYPE,
};

use crate::toml_core::{self, Error as CoreError, SchemaError, Value};
use crate::{
    GC_MAX_ALLOCATION, OBJECT_DESCRIPTOR_MAGIC, OBJECT_DESCRIPTOR_VERSION, OBJECT_KIND_STRING,
    OBJECT_KIND_TOML, ObjectDescriptor, alloc_raw, alloc_text, managed_text_bytes, object_view,
    runtime_failure,
};

const TOML_RESULT_SIZE: usize = 24;
const TOML_RESULT_OK: u32 = 1;
const TOML_RESULT_ERR: u32 = 0;

const TOML_DOCUMENT_LENGTH_SIZE: usize = size_of::<usize>();

static TOML_DOCUMENT_DESCRIPTOR: ObjectDescriptor = ObjectDescriptor {
    magic: OBJECT_DESCRIPTOR_MAGIC,
    version: OBJECT_DESCRIPTOR_VERSION,
    kind: OBJECT_KIND_TOML,
    align: 8,
    payload_align: 8,
    root_blob: 0,
    root_offset: 0,
    reserved: 0,
};

fn checked_output(output: *mut u8) -> usize {
    if output.is_null() || (output as usize).checked_add(TOML_RESULT_SIZE).is_none() {
        runtime_failure("scatto runtime: invalid TOML result storage\n");
    }
    output as usize
}

fn write_error(output: usize, tag: u32, payload: i64) {
    // SAFETY: the FFI contract requires a writable 24-byte result; the entry
    // point checks the address before handing it to this helper.
    unsafe {
        ptr::write_bytes(output as *mut u8, 0, TOML_RESULT_SIZE);
        ptr::write_unaligned(output as *mut u32, TOML_RESULT_ERR);
        ptr::write_unaligned((output + 8) as *mut u32, tag);
        ptr::write_unaligned((output + 16) as *mut i64, payload);
    }
}

fn write_pointer_error(output: usize, tag: u32, payload: usize) {
    // SAFETY: the FFI contract requires a writable 24-byte result; the entry
    // point checks the address before handing it to this helper. The nested
    // error payload is a pointer-sized managed String field at byte offset 16.
    unsafe {
        ptr::write_bytes(output as *mut u8, 0, TOML_RESULT_SIZE);
        ptr::write_unaligned(output as *mut u32, TOML_RESULT_ERR);
        ptr::write_unaligned((output + 8) as *mut u32, tag);
        ptr::write_unaligned((output + 16) as *mut usize, payload);
    }
}

fn write_core_error(output: usize, error: CoreError) {
    match error {
        CoreError::Syntax(offset) => write_error(
            output,
            TOML_ERROR_SYNTAX,
            i64::try_from(offset).unwrap_or_else(|_| {
                runtime_failure("scatto runtime: TOML syntax offset overflow\n")
            }),
        ),
        CoreError::Limit => write_error(output, TOML_ERROR_LIMIT, 0),
        CoreError::InvalidPath => write_error(output, TOML_ERROR_INVALID_PATH, 0),
        CoreError::InvalidSnapshot => {
            runtime_failure("scatto runtime: invalid managed TOML snapshot\n")
        }
    }
}

fn write_pointer(output: usize, value: usize) {
    // SAFETY: the FFI contract requires a writable 24-byte result; the entry
    // point checks the address before handing it to this helper.
    unsafe {
        ptr::write_bytes(output as *mut u8, 0, TOML_RESULT_SIZE);
        ptr::write_unaligned(output as *mut u32, TOML_RESULT_OK);
        ptr::write_unaligned((output + 8) as *mut usize, value);
    }
}

fn write_schema_error(output: usize, error: SchemaError) {
    match error {
        SchemaError::Syntax(offset) => write_error(
            output,
            TOML_SCHEMA_ERROR_SYNTAX,
            i64::try_from(offset).unwrap_or_else(|_| {
                runtime_failure("scatto runtime: TOML schema syntax offset overflow\n")
            }),
        ),
        SchemaError::InvalidSchema(path) => {
            write_schema_path_error(output, TOML_SCHEMA_ERROR_INVALID_SCHEMA, &path)
        }
        SchemaError::Missing(path) => {
            write_schema_path_error(output, TOML_SCHEMA_ERROR_MISSING, &path)
        }
        SchemaError::WrongType(path) => {
            write_schema_path_error(output, TOML_SCHEMA_ERROR_WRONG_TYPE, &path)
        }
        SchemaError::UnknownField(path) => {
            write_schema_path_error(output, TOML_SCHEMA_ERROR_UNKNOWN_FIELD, &path)
        }
        SchemaError::Limit => write_error(output, TOML_SCHEMA_ERROR_LIMIT, 0),
        SchemaError::InvalidSnapshot => {
            runtime_failure("scatto runtime: invalid managed TOML snapshot\n")
        }
    }
}

fn write_schema_path_error(output: usize, tag: u32, path: &str) {
    if path.len() > toml_core::MAX_PATH_BYTES {
        write_error(output, TOML_SCHEMA_ERROR_LIMIT, 0);
        return;
    }

    // The core limits these payloads to an RFC6901 path. This extra validation
    // keeps the managed error field bounded if a future core path changes.
    if path.len() > GC_MAX_ALLOCATION {
        write_error(output, TOML_SCHEMA_ERROR_LIMIT, 0);
        return;
    }

    let payload = alloc_text(OBJECT_KIND_STRING, path.as_bytes());
    // No managed allocation may occur between allocating the error String and
    // publishing it into the compiler-described Result<TomlDocument,
    // TomlSchemaError> result storage.
    write_pointer_error(output, tag, payload);
}

fn allocate_document(bytes: &[u8]) -> Option<usize> {
    if bytes.len() > toml_core::MAX_SNAPSHOT_BYTES {
        return None;
    }
    let payload_size = TOML_DOCUMENT_LENGTH_SIZE.checked_add(bytes.len())?;
    if payload_size > GC_MAX_ALLOCATION {
        return None;
    }

    let document = alloc_raw(
        &TOML_DOCUMENT_DESCRIPTOR as *const ObjectDescriptor as usize,
        payload_size,
    );
    // SAFETY: alloc_raw returned a live allocation with exactly the checked
    // payload size; the prefix and all following snapshot bytes are initialized.
    unsafe {
        ptr::write_unaligned(document as *mut usize, bytes.len());
        if !bytes.is_empty() {
            ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                (document + TOML_DOCUMENT_LENGTH_SIZE) as *mut u8,
                bytes.len(),
            );
        }
    }
    Some(document)
}

fn write_integer(output: usize, value: i64) {
    // SAFETY: the FFI contract requires a writable 24-byte result; the entry
    // point checks the address before handing it to this helper.
    unsafe {
        ptr::write_bytes(output as *mut u8, 0, TOML_RESULT_SIZE);
        ptr::write_unaligned(output as *mut u32, TOML_RESULT_OK);
        ptr::write_unaligned((output + 8) as *mut i64, value);
    }
}

fn write_boolean(output: usize, value: bool) {
    // SAFETY: the FFI contract requires a writable 24-byte result; the entry
    // point checks the address before handing it to this helper.
    unsafe {
        ptr::write_bytes(output as *mut u8, 0, TOML_RESULT_SIZE);
        ptr::write_unaligned(output as *mut u32, TOML_RESULT_OK);
        ptr::write_unaligned((output + 8) as *mut u8, u8::from(value));
    }
}

fn with_document<T>(payload: usize, operation: impl FnOnce(&[u8]) -> T) -> T {
    let view = object_view(payload);
    if !ptr::eq(view.descriptor, &TOML_DOCUMENT_DESCRIPTOR) {
        runtime_failure("scatto runtime: TOML document has the wrong object kind\n");
    }
    let payload_size = view.payload_size;
    if !(TOML_DOCUMENT_LENGTH_SIZE..=GC_MAX_ALLOCATION).contains(&payload_size) {
        runtime_failure("scatto runtime: invalid TOML document size\n");
    }

    // SAFETY: object_view established a live payload, the descriptor matches
    // TOML, and the checked size covers this prefix.
    let raw_length = unsafe { ptr::read_unaligned(payload as *const usize) };
    if raw_length > toml_core::MAX_SNAPSHOT_BYTES {
        runtime_failure("scatto runtime: TOML snapshot exceeds its bound\n");
    }
    let expected_size = TOML_DOCUMENT_LENGTH_SIZE
        .checked_add(raw_length)
        .unwrap_or_else(|| runtime_failure("scatto runtime: TOML document size overflow\n"));
    if expected_size != payload_size {
        runtime_failure("scatto runtime: invalid TOML document length\n");
    }

    // SAFETY: the live managed payload has the exact validated size and the
    // prefix bounds this immutable snapshot slice. Callers keep the document
    // rooted for the full operation, including any result-string allocation.
    let bytes = unsafe {
        slice::from_raw_parts(
            (payload + TOML_DOCUMENT_LENGTH_SIZE) as *const u8,
            raw_length,
        )
    };
    operation(bytes)
}

/// Parses a managed Scatto string into an immutable managed TOML document.
///
/// # Safety
/// `input` must be a live, rooted managed String for the duration of this call.
/// `output` must point to at least 24 writable bytes for
/// `Result<TomlDocument, TomlError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_toml_parse(input: *const u8, output: *mut u8) {
    let output = checked_output(output);
    if input.is_null() {
        runtime_failure("scatto runtime: missing TOML input\n");
    }
    let input = managed_text_bytes(input as usize, OBJECT_KIND_STRING);
    let source = str::from_utf8(input)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: corrupted TOML input String\n"));
    let bytes = match toml_core::parse(source) {
        Ok(bytes) => bytes,
        Err(error) => {
            write_core_error(output, error);
            return;
        }
    };
    let Some(document) = allocate_document(&bytes) else {
        write_error(output, TOML_ERROR_LIMIT, 0);
        return;
    };
    write_pointer(output, document);
}

/// Applies a bounded schema to an immutable managed TOML document.
///
/// # Safety
/// `document` and `schema` must be live, rooted managed values of types
/// `TomlDocument` and String for the duration of this call. `output` must point
/// to at least 24 writable bytes for
/// `Result<TomlDocument, TomlSchemaError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_toml_apply_schema(
    document: *const u8,
    schema: *const u8,
    output: *mut u8,
) {
    let output = checked_output(output);
    if document.is_null() || schema.is_null() {
        runtime_failure("scatto runtime: missing TOML schema argument\n");
    }

    let schema_bytes = managed_text_bytes(schema as usize, OBJECT_KIND_STRING);
    if schema_bytes.len() > toml_core::MAX_SCHEMA_BYTES {
        write_error(output, TOML_SCHEMA_ERROR_LIMIT, 0);
        return;
    }
    let schema = str::from_utf8(schema_bytes)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: corrupted TOML schema String\n"));

    with_document(document as usize, |bytes| {
        let snapshot = match toml_core::apply_schema(bytes, schema) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                write_schema_error(output, error);
                return;
            }
        };

        let Some(document) = allocate_document(&snapshot) else {
            write_error(output, TOML_SCHEMA_ERROR_LIMIT, 0);
            return;
        };
        write_pointer(output, document);
    });
}

/// Looks up one typed value in an immutable managed TOML document.
///
/// `kind` is 1 for String, 2 for Int and 3 for Bool. Other TOML values are
/// deliberately not converted by this first typed surface.
///
/// # Safety
/// `document` and `path` must be live, rooted managed values of types
/// `TomlDocument` and String for the duration of this call. `output` must point
/// to at least 24 writable bytes for the corresponding `Result<T, TomlError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_toml_get(
    document: *const u8,
    path: *const u8,
    kind: u64,
    output: *mut u8,
) {
    let output = checked_output(output);
    if document.is_null() || path.is_null() {
        runtime_failure("scatto runtime: missing TOML lookup argument\n");
    }
    if !matches!(kind, TOML_GET_STRING | TOML_GET_INT | TOML_GET_BOOL) {
        runtime_failure("scatto runtime: invalid TOML lookup kind\n");
    }

    let path_bytes = managed_text_bytes(path as usize, OBJECT_KIND_STRING);
    let path = str::from_utf8(path_bytes)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: corrupted TOML path String\n"));

    with_document(document as usize, |bytes| {
        let value = match toml_core::lookup(bytes, path) {
            Ok(Some(value)) => value,
            Ok(None) => {
                write_error(output, TOML_ERROR_MISSING, 0);
                return;
            }
            Err(error) => {
                write_core_error(output, error);
                return;
            }
        };

        match (kind, value) {
            (TOML_GET_STRING, Value::String(value)) => {
                // The caller roots the document across this allocation; the
                // snapshot is immutable and the managed allocation does not move.
                let value = alloc_text(OBJECT_KIND_STRING, value.as_bytes());
                write_pointer(output, value);
            }
            (TOML_GET_INT, Value::Int(value)) => write_integer(output, value),
            (TOML_GET_BOOL, Value::Bool(value)) => write_boolean(output, value),
            _ => write_error(output, TOML_ERROR_WRONG_TYPE, 0),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_u32(bytes: &[u8], offset: usize) -> u32 {
        u32::from_ne_bytes(bytes[offset..offset + 4].try_into().unwrap())
    }

    fn read_i64(bytes: &[u8], offset: usize) -> i64 {
        i64::from_ne_bytes(bytes[offset..offset + 8].try_into().unwrap())
    }

    #[test]
    fn syntax_error_uses_nested_error_payload_layout() {
        let mut output = [0xff; TOML_RESULT_SIZE];
        write_error(output.as_mut_ptr() as usize, TOML_ERROR_SYNTAX, 37);
        assert_eq!(read_u32(&output, 0), TOML_RESULT_ERR);
        assert_eq!(read_u32(&output, 8), TOML_ERROR_SYNTAX);
        assert_eq!(read_i64(&output, 16), 37);
        assert!(output[4..8].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn scalar_results_write_the_outer_payload_at_offset_eight() {
        let mut output = [0xff; TOML_RESULT_SIZE];
        write_integer(output.as_mut_ptr() as usize, -23);
        assert_eq!(read_u32(&output, 0), TOML_RESULT_OK);
        assert_eq!(read_i64(&output, 8), -23);

        write_boolean(output.as_mut_ptr() as usize, true);
        assert_eq!(read_u32(&output, 0), TOML_RESULT_OK);
        assert_eq!(output[8], 1);
        assert!(output[9..].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn schema_error_string_uses_variant_tag_and_managed_pointer_offsets() {
        let mut output = [0xff; TOML_RESULT_SIZE];
        // This verifies the FFI wire layout only; the compiler's root
        // descriptor is covered by the corresponding MIR/layout tests.
        let path_pointer = 0x1234usize;
        write_pointer_error(
            output.as_mut_ptr() as usize,
            TOML_SCHEMA_ERROR_UNKNOWN_FIELD,
            path_pointer,
        );

        assert_eq!(read_u32(&output, 0), TOML_RESULT_ERR);
        assert_eq!(read_u32(&output, 8), TOML_SCHEMA_ERROR_UNKNOWN_FIELD);
        assert_eq!(
            usize::from_ne_bytes(output[16..24].try_into().unwrap()),
            path_pointer
        );
        assert!(output[4..8].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn schema_syntax_and_limit_errors_keep_the_scalar_payload_layout() {
        let mut output = [0xff; TOML_RESULT_SIZE];
        write_error(output.as_mut_ptr() as usize, TOML_SCHEMA_ERROR_SYNTAX, 19);
        assert_eq!(read_u32(&output, 0), TOML_RESULT_ERR);
        assert_eq!(read_u32(&output, 8), TOML_SCHEMA_ERROR_SYNTAX);
        assert_eq!(read_i64(&output, 16), 19);

        write_error(output.as_mut_ptr() as usize, TOML_SCHEMA_ERROR_LIMIT, 0);
        assert_eq!(read_u32(&output, 0), TOML_RESULT_ERR);
        assert_eq!(read_u32(&output, 8), TOML_SCHEMA_ERROR_LIMIT);
        assert!(output[16..].iter().all(|byte| *byte == 0));
    }
}
