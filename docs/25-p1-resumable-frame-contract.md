# P1 resumable frame contract

Status: frame description and full-frame payload/root-descriptor emission are
implemented under ADR 0036/0037. MIR async functions carry a verified versioned
layout, hidden-header offsets, conservative spill slots and deterministic
resume points; codegen copies a zero-initialised full frame and passes its root
descriptor to the runtime. ADR 0039 adds the runtime waiter edge, retained
completion, one-wake handoff and waiting-subtree cancellation used by nested
awaits. ADR 0042 adds the first compiler-generated Pending/resume path: async
functions are poll bodies, the hidden state selects the exact resume block,
locals are frame-relative, and awaited results are copied into a validated
parent-frame destination. ADR 0044 adds the per-worker execution budget used by
the queue driver. ADR 0045 adds empty async-loop checkpoints, generated
`Yield`, a checkpoint resume state and `resume_reason = 2`. ADR 0049 adds N=1
GC-epoch observation at that checkpoint. ADR 0051 and ABI `0.18.0` add
cooperative running cancellation at those eligible checkpoints, with a sticky
request, checkpoint result `2`, `resume_reason = 3` and terminal poll status
`5`. ADR 0052 adds an internal monotonic cancellation deadline for parked and
running tasks without changing ABI `0.18.0`. ADR 0053 adds fail-closed native
transition quiescence for the current blocking filesystem and entropy
adapters. ADR 0054 adds ordered affine-resource cleanup to
cancellation/deadline checkpoints, so loops with live `using` bindings no
longer skip the checkpoint. ADR 0060 supplies the public structured
`std.task.timeout` surface used by end-user tasks. ADR 0102/D140 permits only a direct task-owned `HttpSession` local to cross `await`; its close callback is retained with the runtime handle and consumed outside the task-table lock on completion or removal. Other affine resources retain the ADR 0068 rejection. Composite ownership, a real
concurrent GC rendezvous, the multi-worker registry, reactor I/O and N>1
scheduling remain open.

## Scope

The current async poll wrapper in
`crates/scatto-cranelift/src/backend.rs` unpacks arguments from the task
payload, calls the synchronous body once, copies a scalar result and returns
`Ready`. The runtime Pending tests use synthetic callbacks; no source async
function can suspend and resume.

P1 must introduce:

- a hidden resume state in the task payload;
- frame storage for every value live across an `await` or approved yield;
- a precise root descriptor covering the whole frame;
- a poll entry that dispatches on the saved state;
- exact restoration at the instruction after the suspension point;
- a result destination owned by the parent frame, not a worker stack address.

At N=1 the frame runs on one managed thread and does not migrate. The layout
must still be migration-ready: no live managed pointer may exist only in a
native register or in an untracked stack slot across a returned poll.

## Compatibility with M4.1

The source-visible async model does not change:

- calling an async function creates a lazy `Task<T>`;
- `await` consumes the task and returns `T`;
- application `Err` values remain ordinary completed payloads;
- `E5002` and `E5003` retain their current meanings;
- no public yield, sleep, spawn or detached-task API is added.

The runtime ABI must bump when the frame layout or poll status set changes.
The exact version is assigned in the ABI ADR. Existing `TaskCreate` and
`TaskAwait` symbol names may remain, but their frame metadata and status
contract must be versioned together.

## Frame layout

The M4.1 payload order is preserved so arguments and result offsets do not
move:

```text
offset 0                 result slot (source return type)
offset field 1..N        source parameters
offset source_end        hidden frame header
offset slots_start       spilled locals / await state / result destinations
```

`source_end` is `align_up(source_payload_size, frame_align)`. The hidden
header is 16 bytes:

| Offset | Field | Meaning |
|---:|---|---|
| `+0` | `state: u32` | `0` start, `1..N` resume point, `u32::MAX` done |
| `+4` | `resume_reason: u32` | start, await, budget yield, cancellation |
| `+8` | `flags: u32` | root-ready, cleanup-required, reserved bits |
| `+12` | `reserved: u32` | zero until a reviewed extension |

