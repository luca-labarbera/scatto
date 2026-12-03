# ADR 0049: P1 checkpoint GC epoch observation

Status: PROVISIONAL. Implements the N=1 safepoint-observation precondition for
P2/P3. It does not add a concurrent collector, cancellation delivery or N>1.

Date: 2026-11-28

Runtime ABI: `0.17.0` is unchanged.

Implementation commit: `559a8e0`.

## Context

ADR 0045 introduced compiler-generated async-loop checkpoints. Extension 35
defines the checkpoint order as root publication, GC-epoch observation,
cancellation/deadline routing, then scheduler yield. At that point only root
publication and the budget yield existed. The runtime had no monotonic
collection generation for a checkpoint to observe.

N=1 executes managed code and collection on one owner thread, so a checkpoint
cannot race a concurrent collector yet. Adding a stop-the-world rendezvous now
would claim P2 behavior that does not exist. Adding only cancellation flags
would be unsafe because arbitrary live affine resources are not yet routed
through a reviewed cleanup path.

## Decision

- The runtime keeps one process-global monotonic `GC_EPOCH`, advanced with
  acquire-release ordering at the start of every collection.
- A dispatched worker records the current epoch in its TLS `WorkerContext`.
- `scatto_rt_task_checkpoint` first checks that a task is dispatched, then
  updates the worker's observed epoch, then charges the existing work unit and
  returns the existing `0|1` continue/yield result.
- A new dispatch records the current epoch and resets the work budget. A
  self-wake, already-ready await and `Yield` requeue do not reset either state.
- The checkpoint does not park, request cancellation, invoke cleanup or alter
  the generated resume state. It only observes the collection generation.
- No source syntax, runtime symbol, exported signature or ABI version changes.

The generated frame remains rooted through the task table, and the checkpoint
block remains empty. The observation therefore neither unroots nor relocates a
managed value.

## Alternatives

- Add a concurrent rendezvous counter now: rejected because N=1 has no second
  managed worker to rendezvous with and the operation would be untested.
- Add a new runtime symbol for epoch reads: rejected because the existing
  checkpoint call is already the generated safepoint boundary and no ABI
  change is needed.
- Combine the epoch observation with cancellation: rejected until the
  resource-liveness and cleanup-routing ADR exists.
- Reset the worker epoch at every checkpoint: rejected because the observed
  generation would become unobservable and no collection boundary would be
  retained.

## Consequences

- P2/P3 can replace the observation with an actual rendezvous without changing
  the generated checkpoint call or source contract.
- A collection that occurs while a task is running is visible to the next
  legal checkpoint.
- Cancellation/deadline delivery and native-boundary quiescence remain open;
  a safepoint is still not task preemption.
- The checkpoint pays one atomic load in addition to its existing budget
  charge.

## Verification

- `checkpoint_observes_collection_epoch_without_resetting_budget` starts a
  dispatch, records the epoch, forces a real `scatto_rt_gc_collect`, and
  verifies the next checkpoint observes the new epoch while charging exactly
  one unit.
- The same test verifies a new dispatch records the newest epoch.
- `checkpoint_without_dispatch_is_rejected` verifies exit 70 before managed
  state mutation outside a dispatch.
- Existing checkpoint budget, async-loop conformance and C interposer tests
  must remain green.
- Formatting, Clippy with `-D warnings`, all-target workspace tests and the
  conformance suite must pass before status is recorded.

## Open gates

- Real stop-the-world rendezvous for registered managed workers.
- Cancellation/deadline delivery with affine cleanup and terminal transition.
- Native-boundary quiescence and registered-worker accounting.
- N>1 scheduling and fairness.

## Impacted specifications

- `docs/00-decisions.md`
- `docs/04-runtime-abi.md`
- `docs/25-p1-resumable-frame-contract.md`
- `docs/implementation/multicore/INTEGRATION-PLAN.md`
- `docs/implementation/multicore/STATUS.md`
- `STATUS.md`
