// A flat array under this byte cap also fits the document's node and depth limits.
const MAX_INPUT_BYTES: usize = 64 * 1024;

/// Parses the bounded subset that can succeed immediately as `Array<I64>`.
/// The generic decoder handles every miss, including the exact error path.
pub(super) fn array(input: &[u8]) -> Option<Vec<[u8; 8]>> {
    if input.len() > MAX_INPUT_BYTES {
        return None;
    }

    let mut rest = whitespace(whitespace(input).strip_prefix(b"[")?);
    if let Some(after) = rest.strip_prefix(b"]") {
        return whitespace(after).is_empty().then(Vec::new);
    }

    let mut values = Vec::with_capacity((rest.len() / 4).min(512));
    loop {
        let (value, after) = integer(rest)?;
        values.push(value.to_ne_bytes());
        match whitespace(after) {
            [b',', after @ ..] => rest = whitespace(after),
            [b']', after @ ..] if whitespace(after).is_empty() => return Some(values),
            _ => return None,
        }
    }
}

fn whitespace(mut rest: &[u8]) -> &[u8] {
    while let [b' ' | b'\t' | b'\n' | b'\r', after @ ..] = rest {
        rest = after;
    }
    rest
}

fn integer(input: &[u8]) -> Option<(i64, &[u8])> {
    let (negative, digits) = match input {
        [b'-', digits @ ..] => (true, digits),
        _ => (false, input),
    };
    match digits {
        [b'0', rest @ ..] => Some((0, rest)),
        [first @ b'1'..=b'9', rest @ ..] => {
            // Accumulate negatively so i64::MIN has a representable magnitude.
            let mut value = -i64::from(*first - b'0');
            let mut rest = rest;
            // Every decimal magnitude with up to eighteen digits fits in i64.
            for _ in 1..18 {
                let [digit @ b'0'..=b'9', after @ ..] = rest else {
                    return Some((if negative { value } else { -value }, rest));
                };
                value = value * 10 - i64::from(*digit - b'0');
                rest = after;
            }
            while let [digit @ b'0'..=b'9', after @ ..] = rest {
                value = value
                    .checked_mul(10)?
                    .checked_sub(i64::from(*digit - b'0'))?;
                rest = after;
            }
            Some((
                if negative {
                    value
                } else {
                    value.checked_neg()?
                },
                rest,
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_json_whitespace_and_signed_boundaries() {
        assert_eq!(array(b" \r[\t]\n"), Some(vec![]));
        let decoded = array(b"[-9223372036854775808, -0, 0, 42, 9223372036854775807]")
            .expect("canonical integers");
        assert_eq!(
            decoded
                .into_iter()
                .map(i64::from_ne_bytes)
                .collect::<Vec<_>>(),
            [i64::MIN, 0, 0, 42, i64::MAX]
        );
    }

    #[test]
    fn leaves_other_values_and_invalid_documents_to_the_general_decoder() {
        for input in [
            "[1,]",
            "[01]",
            "[-01]",
            "[+1]",
            "[1] null",
            "[1",
            "[1.0]",
            "[1e0]",
            "[null]",
            "[[1]]",
            "[\u{c}1]",
            "[9223372036854775808]",
            "[-9223372036854775809]",
            "[123456789012345678901234567890]",
        ] {
            assert!(array(input.as_bytes()).is_none(), "{input:?}");
        }
        assert!(array(b"[1,\xff]").is_none());
        assert!(array(b"[1]\xff").is_none());
        let mut larger = vec![b' '; MAX_INPUT_BYTES];
        larger.extend_from_slice(b"[]");
        assert!(array(&larger).is_none());
    }
}
