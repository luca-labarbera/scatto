# ADR 0146: Bounded regular expressions

Status: accepted for X3.16 by the owner's direction to implement it.
This adds runtime ABI 0.44.0.

## Context and decision

`std.regex` supports pure UTF-8 regular expression matching for workloads
such as validating, finding and redacting fields in text.

```text
compile(String) -> Result<RegexPattern, RegexError>
is_match(RegexPattern, String) -> Result<Bool, RegexError>
find(RegexPattern, String) -> Result<Option<String>, RegexError>
replace_all(RegexPattern, String, String) -> Result<String, RegexError>
```

`RegexPattern` is an opaque managed reference to a validated immutable pattern.
A worker keeps at most eight compiled engines in a local cache. An evicted
pattern can be rebuilt from its validated source. No native handle or
explicit resource close is exposed.

Rust [regex 1.13.2](https://docs.rs/regex/1.13.2/regex/#untrusted-input)
supplies the syntax and the worst-case bound for a single search. The
pattern is capped at 4 KiB, syntax nesting at 64, compiled program size at
1 MiB and the DFA cache at 256 KiB. Input, replacement and output are
capped at 1 MiB each. Replacement uses non-overlapping UTF-8 matches.
It allows at most 16,384 matches and charges the remaining input length
before each search against a 128 MiB cumulative budget. Replacement text
is literal, including dollar signs. A missing match gives
`None` from `find`, while a zero-length match gives `Some("")`.

`RegexError` distinguishes `InvalidPattern`, `PatternLimit`,
`ComplexityLimit`, `InputLimit`, `OutputLimit` and `WorkLimit`.

## Alternatives and consequences

A backtracking engine does not meet the search bound for untrusted text.
An unrestricted replacement loop can repeat otherwise bounded searches too
often on large or dense inputs. The budget makes that case an explicit
error. The previous planned Boolean-only match signature cannot represent
an input limit, so the public operation returns a typed result.

## Verification and migration

The native fixture covers UTF-8 matches, rejected syntax, empty and missing
matches, literal replacement and GC stress. The checked limits are exercised
by runtime tests. The release compiler and runtime must both use ABI 0.44.0.
