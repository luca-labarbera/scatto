use std::cell::RefCell;
use std::collections::VecDeque;
use std::ptr;
use std::rc::Rc;

use regex::{Regex, RegexBuilder};

use crate::{
    OBJECT_KIND_STRING, alloc_text, checked_utf8, managed_text_bytes, object_views,
    runtime_failure, text_bytes_from_view,
};

const MAX_PATTERN_BYTES: usize = 4_096;
const MAX_TEXT_BYTES: usize = 1_048_576;
const MAX_COMPILED_BYTES: usize = 1_048_576;
const MAX_DFA_BYTES: usize = 256 * 1_024;
const MAX_NESTING: u32 = 64;
const MAX_CACHE_ENTRIES: usize = 8;
const MAX_SEARCH_WORK: usize = 128 * 1_024 * 1_024;
const MAX_REPLACEMENTS: usize = 16_384;

const RESULT_OK: u32 = 1;
const RESULT_ERR: u32 = 0;
const OPTION_NONE: u32 = 0;
const OPTION_SOME: u32 = 1;

#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RegexError {
    InvalidPattern = 0,
    PatternLimit = 1,
    ComplexityLimit = 2,
    InputLimit = 3,
    OutputLimit = 4,
    WorkLimit = 5,
}

thread_local! {
    static REGEX_CACHE: RefCell<VecDeque<(String, Rc<Regex>)>> = const { RefCell::new(VecDeque::new()) };
}

fn compile(pattern: &[u8]) -> Result<Rc<Regex>, RegexError> {
    REGEX_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(index) = cache.iter().position(|(key, _)| key.as_bytes() == pattern) {
            let entry = cache.remove(index).expect("located regex cache entry");
            let compiled = Rc::clone(&entry.1);
            cache.push_front(entry);
            return Ok(compiled);
        }

        // Equality to an owned, previously validated key already establishes
        // UTF-8 on a hit. Misses always check the current managed bytes.
        let pattern = checked_utf8(pattern);
        if pattern.len() > MAX_PATTERN_BYTES {
            return Err(RegexError::PatternLimit);
        }
        let mut builder = RegexBuilder::new(pattern);
        builder
            .size_limit(MAX_COMPILED_BYTES)
            .dfa_size_limit(MAX_DFA_BYTES)
            .nest_limit(MAX_NESTING);
        let compiled = builder.build().map_err(|error| match error {
            regex::Error::CompiledTooBig(_) => RegexError::ComplexityLimit,
            regex::Error::Syntax(message)
                if message.contains("nest limit")
                    || message.contains("maximum number of nested") =>
            {
                RegexError::ComplexityLimit
            }
            regex::Error::Syntax(_) => RegexError::InvalidPattern,
            _ => RegexError::InvalidPattern,
        })?;
        let compiled = Rc::new(compiled);
        cache.push_front((pattern.to_owned(), Rc::clone(&compiled)));
        if cache.len() > MAX_CACHE_ENTRIES {
            cache.pop_back();
        }
        Ok(compiled)
    })
}

unsafe fn managed_regex_bytes<'a>(value: *const u8) -> &'a [u8] {
    if value.is_null() {
        runtime_failure("scatto runtime: null regex string\n");
    }
    managed_text_bytes(value as usize, OBJECT_KIND_STRING)
}

/// # Safety
/// The caller must root every operand for the lifetime of the borrowed bytes.
unsafe fn managed_regex_operands<'a, const N: usize>(values: [*const u8; N]) -> [&'a [u8]; N] {
    let payloads = values.map(|value| {
        if value.is_null() {
            runtime_failure("scatto runtime: null regex string\n");
        }
        value as usize
    });
    let views = object_views(payloads);
    std::array::from_fn(|index| {
        text_bytes_from_view(payloads[index], views[index], OBJECT_KIND_STRING)
    })
}

