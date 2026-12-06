use std::borrow::Cow;

use crate::{
    OBJECT_KIND_BYTES, OBJECT_KIND_STRING, alloc_text, validate_text_object, write_text_result,
};

const MAX_DECODE_BYTES: usize = 16 * 1024 * 1024;

// Unicode code points for bytes 0x80 through 0x9F, from the WHATWG Windows-1252 index.
// Other bytes map to their numeric Unicode code point.
const WINDOWS_1252_C1: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

#[derive(Debug, PartialEq, Eq)]
enum CharsetError {
    UnknownEncoding = scatto_abi::CHARSET_ERROR_UNKNOWN_ENCODING as isize,
    InvalidSequence = scatto_abi::CHARSET_ERROR_INVALID_SEQUENCE as isize,
    Limit = scatto_abi::CHARSET_ERROR_LIMIT as isize,
}

enum Encoding {
    Utf8,
    Windows1252,
    Utf16Le,
    Utf16Be,
}

impl Encoding {
    fn from_label(label: &[u8]) -> Result<Self, CharsetError> {
        let label = label.trim_ascii();
        if label.is_empty()
            || label.eq_ignore_ascii_case(b"utf-8")
            || label.eq_ignore_ascii_case(b"utf8")
        {
            Ok(Self::Utf8)
        } else if label.eq_ignore_ascii_case(b"windows-1252")
            || label.eq_ignore_ascii_case(b"cp1252")
        {
            Ok(Self::Windows1252)
        } else if label.eq_ignore_ascii_case(b"utf-16le") || label.eq_ignore_ascii_case(b"utf-16") {
            Ok(Self::Utf16Le)
        } else if label.eq_ignore_ascii_case(b"utf-16be") {
            Ok(Self::Utf16Be)
        } else {
            Err(CharsetError::UnknownEncoding)
        }
    }
}

fn decode<'a>(input: &'a [u8], label: &[u8], limit: usize) -> Result<Cow<'a, str>, CharsetError> {
    if input.len() > limit {
        return Err(CharsetError::Limit);
    }
    let (encoding, bytes) = if let Some(bytes) = input.strip_prefix(b"\xef\xbb\xbf") {
        (Encoding::Utf8, bytes)
    } else if let Some(bytes) = input.strip_prefix(b"\xff\xfe") {
        (Encoding::Utf16Le, bytes)
    } else if let Some(bytes) = input.strip_prefix(b"\xfe\xff") {
        (Encoding::Utf16Be, bytes)
    } else {
        (Encoding::from_label(label)?, input)
    };
    match encoding {
        Encoding::Utf8 => std::str::from_utf8(bytes)
            .map(Cow::Borrowed)
            .map_err(|_| CharsetError::InvalidSequence),
        Encoding::Windows1252 => {
            let chars = bytes.iter().map(|&byte| {
                Ok(match byte {
                    0x80..=0x9f => WINDOWS_1252_C1[usize::from(byte - 0x80)],
                    _ => char::from(byte),
                })
            });
            collect_bounded(chars, bytes.len(), limit).map(Cow::Owned)
        }
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let (pairs, remainder) = bytes.as_chunks::<2>();
            if !remainder.is_empty() {
                return Err(CharsetError::InvalidSequence);
            }
            let units = pairs.iter().map(|&pair| match encoding {
                Encoding::Utf16Le => u16::from_le_bytes(pair),
                _ => u16::from_be_bytes(pair),
            });
            let chars = char::decode_utf16(units)
                .map(|result| result.map_err(|_| CharsetError::InvalidSequence));
            collect_bounded(chars, pairs.len(), limit).map(Cow::Owned)
        }
    }
}

fn collect_bounded(
    chars: impl Iterator<Item = Result<char, CharsetError>>,
    initial_capacity: usize,
    limit: usize,
) -> Result<String, CharsetError> {
    let mut output = String::with_capacity(initial_capacity);
    for value in chars {
        let ch = value?;
        if ch.len_utf8() > limit - output.len() {
            return Err(CharsetError::Limit);
        }
        output.push(ch);
    }
    Ok(output)
}

/// Decodes managed Bytes into a String, or writes a closed CharsetError tag.
///
/// # Safety
/// `input` and `charset` must be live, rooted managed Bytes and String
/// respectively. `output` must point to a distinct writable 16-byte result slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_text_decode(
    input: *const u8,
    charset: *const u8,
    output: *mut u8,
) {
    let input = validate_text_object(input as usize, OBJECT_KIND_BYTES);
    let charset = validate_text_object(charset as usize, OBJECT_KIND_STRING);
    match decode(input, charset, MAX_DECODE_BYTES) {
        Ok(text) => {
            let value = alloc_text(OBJECT_KIND_STRING, text.as_bytes());
            write_text_result(output as usize, Some(value), None);
        }
        Err(error) => write_text_result(output as usize, None, Some(error as u32)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charset_decodes_labels_and_boms() {
        for (input, label, expected) in [
            (&b"Scatto"[..], &b""[..], "Scatto"),
            (b"\x80\x81\x93\xe8\x94", b" Windows-1252 ", "€\u{81}“è”"),
            (b"\xef\xbb\xbfcaf\xc3\xa9", b"windows-1252", "café"),
            (b"\xfe\xff\xd8\x3d\xde\x00", b"unknown", "😀"),
            (b"\xff\xfe\x41\x00", b"utf-16be", "A"),
            (b"\x41\x00", b"UTF-16", "A"),
            (b"\x00\x41", b"utf-16be", "A"),
        ] {
            assert_eq!(decode(input, label, 32).unwrap(), expected);
        }
    }

    #[test]
    fn charset_reports_invalid_unknown_and_size_errors() {
        assert_eq!(decode(b"\xff", b"", 3), Err(CharsetError::InvalidSequence));
        assert_eq!(
            decode(b"\x41", b"utf-16le", 3),
            Err(CharsetError::InvalidSequence)
        );
        assert_eq!(
            decode(b"\xd8\x00", b"utf-16be", 3),
            Err(CharsetError::InvalidSequence)
        );
        assert_eq!(
            decode(b"x", b"utf-32", 3),
            Err(CharsetError::UnknownEncoding)
        );
        assert_eq!(decode(b"abcd", b"", 3), Err(CharsetError::Limit));
        assert_eq!(decode(b"\x80\x80", b"cp1252", 5), Err(CharsetError::Limit));
        assert_eq!(decode(b"\x80\x80", b"cp1252", 6).unwrap(), "€€");
    }
}
