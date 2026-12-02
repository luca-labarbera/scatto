# ADR 0114: Fixed-width exact arithmetic range proofs

Status: IMPLEMENTED for checked integer add, subtract and multiply in the
bounded domains below.

Date: 2026-12-01

## Context

ADR 0109/D147 allows Release to omit overflow checks for proven signed `Int`
arithmetic. Scatto also has fixed-width integer types whose values are
represented directly in Cranelift integer registers. Reusing an `Int` proof for
those types would be unsound: their narrower signed or unsigned bounds must be
checked independently.

## Decision

- The MIR range pass may track integer literals and same-block local values for
  signed `Int`, `I8`, `I16`, `I32`, `U8`, `U16` and `U32`.
- For `Binary` add, subtract and multiply, it computes interval endpoints with
  checked `i128` operations and emits a proof only when the complete result
  interval fits that operation's exact type domain. All supported values fit
  the proof representation's `i64` interval bounds.
- Calls, parameters, unsupported types, unsupported operations, and values
  crossing a basic-block edge remain unknown under this same-block analysis.
  The narrow synchronous CFG and loop subset is separately governed by ADR
  0116/D154. `U64`, async/resume facts, sign-only plans and division/remainder
  rewrites remain excluded.
- The verifier independently traverses the MIR, derives typed intervals, and
  compares the complete expected proof set with the supplied set. It rejects
  altered and omitted proofs. Release codegen removes the overflow check only
  at a verified `Binary` arithmetic proof site; Debug and unproven operations
  keep checked lowering.
- This changes no source syntax, public API, runtime ABI or runtime behavior.

## Alternatives

- Reuse the signed `Int` domain for every integer: rejected because it admits
  results that overflow narrower signed or unsigned types.
- Track `U64` using the existing signed `i64` interval: rejected because the
  full unsigned domain cannot be represented without a wider interval model.
- Extend branch or loop reasoning beyond this same-block rule: not covered by
  this ADR. ADR 0116/D154 separately authorizes the bounded synchronous subset.

## Consequences

Some fixed-width arithmetic with statically bounded operands can use plain
machine arithmetic in Release. The exact type domain is part of every proof
calculation; if any endpoint is unknown or outside that domain, codegen keeps
the existing overflow trap. Debug remains the checked reference.

## Tests and evidence

MIR tests cover signed and unsigned boundaries, safe add/subtract/multiply,
overflow rejection, parameter and cross-block unknowns, plus tampered and
omitted proof rejection. The native range test compares Debug and Release for
safe and overflowing `I8`, `I32`, `U8`, `U16` and `U32` boundary arithmetic;
overflow cases retain the integer-overflow trap diagnostic. Exact commands and
outcomes are recorded in `STATUS.md`. No performance claim is made.

## Impacted specifications

- `STATUS.md`
- `docs/00-decisions.md`
