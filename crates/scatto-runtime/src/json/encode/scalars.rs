use scatto_abi::json_decode as abi;

use crate::{OBJECT_KIND_BYTES, OBJECT_KIND_STRING, runtime_failure, validate_text_object};

use super::super::ErrorKind;

pub(super) enum Scalar<'a> {
    Literal(&'static [u8]),
    Number(String),
    String(&'a [u8]),
    Bytes(&'a [u8]),
}

pub(super) fn scalar(kind: u8, native: &[u8]) -> Result<Scalar<'_>, ErrorKind> {
    match kind {
        abi::UNIT => {
            if !native.is_empty() {
                malformed("unit JSON value has a nonzero native size\n");
            }
            Ok(Scalar::Literal(b"null"))
        }
        abi::BOOL => match read::<1>(native, "bool JSON value has an invalid native size\n")[0] {
            0 => Ok(Scalar::Literal(b"false")),
            1 => Ok(Scalar::Literal(b"true")),
            _ => malformed("bool JSON value is not zero or one\n"),
        },
        abi::SIGNED => Ok(Scalar::Number(read_signed(native).to_string())),
        abi::UNSIGNED => Ok(Scalar::Number(read_unsigned(native).to_string())),
        abi::FLOAT => float(native),
        abi::STRING => {
            let payload = read_pointer(native, "String JSON value has an invalid native size\n");
            Ok(Scalar::String(validate_text_object(
                payload,
                OBJECT_KIND_STRING,
            )))
        }
        abi::BYTES => {
            let payload = read_pointer(native, "Bytes JSON value has an invalid native size\n");
            Ok(Scalar::Bytes(validate_text_object(
                payload,
                OBJECT_KIND_BYTES,
            )))
        }
        _ => malformed("invalid scalar kind in JSON encoder descriptor\n"),
    }
}

pub(super) fn validate_refinement(
    native: &[u8],
    kind: u8,
    constraints: impl Iterator<Item = (u8, i128, i128)>,
) -> Result<(), ErrorKind> {
    let value = match kind {
        abi::SIGNED => read_signed(native),
        abi::UNSIGNED => read_unsigned(native),
        _ => malformed("invalid refinement base kind in JSON encoder descriptor\n"),
    };

    let mut has_constraint = false;
    for (op, bound, upper) in constraints {
        has_constraint = true;
        let valid = match op {
            abi::LESS => value < bound,
            abi::LESS_EQUAL => value <= bound,
            abi::GREATER => value > bound,
            abi::GREATER_EQUAL => value >= bound,
            abi::EQUAL => value == bound,
            abi::NOT_EQUAL => value != bound,
            abi::IN_RANGE => (bound..=upper).contains(&value),
            _ => malformed("invalid refinement operator in JSON encoder descriptor\n"),
        };
        if !valid {
            return Err(ErrorKind::Range);
        }
    }
    if !has_constraint {
        malformed("refinement JSON encoder descriptor has no constraints\n");
    }
    Ok(())
}

fn float(native: &[u8]) -> Result<Scalar<'_>, ErrorKind> {
    match native.len() {
        4 => {
            let value = f32::from_ne_bytes(read::<4>(native, "invalid f32 native size\n"));
            if !value.is_finite() {
                return Err(ErrorKind::Range);
            }
            Ok(Scalar::Number(format!("{value:?}")))
        }
        8 => {
            let value = f64::from_ne_bytes(read::<8>(native, "invalid f64 native size\n"));
            if !value.is_finite() {
                return Err(ErrorKind::Range);
            }
            Ok(Scalar::Number(format!("{value:?}")))
        }
        _ => malformed("float JSON value has an invalid native size\n"),
    }
}

fn read_signed(native: &[u8]) -> i128 {
    match native.len() {
        1 => i8::from_ne_bytes(read::<1>(native, "invalid i8 native size\n")).into(),
        2 => i16::from_ne_bytes(read::<2>(native, "invalid i16 native size\n")).into(),
        4 => i32::from_ne_bytes(read::<4>(native, "invalid i32 native size\n")).into(),
        8 => i64::from_ne_bytes(read::<8>(native, "invalid i64 native size\n")).into(),
        _ => malformed("signed JSON value has an invalid native size\n"),
    }
}

fn read_unsigned(native: &[u8]) -> i128 {
    match native.len() {
        1 => u8::from_ne_bytes(read::<1>(native, "invalid u8 native size\n")).into(),
        2 => u16::from_ne_bytes(read::<2>(native, "invalid u16 native size\n")).into(),
        4 => u32::from_ne_bytes(read::<4>(native, "invalid u32 native size\n")).into(),
        8 => u64::from_ne_bytes(read::<8>(native, "invalid u64 native size\n")).into(),
        _ => malformed("unsigned JSON value has an invalid native size\n"),
    }
}

fn read_pointer(native: &[u8], message: &str) -> usize {
    if native.len() != std::mem::size_of::<usize>() {
        malformed(message);
    }
    let bytes: [u8; std::mem::size_of::<usize>()] =
        native.try_into().unwrap_or_else(|_| malformed(message));
    let pointer = usize::from_ne_bytes(bytes);
    if pointer == 0 {
        malformed("null managed text pointer in JSON encoder\n");
    }
    pointer
}

fn read<const N: usize>(native: &[u8], message: &str) -> [u8; N] {
    native.try_into().unwrap_or_else(|_| malformed(message))
}

fn malformed(message: &str) -> ! {
    runtime_failure(message)
}
