use std::cell::RefCell;
use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::ptr;
use std::rc::{Rc, Weak};

use regex_automata::{Anchored, Input, MatchKind, meta, util::prefilter::Prefilter};
use regex_syntax::ParserBuilder;

use crate::{
    OBJECT_KIND_STRING, alloc_string, checked_utf8, managed_text_bytes, object_views,
    regex_ascii_words::AsciiWordPattern, runtime_failure, text_bytes_from_view,
};

const MAX_PATTERN_BYTES: usize = 4_096;
const MAX_TEXT_BYTES: usize = 1_048_576;
const MAX_COMPILED_BYTES: usize = 1_048_576;
const MAX_DFA_BYTES: usize = 256 * 1_024;
const MAX_NESTING: u32 = 64;
const MAX_CACHE_ENTRIES: usize = 8;
const MAX_IDLE_CACHE_ENTRIES: usize = 2;
const MAX_SEARCH_WORK: usize = 128 * 1_024 * 1_024;
const MAX_REPLACEMENTS: usize = 16_384;
// One literal scan, one anchored attempt and one possible fallback per search.
const PREFIX_SEARCH_PASSES: usize = 3;
const MIN_NEGATIVE_CACHE_INPUT: usize = 512;
const MAX_NEGATIVE_CACHE_INPUT: usize = 16 * 1_024;
const _: () = assert!(
    MAX_NEGATIVE_CACHE_INPUT <= MAX_TEXT_BYTES && MAX_NEGATIVE_CACHE_INPUT <= MAX_SEARCH_WORK
);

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

#[derive(Debug)]
struct CompiledRegex {
    pattern: String,
    regex: meta::Regex,
    minimum_match_len: Option<NonZeroUsize>,
    fixed_match_len: Option<NonZeroUsize>,
    replacement_prefix: Option<Prefilter>,
    ascii_word: Option<AsciiWordPattern>,
}

thread_local! {
    static REGEX_CACHE: RefCell<VecDeque<Rc<CompiledRegex>>> = const { RefCell::new(VecDeque::new()) };
    static NEGATIVE_CACHE: RefCell<NegativeCache> = const {
        RefCell::new(NegativeCache { pending: None, entry: None })
    };
}

pub(crate) fn trim_idle_cache() {
    REGEX_CACHE.with(|cache| cache.borrow_mut().truncate(MAX_IDLE_CACHE_ENTRIES));
}

/// A pending admission needs no allocations or extra references on a miss.
#[derive(Default)]
struct NegativeCache {
    pending: Option<(usize, usize)>,
    entry: Option<NegativeCacheEntry>,
}

/// One confirmed no-match result per worker. The address narrows the lookup
/// and hits still require exact validated bytes for both operands.
struct NegativeCacheEntry {
    regex: Weak<CompiledRegex>,
    input_address: usize,
    input_snapshot: Box<[u8]>,
}

fn cached_no_match(pattern: &[u8], input: &[u8]) -> bool {
    if !(MIN_NEGATIVE_CACHE_INPUT..=MAX_NEGATIVE_CACHE_INPUT).contains(&input.len()) {
        return false;
    }
    let address = input.as_ptr() as usize;
    NEGATIVE_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let hit = cache.entry.as_ref().is_some_and(|entry| {
            entry.input_address == address
                && entry.regex.upgrade().is_some_and(|regex| {
                    // Both operands were validated before the stored search.
                    // Exact equality proves UTF-8 and a miss for this pair.
                    regex.pattern.as_bytes() == pattern && entry.input_snapshot.as_ref() == input
                })
        });
        if hit {
            cache.pending = None;
        }
        hit
    })
}

