# ADR 0104: GO-012 pure Int64 identity

Status: ACCEPTED at the owner's direction on 2026-12-01.

## Context

The Go migration importer recognizes pure Bool predicates and pure comparisons,
but it leaves identity helpers such as `func Identity(v int64) int64 { return
v }` manual. This shape contains no arithmetic, conversion or observable
operation; it can preserve every value in Go's signed 64-bit domain when
mapped to Scatto `Int`.

## Decision

Add deterministic GO-012 for a non-method, non-generic Go function with exactly
one explicitly declared built-in `int64` parameter, one explicitly declared
built-in `int64` result and a body containing one return of that same parameter
object. Comments, aliases, named results, calls, arithmetic, local statements,
methods, generics, variadics, shadowed types and target-name collisions remain
manual. The converter emits a matching Scatto `Int -> Int` function in its
fresh checked library and preserves source read-only behavior.

M5.4 compares the Go and Scatto identities on `MinInt64`, `-1`, `0`, `1` and
`MaxInt64`. Custom fixture expectations may also state a signed 64-bit integer.
Fixture success is evidence only for those recorded values, not a proof over
the entire domain. The verifier still requires explicit execution approval and
offline mode, and runs only the extracted pure function in temporary harnesses.

## Alternatives considered

- Generalize GO-012 to arbitrary expressions that happen to return Int64:
  rejected because arithmetic and calls have different overflow/effect
  semantics.
- Map all Go integer aliases to Scatto `Int`: rejected; this rule recognizes
  only the explicit built-in `int64` spelling.
- Leave the helper manual: safe but excludes a common zero-cost pure function
  from the deterministic subset.

## Consequences

- Exact Int64 identity helpers can be staged without changing runtime ABI or
  source syntax.
- Other integer-returning functions remain manual unless another narrowly
  specified rule accounts for their operations.
- Differential reports support Bool and signed Int64 results while continuing
  to mark universal equivalence unverified.

## Tests and migration

Importer tests cover exact positive identities and near-misses for
calls/aliases/comments/extra statements/methods/generics. The M5.4 end-to-end
CLI test scans, converts and type-checks GO-012, compares signed boundary
fixtures and a custom Int expectation; it passes on the integrated main head.
The implementation adds GO-012 to candidate schemas and signed Int64 results
to verifier reports. No Scatto syntax or runtime ABI changes.

## Impacted specifications

`docs/00-decisions.md`, `docs/08-rewrite.md`, `docs/12-roadmap.md`,
`docs/18-rewrite-recipes.md`, Go importer and conversion schemas,
`go-verification-report.schema.json`, and `STATUS.md`.
