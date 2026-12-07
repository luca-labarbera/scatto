use std::borrow::Cow;

use crate::{
    OBJECT_KIND_BYTES, OBJECT_KIND_STRING, alloc_text, array_header_with_size, managed_text_bytes,
    object_view, runtime_failure, validate_text_object, write_text_result,
};

const MAX_DECODE_BYTES: usize = 16 * 1024 * 1024;
const MAX_CONTENT_TYPE_BYTES: usize = scatto_abi::HTTP_MAX_RESPONSE_HEADER_VALUE_BYTES;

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

#[derive(Clone, Copy)]
enum WebDecodeMode {
    Http,
    Html,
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
    let (encoding, bytes) = match bom_encoding(input) {
        Some(bom) => bom,
        None => (Encoding::from_label(label)?, input),
    };
    decode_bytes(bytes, encoding, limit)
}

fn bom_encoding(input: &[u8]) -> Option<(Encoding, &[u8])> {
    if let Some(bytes) = input.strip_prefix(b"\xef\xbb\xbf") {
        Some((Encoding::Utf8, bytes))
    } else if let Some(bytes) = input.strip_prefix(b"\xff\xfe") {
        Some((Encoding::Utf16Le, bytes))
    } else {
        input
            .strip_prefix(b"\xfe\xff")
            .map(|bytes| (Encoding::Utf16Be, bytes))
    }
}

fn decode_bytes(
    input: &[u8],
    encoding: Encoding,
    limit: usize,
) -> Result<Cow<'_, str>, CharsetError> {
    match encoding {
        Encoding::Utf8 => std::str::from_utf8(input)
            .map(Cow::Borrowed)
            .map_err(|_| CharsetError::InvalidSequence),
        Encoding::Windows1252 => {
            let chars = input.iter().map(|&byte| {
                Ok(match byte {
                    0x80..=0x9f => WINDOWS_1252_C1[usize::from(byte - 0x80)],
                    _ => char::from(byte),
                })
            });
            collect_bounded(chars, input.len(), limit).map(Cow::Owned)
        }
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let (pairs, remainder) = input.as_chunks::<2>();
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

fn decode_web<'a>(
    input: &'a [u8],
    content_type: Option<&[u8]>,
    limit: usize,
    mode: WebDecodeMode,
) -> Result<Cow<'a, str>, CharsetError> {
    if input.len() > limit {
        return Err(CharsetError::Limit);
    }
    let label = match content_type {
        Some(value) => content_type_charset(value)?,
        None => None,
    };
    if let Some((encoding, bytes)) = bom_encoding(input) {
        return decode_bytes(bytes, encoding, limit);
    }
    let encoding = match (label, mode) {
        (Some(label), WebDecodeMode::Http) => Encoding::from_label(&label)?,
        (Some(label), WebDecodeMode::Html) => html_encoding_from_label(&label)?,
        (None, WebDecodeMode::Html) => html_meta_encoding(input)?,
        (None, WebDecodeMode::Http) => Encoding::Utf8,
    };
    decode_bytes(input, encoding, limit)
}

fn html_meta_encoding(input: &[u8]) -> Result<Encoding, CharsetError> {
    use scatto_html::CharsetDeclaration;

    for declaration in scatto_html::charset_declarations(input).map_err(|_| CharsetError::Limit)? {
        let label = match &declaration {
            CharsetDeclaration::Charset(label) => Cow::Borrowed(label.as_bytes()),
            CharsetDeclaration::ContentType(value) => {
                let Ok(Some(label)) = content_type_charset(value.as_bytes()) else {
                    continue;
                };
                label
            }
        };
        let label = label.trim_ascii();
        if label.is_empty() || !label.iter().copied().all(is_token_byte) {
            continue;
        }
        return html_encoding_from_label(label).map(|encoding| match encoding {
            Encoding::Utf16Le | Encoding::Utf16Be => Encoding::Utf8,
            other => other,
        });
    }
    Ok(Encoding::Utf8)
}

fn html_encoding_from_label(label: &[u8]) -> Result<Encoding, CharsetError> {
    if [b"iso-8859-1".as_slice(), b"latin1", b"us-ascii", b"ascii"]
        .iter()
        .any(|alias| label.eq_ignore_ascii_case(alias))
    {
        Ok(Encoding::Windows1252)
    } else {
        Encoding::from_label(label)
    }
}

