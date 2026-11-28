# One-worker context

Status: P1 in progress. This document describes the first implemented slice of
the managed-worker context; it does not claim N>1 execution.

## Scope

The runtime now has a thread-local `WorkerContext` in
`crates/scatto-runtime/src/worker.rs`. Exactly one context exists on the
managed execution thread. It owns:

- the LIFO root-frame stack used by generated code;
- the nested task-context stack used while a runtime poll callback runs.

The heap remains process-global and single-worker. Splitting the heap and
adding worker registration, epochs and rendezvous is P2 work.

## Invariants

- A zero-count root frame is not registered. A non-zero frame records the
  caller-owned entry pointer and count until the matching LIFO pop.
- Root snapshot reads only registered frames. Generated code must keep the
  entries readable until the pop, as required by the C ABI.
- The collector runs on the managed thread and snapshots the TLS root stack
  while holding the heap lock. Root push/pop never acquires the heap lock, so
  there is no reverse heap/worker lock order at N=1.
- A task poll enters the worker task stack before the callback and leaves it
  only after the callback returns. Nested await therefore has a nested LIFO
  context, and a mismatched exit is a fatal runtime failure.
- Poll callbacks still run without the task-table lock. The worker context is
  not held across the callback.

## Not implemented yet

- worker registration and stable worker IDs beyond the single TLS context;
- per-worker GC epochs, safepoints, parking and native-boundary quiescence;
- a runnable queue or scheduler-neutral task transition API;
- resumable compiler frames, saved locals and Pending wake publication;
- N>1 managed workers or any public worker configuration.

## Evidence

`cargo test -p scatto-runtime` covers LIFO root frames, task-context nesting,
root underflow, existing GC-stress roots, nested await and native process
entry. The conformance and CLI suites remain green after the refactor.