unsafe fn write_pointer_result(output: *mut u8, result: Result<usize, RegexError>) {
    if output.is_null() {
        runtime_failure("scatto runtime: null regex result storage\n");
    }
    // SAFETY: the caller provides writable 16-byte Result storage. Both
    // variants use offset 8 and the error tag occupies its first four bytes.
    unsafe {
        ptr::write_bytes(output, 0, 16);
        match result {
            Ok(pointer) => {
                ptr::write_unaligned(output.cast::<u32>(), RESULT_OK);
                ptr::write_unaligned(output.add(8).cast::<usize>(), pointer);
            }
            Err(error) => {
                ptr::write_unaligned(output.cast::<u32>(), RESULT_ERR);
                ptr::write_unaligned(output.add(8).cast::<u32>(), error as u32);
            }
        }
    }
}

fn find_matches(
    regex: &Regex,
    input: &str,
    mut visit: impl FnMut(usize, usize) -> bool,
) -> Result<(), RegexError> {
    let mut start = 0usize;
    let mut last_match_end = None;
    let mut work = 0usize;
    let mut replacements = 0usize;

    loop {
        let cost = input.len().saturating_sub(start);
        work = work.checked_add(cost).ok_or(RegexError::WorkLimit)?;
        if work > MAX_SEARCH_WORK {
            return Err(RegexError::WorkLimit);
        }
        let Some(found) = regex.find_at(input, start) else {
            return Ok(());
        };

        if found.is_empty() && last_match_end == Some(found.end()) {
            if found.start() == input.len() {
                return Ok(());
            }
            // The pinned iterator advances by one byte after an empty match;
            // for a String, the next legal UTF-8 search boundary is one scalar.
            let advance = input[found.start()..]
                .chars()
                .next()
                .map(char::len_utf8)
                .unwrap_or(0);
            start = found.start() + advance;
            continue;
        }

        replacements += 1;
        if replacements > MAX_REPLACEMENTS {
            return Err(RegexError::WorkLimit);
        }
        if !visit(found.start(), found.end()) {
            return Ok(());
        }
        last_match_end = Some(found.end());
        start = found.end();
        if start > input.len() {
            return Ok(());
        }
    }
}

fn bounded_is_match(regex: &Regex, input: &str) -> Result<bool, RegexError> {
    if input.len() > MAX_TEXT_BYTES {
        return Err(RegexError::InputLimit);
    }
    if input.len() > MAX_SEARCH_WORK {
        return Err(RegexError::WorkLimit);
    }
    Ok(regex.is_match(input))
}

fn bounded_find(regex: &Regex, input: &str) -> Result<Option<(usize, usize)>, RegexError> {
    if input.len() > MAX_TEXT_BYTES {
        return Err(RegexError::InputLimit);
    }
    if input.len() > MAX_SEARCH_WORK {
        return Err(RegexError::WorkLimit);
    }
    Ok(regex.find(input).map(|found| (found.start(), found.end())))
}

fn bounded_replace_all(
    regex: &Regex,
    input: &str,
    replacement: &str,
) -> Result<Option<String>, RegexError> {
    if input.len() > MAX_TEXT_BYTES || replacement.len() > MAX_TEXT_BYTES {
        return Err(RegexError::InputLimit);
    }
    let mut output = None::<String>;
    let mut copied_until = 0usize;
    let mut output_limit = false;
    find_matches(regex, input, |start, end| {
        let output =
            output.get_or_insert_with(|| String::with_capacity(input.len().min(MAX_TEXT_BYTES)));
        let Some(next_len) = output
            .len()
            .checked_add(start.saturating_sub(copied_until))
            .and_then(|len| len.checked_add(replacement.len()))
        else {
            return false;
        };
        if next_len > MAX_TEXT_BYTES {
            output_limit = true;
            return false;
        }
        output.push_str(&input[copied_until..start]);
        output.push_str(replacement);
        copied_until = end;
        true
    })?;
    if output_limit {
        return Err(RegexError::OutputLimit);
    }
    let Some(mut output) = output else {
        return Ok(None);
    };
    // Distinguish an output cap from normal completion at the last match.
    if copied_until < input.len() {
        let suffix_len = input.len() - copied_until;
        if output
            .len()
            .checked_add(suffix_len)
            .is_none_or(|len| len > MAX_TEXT_BYTES)
        {
            return Err(RegexError::OutputLimit);
        }
        output.push_str(&input[copied_until..]);
    }
    Ok(Some(output))
}