Spill slots follow `slots_start`, ordered deterministically by source local
ID and then by suspension state. Every slot has the layout alignment of its
type. The compiler computes the total frame size and alignment; it is not
inferred by the runtime from the source type alone.

The frame alignment is `max(source_payload_align, 8, largest_spill_align)`.
The existing 1 MiB task-payload cap remains. A frame that does not fit is
rejected at compile time or `TaskNew` validation, never moved to an unrooted
heap allocation.

`TaskNew` currently accepts power-of-two alignment up to 64 bytes. The compiler
must reject a frame whose computed alignment exceeds that cap; raising the cap
is a separate runtime-ABI change.

An async function with no parameters and a `Unit` result still has a frame:
`source_end` is zero, but the hidden header and any later spill slots make the
runtime frame non-empty. `TaskNew` and the poll entry must not use a null frame
for an async task merely because the source payload type is empty.

## Result ownership

The child task owns its result field at frame offset 0. The parent owns direct
storage for the awaited value in its own frame:

```text
parent frame:
  result slot of the surrounding async function
  child handle slot (i64, not a GC pointer)
  awaited result storage for T
  other live locals
```

The child result remains in the child frame until the parent resume block takes
it. The parent does not store a pointer to its result storage in the child
record. On resume it reads the terminal child and copies directly into its own
frame-owned slot. This keeps both frames self-contained and migration-safe.

The synchronous result binding carried by `PollRequest` is therefore temporary
state for one M4.1 driver, not the owner of a parked result destination. A
resumable frame must not call the legacy `task_await(handle, output, ...)`
contract with a worker-stack address.

ADR 0042 defines the proposed internal handoff: the active parent is inferred
from the worker task context, only a validated parent-frame offset and result
size are retained, and the top-level driver must dispatch unrelated queued
children while a parent is parked. It deliberately reuses the existing waiter
edge and the legacy `task_await` ABI for root callers.

## Poll entry

The internal poll callback keeps the current C-ABI shape for the first slice:

```text
poll(frame: *mut u8) -> i32
```

The frame carries the hidden state. A separate worker-context argument is not
needed while the worker context is TLS; a later ABI may pass a versioned
context handle without changing source syntax.

On entry:

1. Validate the frame pointer and header magic/version if the ABI adds them.
2. Read `state`.
3. `state == 0`: start at the function entry.
4. `state in 1..N`: jump to the exact resume block.
5. `state == u32::MAX` or an unknown state: fail closed.
6. Publish/repair the root slots required by the selected state.
7. Execute until the next await, approved yield or function return.

The poll callback must not call the synchronous MIR body again from the
beginning on resume. That would replay effects and duplicate resource
operations.

## Suspension protocol

At an await edge the compiler performs this sequence:

1. Evaluate the task expression and store the generation-checked handle in a
   frame slot.
2. Store the awaited result destination in the parent frame.
3. Initialise all pointer-bearing slots that will be live on resume.
4. Set `state` to the unique resume block before the parent can be queued.
5. Publish roots by updating the parent frame and its descriptor-backed slots.
6. Attempt work-first execution of the child.
7. If the child is ready, copy the result into the frame destination, clear
   the child handle slot, and continue after the await.
8. If the child is pending, return `Pending` with a registered wake.
9. On resume, load the child handle, verify its generation, take the terminal
   result exactly once, clear the handle slot, and continue at the original
   instruction.

Work-first execution must not re-enter the legacy synchronous
`task_await`. It may poll the child once inline only while preserving the
scheduler state machine; otherwise it advances the child to `Runnable` and
returns `Pending` so the same queue can dispatch it. A lazy child is never
left `New` after its parent parks.

Root publication must not depend on a scheduler lock being held. The task
record already owns the frame; the runtime must ensure its descriptor covers
every pointer-bearing slot before the frame can be polled or collected.

The hidden state write and the task state transition must be ordered so the
scheduler cannot observe `Waiting` with an old resume state.

## Await result copy

The result copy is part of the poll step:

- a scalar result is loaded from the child frame and stored in the parent
  frame destination;
