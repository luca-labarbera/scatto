use base64::Engine as _;

use super::super::*;
use crate::json::descriptor::invalid;

pub(super) enum Scalar<'a> {
    Unit,
    Inline { bytes: [u8; 16], length: usize },
    String(&'a [u8]),
    Bytes(Vec<u8>),
}

pub(super) fn scalar<'a>(
    document: &'a JsonDocument,
    index: u32,
    kind: u8,
    native_size: usize,
) -> Result<Scalar<'a>, JsonFailure> {
    let node = document.node(index);
    match kind {
        scatto_abi::json_decode::UNIT if node.tag == JSON_NODE_NULL => Ok(Scalar::Unit),
        scatto_abi::json_decode::UNIT => Err(error(document, index, ErrorKind::WrongType)),
        scatto_abi::json_decode::BOOL => {
            if node.tag != JSON_NODE_BOOL {
                return Err(error(document, index, ErrorKind::WrongType));
            }
            if native_size != 1 {
                return Err(error(document, index, ErrorKind::Range));
            }
            Ok(inline(&[u8::from(node.data_start != 0)]))
        }
        scatto_abi::json_decode::SIGNED => {
            let value = exact_integer(document, index, true)?;
            encode_signed(document, index, value, native_size)
        }
        scatto_abi::json_decode::UNSIGNED => {
            let value = exact_integer(document, index, false)?;
            encode_unsigned(document, index, value, native_size)
        }
        scatto_abi::json_decode::FLOAT => {
            if node.tag != JSON_NODE_NUMBER {
                return Err(error(document, index, ErrorKind::WrongType));
            }
            let token = document.data(node);
            let text =
                str::from_utf8(token).map_err(|_| error(document, index, ErrorKind::Range))?;
            match native_size {
                4 => match text.parse::<f32>() {
                    Ok(value) if value.is_finite() => Ok(inline(&value.to_ne_bytes())),
                    _ => Err(error(document, index, ErrorKind::Range)),
                },
                8 => match text.parse::<f64>() {
                    Ok(value) if value.is_finite() => Ok(inline(&value.to_ne_bytes())),
                    _ => Err(error(document, index, ErrorKind::Range)),
                },
                _ => Err(error(document, index, ErrorKind::Range)),
            }
        }
        scatto_abi::json_decode::STRING => {
            if node.tag != JSON_NODE_STRING {
                return Err(error(document, index, ErrorKind::WrongType));
            }
            let value = document.data(node);
            str::from_utf8(value).map_err(|_| error(document, index, ErrorKind::Range))?;
            Ok(Scalar::String(value))
        }
        scatto_abi::json_decode::BYTES => {
            if node.tag != JSON_NODE_STRING {
                return Err(error(document, index, ErrorKind::WrongType));
            }
            let value = document.data(node);
            let decoded = scalar_base64_decode(value)
                .map_err(|_| error(document, index, ErrorKind::Range))?;
            Ok(Scalar::Bytes(decoded))
        }
        scatto_abi::json_decode::VALUE => {
            let pointer_size = std::mem::size_of::<usize>();
            let Some(value_size) = pointer_size
                .checked_add(std::mem::size_of::<u32>())
                .and_then(|size| size.checked_add(pointer_size - 1))
                .map(|size| size & !(pointer_size - 1))
            else {
                return Err(error(document, index, ErrorKind::Range));
            };
            if native_size != value_size || value_size > 16 {
                return Err(error(document, index, ErrorKind::Range));
            }
            let mut bytes = [0; 16];
            bytes[..pointer_size].copy_from_slice(&document.payload.to_ne_bytes());
            let index_start = pointer_size;
            bytes[index_start..index_start + std::mem::size_of::<u32>()]
                .copy_from_slice(&index.to_ne_bytes());
            Ok(Scalar::Inline {
                bytes,
                length: value_size,
            })
        }
        _ => Err(error(document, index, ErrorKind::Range)),
    }
}

/// Decodes the scalar wire forms used by ServiceContract v1. The generic
/// `decode<T>` wire format deliberately remains independent of this profile.
pub(super) fn service_scalar<'a>(
    document: &'a JsonDocument,
    index: u32,
    kind: u8,
    native_size: usize,
) -> Result<Scalar<'a>, JsonFailure> {
    match kind {
        scatto_abi::json_decode::SIGNED => {
            let value = service_integer(document, index, native_size)?;
            encode_signed(document, index, value, native_size)
        }
        scatto_abi::json_decode::FLOAT if native_size == 8 => {
            scalar(document, index, kind, native_size)
        }
        scatto_abi::json_decode::BOOL
        | scatto_abi::json_decode::STRING
        | scatto_abi::json_decode::BYTES => scalar(document, index, kind, native_size),
        _ => invalid(),
    }
}

