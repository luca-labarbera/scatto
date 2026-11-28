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
- The first poll validates the output pointer, result offset and result size
  against the task payload and binds that exact slot to the task record. Every
  resume must repeat the same slot; a mismatch fails the task before the
  callback runs. The READY copy uses the bound range, never unchecked resume
  arguments.
- The current bound output pointer points to a Cranelift stack slot in the
  caller's native frame. That is valid only while the recursive sequential
  await keeps the frame alive. It is not a migration-safe frame representation;
  queue-driven parking must move the result destination into the parent task
  frame/payload before any worker transition.
- Poll callbacks still run without the task-table lock. The worker context is
  not held across the callback.

The current slice relies on the embedding to keep every runtime ABI call on
the managed thread. It does not yet claim a process-global owner thread or
reject an ABI call that lazily creates a second TLS context on a helper thread.
That assertion and its negative test are mandatory P1 work before this slice
can be described as enforced N=1.

## Not implemented yet

- worker registration and stable worker IDs beyond the single TLS context;
- process-global owner-thread assertion and helper-thread rejection;
- per-worker GC epochs, safepoints, parking and native-boundary quiescence;
- a runnable queue or scheduler-neutral task transition API;
- resumable compiler frames, saved locals and Pending wake publication;
- N>1 managed workers or any public worker configuration.

## Evidence

`cargo test -p scatto-runtime` covers LIFO root frames, task-context nesting,
root underflow, existing GC-stress roots, nested await and native process
entry. It also covers Pending/resume and rejection of a changed result range or
output pointer before a resumed callback runs. The conformance and CLI suites
remain green after the refactor.
