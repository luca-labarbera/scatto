# P1 runnable queue contract

Status: the bounded FIFO queue, single-worker multi-task dispatch and
nonrecursive nested await are implemented under the task-table lock. Internal
wake publication is required for Pending. ADR 0042 adds the parent-frame
handoff and queue driver; ADR 0043 adds an internal monotonic timer wake source.
ADR 0044 adds the per-worker execution budget and private charge operation.
ADR 0045 connects async loop headers to generated `Yield` with an empty
resumable checkpoint. ADR 0054 adds ordered direct-resource cleanup on the
cancellation/deadline branch, so a live `using` binding no longer makes the
loop checkpoint-ineligible. ADR 0102/D140 separately lets only a direct
task-owned `HttpSession` cross `await`; its adapter close callback is consumed
outside the task-table lock on terminal task cleanup. N>1 remains disabled. This document does not add
source syntax or a production scheduling policy beyond the bounded N=1
reference.

## Scope

The P1 queue replaces the recursive `task_await` driving loop with a
scheduler-neutral transition boundary that:

- carries only generation-checked task handles;
- polls at most one task at a time;
- never holds the task-table lock across a poll callback;
- coalesces repeated scheduling requests;
- parks `Pending` work until an explicit wake;
- keeps `Yield`, `Pending`, cancellation and GC rendezvous distinct.

At P1 there is one managed OS thread and one bounded FIFO reference queue. The
queue abstraction must be usable unchanged by the P3 local deque and work
stealing implementation. P1 must not create worker threads, steal tasks, or
claim parallel execution.

## Prerequisites and known debt

The legacy root `task_await` still creates a `PollRequest` whose output points
to a native caller frame. That pointer is valid only while the synchronous root
call keeps the frame alive and is never stored as parent ownership. A nested
resumable await uses `task_await_into`: the runtime records only the active
parent handle, a descriptor-validated frame offset and the result size. The
child completion is retained in its own payload, the parent is woken once and
the resumed poll copies the result into the parent frame before removing the
child.

Before a parent can return to a scheduler loop while its child is parked, the
result request and destination must move into the parent task frame/payload and
be covered by its root descriptor.

## Constants and accounting

Initial design values, not public promises:

| Item | P1 value | Rule |
|---|---:|---|
| Managed workers | 1 | No executor thread is created |
| Queue capacity | `MAX_TASKS` (65,536) | At most one slot per live task |
| Admission limit | `MAX_TASKS` | Existing task-table bound remains authoritative |
| Poll budget | 128 work units | Reset only on a new dispatch |
| Soft quantum | 1 ms monotonic | Check periodically, never in wall-clock time |
| Queue order | FIFO reference | Fairness is best effort, not deterministic |

Because `queued` coalesces duplicate requests, the production capacity equals
the maximum number of live tasks. A correct runtime therefore cannot overflow
the queue without violating the one-slot-per-task invariant. Unit tests use a
small parameterized capacity to exercise overflow and rollback explicitly.

The 128-unit budget and 1 ms quantum are recorded by ADR 0044. A new dispatch
installs a fresh budget; a self-wake, already-ready await or `Yield` completion
does not. The private charge operation samples the monotonic clock only every
16 units. `MAX_POLLS_PER_AWAIT` remains a separate await-driver guard and is
never treated as scheduler budget.

Queue slots are not heap-byte reservations. Task admission, queue membership,
and GC roots are separate accounting domains and must each release exactly
once.

## State model

`New` is lazy and has no queue slot. It becomes `Runnable` only when the task
is first scheduled.

```text
New --schedule--> Runnable --dispatch--> Running
Running --Pending+wake_required--> Waiting
Running --Yield--> Runnable
Running --Ready--> Complete
New|Runnable --cancel-before-start--> Cancelled
Waiting --wake--> Runnable
```

`Complete` and `Cancelled` are terminal. A stale handle or wake must not revive
them. An application `Err` remains a `Complete` payload and is not a scheduler
failure.

The task record gains scheduler metadata:

```text
queued: bool
notified: bool
poll_count: u64
```

`queued` means exactly one queue slot exists. `notified` records a wake that
arrived while the task was `Running`. `poll_count` counts dispatches, not the
number of source awaits. `cancel_requested` is the sticky P1 request delivered
by ADR 0051 at eligible checkpoints and reused by ADR 0052 deadlines.

## Queue API

The names are internal design names; the implementation may choose equivalents
as long as the transitions remain identical.

