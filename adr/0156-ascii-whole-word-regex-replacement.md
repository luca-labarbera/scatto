# ADR 0156: Scan proven ASCII whole-word replacements directly

Status: implemented under D194. The runtime ABI is unchanged by this optimization.

## Decision

Recognize a bounded, positive, variable-length repetition of an ASCII
word-character class between two ordinary word boundaries in the parsed
regex. All class members must be letters, digits or underscore. For an
ASCII subject, each such match is one entire run of word bytes. Scan those
runs once and accept a run only when its byte count and each member satisfy
the class and repetition. Each start permits one end, which preserves
leftmost-first matching and greedy or lazy repetition. ASCII input makes
ASCII and Unicode word boundaries agree for this shape.

The runtime first validates managed operands and proves the existing input,
output, replacement count and search work limits. Ineligible patterns,
non-ASCII subjects and inconclusive bounds use the existing paths. The
ordinary regex is still compiled and cached under its current limits. The
recognized form is stored with that cache entry, using a fixed-size class
membership table. The output remains a managed String and replacement text
remains literal.

## Alternatives and verification

A fully compiled DFA reduced some transition overhead in an experimental
run. A direct scan removes both DFA passes when word boundaries determine
the span. Differential tests compare regular and lazy repetitions, Unicode
and ASCII boundary rules, and literal output with the Rust regex API. The
native fixture exercises both the ASCII path and the Unicode fallback with
GC stress. No source or ABI migration is required. See the
[benchmark record](../benches/regex/README.md).
