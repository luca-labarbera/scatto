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
  against the task payload. The task record stores only an opaque binding token
  and range; the output pointer remains in the caller's `PollRequest`. Every
  resume must reuse the original request object. A recreated request, changed
  range or changed output fails the task before the callback runs.
- The first managed heap, root or task operation claims a process-global owner
  thread with an immutable production `OnceLock`. Root push/pop, task polling
  and collection from another OS thread exit with runtime failure code 70
  before touching shared managed state.
- The current `PollRequest` output points to a Cranelift stack slot in the
  caller's native frame. That is valid only while the recursive sequential
  await keeps the frame alive. It is no longer retained in the global task
  table, but queue-driven parking must move the request and result destination
  into the parent task frame/payload before any worker transition.
- Poll callbacks still run without the task-table lock. The worker context is
  not held across the callback.

N=1 is enforced for managed heap, root and task operations. Native-only
adapters that do not touch the managed heap are outside this affinity claim.

## Not implemented yet

- worker registration and stable worker IDs beyond the single TLS context;
- per-worker GC epochs, safepoints, parking and native-boundary quiescence;
- queue-driven `task_await` dispatch and the scheduler-neutral transition API;
- resumable compiler frames, saved locals and Pending wake publication;
- N>1 managed workers or any public worker configuration.

## Evidence

`cargo test -p scatto-runtime` covers LIFO root frames, task-context nesting,
root underflow, existing GC-stress roots, nested await and native process
entry. It also covers Pending/resume, request-token identity and rejection of a
changed result range or output pointer before a resumed callback runs. The
integration suite verifies
strict production rejection of helper-thread GC, root pop and task await with
exit code 70. The conformance and CLI suites remain green after the refactor.