```text
ScheduleResult::Enqueued
ScheduleResult::Coalesced
ScheduleResult::AlreadyTerminal
ScheduleResult::InvalidHandle
ScheduleResult::InvalidState
ScheduleResult::QueueFull

enqueue_first(handle) -> ScheduleResult
publish_wake(handle) -> ScheduleResult
dequeue_next() -> Option<QueuedTask>
```

`enqueue_first` is used when `New` work becomes runnable. It accepts only a
live `New` task and performs `New -> Runnable` plus one enqueue.

`publish_wake` is used by a completion, timer, reactor, channel, or test
driver. It follows this table:

| Current state | Action |
|---|---|
| `New` | Reject as `InvalidState`; first scheduling uses `enqueue_first` |
| `Runnable` | Coalesce into the existing queue slot; no extra notification |
| `Running` | Set `notified`; do not enqueue |
| `Waiting` | `Waiting -> Runnable`, enqueue once |
| `Complete` | Ignore, return `AlreadyTerminal` |
| `Cancelled` | Ignore, return `AlreadyTerminal` |
| Invalid generation | Return `InvalidHandle` |

`dequeue_next` removes the oldest queued handle, verifies the generation and
state, clears `queued`, and performs `Runnable -> Running`. The transition and
the single poll ownership are committed under the task-table lock. The lock is
released before invoking the poll callback.

No poll may run twice concurrently. No scheduling method may enqueue a task
whose `queued` bit is already set.

## Poll outcomes

The queue distinguishes:

| Outcome | Queue action | Task state |
|---|---|---|
| `Ready` | No requeue; terminal publication | `Complete` |
| `Pending` | Require a recorded wake source; no immediate re-poll | `Waiting` |
| `Yield` | Requeue once at the tail; retain the admission ticket | `Runnable` |
| `Fault` | Fail closed; remove or quarantine per runtime policy | terminal failure |
| `Invalid` | Reject the transition without a second poll | unchanged or failed |

`Pending` without a wake source is a lost-wake defect, not permission to spin.
An immediately-ready await may be executed work-first without creating a
`Pending` state.

`Yield` does not reset the budget, does not create a new admission, and does not
become `Waiting`. Generated async loop checkpoints use this outcome after the
128-unit budget or soft quantum requests a reschedule; they save the checkpoint
state and resume before the condition without replaying the loop body.
Repeated yields must still allow other ready work to run.

## Dispatch loop

P1 uses a bounded nonblocking loop:

1. Ensure the root target is scheduled if it is `New`.
2. If the root is terminal, return its result; if it is `Running`, fail closed.
3. Dequeue any runnable handle. A root handle uses the legacy checked output
   request; any other handle uses an internal request with no caller-stack
   destination.
4. Poll once without the task-table lock.
5. Apply the outcome under the task-table lock. A retained child completion
   wakes exactly one parent; a Ready internal child stays `Complete` until its
   parent copies it through `task_await_into`.
6. If no runnable task exists and the root is `Waiting`, fail with a lost-wake
   diagnostic unless it has an armed monotonic timer. In that case sleep until
   the deadline without holding the task-table lock, then re-check. This is a
   timer wait, not an I/O reactor, a scheduler park, or a claim of low-latency
   concurrency.

The generated async poll returns `Pending` from `task_await_into`; it does not
recursively invoke the legacy driver. The single-worker loop dispatches the
child and resumes the parent at its saved block. No more than one poll runs at
a time and no second managed worker is created.

The queue must not hold any lock across:

- a poll callback;
- managed allocation or collection;
- a native adapter call;
- a future GC rendezvous;
- a future blocking OS wait.

ADR 0053 adds a native transition for the current blocking filesystem and
entropy adapters. It never holds the task-table lock. `fs_read_chunk` still
holds the read-file table lock while reading; that table is native state and
is not part of the managed root set, but P7 must replace it with an owned
blocking/completion path before N>1. Managed allocation happens only after the
native transition exits.

## Wake while running

A wake that arrives during a poll sets `notified`. After the callback returns,
the transition is resolved under the same task-table lock:

- `Ready` wins terminal publication; the notification is discarded.
- `Yield` requeues once regardless of `notified`, then clears the consumed
  reschedule flag.
- `Pending` moves to `Waiting`; if `notified` is set, it immediately moves back
  to `Runnable` and is enqueued once.
- `Fault` discards notifications and fails closed.

This is the lost-wake prevention point. A wake must never be dropped when it
races with `Running -> Waiting`.

## Monotonic timers

