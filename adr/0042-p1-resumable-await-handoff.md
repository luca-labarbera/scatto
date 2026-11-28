# ADR 0042: P1 resumable await handoff and single-worker queue driver

Status: PROVISIONAL (implemented; owner review pending). The runtime handoff,
compiler lowering and ABI symbol list landed together. No source-level syntax
is added and no N>1 mode is enabled.

Date: 2026-11-28

Implementation commit: `d170d5e` (`feat: resume async frames through the queue
driver`). Runtime ABI: `0.16.0`.

## Context

P1 has a verified hidden frame layout and a runtime `Yield` status, but it still
uses the M4.1 recursive `scatto_rt_task_await` driver. That driver has three
properties that block a resumable parent:

1. It supplies the awaited result destination as a caller-owned pointer. A
   generated parent must eventually store the result in its own task payload,
   not in a worker stack slot that disappears on return.
2. It rejects a handle returned by `dequeue_next` that is not the requested
   target. A parent that returns `Pending` needs the driver to dispatch its
   child while the parent is parked.
3. The child can retain a completion and wake the parent, but the parent cannot
   call the same recursive driver again from a resumed poll without re-entering
   the native stack.

`docs/25-p1-resumable-frame-contract.md` therefore leaves a gap: it specifies
the frame destination and waiter edge but not the ABI operation that registers
the destination and returns `Pending` without using a worker-stack address.

## Decision

Add one internal runtime operation, provisionally named:

```text
scatto_rt_task_await_into(
    child: i64,
    parent_result_offset: usize,
    result_size: usize,
) -> i32
```

The active parent is obtained from the worker task-context stack. The operation
never accepts a parent raw pointer. It performs the following under the task
table lock:

1. Validate the child generation and that the active parent is `Running` with
   no existing `waiting_on` edge.
2. Validate `parent_result_offset + result_size` against the parent task's
   payload size and against a managed result slot in its root descriptor.
3. Record the parent handle, destination offset and result size as one
   await-destination record; reject a changed destination on resume. Store or
   derive one stable result-binding token for that destination. A driver must
   not construct a fresh `PollRequest` for each child dispatch: the runtime
   rejects a changed binding token.
4. Attach the existing single waiter edge and enqueue a New child. A child that
   is already `Complete` is consumed immediately into the parent payload.
5. Return `Ready` after the copy, or `Pending` after the child has been made
   runnable and the parent has been registered. No raw destination pointer is
   retained.

The generated parent code sets its hidden resume state and publishes its frame
roots before calling this operation. The runtime does not infer source state.
On a resumed poll, the parent calls the operation again with the same child and
destination: the retained child completion is copied into the parent frame,
the child is removed exactly once, and the parent continues after the await.

The top-level runtime driver must become a **single-worker queue driver**:

- `scatto_rt_task_await(handle, output, ...)` keeps its legacy signature for
  the process entry and other synchronous callers.
- While its root target is `Waiting` or `Runnable`, it dispatches any valid
  ready handle from the same bounded queue. It must not keep the
  target-only `unexpected runnable task` assertion.
- It stops only when the root reaches a terminal result, a task fails, or the
  queue cannot make progress. It never runs on more than one OS thread.
- The old direct output path remains for the root target; a nested child uses
  `task_await_into` and a parent-frame offset.

## ABI and compatibility

- The new symbol is an internal runtime ABI addition. Version `0.16.0` was
  assigned in the implementation; ABI `0.15.0` and the `Yield = 2` value remain
  stable.
- Update `ALL_RUNTIME_SYMBOLS`, `docs/22-native-adapter-inventory.md`, version
  assertions, cache keys and the raw C harnesses together.
- Keep `scatto_rt_task_await` available for existing process entries; changing
  its signature would break current generated code and caches.
- No source syntax, public task API, scheduler count, thread count or
  work-stealing policy changes in this ticket.

## Alternatives

- Pass a raw parent-frame pointer to `task_await`: rejected because the runtime
  would store a native address and would have to prove its lifetime across
  scheduling.
- Copy at child completion into a pointer supplied by the parent: rejected for
  the same lifetime reason; the parent must resume and consume explicitly.
- Reuse the recursive `task_await` with a frame address: rejected because the
  call still blocks the parent's native stack and cannot return `Pending`.
- Change `task_await` in place: rejected because old compiled programs and
  cached runtime archives depend on its four-argument ABI.
- Add a second public await or spawn API: rejected because the existing
  source-level `await` already defines the language behavior.

## Required tests

- A synthetic native parent parks on a lazy child, the single-worker driver
  dispatches the child, and the parent resumes with the child result exactly
  once.
- A child that completes before the parent parks is consumed from the retained
  `Complete` payload without a second poll.
- A changed parent result offset or size on resume fails closed.
- The child is dispatched repeatedly with the same destination binding token;
  recreating the request fails closed instead of copying to a moving slot.
- The destination is outside the parent payload or outside a managed result
  slot: deterministic rejection before mutation.
- Parent cancellation while the child is queued removes the waiter subtree and
  leaves no stale queue entry.
- The root target and a nested child are both dispatched without the
  target-only assertion, but no second worker is started.
- The C ABI fixture checks the new symbol and the unchanged legacy
  `task_await` behavior.

## Release gate

The generated state dispatch, frame-relative locals, root publication and queue
driver replaced the Ready-only async body path. F-01, F-02, F-05, F-11 and the
aggregate/GC cases pass, including a managed local across an await under
`SCATTO_GC_STRESS=1` and the C ABI handoff. N>1 remains blocked until P2/P3.

## Verification

At `d170d5e`:

- `cargo test --workspace --locked` exits 0; the runtime reports 81 passed and
  10 ignored, and CLI reports 53 passed.
- `cargo test -p scatto-conformance --tests --locked` exits 0; native MIR runs
  5 passed and 1 ignored, including one/two awaits, nested aggregates, managed
  capture across an await under GC stress, terminal resume rejection and
  `scatto_rt_task_await_into` from C.
- `cargo fmt --all -- --check` and
  `cargo clippy --workspace --all-targets --locked -- -D warnings` exit 0.
