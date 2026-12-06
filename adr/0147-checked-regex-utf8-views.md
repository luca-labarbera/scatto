# ADR 0147: Checked UTF-8 views for regex and character counting

Status: implemented under D185, using the existing runtime ABI 0.44.0.

## Context and decision

The no-match regex benchmark spends time validating the same managed text
several times. Keep managed-object liveness, kind, size and range checks, and
keep a fresh UTF-8 check of every regex haystack and replacement. Use the
checked [simdutf8 compat API](https://docs.rs/simdutf8/0.1.5/simdutf8/compat/fn.from_utf8.html)
to return the validated view and fail on invalid input.

A compiled regex cache key is owned, valid UTF-8. Exact byte equality to that
key also establishes that the current pattern is valid UTF-8. A cache miss
checks the current bytes before compiling. This keeps the cache correct if
the bytes at a managed address change.

`text.char_count` uses one ASCII check to establish both validity and scalar
count. It validates non-ASCII text once and then counts the scalars. The
String representation, exported symbols, error types and regex limits
remain unchanged.

## Alternatives and consequences

A validation cache keyed by managed address and GC epoch would require
independently tracking payload mutations at the raw ABI boundary. The chosen
path keeps no cached validity for haystacks or replacement strings.

## Verification

Runtime tests count ASCII and Unicode strings and exercise corrupt haystacks
and a corrupted pattern after cache warmup. The benchmark includes
interleaved before and after runs with the same compiler, fixtures and
checks. See the [benchmark record](../benches/regex/README.md).
