# ADR 0045: generated async-loop budget checkpoints (ABI 0.17.0)

Status: PROVISIONAL. Generated checkpoints and the runtime `Yield` path are
implemented and tested. Safepoints, cancellation, GC-epoch observation,
native-boundary quiescence, N>1 scheduling and fairness guarantees remain
open. Owner review is required before release wording. ADR 0054 amends the
checkpoint terminator with ordered direct-resource cleanup and removes the
live-`using` exclusion; the historical decision below is retained with that
amendment explicitly noted.

Date: 2026-11-28

Runtime ABI: `0.17.0`.

Implementation commit: `567a29e` (`feat: emit async loop budget checkpoints`).

## Context

ADR 0044 added a private 128-unit/1 ms execution budget and the transactional
runtime `Yield` requeue path, but no generated poll consumed that budget. A
new dispatch therefore reset the budget while synchronous async code could
still run until its next await.

Extension 35 permits generated checkpoints only at legal resumable boundaries.
An async loop header is a useful first boundary because the MIR frame already
stores every local and there is no partially evaluated source expression to
replay. A loop with a live affine `using` resource is not eligible in this
slice: yielding would leave a non-migratable resource live across a suspension
edge before the full resource/quiescence policy exists.

## Decision

- Every lowered `while` loop in an async function whose entry has zero active
  `using` bindings receives a distinct, empty checkpoint block before the
  condition. Initial entry, the loop backedge and `continue` all target that
  checkpoint.
- Initially, a loop entered while a `using` resource was already live received
  no budget checkpoint. ADR 0054 supersedes this availability restriction:
  the checkpoint now carries the active direct resources in reverse lexical
  order for cancellation/deadline cleanup.
- MIR originally added `Checkpoint { next }`. ADR 0054 extends the terminator
  with an ordered `cleanup` list. The terminator is valid only in an async
  function, its block must be empty, `next` must exist and the frame
  description assigns it a deterministic resume state.
- Poll codegen calls `scatto_rt_task_checkpoint() -> i32`. Status `0` jumps to
  the loop condition. Status `1` stores the checkpoint resume state, writes
  `resume_reason = 2` to the hidden header and returns
  `TASK_STATUS_YIELD = 2`.
- Resuming a budget checkpoint re-enters the empty checkpoint block and then
  evaluates the condition. No condition, effect, resource operation or
  partially completed expression is replayed.
- Await suspension writes `resume_reason = 1`. The current slice leaves the
  last reason visible after successful completion; `state = u32::MAX` remains
  the authoritative completed marker.
- Runtime ABI `0.17.0` adds `scatto_rt_task_checkpoint`. It charges one work
  unit through the private worker budget and returns `1` when the current
  dispatch must yield. It fails closed outside a dispatched managed task.
- The existing `Yield` requeue keeps the task runnable, preserves its admission
  and waiter state and does not reset the budget. The next dispatch installs a
  fresh budget.
- No source syntax, standard-library API or user-visible effect is added.

## Alternatives rejected

- Charging every loop without a resumable block: the runtime would observe an
  exhausted budget without a legal place to return `Yield`, forcing a fake
  continuation or an unsafe stack suspension.
- Emitting a checkpoint with a live `using` resource before resource
  quiescence and cleanup are reviewed: it could expose an affine handle across
  an unsupported suspension edge.
- Reusing the await path for CPU budget exhaustion: await depends on a child
  completion and a waiter edge, while a budget `Yield` remains runnable.
- Sampling the monotonic clock on every loop iteration: ADR 0044 deliberately
  amortizes clock reads every 16 units.
- Adding public `yield`, `sleep` or deadline syntax: these APIs are not
  specified and remain blocked.

## Consequences

- Generated async loops can now rotate through the N=1 runnable queue after
  their per-dispatch budget expires.
- A yielded task pays the cost of re-entering the empty checkpoint block. That
  cost is outside the source-visible effect graph.
- Long-running synchronous loops remain cooperative only at generated loop
  boundaries. There is no signal-based preemption, fair-share guarantee,
  deadline enforcement or cancellation delivery.
- The ABI advances because generated objects reference a new runtime symbol.
  Compiler and runtime must be rebuilt together.
- The frame resume-state set grows by one entry per eligible async loop. Frame
  size is unchanged; only descriptor metadata and hidden dispatch arms grow.

## Verification

- The original MIR tests asserted that the empty checkpoint block preceded the
  condition, received a frame resume point, was skipped with a live `using`,
  and was rejected outside async functions or when non-empty. ADR 0054
  replaces the live-`using` exclusion with cleanup-list verification tests.
- `crates/scatto-runtime/src/task.rs::task_checkpoint_charges_one_unit_and_requests_yield_at_the_budget`
  checks the exported checkpoint function against the 128-unit budget.
- `native_mir` case `budget-loop` executes a 300-iteration async loop through
  the real runtime and checks the result.
- `async_checkpoint_probe.c` interposes the runtime entry point, forces one
  yield, and checks the saved state, `resume_reason = 2`, exact resume, loop
  backedge checkpoint and final `state = u32::MAX`.
- ABI inventory tests cover the new symbol, and CLI/conformance version tests
  assert `0.17.0`.

## Open gates

- Root publication is supplied by the rooted task frame; ADR 0049 adds N=1
  GC-epoch observation at the checkpoint. A real concurrent rendezvous remains
  a P2/P3 gate.
- Cancellation and deadline checks are supplied by ADR 0051/0052; direct
  cleanup routing is supplied by ADR 0054. Composite cleanup remains open.
- Liveness-safe checkpoints outside the current all-frame-backed MIR model.
- Library I/O and immediately-ready native-boundary checkpoints.
- Native-call quiescence and N>1 worker registration.

## Impacted specifications

- `docs/00-decisions.md`
- `docs/04-runtime-abi.md`
- `docs/12-roadmap.md`
- `docs/19-implementation-plan.md`
- `docs/22-native-adapter-inventory.md`
- `docs/24-p1-runnable-queue-contract.md`
- `docs/25-p1-resumable-frame-contract.md`
- `docs/implementation/multicore/INTEGRATION-PLAN.md`
- `docs/implementation/multicore/STATUS.md`
- `STATUS.md`
