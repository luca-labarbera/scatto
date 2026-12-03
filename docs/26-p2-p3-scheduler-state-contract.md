# P2/P3 worker and scheduler state contract

Status: design contract for P2 and P3. No worker registry, STW collector,
N-greater-than-one scheduler, work stealing or public worker control is
implemented by this document.

This contract refines `docs/implementation/multicore/INTEGRATION-PLAN.md`,
`docs/implementation/multicore/TICKET-READINESS.md`, and extensions 28-29/35-39. The extensions remain
normative. It exists so P2 and P3 cannot invent incompatible state machines or
lock orders while P1 is still landing.

## 1. Worker states

Every managed OS worker has one registry entry with a stable worker ID and one
state:

| State | Managed access | Root publication | Transitions |
|---|---|---|---|
| `Starting` | no | not visible | `Managed` after registration; `Exiting` on failed start |
| `Managed` | yes | writable while not parked | `ParkedGC`, `NativeQuiescent`, `IdleQuiescent`, `Exiting` |
| `ParkedGC` | no | frozen for the epoch | `Managed` after epoch completion or abort |
| `NativeQuiescent` | no | stable; no managed dereference | `Managed` after re-entry epoch gate |
| `IdleQuiescent` | no | stable but may be empty | `Managed` on work/epoch wake |
| `Exiting` | no | discharged/transferred first | terminal |

Rules:

- `Starting` never reads or writes managed memory. A worker that starts during
  an active epoch waits for completion and joins at the next epoch; it may not
  enter `Managed` outside the epoch gate.
- `NativeQuiescent` is entered before a blocking native call. The worker must
  not allocate managed objects, dereference a managed address, mutate roots or
  call generated Scatto code.
- `IdleQuiescent` is an optimization, not permission to skip the epoch gate. A
  wake from idle re-enters through the same synchronization as a parked worker.
- `Exiting` is reachable only after roots are transferred or discharged and the
  registry proves that no in-flight heap operation remains.
- Registration failure, an invalid transition and a failed epoch gate fail
  closed. No partially started worker is published as `Managed`.

## 2. Lock domains and order

P2 keeps the implementation simple by using one explicit order:

```text
registry/epoch control
  -> heap/allocator
  -> task table and runnable/timer metadata
  -> adapter-local locks
```

Additional rules:

- The P2/P3 correctness reference keeps runnable and timer metadata under the
  task-table mutex. Do not introduce independent task-table and runnable-queue
  mutexes until the state model, seeded race suite and a differential harness
  justify them.
- Never hold the task-table lock across a poll callback, allocation, GC
  rendezvous, native call, stdout write or other blocking operation.
- The collector freezes the registry and snapshots all root sources before it
  takes the heap lock for marking. It must not take a worker/root lock while
  holding the heap lock.
- Do not take a queue/channel/adapter lock and then re-enter the task-table or
  heap lock in the opposite direction. Work that needs a second domain uses a
  snapshot or a two-phase release-and-retry protocol.
- A debug build asserts the order. A production build still fails closed on a
  detected invalid lock/state transition; it does not continue with an
  unverifiable heap.

If a future optimization needs a different order, it requires an ADR and a
model-checked/seeded test suite before merge.

## 3. STW collector protocol

The reference collector is non-moving, serialized and precise. A collection
uses a monotonic epoch and progresses through these states:

```text
Idle
  -> Requested(epoch)      one request, coalesced
  -> Rendezvous(epoch)     every registered worker accounted for
  -> Frozen(epoch)         root mutation stopped, snapshot validated
  -> MarkSweep(epoch)      single collector owns the heap
  -> Complete(epoch)       epoch published, workers may resume
```

`Abort(epoch)` is allowed only before sweep. A rendezvous watchdog may report a
stuck worker and terminate the process under the documented failure policy; it
must never time out and sweep anyway.

### Request

1. A worker reaches an allocation threshold, a generated safepoint, an async
   poll boundary or an explicit test hook.
2. It does not request collection while holding the heap, task-table, queue,
   handle or adapter lock.
3. Concurrent requests coalesce onto one pending epoch.
4. The requesting worker publishes its roots before participating as a mutator
   or collector. The collector role is elected under registry/epoch control.

### Rendezvous

1. Freeze the set of workers that can touch the heap for this epoch.
2. Wake idle workers as needed. A worker in `NativeQuiescent` counts as stopped
   only while its published state proves that it cannot dereference managed
   memory.