- an aggregate result is copied into the parent's frame-owned storage;
- nested aggregates use the existing checked layout and copy rules;
- the child handle is cleared only after the copy succeeds;
- the child task is marked consumed and removed exactly once.

If the child is cancelled, the parent cleanup path runs at the resume block;
the result slot is not reused for a successful value. If the parent is
cancelled before resume, its frame must still be present long enough to clear
the child handle and release the admission ticket.

### Terminal retention and waiter handoff

P1 must distinguish result publication from task consumption. A child that
returns `Ready` becomes `Complete` and retains its payload until its single
structured waiter consumes the result. The synchronous M4.1 driver may copy
and remove in the same poll because it owns the native output slot; the
resumable path must not.

The task record needs one explicit waiter edge with these invariants:

- before the parent returns `Pending`, it registers itself as the child's only
  waiter under the task-table lock and records the child handle in its frame;
- registration is atomic with completion: if the child is already `Complete`,
  the parent consumes it immediately and does not park;
- registration rejects self-await and any edge that would create a waiter
  cycle;
- child completion sets `Complete`, retires the waiter edge, and publishes
  exactly one wake to the parent; the payload remains rooted;
- parent resume verifies the child generation, copies the result into the
  parent frame, marks the child consumed, and only then removes the record;
- double consumption, stale handles, and a second waiter fail closed;
- parent cancellation deregisters the edge and cancels or cleans the child
  according to the structured scope; no stale wake may revive either task.

The waiter edge is scheduler-neutral and uses generation-checked handles, not
raw task pointers. It is not a general join graph: P1 supports one parent
waiting on one child. Multiple waiters or scope joins require a reviewed scope
protocol.

The task table retains `Complete` records for GC traversal and diagnostics
until consumption. `Complete` is terminal for execution, not an automatic free.
A parent that never resumes is bounded by scope and admission accounting and
must be visible to the P3 watchdog; it must not be silently reclaimed while its
child handle is live.

`Complete` is consumable. A legacy `task_await` called by the single consumer
may copy the retained result and remove the record; status `4` is reserved for
a terminal invariant, not for an unconsumed `Complete` result.

## Yield and cancellation

An approved loop-backedge or budget checkpoint follows the same state-write and
root-publication sequence, but returns internal `Yield` instead of `Pending`.

- `Yield` records a fresh resume block and requeues once.
- The worker poll budget is not reset on a self-yield.
- Cancellation is checked after root publication and before the next effect.
- A checkpoint carries the direct resources active at its lexical point in
  reverse creation order. On cancellation it closes each resource once before
  writing the terminal resume state. A budget `Yield` does not close them.
- Only `using` resources may be live at a checkpoint. The checker rejects an
  ordinary direct resource or a resource-bearing composite there (ADR 0068),
  so the cleanup list never needs a non-`using` close.
- A cancelled task performs that generated cleanup and terminates; it is never
  resumed for ordinary progress.
- No native unwind is used to abandon a frame.

## Root descriptor

The descriptor is generated from the extended frame layout, not only from the
source payload type. It must classify:

- result fields;
- source arguments;
- hidden header scalars;
- every spill slot;
- the direct await result storage as a managed slot;
- any child handle slot as scalar/non-GC;
- all nested aggregate pointers using the existing descriptor grammar.

Before the first poll, every pointer-bearing slot is zero-initialised. Dead
slots may be cleared for liveness efficiency, but the first implementation may
conservatively retain a slot with a null sentinel as long as the descriptor is
precise. No uninitialised slot may be scanned.

## MIR and Cranelift changes

MIR keeps `TaskCreate` and `TaskAwait` as verified source-level operations. The
async lowering introduces an internal frame description:

- async function ID;
- source payload type and offsets;
- frame size/alignment;
- state count and resume map;
- spill-slot types and offsets;
- root descriptor data;
- result destination offset.

The verifier must reject:

- an async function without a frame description;
- an await edge that does not set a unique resume state;
- a live managed local not represented by a frame slot;
- a pointer-bearing slot outside the root descriptor;
- a resume block that consumes a child twice;
- a result destination outside the parent frame;
- a frame exceeding the bounded size/alignment;
- a direct synchronous call to an async function.