fn remember_no_match(regex: &Rc<CompiledRegex>, input: &str) {
    if !(MIN_NEGATIVE_CACHE_INPUT..=MAX_NEGATIVE_CACHE_INPUT).contains(&input.len()) {
        return;
    }
    let address = input.as_bytes().as_ptr() as usize;
    NEGATIVE_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let hint = (Rc::as_ptr(regex) as usize, address);
        // The addresses are admission hints only. Even after address reuse,
        // the entry below records a fresh, completed miss of the current input.
        if cache.pending.replace(hint) == Some(hint) {
            cache.entry = Some(NegativeCacheEntry {
                regex: Rc::downgrade(regex),
                input_address: address,
                input_snapshot: input.as_bytes().into(),
            });
            cache.pending = None;
        }
    });
}

fn compile(pattern: &[u8]) -> Result<Rc<CompiledRegex>, RegexError> {
    REGEX_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(index) = cache
            .iter()
            .position(|entry| entry.pattern.as_bytes() == pattern)
        {
            let entry = cache.remove(index).expect("located regex cache entry");
            let compiled = Rc::clone(&entry);
            cache.push_front(entry);
            return Ok(compiled);
        }

        // Equality to an owned, previously validated key already establishes
        // UTF-8 on a hit. Misses always check the current managed bytes.
        let pattern = checked_utf8(pattern);
        if pattern.len() > MAX_PATTERN_BYTES {
            return Err(RegexError::PatternLimit);
        }
        // Match the string RegexBuilder's syntax, search and size settings.
        let hir = ParserBuilder::new()
            .utf8(true)
            .nest_limit(MAX_NESTING)
            .build()
            .parse(pattern)
            .map_err(|error| classify_build_error(&error.to_string()))?;
        let minimum_match_len = hir.properties().minimum_len().and_then(NonZeroUsize::new);
        let fixed_match_len =
            minimum_match_len.filter(|len| Some(len.get()) == hir.properties().maximum_len());
        let regex = meta::Regex::builder()
            .configure(
                meta::Config::new()
                    .match_kind(MatchKind::LeftmostFirst)
                    .utf8_empty(true)
                    // A Unicode word boundary can send the lazy DFA to a
                    // fallback on non-ASCII input. Keep the one-pass engine
                    // available there, including for whole-match searches.
                    .onepass(hir.properties().look_set().contains_word_unicode())
                    .nfa_size_limit(Some(MAX_COMPILED_BYTES))
                    .hybrid_cache_capacity(MAX_DFA_BYTES),
            )
            .build_from_hir(&hir)
            .map_err(|error| {
                if error.size_limit().is_some() {
                    RegexError::ComplexityLimit
                } else {
                    classify_build_error(&error.to_string())
                }
            })?;
        let replacement_prefix = if minimum_match_len.is_some() && fixed_match_len.is_none() {
            Prefilter::from_hir_prefix(MatchKind::LeftmostFirst, &hir).filter(Prefilter::is_fast)
        } else {
            None
        };
        let compiled = Rc::new(CompiledRegex {
            pattern: pattern.to_owned(),
            regex,
            minimum_match_len,
            fixed_match_len,
            replacement_prefix,
            ascii_word: AsciiWordPattern::from_hir(&hir),
        });
        cache.push_front(Rc::clone(&compiled));
        if cache.len() > MAX_CACHE_ENTRIES {
            cache.pop_back();
        }
        Ok(compiled)
    })
}

fn classify_build_error(message: &str) -> RegexError {
    if message.contains("nest limit") || message.contains("maximum number of nested") {
        RegexError::ComplexityLimit
    } else {
        RegexError::InvalidPattern
    }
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
    regex: &meta::Regex,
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
        let Some(found) = regex.search(&Input::new(input).range(start..)) else {
            return Ok(());
        };

        if found.start() == found.end() && last_match_end == Some(found.end()) {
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

fn bounded_is_match(regex: &Rc<CompiledRegex>, input: &str) -> Result<bool, RegexError> {
    if input.len() > MAX_TEXT_BYTES {
        return Err(RegexError::InputLimit);
    }
    if input.len() > MAX_SEARCH_WORK {
        return Err(RegexError::WorkLimit);
    }
    let matched = regex.regex.is_match(input);
    if !matched {
        remember_no_match(regex, input);
    }
    Ok(matched)
}

fn bounded_find<'h>(
    regex: &Rc<CompiledRegex>,
    input: &'h str,
) -> Result<Option<&'h str>, RegexError> {
    if input.len() > MAX_TEXT_BYTES {
        return Err(RegexError::InputLimit);
    }
    if input.len() > MAX_SEARCH_WORK {
        return Err(RegexError::WorkLimit);
    }
    let found = regex.regex.find(input).map(|found| &input[found.range()]);
    if found.is_none() {
        remember_no_match(regex, input);
    }
    Ok(found)
}