/// Validates a regex and returns the original managed pattern String.
///
/// # Safety
/// `source` is a live rooted String and `output` is distinct writable storage
/// for a 16-byte Result.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_regex_compile(source: *const u8, output: *mut u8) {
    // SAFETY: the generated caller roots the immutable source for this call.
    let pattern = unsafe { managed_regex_bytes(source) };
    let result = compile(pattern).map(|_| source as usize);
    // SAFETY: the ABI guarantees the output layout.
    unsafe { write_pointer_result(output, result) };
}

/// Checks whether a managed String matches a compiled regex pattern.
///
/// # Safety
/// Pattern and input are live rooted managed values and `output` is distinct
/// writable storage for an 8-byte Result.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_regex_is_match(
    pattern: *const u8,
    input: *const u8,
    output: *mut u8,
) {
    // SAFETY: both immutable operands are rooted by the caller.
    let [pattern_bytes, input_bytes] = unsafe { managed_regex_operands([pattern, input]) };
    let input_text = checked_utf8(input_bytes);
    let result = compile(pattern_bytes).and_then(|regex| bounded_is_match(&regex, input_text));
    if output.is_null() {
        runtime_failure("scatto runtime: null regex result storage\n");
    }
    // SAFETY: the caller supplied the result slot. Both payloads start at 4.
    unsafe {
        ptr::write_bytes(output, 0, 8);
        ptr::write_unaligned(
            output.cast::<u32>(),
            if result.is_ok() {
                RESULT_OK
            } else {
                RESULT_ERR
            },
        );
        match result {
            Ok(value) => ptr::write(output.add(4), u8::from(value)),
            Err(error) => ptr::write_unaligned(output.add(4).cast::<u32>(), error as u32),
        }
    }
}

/// Returns the first match as `Result<Option<String>, RegexError>`.
///
/// # Safety
/// Pattern and input are live rooted managed values and `output` is distinct
/// writable storage for a 24-byte Result.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_regex_find(
    pattern: *const u8,
    input: *const u8,
    output: *mut u8,
) {
    // SAFETY: both operands, including the source of the matched substring,
    // remain rooted across the result allocation.
    let [pattern_bytes, input_bytes] = unsafe { managed_regex_operands([pattern, input]) };
    let input_text = checked_utf8(input_bytes);
    let result = compile(pattern_bytes).and_then(|regex| bounded_find(&regex, input_text));
    if output.is_null() {
        runtime_failure("scatto runtime: null regex result storage\n");
    }
    // SAFETY: the caller supplied the Result slot; the Option payload writes
    // below stay within it and publish the String before another allocation.
    unsafe { ptr::write_bytes(output, 0, 24) };
    match result {
        Ok(found) => {
            unsafe { ptr::write_unaligned(output.cast::<u32>(), RESULT_OK) };
            if let Some((start, end)) = found {
                let matched = &input_text[start..end];
                let string = alloc_text(OBJECT_KIND_STRING, matched.as_bytes());
                unsafe {
                    ptr::write_unaligned(output.add(8).cast::<u32>(), OPTION_SOME);
                    ptr::write_unaligned(output.add(16).cast::<usize>(), string);
                }
            } else {
                unsafe { ptr::write_unaligned(output.add(8).cast::<u32>(), OPTION_NONE) };
            }
        }
        Err(error) => unsafe {
            ptr::write_unaligned(output.cast::<u32>(), RESULT_ERR);
            ptr::write_unaligned(output.add(8).cast::<u32>(), error as u32);
        },
    }
}

