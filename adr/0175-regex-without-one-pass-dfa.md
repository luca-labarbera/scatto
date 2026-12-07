# ADR 0175: Use bounded whole-match regex engines

Status: implemented on the Datastampa RSS candidate.

## Context

The Datastampa reader keeps compiled expressions in the runtime's
per-worker cache after login. The allocation profile between polls
found three retained one-pass DFA transition tables of 48 KiB each.
Scatto returns the whole match and treats replacement text literally.

## Decision

Build the regex runtime without the optional one-pass DFA. Explicitly
disable that engine in the meta configuration so test or workspace
feature unification gives the same choice. Keep lazy DFA search and the
library's bounded fallback engines.

The expression syntax, UTF-8 validation, cache entry cap, pattern and
NFA size bounds, input and output limits, and replacement work budget
remain in force. Patterns can still contain explicit capture groups.

## Consequences

The runtime avoids constructing and retaining the one-pass tables.
Anchored expressions can use the existing bounded fallbacks when the
lazy DFA cannot search the input. The anchored Unicode benchmark took
22 ms with the fallback and 19 ms with the one-pass DFA available.

## Verification

Compare find, match and literal replacement against Rust regex for
anchored expressions with named groups and Unicode boundaries. Run
the native fixture with GC stress and compare resident memory for
the two Datastampa Release builds on the same articles. The standard
redaction and no-match benchmark verifies output and loop scores.

## Migration and specifications

The Scatto API and runtime ABI are unchanged. The bounds and semantics
are specified in [ADR 0146](0146-bounded-regex.md).
