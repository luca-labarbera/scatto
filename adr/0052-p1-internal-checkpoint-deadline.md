# ADR 0052: internal monotonic deadline delivery at P1 checkpoints

Status: PROVISIONAL. This is an internal P1 cancellation/deadline slice. It
does not add a public timeout or sleep API, enable N>1, or claim hard
preemption.

Date: 2026-11-28

Runtime ABI: `0.18.0` (unchanged).

## Context

The scheduler contract requires external cancellation and deadlines to use a
monotonic clock. ADR 0043 introduced one internal wake timer per task, and
ADR 0051 introduced cooperative cancellation at eligible generated async-loop
checkpoints. A wake timer is not a cancellation deadline: an unrelated wake
must clear the wake timer, while a task deadline must remain armed until it
fires or the task becomes terminal.

No source-level timeout signature is defined, so a public API cannot be added
in this slice. The runtime nevertheless needs a reviewed internal primitive
that can be connected later to scope and adapter contracts without redefining
the checkpoint result or terminal task status. ADR 0054 later adds direct
`using` cleanup at the cancellation/deadline checkpoint.

## Decision

- A task record carries one optional absolute monotonic cancellation deadline,
  separate from its optional wake timer.
- A deadline can currently be armed only by internal runtime code for the
  current `Running` task. There is no C ABI symbol, source syntax, standard
  library function or package-visible entry point.
- Re-arming replaces the previous deadline for that task. Task removal discards
  both the wake timer and the cancellation deadline.
- The bounded timer map stores a typed entry for either a wake or a deadline.
  If a due deadline cannot enqueue a `Waiting` task because the runnable queue
  is full, the entry and the task's deadline remain registered and delivery
  retries after queue space is available.
- A due deadline sets the same sticky cancellation request used by
  `task_cancel`. A `Waiting` task is woken and reaches its next eligible
  checkpoint; an already `Runnable` task remains queued; a `Running` task
  observes the request at its next checkpoint.
- A `Pending` wait searches the task and its `waiting_on` chain for the
  earliest internal wake timer or cancellation deadline. The driver sleeps
  without holding the task-table lock until that monotonic instant.
- The checkpoint order remains GC epoch observation, cancellation request or
  deadline check, then budget charging.
- Deadline delivery reuses `TASK_CHECKPOINT_CANCELLED`,
  `TASK_STATUS_CANCELLED = 5` and `TASK_RESUME_REASON_CANCEL = 3`. It does not
  introduce a second terminal task type or overload application errors.
- Completion still wins over a deadline that has not produced a terminal
  checkpoint result. A final `Ready` status removes the deadlined task without
  exposing a cancellation result to its owner.
- Normal wake publication clears only the wake timer. It does not cancel a
  separate task deadline.
- Deadline delivery remains cooperative and bounded by eligible checkpoints.
  No signal-based or native-stack preemption is introduced.
- This slice adds no cleanup route for a live affine resource. ADR 0054 later
  removes the checkpoint exclusion and closes active direct resources before
  the terminal state.

## ABI

There is no ABI change. The new deadline state is internal to
`scatto-runtime`; generated code already handles the cancellation checkpoint
result and terminal status introduced by ADR 0051.

## Alternatives rejected

- Reuse the wake timer: rejected because an external wake must clear that timer
  while a cancellation deadline must survive the same wake.
- Return a new deadline status or resume reason: rejected because no public
  `TaskError` distinction is specified and ADR 0051 already defines the
  terminal cancellation path.
- Poll `Instant::now()` on every checkpoint for every task: rejected as
  unnecessary overhead. The clock is sampled only when a task has an armed
  deadline.
- Add a public timeout function now: rejected because no exact source or
  standard-library signature is normative.
- Terminate a running task from the reactor: rejected because it would expose
  or free a live native stack and bypass generated cleanup/checkpoint code.

## Consequences

- `TaskRecord` gains one optional absolute instant. Tasks without deadlines pay
  only a not-present branch on the checkpoint path.
- The bounded timer map carries a small kind tag per entry and can wake parked
  work for either ordinary timer progress or cancellation.
- A child timer/deadline on the parent's `waiting_on` chain no longer causes a
  spurious lost-wake failure merely because the root has no timer of its own.
- The single-worker driver still uses monotonic `thread::sleep`; it is not a
  scheduler park and does not provide low-latency I/O or N>1 behavior.
- Public scope deadlines, timeout admission, composite cleanup, native-boundary
  quiescence, fairness and real multi-worker rendezvous remain open. Direct
  live-`using` cleanup is supplied by ADR 0054.

## Verification

- `parked_deadline_wakes_the_task_and_delivers_checkpoint_cancellation` arms a
  20 ms internal deadline, parks on `Pending`, verifies no premature state
  change, waits for the monotonic deadline, then observes checkpoint
  cancellation and terminal task removal.
- `completion_wins_over_an_armed_deadline` returns `Ready` before a checkpoint
  and preserves the ordinary result.
- `deadlines_are_replaced_and_removed_with_the_task` covers replacement and
  removal accounting.
- `due_deadline_is_retained_when_the_wake_queue_is_full` covers transactional
  retry on queue saturation.
- The existing timer, cancellation, waiter, queue and budget suites remain
  green.
- The release microbenchmark records 16.016 ns/checkpoint without a deadline
  and 25.497 ns/checkpoint with a future deadline armed on the reference
  Apple M4 Pro host. Raw evidence is in
  `benches/raw/p1-checkpoint-deadline-microbench.md`.

## Migration

No source or binary migration is required. Later scope/adapter work must call
the private deadline admission primitive only from a managed runtime context
and must define public ownership, error mapping and cleanup before exposing it.

## Impacted specifications

- `docs/00-decisions.md`
- `docs/04-runtime-abi.md`
- `docs/05-effects-concurrency.md`
- `docs/12-roadmap.md`
- `docs/19-implementation-plan.md`
- `docs/24-p1-runnable-queue-contract.md`
- `docs/25-p1-resumable-frame-contract.md`
- `README.md`
- `STATUS.md`
- `docs/implementation/multicore/INTEGRATION-PLAN.md`
- `docs/implementation/multicore/STATUS.md`