ADR 0043 adds the first M4.2 reactor input without changing this queue
protocol. A Running or Waiting task may carry one internal one-shot wake timer
measured with the monotonic `Instant` clock. Due entries call `publish_wake`;
the timer is removed only after the wake transition succeeds. If the runnable
queue is full, the due entry remains registered and the scheduler fails
transiently rather than losing the wake.

Any successful external wake clears the wake timer. Removing a task removes
its timer. `task_await` drains due timers and sleeps until a future deadline
without holding the task-table lock. No public timeout API exists yet, no poll
is repeated before the wake timer fires, and no runtime ABI value changes.

## Cancellation deadlines

ADR 0052 adds a second internal timer kind without changing the ABI. A task
may carry one absolute monotonic cancellation deadline, separate from its wake
timer. An ordinary wake clears only the wake timer; it does not disarm the
cancellation deadline.

When a deadline is due:

- a `Waiting` task receives the sticky cancellation request and is enqueued
  once through the same bounded wake protocol;
- a `Runnable` task remains queued and observes the request when it next runs;
- a `Running` task observes the request at its next eligible resumable
  checkpoint;
- if the queue is full, the due entry remains registered and delivery retries
  after queue space is available.

The checkpoint order is GC epoch, cancellation/deadline request, then budget.
Deadline delivery reuses checkpoint result `2`, `TASK_STATUS_CANCELLED = 5` and
`resume_reason = 3`. A task that returns `Ready` before its next checkpoint
completes normally. The primitive is internal-only until a public timeout
signature and ownership contract are approved.

## Result slot boundary

For the P1 synchronous driver, the first poll still validates and binds the
caller-provided result slot. The queue may reuse that slot across dequeues
because the caller's frame remains alive.

The implementation must add a comment and test that parking the parent is not
allowed while the result slot points outside the parent's rooted frame. When
parent parking is introduced, `poll_running` must receive a frame-owned result
request and the raw stack pointer must remain absent from `TaskRecord`.

## Cancellation

P1 combines M4.1 pre-start cancellation with the waiter, checkpoint and
deadline contracts added by ADR 0039, ADR 0051 and ADR 0052. In queue terms:

- `New` or `Runnable` before its first poll: transition to `Cancelled`, remove
  its queue slot if present, and release accounting once.
- `Waiting` without an external waiter: remove its complete non-active
  `waiting_on` subtree, including queued entries, exactly once under ADR 0039.
  The cancelled parent is not resumed merely to observe a later checkpoint.
- `Running` or active: return the existing “already running” status `2`,
  record a sticky cancellation request, and leave the live task state intact.
  ADR 0051 delivers that request at an eligible generated checkpoint.
- `Waiting` with an external waiter: reject the cancellation handle as invalid;
  P1 has no sibling or transitive cancellation protocol.
- `Complete`/`Cancelled`: reject a stale handle.

A stale wake after cancellation must not enqueue the task. Cancellation is not
a GC rendezvous and does not imply an immediate native-stack unwind.

## Required tests

| ID | Test | Oracle |
|---|---|---|
| Q-01 | Enqueue the same handle twice | One queue slot, state remains `Runnable` |
| Q-02 | Queue capacity 2, three distinct handles | Third enqueue is `QueueFull`; no partial state |
| Q-03 | Enqueue a terminal or stale handle | Rejected, no queue mutation |
| Q-04 | Wake during a `Running` poll, callback returns `Pending` | Single immediate requeue, no loss |
| Q-05 | Repeated wake while `Waiting` or `Runnable` | Coalesced, one poll |
| Q-06 | `Pending` with no wake | No re-poll; deterministic lost-wake failure |
| Q-07 | Consecutive `Yield` outcomes | Tail rotation, budget not reset, eventual progress |
| Q-08 | Ready and wake/cancel race | Exactly one terminal transition; stale wake ignored |
| Q-09 | Nested await through the queue | No task-table lock in callback; GC stress passes |
| Q-10 | Queue-full rollback | Task count, queue count and flags return to baseline |
| Q-11 | Cancellation in New, Runnable, Waiting and Running | Pre-start and non-active waiting subtree release once; Running/active returns 2 with a sticky request; an externally awaited handle is rejected |
| Q-12 | Existing M4.1/P1 native and CLI tests | Byte-identical behavior; no N>1 claim |
| Q-13 | Wake-timer ordering, replacement, external-wake cancellation and queue saturation | One due wake, stale timer ignored, due entry retained on saturation |
| Q-14 | Cancellation-deadline arming, replacement, parked wake, running checkpoint and queue saturation | One terminal cancellation, completion wins if earlier, due entry retained on saturation |