/// ServiceContract integers use a decimal JSON string for `Int`/`I64`, while
/// `I32` accepts a JSON number that is mathematically integral and in range.
pub(super) fn service_integer(
    document: &JsonDocument,
    index: u32,
    native_size: usize,
) -> Result<i128, JsonFailure> {
    let node = document.node(index);
    match native_size {
        8 => {
            if node.tag != JSON_NODE_STRING {
                return Err(error(document, index, ErrorKind::WrongType));
            }
            parse_canonical_i64(document.data(node))
                .map(i128::from)
                .map_err(|()| error(document, index, ErrorKind::Range))
        }
        4 => {
            if node.tag != JSON_NODE_NUMBER {
                return Err(error(document, index, ErrorKind::WrongType));
            }
            parse_exact_i32_number(document.data(node))
                .map(i128::from)
                .map_err(|()| error(document, index, ErrorKind::Range))
        }
        _ => Err(error(document, index, ErrorKind::Range)),
    }
}

pub(super) fn exact_integer(
    document: &JsonDocument,
    index: u32,
    signed: bool,
) -> Result<i128, JsonFailure> {
    let node = document.node(index);
    if node.tag != JSON_NODE_NUMBER {
        return Err(error(document, index, ErrorKind::WrongType));
    }
    parse_integer_token(document.data(node), signed)
        .map_err(|()| error(document, index, ErrorKind::Range))
}

pub(super) fn error(document: &JsonDocument, index: u32, kind: ErrorKind) -> JsonFailure {
    match document.path(index) {
        Ok(path) => JsonFailure::new(kind, path),
        Err(failure) => failure,
    }
}

fn parse_integer_token(token: &[u8], signed: bool) -> Result<i128, ()> {
    if token.is_empty() || token.iter().any(|byte| matches!(byte, b'.' | b'e' | b'E')) {
        return Err(());
    }
    let (negative, digits) = match token.first() {
        Some(b'-') if signed => (true, &token[1..]),
        Some(b'-') => return Err(()),
        _ => (false, token),
    };
    if digits.is_empty()
        || digits.iter().any(|byte| !byte.is_ascii_digit())
        || (digits.len() > 1 && digits[0] == b'0')
    {
        return Err(());
    }
    let text = str::from_utf8(token).map_err(|_| ())?;
    if negative {
        text.parse::<i128>().map_err(|_| ())
    } else if signed {
        text.parse::<i128>().map_err(|_| ())
    } else {
        text.parse::<u64>().map(i128::from).map_err(|_| ())
    }
}

fn parse_canonical_i64(token: &[u8]) -> Result<i64, ()> {
    let digits = match token.first() {
        Some(b'0') if token.len() == 1 => return Ok(0),
        Some(b'-') => {
            let digits = &token[1..];
            if digits.is_empty()
                || digits[0] == b'0'
                || digits.iter().any(|byte| !byte.is_ascii_digit())
            {
                return Err(());
            }
            digits
        }
        Some(b'1'..=b'9') => {
            if token.iter().any(|byte| !byte.is_ascii_digit()) {
                return Err(());
            }
            token
        }
        _ => return Err(()),
    };
    if digits.iter().any(|byte| !byte.is_ascii_digit()) {
        return Err(());
    }
    str::from_utf8(token)
        .map_err(|_| ())?
        .parse::<i64>()
        .map_err(|_| ())
}

