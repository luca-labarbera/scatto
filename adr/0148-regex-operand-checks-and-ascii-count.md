# ADR 0148: Batched regex operand checks and vector ASCII counting

Status: implemented under D186. The runtime ABI remains 0.44.0.

## Context and decision

The no-match profile at `3d27109` showed substantial time in the ASCII
branch of `text.char_count` and in managed-object lookups.

On AArch64 builds with NEON, character counting checks the high bit of
every byte in 128-byte blocks, then checks the remaining bytes. The fast
path returns the byte length only if every byte is ASCII. Other builds
and short strings use the standard library ASCII check. Non-ASCII input
still undergoes full UTF-8 validation before Unicode scalars are counted.
Loads stay within the slice and accept unaligned byte addresses.

Each regex match, find and replacement resolves all its rooted arguments
at one safepoint under one heap lock. It still checks liveness, kind,
descriptor-derived geometry and the byte range per operand. UTF-8 checking
and all regex budgets remain in force, including validation of a replacement
when the pattern returns no matches.

## Alternatives and consequences

Caching the contents of managed String operands would require tracking
changes through the raw ABI. These optimizations examine the current bytes
and resolve live objects each time. The vector loop is isolated in one
target-gated helper; the regex engine and source APIs keep their contracts.

## Verification

The ASCII helper is compared with the standard library across alignment
offsets and every position of the high bit, including tile boundaries.
Regressions exercise a malformed UTF-8 tail and a replacement of the
wrong managed kind even on a miss. See the [benchmark record](../benches/regex/README.md)
for the before-and-after samples and profile.