Cranelift lowering emits:

- zero-initialisation of frame slots at task creation;
- a state dispatch table at poll entry;
- state stores before every suspension return;
- frame-relative loads/stores for resumed locals;
- `Ready`, `Pending`, `Yield` and failure returns;
- the existing root-frame calls where a synchronous helper still needs them.

The exact poll status constants belong in `scatto-abi` and must be shared by
the runtime, compiler and tests. `Pending` is not `Yield`, and neither is a
GC safepoint.

## Migration constraints

At P1, tasks do not migrate. The frame is still designed so a future scheduler
can move the task between workers only between polls:

- no live managed pointer in a register across suspension;
- no live managed pointer in an untracked native stack slot;
- no worker TLS address stored in the frame;
- no task handle treated as a GC pointer;
- no borrowed resource left live across await unless the existing checker
  rejects it;
- no scheduler or heap lock held while the poll body runs.

## Required tests

| ID | Test | Oracle |
|---|---|---|
| F-01 | One await becomes Pending then resumes | Exact state block, side effect once, result correct |
| F-02 | Two awaits resume in reverse state order | Both child results copied exactly once |
| F-03 | Aggregate and nested aggregate result across await | Byte-identical value and descriptor validity |
| F-04 | Managed local live across await under forced GC | Root remains live; dead slot reclaimed |
| F-05 | Nested await through the queue | No recursive native drive, no lost wake |
| F-06 | Cancellation before and at a resume edge | Cleanup once, child handle released, no replay |
| F-07 | Unknown or terminal resume state | Deterministic runtime failure |
| F-08 | Frame descriptor mismatch or uninitialised pointer | Fail closed before scan |
| F-09 | Frame exceeding the payload cap | Deterministic rejection |
| F-10 | Existing M4.1 native and CLI cases | Same output, no N>1 claim |
| F-11 | Child completes while parent is `Waiting` | Result retained, one parent wake, consume exactly once |
| F-12 | Parent cancellation while child is parked | Waiter edge removed, child cleanup once, stale wake ignored |
| F-13 | Self-await or waiter cycle | Rejected before registration; no task lost |

Verifier negative fixtures mirror F-07 through F-09 at the MIR level.

## Benchmarks

- Frame bytes and alignment for scalar, aggregate and managed-capture tasks.
- Poll/resume latency at one, two and four awaits.
- B0/B1 compiler and native quick cases after lowering changes.
- Forced-yield loop throughput and cancellation latency at N=1.

These measure the resumable substrate, not parallel speedup.

## Implementation order

1. Add the versioned frame description and root descriptor generation.
2. Add state storage and zero-initialisation without changing source behavior.
3. Lower the first await into a Pending/resume pair behind the runtime tests.
4. Add waiter registration and terminal-result retention before enabling a
   real child completion wake.
5. Add exact-resume and GC-stress tests.
6. Add multiple awaits, aggregates, managed locals and cancellation.
7. Remove the Ready-only wrapper only after F-01 through F-13 pass.
8. Publish raw quick benchmark data and update the ledger.

No production N>1 mode is enabled by this sequence.

## Implementation evidence

The metadata and frame-materialization halves of steps 1 and 2 are implemented
in `crates/scatto-mir/src/frame.rs`, `crates/scatto-mir/src/model.rs` and
`crates/scatto-cranelift/src/backend.rs`:

- `AsyncFrame` version 1 records the canonical payload, size/alignment,
  `source_end`, result offset, four hidden-header fields, conservative local
  slots and deterministic resume points.
- The lowerer attaches a frame to every async function and rejects layout
  failures instead of falling back to an inferred payload.
- The verifier recomputes the frame and rejects missing, tampered or
  inconsistent metadata, including a mismatched `TaskCreate` payload.
- Every `await` is now a CFG boundary. The lowerer stores the task handle in a
  frame-backed temporary, terminates the preceding block, and starts a new
  block with one handle reload immediately followed by exactly one
  `TaskAwait` for that reloaded value. Resume points therefore identify block
  entry at instruction 0; the verifier rejects internal resume points,
  replayable prefixes, mismatched reload/await operands and multi-await
  resume blocks under ADR 0038.