/// Converts a JSON decimal token to an exact i32 without using binary floating
/// point. The JSON parser has already validated the number grammar.
fn parse_exact_i32_number(token: &[u8]) -> Result<i32, ()> {
    if token.is_empty() {
        return Err(());
    }
    let negative = token.first() == Some(&b'-');
    let start = if negative { 1 } else { 0 };
    let exponent_start = token
        .iter()
        .position(|byte| matches!(byte, b'e' | b'E'))
        .unwrap_or(token.len());
    if exponent_start < start {
        return Err(());
    }
    let mantissa = &token[start..exponent_start];
    let exponent = if exponent_start < token.len() {
        decimal_exponent(&token[exponent_start + 1..])?
    } else {
        0
    };
    let fraction_digits = mantissa
        .iter()
        .position(|byte| *byte == b'.')
        .map_or(0, |dot| mantissa.len() - dot - 1);

    let mut significant_digits = 0usize;
    let mut nonzero_seen = false;
    for byte in mantissa.iter().copied().filter(|byte| *byte != b'.') {
        if !byte.is_ascii_digit() {
            return Err(());
        }
        if byte != b'0' || nonzero_seen {
            nonzero_seen = true;
            significant_digits += 1;
        }
    }
    if !nonzero_seen {
        return Ok(0);
    }

    let shift = exponent.saturating_sub(i64::try_from(fraction_digits).map_err(|_| ())?);
    let kept_digits = if shift < 0 {
        let removed = usize::try_from(shift.unsigned_abs()).map_err(|_| ())?;
        if removed > significant_digits {
            return Err(());
        }
        for byte in mantissa
            .iter()
            .rev()
            .copied()
            .filter(|byte| *byte != b'.')
            .take(removed)
        {
            if byte != b'0' {
                return Err(());
            }
        }
        significant_digits - removed
    } else {
        significant_digits
            .checked_add(usize::try_from(shift).map_err(|_| ())?)
            .ok_or(())?
    };
    if kept_digits > 10 {
        return Err(());
    }

    let significant_to_keep = kept_digits.min(significant_digits);
    let mut magnitude = 0u64;
    let mut remaining = significant_to_keep;
    let mut started = false;
    for byte in mantissa.iter().copied().filter(|byte| *byte != b'.') {
        if !byte.is_ascii_digit() {
            return Err(());
        }
        if !started && byte == b'0' {
            continue;
        }
        started = true;
        if remaining == 0 {
            break;
        }
        magnitude = magnitude
            .checked_mul(10)
            .and_then(|value| value.checked_add(u64::from(byte - b'0')))
            .ok_or(())?;
        remaining -= 1;
    }
    if remaining != 0 {
        return Err(());
    }
    for _ in significant_to_keep..kept_digits {
        magnitude = magnitude.checked_mul(10).ok_or(())?;
    }

    if negative {
        let limit = i32::MAX as u64 + 1;
        if magnitude > limit {
            return Err(());
        }
        if magnitude == limit {
            Ok(i32::MIN)
        } else {
            Ok(-(i32::try_from(magnitude).map_err(|_| ())?))
        }
    } else {
        i32::try_from(magnitude).map_err(|_| ())
    }
}

fn decimal_exponent(token: &[u8]) -> Result<i64, ()> {
    let (negative, digits) = match token.first() {
        Some(b'-') => (true, &token[1..]),
        Some(b'+') => (false, &token[1..]),
        _ => (false, token),
    };
    if digits.is_empty() || digits.iter().any(|byte| !byte.is_ascii_digit()) {
        return Err(());
    }
    // The source is bounded to a few MiB. Saturating well above that bound is
    // enough to distinguish every exponent that could produce an i32.
    const EXPONENT_LIMIT: i64 = 8_000_000;
    let value = digits.iter().fold(0i64, |value, byte| {
        value
            .saturating_mul(10)
            .saturating_add(i64::from(byte - b'0'))
            .min(EXPONENT_LIMIT)
    });
    Ok(if negative { -value } else { value })
}

fn encode_signed<'a>(
    document: &JsonDocument,
    index: u32,
    value: i128,
    native_size: usize,
) -> Result<Scalar<'a>, JsonFailure> {
    match native_size {
        1 => i8::try_from(value)
            .map(|value| inline(&value.to_ne_bytes()))
            .map_err(|_| error(document, index, ErrorKind::Range)),
        2 => i16::try_from(value)
            .map(|value| inline(&value.to_ne_bytes()))
            .map_err(|_| error(document, index, ErrorKind::Range)),
        4 => i32::try_from(value)
            .map(|value| inline(&value.to_ne_bytes()))
            .map_err(|_| error(document, index, ErrorKind::Range)),
        8 => i64::try_from(value)
            .map(|value| inline(&value.to_ne_bytes()))
            .map_err(|_| error(document, index, ErrorKind::Range)),
        _ => Err(error(document, index, ErrorKind::Range)),
    }
}

