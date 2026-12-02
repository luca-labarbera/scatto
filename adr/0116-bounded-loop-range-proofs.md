# ADR 0116: Bounded CFG and loop range proofs

Status: LOCKED; implementation authorized within this bounded scope.

Decision ID: D154.

Date: 2026-12-02

Owner approval: 2026-12-02, following an explicit request to approve this
bounded proposal.

## Normative conflict

Before this amendment, the O5 decisions constrained range proofs to
same-block facts. The owner-authorized D147 baseline stated:

> D147 | LOCKED | Owner-authorized O5 optimization: Release may omit checked-overflow flags for signed `Int` `+`, `-` and `*` only when literal/same-block local interval propagation proves the full result fits i64 and the verifier independently reconstructs the complete proof set from MIR. Invalid proof sets are discarded and unproven sites remain checked. No branch or loop facts, fixed-width analysis, sign-only plans, division rewrite, syntax, public API or ABI change. ADR 0109 records the bounded slice

The D152 implementation extended the integer domains while retaining that
same-block analysis boundary:

> Calls, parameters, unsupported types, unsupported operations, and values crossing a basic-block edge remain unknown. `U64`, branch facts, loop induction, sign-only plans and division/remainder rewrites are excluded.

A guarded-loop analysis crosses basic-block edges, applies comparison facts
to branch successors, and derives intervals at loop headers. The owner
approved the bounded change on 2026-12-02. Implementation may proceed only
within the scope below.

## Decision

Extend the synchronous MIR range pass to propagate intervals through CFG edges
and prove the bounded subset of guarded loops below. Keep
the existing exact arithmetic rule: release codegen may omit overflow checks
only when the complete result interval fits the exact signed or unsigned type
domain and the proof is recomputed from the original MIR.

The authorized refinement subset is:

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

Implementation acceptance requires MIR and native Debug/Release tests for:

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

## Consequences

For local A/B measurements with the same Release compiler, set
`SCATTO_OPT_RANGE=0` for checked arithmetic or `SCATTO_OPT_RANGE=1` for
the default proof pass. The executable cache includes the effective setting,
so builds under the two settings use distinct keys.

The O5 proof boundary would expand from same-block facts to a narrow set of
synchronous CFG edges and guarded loops. More Release operations could omit
overflow checks; unproved operations would remain checked. This decision
amends D147/ADR 0109 and ADR 0114/D152; every unsupported or unproved operation
retains its existing checked lowering.

## Impacted specifications

- `docs/00-decisions.md`
- `adr/0109-o5-constant-range-proofs.md`
- `adr/0114-fixed-width-exact-range-proofs.md`
- `STATUS.md` (after implementation)
