# ADR 0044: per-worker execution budget state

Status: PROVISIONAL. The runtime state, dispatch reset and synthetic `Yield`
requeue path are implemented. Compiler-emitted checkpoints and generated
`Yield` selection remain open. No source syntax or public API is added.

Date: 2026-11-28

Implementation commit: `db176f1` (`feat: add per-worker execution budget`).

## Context

ADR 0033 requires one execution context per managed worker with a poll budget,
a monotonic quantum anchor and a reschedule flag. ADR 0041 added the internal
`Yield` result and the runtime requeue path, but no per-worker budget existed.
`MAX_POLLS_PER_AWAIT` is an await-driver safety guard; it is not a scheduler
budget and must not be reused as one.

The resumable-await slice now dispatches generated async polls through the
single-worker queue. That creates the first safe place to reset a per-dispatch
budget: immediately before a task poll begins, not inside a `Yield` completion,
a self-wake or an already-ready await.

## Decision

- `WorkerContext` carries an optional execution budget containing
  `remaining_units`, a monotonic `quantum_started` anchor and
  `reschedule_requested`.
- The initial values are 128 work units and a soft 1 ms quantum. They are
  engineering defaults from extension 35, not latency guarantees.
- `begin_dispatch` installs a fresh budget and enters the task context. Every
  other state transition preserves the budget.
- A private `charge_work(units)` operation decrements the budget. Exhausting
  128 units requests rescheduling. The monotonic clock is inspected only after
  every 16 charged units, not on every charge; a quantum that has already
  expired also requests rescheduling.
- Once requested, the reschedule flag remains set until the next dispatch.
  This prevents a `Yield` from being lost between a charge and the checkpoint.
- `Yield` remains a runtime control result. The runtime validates and requeues
  exactly one runnable slot before mutating task state. Queue exhaustion is a
  fail-closed runtime failure and leaves the task neither `Complete` nor
  `Cancelled`.
- Waiter edges, retained terminal results and the existing await guard are not
  changed by a budget charge or a `Yield`.
- `charge_work` is private runtime machinery. It is not a source API, an ABI
  export or a public configuration knob.
- Compiler-generated loop checkpoints, liveness splitting, cancellation and
  safe-point ordering remain a separate gate. A full budget alone never
  suspends synchronous code.

## Alternatives rejected

- Reusing `MAX_POLLS_PER_AWAIT` as the scheduler budget: it counts await-driver
  iterations and would conflate a correctness guard with fairness.
- Resetting the budget on every `Pending`, `Yield` completion or self-wake:
  that would let a yielding task evade accounting.
- Calling `Instant::now()` on every charged unit: the clock-read cost dominates
  the arithmetic and is unnecessary because extension 35 permits periodic
  observation.
- Signal-based or native-stack preemption: explicitly outside the P1 safety
  model.

## Consequences

- The budget is per worker, not a global scheduler account. N>1 still requires
  P2/P3 worker registration and scheduler ownership.
- A dispatch has a small fixed monotonic-clock cost even when no generated
  checkpoint consumes the budget. The C yield-dispatch benchmark records that
  cost separately from the private charge benchmark.
- No ABI version changes. The state is internal to `scatto-runtime`.

## Verification

Runtime unit and child-process tests cover:

- reset at a new dispatch and preservation across a self-wake;
- 128-unit exhaustion and the 1 ms soft quantum;
- one synthetic `Yield`, followed by a fresh budget on the next dispatch;
- waiter and terminal-state preservation across a yielding child;
- transactional queue-full failure without `Complete` or `Cancelled`;
- foreign-thread budget rejection before managed state mutation.

The private charge benchmark is
`crates/scatto-runtime/src/worker.rs::p1_worker_budget_charge_microbenchmark`,
run with `cargo test --release -p scatto-runtime ... --ignored --nocapture`.
The exact reference-host output and the rerun of the C `Yield` benchmark are
recorded under `benches/raw/`.

Three release runs at `db176f1` produced a median-of-run-medians of 3.865
ns/unit on the runtime charge path (258,738,488 units/s) and 3.508 ns/unit over
the arithmetic baseline. The existing C `Yield` path measured
96.50/146.80/188.30/278.40 ns for 0/1/2/4 yields. That is 10-30% above the
earlier single run on the same synthetic harness; p95 was too noisy for a
release gate. No fairness or preemption claim follows from these numbers.

## Impacted specifications

- `docs/00-decisions.md`
- `docs/12-roadmap.md`
- `docs/19-implementation-plan.md`
- `docs/24-p1-runnable-queue-contract.md`
- `docs/25-p1-resumable-frame-contract.md`
- `docs/implementation/multicore/INTEGRATION-PLAN.md`
- `docs/implementation/multicore/STATUS.md`
- `STATUS.md`
