# ADR 0150: Prove regex replacement bounds before substitution

Status: implemented under D188. Runtime ABI 0.44.0.

## Decision

For `std.regex.replace_all`, lazily read the minimum positive match length
from the compiled pattern's syntax using the same string rules and nesting
limit as the engine. Cache the result alongside the compiled regex. For an
input of `n` bytes and minimum match length `m`, non-overlapping matches can
occur at most `floor(n / m)` times. Each search can cost at most `n` bytes,
including the final attempt. Each match can grow the output by at most
`max(0, replacement_bytes - m)` bytes. These bounds cover the replacement
count, search budget and every partial or final output. Use checked arithmetic
in the preflight.

When every bound fits, use the engine's literal replacement API with
`NoExpand`. The iterator reuses the engine's search workspace across matches.
For a potentially empty match or an inconclusive bound, use the original
per-search accounting and Unicode scalar advancement. The managed operand
and input checks precede either path. Allocate a managed String from the
engine's typed UTF-8 output. Byte-backed String allocation still checks UTF-8.

## Verification

Focused runtime cases cover literal `$1`, Unicode and anchors, empty matches,
output limit boundaries and the budget for the final search. The native CLI
fixture also runs with GC stress enabled. See the
[raw comparison and profile summary](../benches/regex/README.md).