3. Each active worker reaches a safepoint, publishes/repairs required roots,
   enters `ParkedGC` and waits for the epoch.
4. A worker that enters managed code during this window waits at the epoch gate
   and does not become an unaccounted mutator.
5. A newly starting worker waits in `Starting`; it does not join the active
   epoch.

### Freeze and collect

1. Stop root mutation for the epoch.
2. Snapshot every registered worker's root stack, every task frame/result,
   retained terminal payload, timer-owned task, native strong handle and
   channel/chunk table that retains managed values.
3. Validate descriptors and root storage bounds before traversal.
4. Take the heap lock and perform iterative precise marking from the frozen
   snapshot. The collector is single-threaded in P2.
5. Sweep only unreachable allocated objects. Caches are not part of P2; the
   central allocation path remains the reference.
6. Publish the completed epoch, recalculate the allocation threshold, restore
   worker states and wake participants.

### Root ownership during transfer

| Root source | Owner before transfer | Transfer rule |
|---|---|---|
| Worker shadow stack | worker | snapshot after the epoch freeze |
| Task frame/local slots | task table | table entry stays live while queued, running, waiting or complete |
| Retained child result | task table | remains rooted until the single waiter consumes and removes it |
| Await destination | parent task | store only frame offset/size, never a raw pointer |
| Runnable/timer handle | task table | a queue entry is not a root; enumerate the task record |
| Native handle | trusted handle table | generation checked; release exactly once |
| Channel/chunk payload | owning runtime object | root until delivery, cancellation or documented discard |

Overlap is allowed during publication, but the old root is never cleared before
the new root is visible. A task record is removed only after all queue, waiter,
timer and result references are invalidated.

## 4. Task state machine

`CancellationRequested` and `resume_requested` are flags/generations, not
additional task states. The shared state set remains:

```text
New -> Runnable -> Running -> Complete
                     |  \-> Runnable       (Yield)
                     |  \-> Waiting       (Pending with registered wake)
                     \-> Cancelled        (cleanup completed)
Waiting -> Runnable                        (valid wake)
New/Runnable/Waiting -> Cancelled          (cleanup at a legal point)
```

Transition invariants:

- `New -> Runnable` happens at first admission or when a parent awaits a lazy
  child. The child is no longer `New` when the parent returns `Pending`.
- Exactly one scheduler claim changes a generation from `Runnable` to
  `Running`. A second claim for the same generation fails closed.
- `Yield` changes `Running` to `Runnable`, requeues once and preserves the
  admission ticket, scope, waiter edge and budget charge. It is not `Waiting`.
- `Pending` is legal only with a wake source already registered or with a
  notification observed during the same poll. A lost wake is a runtime
  failure, never a busy re-poll.
- A wake while `Running` records one notification. When the poll returns
  `Pending`, the notification is consumed under the same lock transition and
  requeues the task exactly once.
- `Complete` publishes the retained payload and retires the waiter edge under
  the task-table lock. The payload remains rooted until the single waiter
  consumes it.
- Cancellation is a request flag plus generation. A running task observes it at
  a checkpoint, performs cleanup and reaches `Cancelled`; the scheduler does not
  mark a live task cancelled behind its back.
- `Complete` and `Cancelled` are terminal. A stale wake, cancel or dispatch is
  ignored by generation; it must not revive a terminal record.
- Terminal publication wins over cancellation. A cancellation that loses the
  race cannot overwrite an already published `Complete` result.

## 5. Scheduler queues and wake protocol

P2/P3 reference rules:

- One bounded global admission/injector structure and bounded per-worker run
  queues. The initial implementation may keep the injector and runnable state
  under the task-table lock; this is the correctness reference.
- A queue stores only a generation-checked handle. A handle in a queue does not
  root its payload; the live task-table record does.
- Owner push/pop prefers local work, periodically checks the injector and
  timers, and steals with finite probes and bounded backoff.
- Never spin indefinitely. A failed steal or empty queue enters a predicate
  park with a generation counter or condition-variable predicate.
- A wake of `Waiting` transitions to `Runnable` once. A wake of `Running` sets
  notification. A wake of `Runnable` coalesces. A wake of terminal is ignored.
- A `Yield`/wake/cleanup reservation must exist for every admitted task so
  queue saturation cannot lose a later terminal event. New admissions may be
  rejected while existing wake/cleanup paths still progress.