The P1 portion of T-P02 is covered by the runtime race tests: Ready wins over a
wake, repeated wakes coalesce, a wake during `Yield` is absorbed by the single
requeue, terminal `Complete`/`Cancelled` handles reject later wakes, a queued
cancel removes its queue slot before a stale wake, and cancellation of a
`Running` awaited child returns status `2` without touching the waiter edge.
ADR 0052 adds a parked-deadline wake/checkpoint test, completion-wins coverage,
deadline replacement/removal and transactional queue-saturation coverage.

The old deterministic Pending callback test must publish a wake before
returning `Pending`; an immediate re-poll is no longer an acceptable oracle.

## Benchmarks

Q-B1 and Q-B3 have timing evidence on the reference host:

- Q-B1: enqueue, dequeue, poll and wake overhead for 1, 1k and 10k tasks.
- Q-B2: parked wait CPU time; blocked in P1 because there is no scheduler park
  or external wake source. It requires the P2/P3 park/wake harness.
- Q-B3: queue high-water, memory and throughput at N=1.
- Existing B0/B1 quick cases to detect compiler and runtime regression.

The benchmark uses independent batches per sample so the N=1 case cannot
disappear below timer resolution. Queue setup is outside the timed region.
The `pending-wake-requeue` case executes exactly two polls per task and is an
overhead/correctness observation, not a Q-B2 CPU-idle pass. Its CPU/wall ratio
is expected to be near one because the wake is published during the first poll.
Queue memory is the observed `VecDeque` capacity without task-record or
allocator overhead.

The CSV poll column records per-sample counts including batch iterations. The
pending/requeue case therefore records 20,000 polls for 1,000 tasks at 10
iterations per sample.

The reviewed baseline is
`benches/baselines/aarch64-apple-darwin/p1/p1-queue-bench.md`; the raw first run
and repeat are under `benches/raw/p1-queue-bench*.csv`. These are N=1
measurements, not a multicore speedup claim.

## Implementation order

1. Add the bounded queue and metadata under the task-table lock.
2. Add queue, coalescing and lost-wake unit tests without changing source
   behavior.
3. Add internal wake publication and update Pending callbacks to use it.
4. Route `task_await` through one-poll-at-a-time queue dispatch.
5. Remove the `MAX_POLLS_PER_AWAIT` busy-repoll loop. Pending no longer
   re-polls without a wake; the bound remains only as a defensive watchdog
   until exact resume frames replace the synchronous driver.
6. Add cancellation and queue rollback tests.
7. Record B0/B1 plus Q-B1 and Q-B3 evidence; leave Q-B2 parked-wait blocked
   until a real park/wake harness exists.

Do not add public syntax, a public admission error, or N>1 configuration in
this sequence. The P3 scheduler replaces the FIFO reference queue with the
local deque, injector and stealing implementation while preserving these
transitions.

## Implementation evidence

Steps 1 and 2 are implemented in `crates/scatto-runtime/src/task.rs`:

- `TaskTable` owns a bounded FIFO `VecDeque<i64>` with `queue_capacity`,
  `queue_high_water`, and one `queued` bit per task.
- `enqueue_first`, `publish_wake`, `dequeue_next` and queued cancellation
  release queue membership exactly once under the task-table lock.
- `Runnable`, `notified`, `poll_count` and request-token binding are represented
  in the task metadata.
- Every fresh or resumed poll revalidates the bound result range and rejects a
  changed request, including a resumed range outside the payload.
- Unit tests cover Q-01, Q-02, Q-03, all Runnable/Running/Waiting coalescing in
  Q-05, Q-10, Q-11 for queued, waiting-subtree and running paths, the
  Ready-wins portion of Q-08 and queue rollback. Tests use a small
  parameterized capacity; production capacity remains `MAX_TASKS`.

`task_await` now schedules the root, dispatches any queued handle, and uses an
internal request for non-root tasks. `task_await_into` provides the
frame-offset destination and returns Pending without a caller-stack pointer, so
the generated parent resumes through the same queue. Tests cover Q-04, Q-05,
Q-06 and the existing native/CLI suite (Q-12), plus the two-await and nested
async native cases. ADR 0045 now connects eligible async loop headers to
generated `Yield`; Q-07's basic N=1 requeue path is covered, while cancellation
and fairness cases remain open. Q-B1 and Q-B3 have reference-host timing
evidence; Q-B2 parked-wait remains blocked.
