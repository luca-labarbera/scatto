# ADR 0157: Check Unicode boundaries on ASCII word runs

Status: implemented under D195. Runtime ABI 0.47.0.

## Decision

Extend the existing whole-word substitution for a bounded, positive,
variable-length repetition of an ASCII word-character class. The subject
can contain any valid UTF-8. Each match must consume a complete run of
ASCII word bytes, because every position inside that run has a word
character on either side under either boundary mode.

Keep the mode of each endpoint from the parsed pattern. At a Unicode
endpoint with a non-ASCII neighbor, classify the adjacent scalar with
`regex-syntax`'s Unicode word predicate, which is also used by the regex
engine. This covers combining marks, connector punctuation and join
controls alongside letters and digits. Each candidate consists of ASCII
bytes, so its endpoints are scalar boundaries and the replacement spans
remain byte offsets into the original UTF-8 string.

The runtime verifies operands and proves the existing output, match-count
and work bounds before selecting this scanner. Other pattern shapes and
inconclusive limits use the general or checked paths. The original regex
is still compiled under its size and nesting limits. The source API,
literal replacement semantics and runtime ABI require no migration.

## Verification

Compare match spans and output with the Rust regex API for mixed boundary
modes, Unicode word and non-word neighbors, greedy and lazy repetitions,
and limit cases. The native regex fixture exercises the mixed-input path
under GC stress. See the [benchmark record](../benches/regex/README.md).
