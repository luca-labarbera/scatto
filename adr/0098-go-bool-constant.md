# ADR 0098: GO-011 Go Bool constants

Status: ACCEPTED at the owner's direction on 2026-12-01.

## Context

The protocol-2 Go importer and deterministic converter already handle a narrow
pure subset of Bool predicates. Small libraries also commonly expose
zero-argument helpers whose entire body is `return true` or `return false`.
These are deterministic constants with no parameter evaluation or effects.

## Decision

Add GO-011 for a non-method, non-generic Go function with zero parameters, one
built-in `bool` result, and a body containing exactly one return of the
predeclared `true` or `false` identifier. Reject comments, shadowed identifiers,
local declarations, extra statements, calls, alternate Bool expressions and
target-name collisions. Stage a matching zero-argument Scatto function into
the fresh checked conversion library; report behavioral equivalence as
unverified until differential fixtures pass.

The verifier runs one empty-input fixture per GO-011 candidate. An optional
custom fixture may supply `"inputs": []` and an expected Bool. It still runs
only the generated candidate harness under the existing execution approval
and offline gates.

## Alternatives considered

- Generalize GO-009 to arbitrary zero-parameter Bool expressions: rejected
  because this rule needs only literal constants and must not admit calls.
- Execute the original project to discover configuration-dependent results:
  rejected; this rule recognizes only the literal return in a single statement.

## Consequences

- Constant Bool helpers become eligible for deterministic staging and fixture
  verification without invoking source project code.
- Shadowed identifiers, methods, comments and all non-literal forms stay
  manual.
- A successful fixture report remains finite evidence, not universal proof.

## Tests and migration

Test `true` and `false` candidates, no-argument source/target harness calls,
expected custom values, comments, statements, calls, methods, shadowing and
target collisions. Importer tests exercise both literals and the near misses;
the M5.4 end-to-end CLI test converts and verifies a zero-argument GO-011
candidate with its empty-input fixture and passes on the integrated main head.
The change adds rule GO-011 to versioned candidate schemas; it changes neither
language syntax nor runtime ABI.

## Impacted specifications

`docs/00-decisions.md`, `docs/08-rewrite.md`, `docs/12-roadmap.md`,
`docs/18-rewrite-recipes.md`, Go importer and verification schemas, and
`STATUS.md`.
