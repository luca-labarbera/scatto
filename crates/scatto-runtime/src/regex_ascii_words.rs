//! Whole-word matching for a repeated ASCII word character class.

use regex_syntax::{
    hir::{Class, Hir, HirKind, Look},
    is_word_character,
};

#[derive(Debug)]
pub(super) struct AsciiWordPattern {
    members: [bool; 256],
    min_len: usize,
    max_len: usize,
    unicode_left: bool,
    unicode_right: bool,
}

impl AsciiWordPattern {
    pub(super) fn from_hir(hir: &Hir) -> Option<Self> {
        let HirKind::Concat(parts) = hir.kind() else {
            return None;
        };
        let [left, body, right] = parts.as_slice() else {
            return None;
        };
        let unicode_left = boundary_mode(left)?;
        let unicode_right = boundary_mode(right)?;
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
            unicode_left,
            unicode_right,
        })
    }

    pub(super) fn spans<'p, 'h>(
        &'p self,
        input: &'h str,
    ) -> impl Iterator<Item = (usize, usize)> + use<'p, 'h> {
        let bytes = input.as_bytes();
        // Both boundaries rule out endpoints inside an ASCII word run.
        // If a run ends at non-ASCII text, the corresponding Unicode
        // boundary needs a separate check. An ASCII run always begins and
        // ends on UTF-8 scalar boundaries.
        let mut cursor = 0;
        std::iter::from_fn(move || {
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
                if valid
                    && (self.min_len..=self.max_len).contains(&(cursor - start))
                    && (!self.unicode_left || unicode_boundary_before(input, start))
                    && (!self.unicode_right || unicode_boundary_after(input, cursor))
                {
                    return Some((start, cursor));
                }
            }
            None
        })
    }
}

fn boundary_mode(hir: &Hir) -> Option<bool> {
    match hir.kind() {
        HirKind::Look(Look::WordUnicode) => Some(true),
        HirKind::Look(Look::WordAscii) => Some(false),
        _ => None,
    }
}

#[inline]
fn unicode_boundary_before(input: &str, start: usize) -> bool {
    if start == 0 || input.as_bytes()[start - 1].is_ascii() {
        return true;
    }
    !input[..start]
        .chars()
        .next_back()
        .is_some_and(is_word_character)
}

#[inline]
fn unicode_boundary_after(input: &str, end: usize) -> bool {
    if end == input.len() || input.as_bytes()[end].is_ascii() {
        return true;
    }
    !input[end..].chars().next().is_some_and(is_word_character)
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