fn content_type_charset(value: &[u8]) -> Result<Option<Cow<'_, [u8]>>, CharsetError> {
    if value.len() > MAX_CONTENT_TYPE_BYTES {
        return Err(CharsetError::Limit);
    }
    // RFC 9110 media-type: type "/" subtype parameters.
    let mut rest = skip_http_whitespace(value);
    take_token(&mut rest)?;
    rest = rest
        .strip_prefix(b"/")
        .ok_or(CharsetError::InvalidSequence)?;
    take_token(&mut rest)?;

    let mut charset = None;
    loop {
        rest = skip_http_whitespace(rest);
        if rest.is_empty() {
            return Ok(charset);
        }
        rest = skip_http_whitespace(
            rest.strip_prefix(b";")
                .ok_or(CharsetError::InvalidSequence)?,
        );
        if rest.is_empty() || rest.starts_with(b";") {
            continue;
        }
        let name = take_token(&mut rest)?;
        rest = rest
            .strip_prefix(b"=")
            .ok_or(CharsetError::InvalidSequence)?;
        let value = take_parameter_value(&mut rest)?;
        if name.eq_ignore_ascii_case(b"charset") {
            if charset.is_some() || value.is_empty() || !value.iter().copied().all(is_token_byte) {
                return Err(CharsetError::InvalidSequence);
            }
            charset = Some(value);
        }
    }
}

fn skip_http_whitespace(mut value: &[u8]) -> &[u8] {
    while let [b' ' | b'\t', rest @ ..] = value {
        value = rest;
    }
    value
}

fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^`_|~".contains(&byte)
}

fn take_token<'a>(rest: &mut &'a [u8]) -> Result<&'a [u8], CharsetError> {
    let length = rest
        .iter()
        .copied()
        .take_while(|&byte| is_token_byte(byte))
        .count();
    if length == 0 {
        return Err(CharsetError::InvalidSequence);
    }
    let (token, tail) = rest.split_at(length);
    *rest = tail;
    Ok(token)
}

fn is_quoted_byte(byte: u8) -> bool {
    matches!(byte, b'\t' | b' '..=b'~' | 0x80..=0xff)
}

fn take_parameter_value<'a>(rest: &mut &'a [u8]) -> Result<Cow<'a, [u8]>, CharsetError> {
    let Some(quoted) = rest.strip_prefix(b"\"") else {
        return take_token(rest).map(Cow::Borrowed);
    };
    let mut unescaped = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while let Some(&byte) = quoted.get(index) {
        match byte {
            b'"' => {
                *rest = &quoted[index + 1..];
                let tail = &quoted[start..index];
                if start == 0 {
                    return Ok(Cow::Borrowed(tail));
                }
                unescaped.extend_from_slice(tail);
                return Ok(Cow::Owned(unescaped));
            }
            b'\\' => {
                let next = *quoted.get(index + 1).ok_or(CharsetError::InvalidSequence)?;
                if !is_quoted_byte(next) {
                    return Err(CharsetError::InvalidSequence);
                }
                unescaped.extend_from_slice(&quoted[start..index]);
                unescaped.push(next);
                index += 2;
                start = index;
            }
            _ if is_quoted_byte(byte) => index += 1,
            _ => return Err(CharsetError::InvalidSequence),
        }
    }
    Err(CharsetError::InvalidSequence)
}

fn http_content_type(content_types: usize) -> Result<Option<&'static [u8]>, CharsetError> {
    let view = object_view(content_types);
    let (header, offset, element_size, _) =
        array_header_with_size(content_types, view.payload_size, view.descriptor);
    if element_size != size_of::<usize>() {
        runtime_failure("scatto runtime: expected pointer elements in Content-Type array\n");
    }
    match header.length {
        0 => Ok(None),
        1 => {
            let address = content_types.checked_add(offset).unwrap_or_else(|| {
                runtime_failure("scatto runtime: Content-Type array overflow\n")
            });
            // SAFETY: the validated header bounds one initialized pointer-sized slot;
            // the caller keeps the Array<String> and its elements rooted.
            let value = unsafe { std::ptr::read_unaligned(address as *const usize) };
            Ok(Some(managed_text_bytes(value, OBJECT_KIND_STRING)))
        }
        _ => Err(CharsetError::InvalidSequence),
    }
}

fn write_decoded(output: *mut u8, decoded: Result<Cow<'_, str>, CharsetError>) {
    match decoded {
        Ok(text) => {
            let value = alloc_text(OBJECT_KIND_STRING, text.as_bytes());
            write_text_result(output as usize, Some(value), None);
        }
        Err(error) => write_text_result(output as usize, None, Some(error as u32)),
    }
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
    write_decoded(output, decode(input, charset, MAX_DECODE_BYTES));
}

/// Decodes managed HTTP response bytes using the Content-Type field values.
///
/// # Safety
/// `input` and `content_types` must be live, rooted managed Bytes and
/// Array<String>. `output` must point to a distinct writable 16-byte result slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_text_decode_http(
    input: *const u8,
    content_types: *const u8,
    output: *mut u8,
) {
    decode_web_managed(input, content_types, output, WebDecodeMode::Http);
}

/// Decodes managed HTML bytes using Content-Type and a bounded HTML prescan.
///
/// # Safety
/// `input` and `content_types` must be live, rooted managed Bytes and
/// Array<String>. `output` must point to a distinct writable 16-byte result slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_text_decode_html(
    input: *const u8,
    content_types: *const u8,
    output: *mut u8,
) {
    decode_web_managed(input, content_types, output, WebDecodeMode::Html);
}

fn decode_web_managed(
    input: *const u8,
    content_types: *const u8,
    output: *mut u8,
    mode: WebDecodeMode,
) {
    let input = validate_text_object(input as usize, OBJECT_KIND_BYTES);
    if input.len() > MAX_DECODE_BYTES {
        write_decoded(output, Err(CharsetError::Limit));
        return;
    }
    write_decoded(
        output,
        http_content_type(content_types as usize)
            .and_then(|value| decode_web(input, value, MAX_DECODE_BYTES, mode)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_http<'a>(
        input: &'a [u8],
        content_type: Option<&[u8]>,
        limit: usize,
    ) -> Result<Cow<'a, str>, CharsetError> {
        decode_web(input, content_type, limit, WebDecodeMode::Http)
    }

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

    #[test]
    fn http_charset_decodes_tokens_quoted_parameters_and_default() {
        for (content_type, expected) in [
            (
                &b"text/plain; ChArSeT=windows-1252"[..],
                Some(&b"windows-1252"[..]),
            ),
            (
                &br#" Text/HTML; note="x;charset=other"; CHARSET="CP\1252" ;; "#[..],
                Some(&b"CP1252"[..]),
            ),
            (&br#"text/html; note="a, b; \"quoted\"""#[..], None),
        ] {
            assert_eq!(
                content_type_charset(content_type).unwrap().as_deref(),
                expected
            );
        }
        assert_eq!(decode_http(b"plain", None, 32).unwrap(), "plain");
        assert_eq!(
            decode_http(b"caf\xe8 \x80", Some(b"text/plain;charset=cp1252"), 32).unwrap(),
            "cafè €"
        );
        assert_eq!(
            decode_http(
                b"\xef\xbb\xbf\xc3\xa8",
                Some(b"text/plain;charset=unsupported"),
                32,
            )
            .unwrap(),
            "è"
        );
        assert_eq!(
            decode_http(b"plain", Some(b"text/plain;charset=unsupported"), 32),
            Err(CharsetError::UnknownEncoding)
        );
        assert_eq!(
            decode_http(b"\xff", Some(b"text/plain"), 32),
            Err(CharsetError::InvalidSequence)
        );
    }

    #[test]
    fn http_charset_rejects_malformed_ambiguous_and_oversized_metadata() {
        for content_type in [
            &b""[..],
            b"text",
            b"text /plain",
            b"text/plain,text/html",
            b"text/plain; charset =utf-8",
            b"text/plain; charset=\"utf-8",
            b"text/plain; charset=utf-8; CHARSET=utf-8",
            b"text/plain; charset=\"\"",
            b"text/plain; charset=\"utf 8\"",
            b"text/plain; ignored=\"\\\r\"",
            b"text/plain\r\n; charset=utf-8",
        ] {
            assert_eq!(
                content_type_charset(content_type),
                Err(CharsetError::InvalidSequence),
                "{content_type:?}"
            );
        }
        let mut content_type = b"text/plain; padding=".to_vec();
        content_type.resize(MAX_CONTENT_TYPE_BYTES, b'x');
        assert_eq!(content_type_charset(&content_type), Ok(None));
        content_type.push(b'x');
        assert_eq!(
            content_type_charset(&content_type),
            Err(CharsetError::Limit)
        );
        assert_eq!(
            decode_http(b"long", Some(b"malformed"), 3),
            Err(CharsetError::Limit)
        );
        assert_eq!(
            decode_http(b"\x80\x80", Some(b"text/plain;charset=cp1252"), 5),
            Err(CharsetError::Limit)
        );
        assert_eq!(
            decode_http(b"\xef\xbb\xbftext", Some(b"text/plain, text/html"), 32),
            Err(CharsetError::InvalidSequence)
        );
    }

    #[test]
    fn html_charset_uses_bom_then_transport_then_first_head_declaration() {
        let body = b"<meta charset=windows-1252><p>caf\xc3\xa9";
        assert_eq!(
            decode_web(
                body,
                Some(b"text/html; charset=UTF-8"),
                128,
                WebDecodeMode::Html
            )
            .unwrap(),
            "<meta charset=windows-1252><p>café"
        );
        let mut bom = b"\xef\xbb\xbf".to_vec();
        bom.extend_from_slice(body);
        assert_eq!(
            decode_web(
                &bom,
                Some(b"text/html; charset=cp1252"),
                128,
                WebDecodeMode::Html
            )
            .unwrap(),
            "<meta charset=windows-1252><p>café"
        );
        let body = b"<META content='text/html; charset=latin1' HTTP-EQUIV=Content-Type><meta charset=utf8><p>caf\xe9 \x80";
        assert!(
            decode_web(body, Some(b"text/html"), 256, WebDecodeMode::Html)
                .unwrap()
                .ends_with("café €")
        );
        assert_eq!(
            decode_web(
                b"<meta charset=UTF-16BE>caf\xc3\xa9",
                None,
                128,
                WebDecodeMode::Html
            )
            .unwrap(),
            "<meta charset=UTF-16BE>café"
        );
        assert_eq!(
            decode_web(b"<meta charset=koi8-r>test", None, 128, WebDecodeMode::Html),
            Err(CharsetError::UnknownEncoding)
        );
        assert_eq!(
            decode_web(
                b"test",
                Some(b"text/html, text/plain"),
                128,
                WebDecodeMode::Html
            ),
            Err(CharsetError::InvalidSequence)
        );
    }

    #[test]
    fn html_charset_limits_prescan_and_ignores_inert_declarations() {
        let long = (b' ', b"<meta charset=cp1252>");
        let mut body = vec![long.0; 1_024 - long.1.len()];
        body.extend_from_slice(long.1);
        body.extend_from_slice(b"<p>\x80");
        assert!(
            decode_web(&body, None, 2_048, WebDecodeMode::Html)
                .unwrap()
                .ends_with("<p>€")
        );
        body.insert(0, b' ');
        assert_eq!(
            decode_web(&body, None, 2_048, WebDecodeMode::Html),
            Err(CharsetError::InvalidSequence)
        );
        for prefix in [
            &b"<!-- <meta charset=cp1252> -->"[..],
            b"<script>const text = '<meta charset=cp1252>';</script>",
            b"<title><meta charset=cp1252></title>",
            b"<template><meta charset=cp1252></template>",
            b"<body><meta charset=cp1252>",
            b"<meta name=description content='text/html; charset=cp1252'>",
        ] {
            let mut input = prefix.to_vec();
            input.extend_from_slice(b"<p>\x80");
            assert_eq!(
                decode_web(&input, None, 256, WebDecodeMode::Html),
                Err(CharsetError::InvalidSequence),
                "{prefix:?}"
            );
        }
    }
}