- The timer reactor remains scheduler-neutral. A park uses the earliest timer
  in the bounded table, not only the timer of the root handle. A due timer is
  retried, not dropped, if the runnable reservation is temporarily exhausted.
- A task blocked on a future timer must not be force-failed merely because the
  current root has no timer. This is the P3 replacement for the P1 root-only
  timer check.

## 6. Admission and backpressure

Admission is separate from scheduling:

| Resource | Admission rule | Release rule |
|---|---|---|
| Live task record | reserve before creating the record | exactly once on terminal consumption |
| Queued/runnable slot | bounded; one coalesced registration per task | dequeue or cancellation |
| Retained result | bounded by live tasks plus bytes | waiter consumes or scope cleanup |
| Cleanup/wake slot | reserved for every admitted task | exactly once at terminal transition |
| Channel message/waiter | reserve before payload publication | delivery, close or cancellation |
| Native job/thread | bounded separately from managed workers | acknowledged completion or documented failure |

A task waiting for admission is accounted for and cancellable. Saturation never
spawns an unbounded thread, silently runs work inline under a different
semantic, or drops a terminal wake. The failure is a typed admission error or a
documented asynchronous wait; API changes require an ADR.

## 7. Work-first nested progress

At N=1, a parent that awaits a lazy child must make the child runnable before
parking. The driver then dispatches from the bounded queue until the root
terminal state is reached. At N-greater-than-one, the same rule is expressed as
work-first local scheduling:

1. reserve the child/chunk admission;
2. run or enqueue the child locally when the deque has capacity;
3. otherwise push to the bounded injector or execute a bounded chunk inline;
4. if no progress is possible, park with a timer/injector/steal predicate;
5. never block a managed worker on a descendant that needs that same worker.

This is a forward-progress rule, not a FIFO guarantee. Output order for public
parallel APIs is preserved by their own result slots, not by scheduler order.

## 8. Failure and cleanup matrix

| Event | Required result |
|---|---|
| Parent removed while a child is New/Runnable/Waiting/Complete | remove or cancel the owned child subtree; no queued handle or retained payload survives |
| Child fails to publish a retained result | parent cleanup runs once; child record is not orphaned |
| Queue full on wake/Yield/completion | fail closed without dropping the only wake, or preserve the reservation and retry |
| Timer due with full queue | restore the timer and park/retry; never spin or lose the deadline |
| Worker startup failure | no published worker, no leaked root, no partial pool |
| GC rendezvous timeout | report stuck worker/epoch; never sweep or continue as if collected |
| Native transition with managed pointer | reject before the call; no raw managed address crosses the boundary |
| Stale handle/generation | ignore wake; reject cancellation/dispatch according to the terminal contract |

## 9. Required P2/P3 evidence

In addition to T-P01, T-P03-T-P07, T-P13 and T-P15, the following unit/model
cases are mandatory:

- The current executable oracle is
  `crates/scatto-runtime/tests/multicore_model.rs`. Run
  `cargo test -p scatto-runtime --test multicore_model`. It exercises the
  worker/epoch/STW contract, lock order, 256 seeded task interleavings,
  256 seeded worker/epoch interleavings, wake/cancel races, queue saturation,
  bounded local deques with injector fallback, finite-probe stealing, retained
  results, nested timers and subtree cleanup. Passing it is model evidence
  only; it does not replace the real scheduler tests below.
- Every worker-state transition, including a worker starting during an epoch,
  native-quiescent participation, idle wake and failed start.
- Every task transition with 256 seeded interleavings, including wake during
  `Running`, repeated wake, stale wake, completion versus cancellation and
  `Yield` versus terminal.
- A nested parent/child/timer case where only the child owns a future deadline.
- Parent removal with child `New`, `Runnable`, `Waiting` and `Complete`, with
  an assertion that table live count, queue length, waiter edges and timer
  entries return to baseline.
- Forced GC at every allocation, poll, steal and native-quiescent boundary.
- Queue saturation with existing wake/cleanup reservations; admission may fail
  but accepted work must still terminate.
- A deterministic reference scheduler versus the real scheduler with byte
  identical output and the same terminal state counts.
- Raw P-B0/B5/B6 evidence at N=1/2/4/8, including dispatch delay, timer
  lateness, steal counts, GC pause and cancellation latency.

No P2/P3 claim is complete until these tests and the raw evidence exist at the
implementation commit. N-greater-than-one remains disabled until P2 passes and
P3's two-worker simultaneous-execution test passes.
