# ADR 0151: Recover fixed-width regex spans from their end offsets

Status: implemented under D189. Runtime ABI 0.44.0.

## Decision

Use the same pinned `regex-automata` engine directly in the runtime. Compile
one engine per pattern with the existing string syntax, leftmost-first
semantics and size limits. Read the minimum and maximum byte lengths from
the same parsed expression used to build the engine.

When both lengths equal a positive width, each match's start is its end
minus that width. If the replacement bounds in ADR 0150 fit, request only
match ends. Each search starts at the preceding end and retains the entire
subject as context for anchors and word boundaries. Variable-width patterns
with proven bounds use the standard match iterator. All other cases use
per-search accounting, including the existing treatment of empty matches.
First-match results can allocate the managed String from the engine's
validated substring. The runtime keeps the input checks and literal
replacement semantics.

## Verification

The runtime compares the fixed-width spans and literal output with the
string regex API for overlapping alternatives, anchors, Unicode boundaries
and misses. Runtime tests cover the existing limits. The ABI and source API
require no migration. See the [benchmark record](../benches/regex/README.md).
