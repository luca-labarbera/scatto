# ADR 0154: Confirm variable-width regex matches at literal prefixes

Status: implemented under D192. Runtime ABI 0.46.0.

## Decision

For a variable-width regex with a positive minimum match length, keep a fast
prefix prefilter when the engine can derive one from the parsed pattern. The
first search uses the normal engine. After a match, scan from its end for the
first prefix candidate. An anchored, leftmost-first search at that offset
confirms the match and returns its end. The search views the original subject
so assertions can see the text around the span. When confirmation fails, the
ordinary search resumes one byte after the candidate, retaining overlapping
prefixes and the engine's UTF-8 boundaries. The prefix prefilter guarantees
that earlier offsets cannot match.

The existing match-count and output bounds still apply. The optimization
requires room in the search budget for up to three passes per attempt: the
prefix scan, the anchored search and the possible fallback. A first miss
keeps the normal search cost and the existing confirmed-miss cache. The
standard iterator handles cases with proven limits where the prefix shortcut
is unavailable. The checked loop handles the remaining cases, including empty
matches. Literal replacements keep their existing semantics.

## Verification

Compare spans and output with the string regex API for variable-width patterns,
including overlapping false candidates, anchors, Unicode and literal dollar
signs. Exercise output and work limits and run the native fixture with GC
stress. No migration is required. See the [benchmark record](../benches/regex/README.md).