fn encode_unsigned<'a>(
    document: &JsonDocument,
    index: u32,
    value: i128,
    native_size: usize,
) -> Result<Scalar<'a>, JsonFailure> {
    match native_size {
        1 => u8::try_from(value)
            .map(|value| inline(&value.to_ne_bytes()))
            .map_err(|_| error(document, index, ErrorKind::Range)),
        2 => u16::try_from(value)
            .map(|value| inline(&value.to_ne_bytes()))
            .map_err(|_| error(document, index, ErrorKind::Range)),
        4 => u32::try_from(value)
            .map(|value| inline(&value.to_ne_bytes()))
            .map_err(|_| error(document, index, ErrorKind::Range)),
        8 => u64::try_from(value)
            .map(|value| inline(&value.to_ne_bytes()))
            .map_err(|_| error(document, index, ErrorKind::Range)),
        _ => Err(error(document, index, ErrorKind::Range)),
    }
}

fn inline<'a>(bytes: &[u8]) -> Scalar<'a> {
    let mut storage = [0; 16];
    let length = bytes.len();
    storage[..length].copy_from_slice(bytes);
    Scalar::Inline {
        bytes: storage,
        length,
    }
}

fn scalar_base64_decode(input: &[u8]) -> Result<Vec<u8>, ()> {
    base64::engine::general_purpose::STANDARD
        .decode(input)
        .map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::{
        parse_canonical_i64, parse_exact_i32_number, parse_integer_token, scalar_base64_decode,
    };

    #[test]
    fn exact_integer_tokens_preserve_signedness_and_range() {
        assert_eq!(
            parse_integer_token(b"-9223372036854775808", true),
            Ok(i64::MIN.into())
        );
        assert_eq!(
            parse_integer_token(b"18446744073709551615", false),
            Ok(u64::MAX.into())
        );
        assert!(parse_integer_token(b"18446744073709551616", false).is_err());
        assert!(parse_integer_token(b"-0", false).is_err());
    }

    #[test]
    fn integer_decoder_rejects_fraction_exponent_and_non_json_integer_forms() {
        for token in [b"1.0".as_slice(), b"1e0", b"+1", b"01", b"-"] {
            assert!(
                parse_integer_token(token, true).is_err(),
                "accepted {token:?}"
            );
        }
    }

    #[test]
    fn service_i64_requires_canonical_decimal_strings() {
        for (token, expected) in [
            (b"0".as_slice(), 0),
            (b"42", 42),
            (b"-42", -42),
            (b"9223372036854775807", i64::MAX),
            (b"-9223372036854775808", i64::MIN),
        ] {
            assert_eq!(parse_canonical_i64(token), Ok(expected));
        }
        for token in [
            b"-0".as_slice(),
            b"+1",
            b"01",
            b"-01",
            b" 1",
            b"1 ",
            b"9223372036854775808",
            b"-9223372036854775809",
            b"",
        ] {
            assert!(
                parse_canonical_i64(token).is_err(),
                "accepted noncanonical i64 {token:?}"
            );
        }
    }

    #[test]
    fn service_i32_accepts_only_exact_integral_json_number_spellings() {
        for (token, expected) in [
            (b"0".as_slice(), 0),
            (b"-0.0", 0),
            (b"1", 1),
            (b"1.0", 1),
            (b"1e0", 1),
            (b"1.20e1", 12),
            (b"100e-2", 1),
            (b"-2147483648", i32::MIN),
            (b"2147483647.0", i32::MAX),
        ] {
            assert_eq!(parse_exact_i32_number(token), Ok(expected), "{token:?}");
        }
        for token in [
            b"1.1".as_slice(),
            b"1e-1",
            b"2147483648",
            b"-2147483649",
            b"1e1000000000",
            b"1e-1000000000",
        ] {
            assert!(
                parse_exact_i32_number(token).is_err(),
                "accepted nonintegral or out-of-range i32 {token:?}"
            );
        }
    }

    #[test]
    fn standard_base64_requires_canonical_rfc4648_padding() {
        for (encoded, expected) in [
            (b"".as_slice(), b"".as_slice()),
            (b"Zg==", b"f"),
            (b"Zm8=", b"fo"),
            (b"Zm9v", b"foo"),
        ] {
            let decoded = scalar_base64_decode(encoded).expect("valid base64");
            assert_eq!(decoded.as_slice(), expected);
        }
        for encoded in [b"Zg".as_slice(), b"Zh==", b"Zg===", b"Zm9v\n", b"_w=="] {
            assert!(
                scalar_base64_decode(encoded).is_err(),
                "accepted {encoded:?}"
            );
        }
    }
}
