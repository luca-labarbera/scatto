# ADR 0116: Bounded CFG and loop range proofs

Status: PROPOSED; owner approval required before implementation.

Proposed decision ID: D154 (OPEN; not an approved implementation choice).

Date: 2026-12-02

## Normative conflict

The current O5 decisions constrain range proofs to same-block facts:

> D147 | LOCKED | Owner-authorized O5 optimization: Release may omit checked-overflow flags for signed `Int` `+`, `-` and `*` only when literal/same-block local interval propagation proves the full result fits i64 and the verifier independently reconstructs the complete proof set from MIR. Invalid proof sets are discarded and unproven sites remain checked. No branch or loop facts, fixed-width analysis, sign-only plans, division rewrite, syntax, public API or ABI change. ADR 0109 records the bounded slice

ADR 0114/D152 implements the fixed-width extension and explicitly keeps CFG
facts out:

> Calls, parameters, unsupported types, unsupported operations, and values crossing a basic-block edge remain unknown. `U64`, branch facts, loop induction, sign-only plans and division/remainder rewrites are excluded.

A guarded-loop analysis would cross basic-block edges, apply comparison facts
to branch successors, and derive intervals at loop headers. That behavior
conflicts with both the locked O5 boundary and the implemented ADR 0114
contract. The implementation must remain unchanged until the owner explicitly
approves this proposal.

## Proposal

After owner approval, extend the synchronous MIR range pass to propagate
intervals through CFG edges and prove a bounded subset of guarded loops. Keep
the existing exact arithmetic rule: release codegen may omit overflow checks
only when the complete result interval fits the exact signed or unsigned type
domain and the proof is recomputed from the original MIR.

The proposed refinement subset is:

- Track exact integer locals for `Int`, `I8`, `I16`, `I32`, `U8`, `U16` and
  `U32`. Keep `U64` unsupported.
- Refine an edge only when its branch condition is a comparison in that same
  block between a direct load of a local and a singleton known value. Handle
  operand reversal and the false edge; do not refine when both branch targets
  are the same block.
- Invalidate a comparison alias after any intervening store to its local.
  Calls, non-singleton comparisons, switch branches and unsupported values
  contribute no branch fact.
- Permit loop induction only when the guard and seed establish an interval
  inside the exact integer domain. Use a sound widening threshold; if analysis
  does not converge within its bound, use no proof for that function.
- Keep async functions and locals that cross await/checkpoint state changes
  outside the analysis until their writes are modeled.
- Preserve checked lowering for unknown, out-of-domain or overflow-capable
  intervals. Debug keeps its checked reference behavior.

This proposal adds no syntax, public API, runtime ABI or source-level integer
semantics. The old implementation candidate `opt/backend:f52b72b` is reference
material only; its benchmark and code are not approved evidence for this
proposal.

## Alternatives considered

- Keep the existing same-block proof boundary: fully consistent with D147 and
  ADR 0114/D152; no new correctness risk, but it forgoes bounded-loop proofs.
- Import the old optimization branch wholesale: rejected because its base and
  proof implementation predate the current `main` range pass and fixed-width
  proof contract.
- Infer facts across arbitrary CFG paths or async suspension: deferred because
  aliasing, writes, unreachable blocks and resume-state effects require a
  broader verifier contract.

## Tests and verification required

Before implementation, add MIR and native Debug/Release tests for:

- A bounded positive-seed loop and negative-seed signed loop, including exact
  proof bounds for the body operation.
- Reversed comparisons (`K > i`) and the false edge of `i >= K`.
- Duplicate branch targets, stale comparison aliases after `StoreLocal`, and
  multiple-predecessor joins.
- Signed and unsigned fixed-width domain boundaries, including a U32 loop
  whose body operation can overflow and must retain its trap.
- Unknown seeds, unbounded and non-convergent loops, impossible guards at
  signed minima/maxima, nested loops, and unsupported/async paths; each must
  remain unproved when its range cannot be established.
- Tampered and omitted proof rejection, along with identical observable
  values and overflow traps between Debug and Release.

Only after those checks pass should implementation evidence and performance
measurements, if any, be recorded in `STATUS.md`. No benchmark claim should be
copied from the old branch.

## Consequences if approved

The O5 proof boundary would expand from same-block facts to a narrow set of
synchronous CFG edges and guarded loops. More Release operations could omit
overflow checks; unproved operations would remain checked. Approval would
amend D147/ADR 0109 and ADR 0114/D152. Until approval, this ADR changes no
implementation or decision-register status.

## Impacted specifications

- `docs/00-decisions.md` (OPEN status only; implementation requires approval)
- `adr/0109-o5-constant-range-proofs.md`
- `adr/0114-fixed-width-exact-range-proofs.md`
- `STATUS.md` (after implementation)