- The runtime now keeps one generation-checked waiter edge per task under the
  task-table lock. Nested await registers the active parent before polling,
  retains a Ready child as `Complete` until the parent copies it, publishes
  exactly one wake, consumes/removes the child once and rejects self, multiple
  or cyclic waiter edges. Parent cancellation of a non-active waiting subtree
  removes the chain and queued entries exactly once under ADR 0039.
- Codegen emits a zero-filled image and a precise root descriptor for every
  verified frame. `TaskCreate` and the async process entry copy the complete
  size/alignment, preserve source offsets and pass that descriptor to
  `task_new`; `async fn main() -> Unit` therefore has a non-empty frame.
- A native interposer test checks the process-entry handoff directly: at least
  16 bytes, zero hidden header, struct descriptor with exact size/alignment and
  a Ready poll result.
- Runtime ABI `0.14.0` records the extended payload layout under ADR 0037;
  the current ABI `0.15.0` adds the `Yield` status under ADR 0041 without
  changing that layout.
- Two rounds of two full-profile W0/W1 A/B runs (pre-commit and post-commit
  confirmation) with pooled 40-sample medians stayed within the provisional
  10% gate. The cold-build case stayed within +2.5%; the check case is
  noise-dominated and is not used for fine-grained decisions. Raw and
  summarized evidence, including both compiler hashes, is under `benches/raw/`.
- ABI `0.16.0` adds `scatto_rt_task_await_into` and the single-worker queue
  driver. Generated polls dispatch on the hidden state, store a resume state
  before returning Pending, resume at the next block rather than the function
  entry, and copy a retained child result into the parent frame. The native
  conformance cases cover one await, two awaits, nested aggregates, a managed
  local across an await under GC stress, and the C ABI handoff.
- ADR 0044 adds the per-worker 128-unit budget and 1 ms soft quantum. A new
  dispatch resets it; self-wakes and `Yield` completions do not. A synthetic
  poll proves the runtime requeue path and the transactional queue-full
  failure.
- ABI `0.17.0` and ADR 0045 add compiler-generated async-loop checkpoints. The
  checkpoint block is empty and precedes the condition; initial entry, the
  backedge and `continue` target it. Codegen calls
  `scatto_rt_task_checkpoint`, stores the resume state, writes reason `2` and
  returns `Yield` when the budget expires. A native interposer test forces the
  yield and checks exact resume, while the `budget-loop` conformance case runs
  through the real runtime. Liveness splitting, cancellation, native-boundary
  quiescence and a real concurrent GC rendezvous remain open.
- ADR 0049 adds GC-epoch observation to that checkpoint with unchanged ABI
  `0.17.0`. A collection advances a process-global monotonic epoch; a new
  dispatch records it and the checkpoint observes it before charging work.
  This is not a concurrent stop-the-world rendezvous.
- ADR 0051 and ABI `0.18.0` add cooperative running cancellation to eligible
  loop checkpoints. `task_cancel` records a sticky request while preserving
  return `2`; the checkpoint observes the GC epoch, checks that request, then
  charges work. Cancellation writes `state = u32::MAX`,
  `resume_reason = 3` and returns `TASK_STATUS_CANCELLED = 5`. Completion wins
  over a late request.
- ADR 0052 adds internal monotonic cancellation deadlines. A due deadline sets
  the same sticky request, wakes a `Waiting` task and is observed by a
  `Running` task at its next eligible checkpoint. It reuses the terminal
  cancellation path and ABI `0.18.0`; completion still wins. Public timeout
  admission remains open.
- ADR 0053 adds a non-`Send` native transition guard. Managed allocation, GC,
  root mutation and task/runtime entry fail while it is active; managed result
  allocation occurs only after an epoch-refreshing exit. Current blocking
  filesystem and entropy adapters use it. Worker registration and a real
  multi-worker rendezvous remain P2.
- ADR 0054 makes checkpoint blocks carry ordered direct-resource cleanup.
  Cancellation and deadlines close live `using` resources in reverse lexical
  order before the terminal state; `Yield` preserves them for resume.
