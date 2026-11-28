# ADR 0033: Managed M:N scheduler amendment to D013

Status: PROVISIONAL. This ADR specifies the intended D013 extension. The
current implementation remains a sequential task driver and exposes no N>1
managed worker mode.

Date: 2026-11-28

Owner instruction: continue the multicore work under the revision-1.0 addendum.
Explicit owner approval is still required before P1-P3 is marked passed.

## Context

D013 specifies cooperative structured async and leaves isolate-style workers as
the later parallelism direction. Revision 1.0 requires one managed M:N pool with
bounded work stealing while retaining stackless structured tasks, affine
`Task<T>` values, the `Task` effect and deterministic failure semantics.

The live M4.1 runtime is not a scheduler. `scatto_rt_task_await` recursively
polls a child on the caller's native stack and immediately re-polls Pending.
The generated poll wrapper executes the async body to Ready. There is no ready
queue, worker context, wake protocol, resumable source frame, scope owner or
admission budget.

## Decision

### Execution model

- Scatto has one managed task pool with N OS workers. N is explicit and
  bounded by a configuration contract approved in a later ADR. Until that
  contract exists, only N=1 is available and no configuration key is invented.
- Tasks remain stackless compiler-generated state machines. A task is not an OS
  thread and the runtime never creates one thread per task.
- Each worker owns a bounded local ready deque. The pool has a bounded
  injection mechanism and work stealing; exact queue and stealing constants are
  implementation details subject to capacity and latency tests.
- A worker context contains worker identity, current task, poll budget,
  cancellation/deadline state, observed collection epoch, safepoint state and a
  reschedule flag.
- The initial cooperative quantum is 128 work units with a soft 1 ms monotonic
  budget. These values are tunable only through measured evidence; timing is
  never derived from wall-clock calendar time.

### Task lifecycle

- The externally observable states are New, Running, Waiting, Complete and
  Cancelled. Handles remain generation-checked and bounded.
- A poll returns Pending or Ready once per scheduling decision. Pending requires
  a recorded wake source; waking is idempotent and a stale wake after terminal
  state must not cause a second poll.
- `await` consumes the affine child and suspends the parent until the child is
  terminal. It never recursively polls the child on the parent's native stack,
  and it never turns a Pending child into a busy recursive loop.
- Compiler-generated frames persist live locals, resume state, root descriptors
  and result storage. A resumed poll continues at the exact suspension edge.
- Pending root publication is part of the frame layout. A frame cannot be
  queued before its roots are visible to the collector.
- Cancellation before start, cancellation while running and cancellation while
  suspended are distinct transitions. Running cancellation is cooperative at
  approved checkpoints until the relevant adapter declares stronger behavior.
  Cancellation is not GC rendezvous and not scheduler preemption.

### Checkpoint protocol

The scheduler uses three distinct control results plus the external task state:

- `Yield` means the current task is still runnable but its per-poll work budget
  is exhausted or fairness requires another task to run. It is an internal
  scheduler action, not a source-visible `Task` result and not `Pending`.
- `Pending` means the task is blocked on a wake source (child completion,
  timer, channel or native completion). The wake source must be recorded before
  the poll returns. A stale wake after terminal state is ignored.
- `Waiting` means the task is parked in the scheduler and is not runnable until
  an explicit wake publication. It is a task-record state, not a poll return
  value.
- A GC rendezvous is a separate stop request. A task observed at a safepoint
  parks for the collector and does not thereby become `Pending`, `Waiting` or
  cancelled.

At every compiler-approved checkpoint the order is fixed:

1. publish or update all managed roots for the current frame;
2. observe the current GC epoch and enter the rendezvous if requested;
3. check cancellation and deadline state;
4. apply the work budget;
5. record `Yield`, `Pending` or `Waiting` and its wake/reschedule condition;
6. leave the native frame without retaining a live managed pointer.

No checkpoint may poll a task twice, drop a wake, or convert cancellation into
an application result. A timeout is a failure to make progress, never a
successful completion. The executor must fail closed if the protocol cannot
observe a registered worker or a complete root set.

### Structured ownership and admission

- Task scopes own their children and join or cancel them before lexical exit.
  Detached tasks, fire-and-forget and implicit worker spawning remain
  unavailable.
- Admission is bounded by configured task count and queue capacity. Saturation
  must produce a documented failure or backpressure path; it must not allocate
  without bound or block a worker indefinitely.
- A scheduler failure is not converted into an application `Err`. The pending
  task is terminated through the documented runtime failure path.
- Lost, discarded or inconsistently joined tasks remain compile-time `E5002`
  errors.

### Effects and adapters

- Async calls retain the existing conservative `Task` effect. Creating a task
  does not execute the body, but the caller still declares the callee's
  potential effects.
- CPU parallel helpers and capturing callbacks are not part of P0-P3. They
  require P4/P5 grammars and capability checks.
- Filesystem, environment, random, clock, HTTP and process operations enter a
  bounded native boundary. Blocking operations use a separate bounded pool;
  worker threads must not perform unbounded blocking work.
- Every adapter classification, including cancellation and thread affinity, is
  recorded in `docs/22-native-adapter-inventory.md` and must be tested under
  N>1 before the adapter is enabled there.

### Observability and failure

- Runtime statistics are additive and versioned. They may report configured and
  actual workers, active high-water, queue sizes, steals, polls, GC epochs,
  rendezvous and pause data, but never payloads, secrets or user paths.
- A watchdog must distinguish a stuck safepoint, a lost wake, a deadlocked scope
  and a native blocking wait. A timeout is a failure, not a successful
  cancellation or completion.

## Alternatives rejected

- Tokio as the public task model: Scatto needs its own deterministic stackless
  `Task<T>` semantics, frame roots and structured scopes; Tokio is only a
  possible native reactor implementation.
- Isolate-only execution: insufficient for shared managed M:N execution.
- Thread per task: violates the resource and admission requirements.
- Silent sequential fallback when N>1 is requested: hides a missing runtime
  capability and makes performance claims false.
- Enabling general parallel callbacks before function-value grammar: would
  invent syntax and a capture ABI.

## Consequences

- M4.1 must first produce a real resumable compiler frame; the current recursive
  `task_await` helper is reference behavior only.
- P1 introduces worker/root abstractions on N=1 and preserves every sequential
  conformance and native test.
- P2 proves the shared-heap rendezvous before P3 adds actual workers.
- P3 exposes N>1 only after scheduler, root, GC, cancellation, adapter and
  deterministic-interleaving gates pass.
- P4 adds Transfer/Share, suspension eligibility and channels; P5 adds
  noncapturing function values and parallel map/join.

## Required evidence

- T-P01 through T-P03, T-P07, T-P08, T-P13 and T-P15.
- Real N=1, N=2, N=4 and available-worker runs on the reference host, with
  different worker IDs observed by a barrier, not inferred from elapsed time.
- Repeated randomized schedules with recorded seeds and minimized failures.
- Adapter quiescence and blocking-pool tests before any adapter is enabled under
  N>1.

## Impacted specifications

- `docs/00-decisions.md`
- `docs/04-runtime-abi.md`
- `docs/05-effects-concurrency.md`
- `docs/extensions/28-scheduler.md`
- `docs/extensions/35-fairness-preemption.md`
- `docs/extensions/37-parallel-closures-simd.md`
- `docs/extensions/38-operations-backpressure.md`
- `docs/22-native-adapter-inventory.md`