/// Replaces matches literally, with no replacement interpolation.
///
/// # Safety
/// All operands are live rooted managed values and `output` is distinct
/// writable storage for a 16-byte Result.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_regex_replace_all(
    pattern: *const u8,
    input: *const u8,
    replacement: *const u8,
    output: *mut u8,
) {
    // SAFETY: these immutable operands remain rooted for the call.
    let [pattern_bytes, input_bytes, replacement_bytes] =
        unsafe { managed_regex_operands([pattern, input, replacement]) };
    let input_text = checked_utf8(input_bytes);
    let replacement_text = checked_utf8(replacement_bytes);
    let result = compile(pattern_bytes)
        .and_then(|regex| bounded_replace_all(&regex, input_text, replacement_text))
        .map(|value| {
            value
                .map(|value| alloc_text(OBJECT_KIND_STRING, value.as_bytes()))
                .unwrap_or(input as usize)
        });
    // SAFETY: the ABI guarantees the output layout and there is no intervening
    // allocation between creating the String and publishing its pointer.
    unsafe { write_pointer_result(output, result) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compile_cache_is_bounded_and_reuses_entries() {
        assert!(compile(b"a+").unwrap().is_match("aaa"));
        for index in 0..MAX_CACHE_ENTRIES + 2 {
            compile(format!("x{index}").as_bytes()).unwrap();
        }
        REGEX_CACHE.with(|cache| assert_eq!(cache.borrow().len(), MAX_CACHE_ENTRIES));
        assert!(compile(b"a+").unwrap().is_match("aaaa"));
    }

    #[test]
    fn empty_and_unicode_replacements_match_standard_iterator() {
        for (pattern, input) in [("", "éx"), ("a|(?:)", "a"), ("é", "héé")] {
            let regex = compile(pattern.as_bytes()).unwrap();
            let expected = regex.replace_all(input, "_").into_owned();
            assert_eq!(
                bounded_replace_all(&regex, input, "_").unwrap(),
                Some(expected),
                "{pattern:?} on {input:?}"
            );
        }
    }

    #[test]
    fn replacement_is_literal_and_limits_output() {
        let regex = compile(b"(a)").unwrap();
        assert_eq!(
            bounded_replace_all(&regex, "a", "$1\\x").unwrap(),
            Some("$1\\x".to_owned())
        );
        let regex = compile(b"a").unwrap();
        assert_eq!(
            bounded_replace_all(&regex, "a", &"x".repeat(MAX_TEXT_BYTES + 1)),
            Err(RegexError::InputLimit)
        );
        assert_eq!(bounded_replace_all(&regex, "b", "x").unwrap(), None);
    }

    #[test]
    fn rejects_invalid_and_oversized_patterns() {
        assert_eq!(compile(b"[").unwrap_err(), RegexError::InvalidPattern);
        assert_eq!(
            compile("a".repeat(MAX_PATTERN_BYTES + 1).as_bytes()).unwrap_err(),
            RegexError::PatternLimit
        );
    }

    #[test]
    fn classifies_nesting_limit_as_complexity() {
        let nested = format!(
            "{}a{}",
            "(".repeat(MAX_NESTING as usize + 1),
            ")".repeat(MAX_NESTING as usize + 1)
        );
        assert_eq!(
            compile(nested.as_bytes()).unwrap_err(),
            RegexError::ComplexityLimit
        );
    }

    #[test]
    fn caps_pathological_replacement_work() {
        let regex = compile(b"a").unwrap();
        let input = "a".repeat(MAX_TEXT_BYTES);
        assert_eq!(
            bounded_replace_all(&regex, &input, "x").unwrap_err(),
            RegexError::WorkLimit
        );
    }
}
