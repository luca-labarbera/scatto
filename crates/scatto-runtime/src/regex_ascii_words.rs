//! Whole-word matching for a repeated ASCII word character class.

use regex_syntax::hir::{Class, Hir, HirKind, Look};

use crate::ascii_count;

#[derive(Debug)]
pub(super) struct AsciiWordPattern {
    members: [bool; 256],
    min_len: usize,
    max_len: usize,
}

impl AsciiWordPattern {
    pub(super) fn from_hir(hir: &Hir) -> Option<Self> {
        let HirKind::Concat(parts) = hir.kind() else {
            return None;
        };
        let [left, body, right] = parts.as_slice() else {
            return None;
        };
        if !matches!(
            left.kind(),
            HirKind::Look(Look::WordAscii | Look::WordUnicode)
        ) || !matches!(
            right.kind(),
            HirKind::Look(Look::WordAscii | Look::WordUnicode)
        ) {
            return None;
        }
        let HirKind::Repetition(repeat) = body.kind() else {
            return None;
        };
        let min_len = usize::try_from(repeat.min).ok()?;
        let max_len = usize::try_from(repeat.max?).ok()?;
        if min_len == 0 || min_len == max_len {
            return None;
        }
        let HirKind::Class(class) = repeat.sub.kind() else {
            return None;
        };
        let mut members = [false; 256];
        match class {
            Class::Unicode(class) => {
                for range in class.ranges() {
                    insert_range(
                        &mut members,
                        u8::try_from(range.start()).ok()?,
                        u8::try_from(range.end()).ok()?,
                    )?;
                }
            }
            Class::Bytes(class) => {
                for range in class.ranges() {
                    insert_range(&mut members, range.start(), range.end())?;
                }
            }
        }
        Some(Self {
            members,
            min_len,
            max_len,
        })
    }

    pub(super) fn spans<'p, 'h>(
        &'p self,
        input: &'h str,
    ) -> Option<impl Iterator<Item = (usize, usize)> + use<'p, 'h>> {
        let bytes = input.as_bytes();
        if !ascii_count::is_ascii(bytes) {
            return None;
        }
        // Both boundaries require a whole word, since the class contains
        // only word bytes. There is only one possible length at a start, so
        // greedy and lazy repetitions produce the same span here.
        let mut cursor = 0;
        Some(std::iter::from_fn(move || {
            while cursor < bytes.len() {
                let byte = bytes[cursor];
                let start = cursor;
                cursor += 1;
                if !is_word(byte) {
                    continue;
                }
                let mut valid = self.members[usize::from(byte)];
                while cursor < bytes.len() && is_word(bytes[cursor]) {
                    valid &= self.members[usize::from(bytes[cursor])];
                    cursor += 1;
                }
                if valid && (self.min_len..=self.max_len).contains(&(cursor - start)) {
                    return Some((start, cursor));
                }
            }
            None
        }))
    }
}

fn insert_range(members: &mut [bool; 256], start: u8, end: u8) -> Option<()> {
    for byte in start..=end {
        if !is_word(byte) {
            return None;
        }
        members[usize::from(byte)] = true;
    }
    Some(())
}

#[inline]
fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}