fn replacement_work_bound(
    input_len: usize,
    replacement_len: usize,
    min_match: NonZeroUsize,
) -> Option<usize> {
    let min_match = min_match.get();
    let max_matches = input_len / min_match;
    if max_matches > MAX_REPLACEMENTS {
        return None;
    }
    // Search work includes the final attempt. Each search can be charged at
    // most the original input length.
    let work = (max_matches + 1).checked_mul(input_len)?;
    if work > MAX_SEARCH_WORK {
        return None;
    }
    // Only growth contributes to the bound. The output grows monotonically
    // as pieces are appended, so this also bounds each intermediate length.
    let output_fits = max_matches
        .checked_mul(replacement_len.saturating_sub(min_match))
        .and_then(|growth| input_len.checked_add(growth))
        .is_some_and(|len| len <= MAX_TEXT_BYTES);
    output_fits.then_some(work)
}

fn replace_with_spans(
    input: &str,
    replacement: &str,
    mut matches: impl Iterator<Item = (usize, usize)>,
) -> Option<String> {
    let (start, end) = matches.next()?;
    let mut output = String::with_capacity(input.len());
    output.push_str(&input[..start]);
    output.push_str(replacement);
    let mut copied_until = end;
    for (start, end) in matches {
        output.push_str(&input[copied_until..start]);
        output.push_str(replacement);
        copied_until = end;
    }
    output.push_str(&input[copied_until..]);
    Some(output)
}

fn fixed_match_spans<'r, 'h>(
    regex: &'r meta::Regex,
    input: &'h str,
    width: NonZeroUsize,
) -> impl Iterator<Item = (usize, usize)> + use<'r, 'h> {
    let mut search = Input::new(input);
    std::iter::from_fn(move || {
        // Keep the full haystack for anchors and word boundaries. Never
        // request an early match: the end must be the leftmost-first end.
        let end = regex.search_half(&search)?.offset();
        search.set_start(end);
        Some((end - width.get(), end))
    })
}

fn prefixed_match_spans<'r, 'h>(
    regex: &'r meta::Regex,
    prefix: &'r Prefilter,
    input: &'h str,
) -> Option<impl Iterator<Item = (usize, usize)> + use<'r, 'h>> {
    // Use the ordinary engine for the first search. In particular, a miss
    // must not pay for both an anchored attempt and an unanchored search.
    let first = regex.find(input)?;
    let mut search = Input::new(input).range(first.end()..);
    let rest = std::iter::from_fn(move || {
        // The extracted prefixes cover every possible start. Confirm only the
        // first candidate, with the original haystack and leftmost priority.
        let start = prefix.find(input.as_bytes(), search.get_span())?.start;
        search.set_start(start);
        search.set_anchored(Anchored::Yes);
        let end = regex.search_half(&search);
        search.set_anchored(Anchored::No);
        let found = if let Some(end) = end {
            (start, end.offset())
        } else {
            // Exactly one anchored attempt per match. Earlier offsets cannot
            // match, and the anchored attempt ruled out this one. Advance one
            // byte to retain overlapping candidates; the matcher still uses
            // the full UTF-8 haystack's boundaries.
            search.set_start(start + 1);
            let found = regex.search(&search)?;
            (found.start(), found.end())
        };
        search.set_start(found.1);
        Some(found)
    });
    Some(std::iter::once((first.start(), first.end())).chain(rest))
}

