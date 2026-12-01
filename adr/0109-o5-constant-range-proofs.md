# ADR 0109: O5 constant range proofs for checked `Int` arithmetic

Status: IMPLEMENTED on `integration/o5-range`; review and merge are pending.
Ticket: D147.

## Context

MIR integer `+`, `-` and `*` use checked signed arithmetic and trap on
overflow. Release codegen can avoid the overflow check when MIR facts prove
that the complete result range fits `Int`, while Debug codegen remains the
checked reference. A proof must never be treated as trusted input to codegen:
the expected proof set must be independently reconstructed from MIR, and an
invalid set must leave the checked lowering in place.

## Decision

Add a conservative O5 slice that tracks signed `Int` intervals within each
basic block. `Int` literals start as singleton intervals. A local load may
reuse a known interval only after a store in the same block; every block
starts with unknown local values. `+`, `-` and `*` propagate their operand
intervals with checked `i128` bound calculations. A proof is emitted only when
the entire result interval is within `i64::MIN..=i64::MAX`.

Parameters, call results, values from another block, arithmetic outside this
constant-derived path, non-`Int` types and unsupported operations remain
unknown. There is no branch-condition reasoning, loop induction, fixed-width
integer analysis, sign-only plan, division strength reduction or syntax
change. Debug and non-Release codegen retain overflow checks. Release emits a
plain signed machine operation only for a site in the proof set.

The verifier walks MIR again and reconstructs the complete expected proof map
from constants, same-block local stores/loads and supported operations. It
requires exact equality with the candidate map. Release codegen calls this
verifier and discards the entire set on any error, keeping checked lowering as
the fallback.

## Alternatives considered

- Keep overflow checks at every operation: preserves behavior but forgoes the
  safe Release optimization.
- Carry intervals across branches or loops: deferred because it needs joins,
  mutation handling and bounded fixpoint logic beyond this ticket.
- Trust proof witnesses supplied by the optimizer: rejected because a stale or
  malformed witness could remove a required overflow trap.
- Optimize signedness, division or fixed-width types in the same change:
  deferred to keep the arithmetic domain and verifier small.

## Consequences

- Proven constant-derived `Int` operations in Release no longer emit explicit
  overflow tests; every unproven operation keeps the existing checked path.
- The first slice is intentionally narrow. It does not optimize general
  parameter arithmetic or ranges established by control flow.
- MIR and runtime semantics, public APIs, language syntax and ABI are
  unchanged.

## Tests and migration

Add MIR tests for valid `+`, `-`, `*` proofs, local propagation, overflow and
unknown operands, cross-block reset, and tampered proof rejection. Add native
Debug-versus-Release differential cases for a proven safe operation and a
trapping overflow. No source migration or ABI change is required.

## Impacted areas

`crates/scatto-mir/src/range.rs`, MIR exports, Cranelift Release lowering,
focused MIR and native conformance tests, and `STATUS.md`. No language
specification section changes.
