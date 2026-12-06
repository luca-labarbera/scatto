use base64::Engine as _;

use super::super::*;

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
    use super::{parse_integer_token, scalar_base64_decode};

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