fn bounded_replace_all(
    regex: &Rc<CompiledRegex>,
    input: &str,
    replacement: &str,
) -> Result<Option<String>, RegexError> {
    if input.len() > MAX_TEXT_BYTES || replacement.len() > MAX_TEXT_BYTES {
        return Err(RegexError::InputLimit);
    }
    if let Some(work) = regex
        .minimum_match_len
        .and_then(|len| replacement_work_bound(input.len(), replacement.len(), len))
    {
        let output = if let Some(pattern) = &regex.ascii_word {
            replace_with_spans(input, replacement, pattern.spans(input))
        } else if let Some(width) = regex.fixed_match_len {
            replace_with_spans(
                input,
                replacement,
                fixed_match_spans(&regex.regex, input, width),
            )
        } else if let Some(prefix) = regex
            .replacement_prefix
            .as_ref()
            .filter(|_| work <= MAX_SEARCH_WORK / PREFIX_SEARCH_PASSES)
        {
            // Charge an upper bound for the prefix scan, anchored attempt
            // and unanchored fallback on every search, including the last.
            prefixed_match_spans(&regex.regex, prefix, input)
                .and_then(|spans| replace_with_spans(input, replacement, spans))
        } else {
            replace_with_spans(
                input,
                replacement,
                regex
                    .regex
                    .find_iter(input)
                    .map(|found| (found.start(), found.end())),
            )
        };
        if output.is_none() {
            remember_no_match(regex, input);
        }
        return Ok(output);
    }

    let mut output = None::<String>;
    let mut copied_until = 0usize;
    let mut output_limit = false;
    find_matches(&regex.regex, input, |start, end| {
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
        remember_no_match(regex, input);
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
    let result = if cached_no_match(pattern_bytes, input_bytes) {
        Ok(false)
    } else {
        let input_text = checked_utf8(input_bytes);
        compile(pattern_bytes).and_then(|regex| bounded_is_match(&regex, input_text))
    };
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
    let result = if cached_no_match(pattern_bytes, input_bytes) {
        Ok(None)
    } else {
        let input_text = checked_utf8(input_bytes);
        compile(pattern_bytes).and_then(|regex| bounded_find(&regex, input_text))
    };
    if output.is_null() {
        runtime_failure("scatto runtime: null regex result storage\n");
    }
    // SAFETY: the caller supplied the Result slot; the Option payload writes
    // below stay within it and publish the String before another allocation.
    unsafe { ptr::write_bytes(output, 0, 24) };
    match result {
        Ok(found) => {
            unsafe { ptr::write_unaligned(output.cast::<u32>(), RESULT_OK) };
            if let Some(matched) = found {
                let string = alloc_string(matched);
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
    let replaced = if cached_no_match(pattern_bytes, input_bytes) {
        let replacement_text = checked_utf8(replacement_bytes);
        if replacement_text.len() > MAX_TEXT_BYTES {
            Err(RegexError::InputLimit)
        } else {
            Ok(None)
        }
    } else {
        let input_text = checked_utf8(input_bytes);
        let replacement_text = checked_utf8(replacement_bytes);
        compile(pattern_bytes)
            .and_then(|regex| bounded_replace_all(&regex, input_text, replacement_text))
    };
    let result = replaced.map(|value| {
        value
            .map(|value| alloc_string(&value))
            .unwrap_or(input as usize)
    });
    // SAFETY: the ABI guarantees the output layout and there is no intervening
    // allocation between creating the String and publishing its pointer.
    unsafe { write_pointer_result(output, result) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alloc_text;

    #[test]
    fn compile_cache_is_bounded_and_reuses_entries() {
        assert!(compile(b"a+").unwrap().regex.is_match("aaa"));
        for index in 0..MAX_CACHE_ENTRIES + 2 {
            compile(format!("x{index}").as_bytes()).unwrap();
        }
        REGEX_CACHE.with(|cache| assert_eq!(cache.borrow().len(), MAX_CACHE_ENTRIES));
        assert!(compile(b"a+").unwrap().regex.is_match("aaaa"));
    }

    #[test]
    fn idle_cache_keeps_recent_regexes_and_rebuilds_evicted_patterns() {
        let cold = Rc::downgrade(&compile(b"cold").unwrap());
        let warm = compile(b"warm").unwrap();
        let hot = compile(b"hot").unwrap();
        assert!(cold.upgrade().is_some());

        trim_idle_cache();

        assert!(cold.upgrade().is_none());
        assert!(Rc::ptr_eq(&warm, &compile(b"warm").unwrap()));
        assert!(Rc::ptr_eq(&hot, &compile(b"hot").unwrap()));
        let rebuilt = compile(b"cold").unwrap();
        assert_eq!(bounded_find(&rebuilt, "cold beer"), Ok(Some("cold")));
    }

    #[test]
    fn empty_and_unicode_replacements_match_standard_iterator() {
        for (pattern, input) in [("", "éx"), ("a|(?:)", "a"), ("é", "héé")] {
            let regex = compile(pattern.as_bytes()).unwrap();
            let expected = regex::Regex::new(pattern)
                .unwrap()
                .replace_all(input, "_")
                .into_owned();
            assert_eq!(
                bounded_replace_all(&regex, input, "_").unwrap(),
                Some(expected),
                "{pattern:?} on {input:?}"
            );
        }
    }

    #[test]
    fn proven_limits_preserve_literal_replacements() {
        for (pattern, input, expected) in [
            ("(?m)^([0-9]+)", "42\n0\né\n", "$1\n$1\né\n"),
            ("(?i)ê|ab", "ab–Êê–ab", "$1–$1$1–$1"),
            (r"\bfoo\b", "foo xfoo foo", "$1 xfoo $1"),
        ] {
            let regex = compile(pattern.as_bytes()).unwrap();
            let min_match = regex.minimum_match_len.unwrap();
            assert!(replacement_work_bound(input.len(), 2, min_match).is_some());
            assert_eq!(
                bounded_replace_all(&regex, input, "$1").unwrap().as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn anchored_capture_patterns_keep_whole_matches_and_literal_replacements() {
        for (pattern, use_onepass, inputs) in [
            (
                r"^(?P<word>\b\p{L}+\b)[?!]?$",
                true,
                ["élan!", "x_2", "è ?", "ciao"],
            ),
            (r"(?m)^(?P<first>ab|a)", false, ["ab\na", "xa\nab", "b", ""]),
        ] {
            let expected = regex::Regex::new(pattern).unwrap();
            let compiled = compile(pattern.as_bytes()).unwrap();
            assert_eq!(compiled.regex.get_config().get_onepass(), use_onepass);
            for input in inputs {
                assert_eq!(
                    bounded_find(&compiled, input).unwrap(),
                    expected.find(input).map(|found| found.as_str())
                );
                assert_eq!(
                    bounded_is_match(&compiled, input),
                    Ok(expected.is_match(input))
                );
                let replaced = bounded_replace_all(&compiled, input, "$1").unwrap();
                assert_eq!(
                    replaced.as_deref().unwrap_or(input),
                    expected.replace_all(input, regex::NoExpand("$1"))
                );
            }
        }
    }

    #[test]
    fn fixed_width_search_preserves_spans_and_surrounding_context() {
        for (pattern, input) in [
            (r"(?:abc|bcd|[0-9]{3})", "abcd012ébcd"),
            (r"(?m)^ab$", "ab\nzab\nab\n"),
            (r"\b[éê]{2}\b", "éê caféê êté êé"),
            (r"[a-z]{3}\B", "abcdabc"),
            (r"[a-z]{3}", "a"),
        ] {
            let reference = regex::Regex::new(pattern).unwrap();
            let compiled = compile(pattern.as_bytes()).unwrap();
            let width = compiled.fixed_match_len.unwrap();
            let expected: Vec<_> = reference
                .find_iter(input)
                .map(|found| (found.start(), found.end()))
                .collect();
            assert_eq!(
                fixed_match_spans(&compiled.regex, input, width).collect::<Vec<_>>(),
                expected,
                "{pattern:?} on {input:?}"
            );
            assert_eq!(
                bounded_replace_all(&compiled, input, "Ё$1")
                    .unwrap()
                    .as_deref()
                    .unwrap_or(input),
                reference.replace_all(input, regex::NoExpand("Ё$1"))
            );
        }
        assert!(
            compile(r"é|x".as_bytes())
                .unwrap()
                .fixed_match_len
                .is_none()
        );
        assert!(compile(b"a*").unwrap().fixed_match_len.is_none());
    }

    #[test]
    fn prefix_search_preserves_spans_and_surrounding_context() {
        for (pattern, input) in [
            (r"id=[a-f]{2,4}", "id=zz id=abcd,id=ab id=z"),
            (r"\bid=[a-f]+?", "xid=ab id=ab id=fff id=z"),
            (r"(?m)^ab+", "zab\nabb\nab\nabbb"),
            (r"aaaa[bc]+", "aaaab aaaaabc aaaaabbb aaaa"),
            (r"(?:prefix[0-9]+|prefix[0-9]+x)", "prefix12x prefix9"),
            (r"é[βδ]+", "éδ éz éδβxéβ"),
            (r"id=[a-f]+", "no prefixes"),
        ] {
            let reference = regex::Regex::new(pattern).unwrap();
            let compiled = compile(pattern.as_bytes()).unwrap();
            let prefix = compiled.replacement_prefix.as_ref().unwrap();
            let expected: Vec<_> = reference
                .find_iter(input)
                .map(|found| (found.start(), found.end()))
                .collect();
            assert_eq!(
                prefixed_match_spans(&compiled.regex, prefix, input)
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>(),
                expected,
                "{pattern:?} on {input:?}"
            );
            assert_eq!(
                bounded_replace_all(&compiled, input, "é$1")
                    .unwrap()
                    .as_deref()
                    .unwrap_or(input),
                reference.replace_all(input, regex::NoExpand("é$1"))
            );
        }
        assert!(compile(b"[0-9]+").unwrap().replacement_prefix.is_none());
        assert!(compile(b"(?:abc)?").unwrap().replacement_prefix.is_none());
    }

    #[test]
    fn ascii_whole_word_replacement_matches_the_unicode_engine() {
        let ascii = " ab ac abc ABC 123x 123 12 1234 abcde _abc abc_ a abababab z\0ab!";
        let unicode = concat!(
            "éab abé βab abβ \u{301}ab ab\u{301} ab\u{203f} \u{203f}ab ",
            "\u{200c}ab ab\u{200d} ١ab ab١ 🦀abc abc🦀 a—ab—b ab\0ab _abc ab_"
        );
        for pattern in [
            r"\b[a-c]{2,4}\b",
            r"\b[ab]{1,3}?\b",
            r"(?-u:\b[0-9]{2,4}\b)",
            r"(?-u:\b)[ab]{1,3}\b",
            r"\b[ab]{1,3}(?-u:\b)",
            r"(?i:\b[ab]{1,3}\b)",
            r"\b[a-z_]{1,5}\b",
            r"\b[0-9]{2,4}\b",
        ] {
            let compiled = compile(pattern.as_bytes()).unwrap();
            let words = compiled.ascii_word.as_ref().unwrap();
            let reference = regex::Regex::new(pattern).unwrap();
            for input in ["", ascii, unicode] {
                let expected: Vec<_> = reference
                    .find_iter(input)
                    .map(|found| (found.start(), found.end()))
                    .collect();
                assert_eq!(
                    words.spans(input).collect::<Vec<_>>(),
                    expected,
                    "{pattern:?} on {input:?}"
                );
                assert_eq!(
                    bounded_replace_all(&compiled, input, "é$1")
                        .unwrap()
                        .as_deref()
                        .unwrap_or(input),
                    reference.replace_all(input, regex::NoExpand("é$1")),
                    "{pattern:?} on {input:?}"
                );
            }
        }
        for pattern in [
            r"\B[a-z]{2,4}\b",
            r"\b[ab-]{2,4}\b",
            r"\b[abé]{2,4}\b",
            r"\b[ab]{0,4}\b",
            r"\b[ab]{2,4}z\b",
        ] {
            assert!(
                compile(pattern.as_bytes()).unwrap().ascii_word.is_none(),
                "{pattern}"
            );
        }
    }

    #[test]
    fn ascii_whole_word_replacement_preserves_work_and_output_limits() {
        let compiled = compile(br"\b[a-c]{1,2}\b").unwrap();
        assert!(compiled.ascii_word.is_some());
        let input = "ab ".repeat(MAX_TEXT_BYTES / 3);
        assert_eq!(
            bounded_replace_all(&compiled, &input, "x"),
            Err(RegexError::WorkLimit)
        );
        let replacement = "x".repeat(MAX_TEXT_BYTES);
        for input in ["ab!", "ab🦀"] {
            assert_eq!(
                bounded_replace_all(&compiled, input, &replacement),
                Err(RegexError::OutputLimit)
            );
        }
        assert_eq!(
            bounded_replace_all(&compiled, "ab", &replacement)
                .unwrap()
                .unwrap()
                .len(),
            MAX_TEXT_BYTES
        );
    }

    #[test]
    fn prefix_replacement_preserves_work_and_output_limits() {
        let regex = compile(b"key=[a-z]+").unwrap();
        assert!(regex.replacement_prefix.is_some());
        let large = "key=a ".repeat(MAX_TEXT_BYTES / 6);
        assert_eq!(
            bounded_replace_all(&regex, &large, "_"),
            Err(RegexError::WorkLimit)
        );
        let replacement = "x".repeat(MAX_TEXT_BYTES);
        assert_eq!(
            bounded_replace_all(&regex, "key=a!", &replacement),
            Err(RegexError::OutputLimit)
        );
        assert_eq!(
            bounded_replace_all(&regex, "key=a", &replacement)
                .unwrap()
                .unwrap()
                .len(),
            MAX_TEXT_BYTES
        );
    }

    #[test]
    fn replacement_charges_the_terminal_search_even_after_the_last_match() {
        let regex = compile(b"a").unwrap();
        let input = "a".repeat(128) + &"b".repeat(MAX_TEXT_BYTES - 128);
        assert!(regex.minimum_match_len.is_some());
        // The 128 successful searches fit. Charging one more attempt for
        // the trailing text exceeds the budget even though there is no match.
        assert_eq!(
            bounded_replace_all(&regex, &input, "_"),
            Err(RegexError::WorkLimit)
        );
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
        assert_eq!(
            bounded_replace_all(&regex, "ab", &"x".repeat(MAX_TEXT_BYTES)),
            Err(RegexError::OutputLimit)
        );
        // A pessimistic bound can exceed a limit even if the actual output fits.
        assert_eq!(
            bounded_replace_all(&regex, "ba", &"x".repeat(MAX_TEXT_BYTES - 1))
                .unwrap()
                .unwrap()
                .len(),
            MAX_TEXT_BYTES
        );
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

    #[test]
    fn negative_cache_requires_exact_input_and_regex_identity() {
        NEGATIVE_CACHE.with(|cache| *cache.borrow_mut() = NegativeCache::default());
        let regex = compile(b"TARGET").unwrap();
        let mut input = "x".repeat(MIN_NEGATIVE_CACHE_INPUT);

        assert!(!bounded_is_match(&regex, &input).unwrap());
        // A second confirmed miss admits an owned snapshot. Cache hits are
        // shared across the three operations because they prove the same fact.
        assert_eq!(bounded_find(&regex, &input).unwrap(), None);
        assert!(cached_no_match(b"TARGET", input.as_bytes()));
        assert!(!cached_no_match(b"x+", input.as_bytes()));
        assert_eq!(bounded_replace_all(&regex, &input, "z").unwrap(), None);

        // Preserve the allocation address but change the bytes in place. The
        // address is only a hint, so exact equality must invalidate the hit.
        input.replace_range(0..6, "TARGET");
        assert!(!cached_no_match(b"TARGET", input.as_bytes()));
        assert!(bounded_is_match(&regex, &input).unwrap());

        // Even identical input bytes cannot reuse a result from another Regex.
        let other_regex = compile(b"x+").unwrap();
        assert!(bounded_is_match(&other_regex, &input).unwrap());
    }

    #[test]
    fn negative_cache_obeys_input_bounds_before_lookup() {
        NEGATIVE_CACHE.with(|cache| *cache.borrow_mut() = NegativeCache::default());
        let regex = compile(b"absent").unwrap();
        let input = "x".repeat(MIN_NEGATIVE_CACHE_INPUT);
        assert!(!bounded_is_match(&regex, &input).unwrap());
        assert!(!bounded_is_match(&regex, &input).unwrap());

        let oversized = "x".repeat(MAX_TEXT_BYTES + 1);
        assert_eq!(
            bounded_is_match(&regex, &oversized),
            Err(RegexError::InputLimit)
        );
    }

    #[test]
    fn negative_cache_hit_still_checks_the_replacement_limit() {
        let _guard = crate::tests::test_lock();
        crate::scatto_rt_gc_stress(0);
        crate::scatto_rt_gc_collect();
        NEGATIVE_CACHE.with(|cache| *cache.borrow_mut() = NegativeCache::default());
        let pattern = alloc_text(OBJECT_KIND_STRING, b"absent") as *const u8;
        let input = alloc_text(OBJECT_KIND_STRING, &[b'x'; MIN_NEGATIVE_CACHE_INPUT]) as *const u8;
        let replacement =
            alloc_text(OBJECT_KIND_STRING, &vec![b'x'; MAX_TEXT_BYTES + 1]) as *const u8;
        let mut predicate = [0u32; 2];
        let mut output = [0u64; 2];
        // SAFETY: the freshly allocated operands are live, and the result
        // slots have the documented sizes. A miss and size error allocate
        // no managed output.
        unsafe {
            for _ in 0..2 {
                scatto_rt_regex_is_match(pattern, input, predicate.as_mut_ptr().cast());
                assert_eq!(predicate, [RESULT_OK, 0]);
            }
            assert!(cached_no_match(b"absent", managed_regex_bytes(input)));
            scatto_rt_regex_replace_all(pattern, input, replacement, output.as_mut_ptr().cast());
        }
        assert_eq!(output, [RESULT_ERR as u64, RegexError::InputLimit as u64]);
    }

    #[test]
    fn negative_cache_does_not_retain_the_compiled_regex() {
        NEGATIVE_CACHE.with(|cache| *cache.borrow_mut() = NegativeCache::default());
        let regex = compile(b"absent").unwrap();
        REGEX_CACHE.with(|cache| cache.borrow_mut().clear());
        let weak = Rc::downgrade(&regex);
        let input = "x".repeat(MIN_NEGATIVE_CACHE_INPUT);
        assert!(!bounded_is_match(&regex, &input).unwrap());
        assert!(!bounded_is_match(&regex, &input).unwrap());
        assert!(cached_no_match(b"absent", input.as_bytes()));
        drop(regex);
        assert!(weak.upgrade().is_none());
        assert!(!cached_no_match(b"absent", input.as_bytes()));
    }
}
