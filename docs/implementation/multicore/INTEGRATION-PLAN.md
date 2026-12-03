# Scatto Multicore Integration Plan

Status: P0 accepted for staged implementation by owner direction; P1 is in
progress. Only N=1 is enabled and no multicore performance claim is made.

Date: 2026-11-28

Baseline commit: `e4649405d5b3dc04278b26cc9b1d3c0368d250b9`

Baseline worktree: dirty. M4.1 was present but uncommitted at the time of the
initial analysis. The P0 analysis did not modify Rust core files; after owner
direction, the P1 Yield slice added runtime/ABI changes in `7291ad2` and the
benchmark in `6b2e43a`. This plan does not own the lowering/backend work.

P0 integration commit: `15bdf11faf11ba0d20a01ef76f91bc3544159ec4`.

P0 verification commit: `53628a3`.

M4.1 sequential completion boundary:
`1caec43bded6819bbcdf850c4685c65a81441eac` (ADR 0035).

P1 evidence commits:
`6c8f1ff` (TLS worker context), `6c18ce9` (immutable poll result slot),
`542a82b` (managed-thread affinity), `cc62022` (P1 regression evidence),
`522af00` (bounded runnable queue core), `98ab2ec` (one-poll dispatch),
`f4ca515`/`7aca309` (waiter handoff contracts), `5e2099c` and `a40cc51`
(Q-B1/Q-B3 baseline and poll accounting), and `54e97d6` (verified async-frame
description), with the runtime `Yield` contract in `7291ad2` and its
microbenchmark in `6b2e43a`. The resumable await handoff, generated state
dispatch and single-worker queue driver are implemented in `d170d5e` at ABI
`0.16.0` under ADR 0042.
Generated async-loop checkpoints are implemented in `567a29e` at ABI `0.17.0`
under ADR 0045.

Reference host: macOS 27.3, Apple M4 Pro, arm64, 12 logical CPUs, Rust 1.97.1.

## 1. Scope and authority

This plan integrates the revision-1.0 multicore addendum into the live
repository and maps it to the actual implementation. It does not claim that
multicore is implemented. The addendum is a design contract; the current code
is evidence only for the behavior it actually passes.

Authoritative order for this work:

1. `AGENTS.md`, then `docs/extensions/AGENTS-ADDENDUM.md`, then `docs/implementation/multicore/AGENTS.md`.
2. `docs/00-decisions.md`, `docs/02-types-and-checks.md`,
   `docs/04-runtime-abi.md`, `docs/05-effects-concurrency.md`,
   `docs/12-roadmap.md`, `docs/16-grammar.md`, and `docs/17-library-api.md`.
3. `docs/extensions/27` through `docs/extensions/34`.
4. `docs/extensions/35` through `docs/extensions/39`; document 39 wins over
   earlier multicore text where the precedence register says so.
5. Live code, tests, benchmark output, and `STATUS.md`.

No production path may enable N greater than 1 until P2 is complete and the
P3 safety gate has passed. Until then the runtime remains a one-managed-worker
reference implementation. A process must never silently report or claim
parallel execution when the requested pool could not be created.

## 2. Executive finding

The current architecture is a valid single-worker bootstrap, not a base for
simply switching on multiple threads. The M4.1 slice already has useful
pieces: lazy tasks, generation-checked handles, typed task payloads, precise
descriptors, a nonmoving mark/sweep heap, effect checking, a verified MIR, and
a reproducible native path. Those pieces should be preserved and refactored.

The following are hard blockers, not optimization items:

1. `HeapState` owns one global `Mutex`, and collection runs while that mutex is
   held. A worker cannot safely allocate, poll, or reach a safepoint in
   parallel with the collector.
2. Root frames are stored in a single global `Vec<RootFrame>` inside the heap.
   Push/pop is process-global LIFO state, not per-worker state. Two workers
   interleaving frames corrupt root ownership.
3. The task executor recursively drives `await` on the caller's native stack.
   It has no runnable queue, no worker context, no wake protocol, and no
   resumable source frame. `Pending` is immediately re-polled.
4. `TaskCreate` copies only parameters plus result storage. It does not carry
   live locals, a resume state, a scope, a cancellation generation, or a
   worker-migration descriptor.
5. The generated async poll wrapper runs the synchronous body to `Ready`.
   M4.1 is verified only for sequential ready completion under ADR 0035;
   source-level suspension remains an M4.2/P1 frame gate.
6. Function values and closures are rejected by the checker. The P5 parallel
   API therefore cannot be specified as usable today, and capturing closures
   require a separate grammar and capture ABI.
7. There is no scheduler, worker registry, bounded injection queue, work
   stealing, channel type, Transfer/Share capability, runtime worker setting,
   statistics schema, or adapter-quiescence protocol.
8. The existing diagnostic code `E5003` already means "`await` outside async".
   The multicore proposal to use `E5003` for a non-transferable value would
   collide with a shipped contract.

The intended evolution is therefore an in-place runtime and lowering
evolution, not a new runtime and not an isolate-only workaround.

## 3. Current code map

| Area | Current implementation | Reuse decision | Required change |
|---|---|---|---|
| Native backend | Cranelift object/backend in `crates/scatto-cranelift/src/backend.rs` | Keep | Add resumable async lowering, checkpoint checks, frame-aware polls, and versioned internal callback ABI |
| MIR | `crates/scatto-mir/src/model.rs`, `lower.rs`, `verify.rs`, `layout.rs` | Keep structure and verifier discipline | Add task frame layout, resume states, strict safepoints, root publication invariants, and frame-local migration metadata |
| Types | `crates/scatto-types/src/model.rs`, `checker.rs`, `layout.rs` | Keep nominal types and existing ownership analysis | Add closed Transfer/Share derivation, suspension eligibility, function-value types, and new diagnostics |
| Effects | `crates/scatto-effects/src/lib.rs` | Keep closed effect set | Add no new effect for M:N scheduling; capability checks are type-derived, not a new public effect |
| ABI | `crates/scatto-abi/src/lib.rs`, currently `0.17.0` | Keep names and compatibility rules | Add versioned internal poll/worker/scheduler symbols only with the first incompatible runtime change |
| Heap | `crates/scatto-runtime/src/lib.rs` around `HeapState`, `HEAP`, `collect_locked`, `alloc_raw` | Keep mark/sweep and descriptors | Split heap state from worker state; add registry, epoch, rendezvous, frozen root snapshot, and allocator slow path |
| Roots | `scatto_rt_roots_push`/`pop` and `RootFrame` in `lib.rs` | Keep descriptor format | Replace the global frame vector with per-worker root stacks; make publication and transfer explicit |
| Tasks | `crates/scatto-runtime/src/task.rs` | Keep generation-safe handles and payload rooting | Replace recursive await with state transitions, queue IDs, scope ownership, wake/notify bits, cancellation, and terminal result handoff |
| Resource table | `ReadFileTable` and `READ_FILES` in `lib.rs` | Keep generation checks | Classify as thread-affine or bounded native work; prevent migration or closing while an operation is outstanding |
| JSON/text/random/env | Runtime functions in `lib.rs` and `json.rs` | Keep tested behavior | Audit every managed-pointer access and allocate only on a registered managed worker |
| Manifest | `crates/scatto-build/src/manifest.rs` | Keep strict name/validation style | Add runtime settings only after a configuration ADR; reject unknown keys and out-of-range values |
| CLI | `crates/scatto-cli/src/lib.rs`, `metadata.rs`, `doctor.rs` | Keep command tree and JSON conventions | Add validated worker selection, explicit unavailable/error reporting, runtime stats, and no silent fallback |
| Conformance | `crates/scatto-conformance/tests`, `crates/scatto-runtime` unit tests | Keep harness | Add scheduler, worker, GC, cancellation, race, and negative fixtures |
| Benchmarks | `benches/scatto-bench` and `schemas/extensions/benchmark-report.schema.json` | Keep schema and raw-sample policy | Add P-B cases and optional runtime fields without overwriting v1; version any incompatible schema |

## 4. Compatibility and migration risks

### 4.1 Locked decisions

`D010` still says "stop-the-world on one managed thread". `D013` still says
"isolate-style worker parallelism later". Revision 1.0 requires a reviewed
ADR that preserves the nonmoving precise collector while extending it to
registered managed workers and a shared heap. It also makes M:N managed
workers and work stealing first-class, while retaining isolates as optional.

The owner accepted staged implementation of the D010/D013 amendments on
2026-11-28, which permits P1/P2 work to proceed without enabling production
N greater than 1. The ADR text remains provisional for release wording:
production multicore still requires the final decision-register ratification
and all P2/P3 safety gates. Do not edit the decision register silently.

The old `docs/05` wording "later isolated workers with no shared managed heap"
is a historical rule for M4.2. It must be amended by the same reviewed ADR.
Isolates remain useful for fault containment, hostile code, and hard
termination, but they are not the implementation of ordinary multicore.

### 4.2 Existing M4.1 behavior

The following must remain compatible where the new specification does not
explicitly supersede it:

- lazy `Task<T>` creation;
- consuming `await`;
- affine task ownership and the existing `E5002` lost/double-used task rule;
- `E5003` for awaiting outside an async function;
- precise task payload roots;
- generation-safe task handles;
- application `Result` values remaining ordinary completed payloads;
- no detached tasks;
- no arbitrary native callbacks;
- checked arithmetic and fatal trap behavior;
- no dependency on Cargo, Go, LLVM, or a model for ordinary consumers.

Adding a scheduler must not change the public result type of `await` or turn
an application `Err` into a scheduler error.

### 4.3 ABI

The current runtime ABI is `0.17.0`. Existing task symbols can be retained for
the N=1 reference path, but any new public runtime symbol, changed poll
signature, or changed frame layout requires a minor ABI bump. The exact new
version must be assigned in the ABI ADR, not guessed in a fixture.

The executable cache key already includes compiler, ABI, target, profile,
runtime archive, linker, and source identity. It must also include any
serialized capability or frame-layout version that can change native behavior.
Old cached binaries must not be reused after a scheduler/frame ABI change.

### 4.4 Diagnostics

Keep `E5003` for the existing await-context error. Use a distinct range for
multicore source errors, at minimum:

- non-transferable value;
- unsafe shared capture;
- non-migratable value live across suspension;
- invalid parallel callback effect or shape;
- unsupported function-value/closure form.

The proposed reservation in `adr/0034-concurrency-diagnostic-reservation.md`
uses `E8001` through `E8005` and leaves `E5003` unchanged. The final numbers
and machine-readable fields still require the diagnostics ADR to be accepted
and every fixture to agree with the registry. Do not document a code as
available before that happens.

### 4.5 Performance versus compiler simplicity

Correctness-first STW and full rooting are expected to have a measurable
single-worker cost. That cost is acceptable only if measured and documented.
Do not hide it with a separate sequential scheduler, a fake parallel path, or
an unchecked fast path. Binary size, startup, compiler time, and runtime
latency are separate gates.

### 4.6 Initial adapter inventory

`docs/22-native-adapter-inventory.md` is the authoritative entry-point
inventory. The table below is a summary for planning; it does not replace the
per-symbol affinity, blocking, managed-use, effect and N-greater-than-1 gate
classification. P7 must turn every row into a tested adapter contract.

| Entry points | Current behavior | Initial multicore class | P3/P7 action |
|---|---|---|---|
| `scatto_rt_int_*`, `scatto_rt_trap`, test assertions, time helpers | Scalar or control-only; no managed dereference | Managed-safe, short | Keep; add cancellation/safepoint coverage where a generated call can be long |
| `scatto_rt_alloc`, roots, text, Array, Map, JSON, env-args construction | Managed access and allocation; may collect | Managed-only | Require a registered managed worker and a valid root stack; never call from a native worker |
| `scatto_rt_task_*` | Sequential task table and recursive await | Scheduler control | Replace executor protocol; retain generation handles |
| `scatto_rt_gc_*` | Collector control and metrics | Managed-only debug/test path | Make epoch-aware; never expose as an unsynchronized parallel control surface |
| `scatto_rt_console_print_i64` | Short scalar formatting and stdout lock | Short native I/O | Keep for now; account for potential stdout blocking and output interleaving |
| `scatto_rt_console_print_string` | Reads a managed String while holding the stdout path | Short managed call with possible OS block | Copy to native storage before the blocking write in P7 |
| `scatto_rt_env_get` | Copies a managed name, consults the runner allowlist, returns managed storage | Short managed call | Keep on a managed worker; preserve transitive permission context |
| `scatto_rt_random_secure_bytes` | OS random fill under the P1 native transition, then managed allocation | Native-only copied call plus managed publication | P1 transition is implemented; P7 must add worker-safe allocation and account native time |
| `scatto_rt_fs_open`, `fs_close_read` | Canonical path/open and generation-safe handle table | Thread-affine resource candidate | P1 native transition covers open; P7 must choose a dedicated owner or explicit proxy and retain no migration while borrowed |
| `scatto_rt_fs_read`, `fs_read_chunk` | Blocking file read under the P1 native transition, followed by managed Bytes allocation | Native-only copied call | P1 transition and post-exit allocation are implemented; P7 must remove the read-file table lock from the blocking path and add completion ownership |
| `scatto_rt_fs_write_atomic` | Managed path/data copy, then atomic replacement under the P1 native transition | Native-only copied call with managed input | P1 transition and input snapshot are implemented; P7 keeps write-root/TOCTOU checks on the trusted side |
| `scatto_rt_text_*`, `scatto_rt_array_*`, `scatto_rt_map_*`, JSON accessors | Managed reads/writes and allocations | Managed-only, short to bounded | Root every partial result; no native worker may access these pointers |
| `scatto_rt_copy_bytes` | Raw non-overlapping byte copy on generated frame storage | Compiler primitive | Keep as non-escaping generated-code operation; do not expose it as an adapter |

Unknown adapters default to unsupported under N greater than 1. A native
worker may receive copied bytes or opaque IDs, never a raw managed address.

## 5. Target architecture

The target remains a native AOT compiler with stackless structured tasks:

```
structured scopes / CPU parallel calls
              |
       scheduler control blocks
              |
  managed workers: local ready work, bounded queues,
  async polls and bounded CPU chunks, work stealing
              |
  shared nonmoving precise heap + worker root stacks
              |
  STW epoch coordinator (reference protocol first)
              |
  native I/O reactor and bounded blocking pool
  (opaque IDs / copied native bytes; no raw GC pointer)
```

Key internal contracts:

- A task can migrate only between polls, never inside a native call stack.
- Exactly one execution owner may poll or run a task at a time.
- Every managed reference reachable from a managed stack, task frame, queue,
  channel, scope, result, or native handle has one authoritative rooted
  representation.
- GC safepoints, cancellation checkpoints, and scheduler yield points are
  separate mechanisms even when inserted at the same generated location.
- The scheduler has one total managed-worker budget. A nested parallel call
  cannot create a second managed pool.
- Native workers do not execute generated Scatto code. Blocking native work
  receives copied native data or opaque IDs and returns owned native bytes/IDs.
- A Pending task is parked until a registered wake event; Pending must never
  mean a busy recursive poll loop.

Proposed internal state vocabulary:

```
TaskState: New, Runnable, Running, Waiting, Complete, Cancelled
PollOutcome: Ready, Pending, Yield, Fault
WorkerState: Starting, Managed, ParkedGc, NativeQuiescent, IdleQuiescent, Exiting
```

`Yield` is distinct from `Pending`: it has no external event dependency and is
requeued once. It is an internal scheduler result, not a public Scatto syntax
or effect.

### 5.1 Objective check

| Objective | Design response | What would violate it |
|---|---|---|
| Speed | Cranelift AOT remains the default; one bounded managed pool; local queues and stealing; immutable values share a heap without mandatory serialization; worker-local allocation is measured before adoption | Per-task threads, mandatory LLVM, per-call cross-heap encoding, a hidden sequential path, or unbounded specialization |
| Safety | Worker registration and STW epoch; complete root categories; one poll owner; affine tasks and resources; derived Transfer/Share; bounded native transitions | Concurrent sweep with a running mutator, untracked managed pointers in native code, raw user Send/Share, or suspension of arbitrary native stacks |
| Lightness | Standard threads, mutexes and condition variables are the reference; no mandatory Tokio/Rayon runtime; native reactor and blocking pool are bounded and separate; no model or Cargo requirement for consumers | An extra managed pool per nested operation, an unbounded thread/queue set, or a second runtime dependency without measured need |
| Simplicity | Keep stackless structured tasks and the existing descriptors; one scheduler; no general borrow checker; no stackful fibers, signal preemption, moving GC or concurrent GC in the first release | Inventing syntax before grammar approval, adding a second task abstraction, or claiming preemption/GC modes not present |

The design deliberately accepts a measurable N=1 cost during the correctness
phase. It does not accept a performance claim without raw evidence.

## 6. Ordered implementation plan

The per-ticket entry gates, first safe slices, required evidence and ownership
are expanded in [P-TICKET-READINESS.md](TICKET-READINESS.md). That document
does not change the dependency order below and must not be used to mark a
ticket complete without the executable evidence defined here.

### P0 - Baseline, decisions, and integration freeze

Owner: audit/integration agent. Core edits: none.

Deliverables:

1. Integrate the revision-1.0 files at the repository root:
   `docs/implementation/multicore/AGENTS.md`, `docs/implementation/multicore/README.md`,
   `docs/extensions/27` through `39`, and
   `examples/extensions/multicore-recipes.md`.
2. Keep `docs/implementation/multicore/STATUS.md` as the live MC01-MC11 and P0-P8 ledger.
3. Audit `D010`, `D013`, `docs/04`, `docs/05`, the M4.2 wording, and ABI policy.
4. Produce and review the ADR authorizing shared-heap worker registration and
   a first-class managed M:N scheduler. P0 companion drafts are
   `adr/0032-d010-shared-heap-multicore-collector.md` and
   `adr/0033-d013-managed-mn-scheduler.md`; both are accepted for staged
   implementation and remain provisional for release wording.
5. Reserve diagnostics after checking collisions. The proposed reservation is
   `adr/0034-concurrency-diagnostic-reservation.md`; `E5003` remains unchanged.
6. Inventory every existing native entry point. The detailed P0 inventory is
   `docs/22-native-adapter-inventory.md`; an unknown adapter defaults to
   unsupported under N greater than 1.
7. Record the baseline on a pinned commit and keep the current M4.1 worktree
   separate from any implementation worktree.
8. Ask the main owner to review the plan before locking M4.2 architecture.

Acceptance:

- The new documents are present and linked from the coordinated integration
  commit.
- The D010/D013 staged acceptance is recorded, or every dependent ticket is
  marked blocked. Production N greater than 1 remains blocked until final
  ratification and P2/P3 gates pass.
- Before ADR 0033 acceptance, its poll protocol includes the internal `Yield`
  outcome and checkpoint order required by extension 35; `Pending`, `Yield`,
  GC rendezvous and cancellation remain distinct.
- `docs/implementation/multicore/STATUS.md` has an evidence row for each MC requirement.
- No user-facing command claims multicore availability.

### P1 - One-worker context, resumable frame, and queue protocol

Dependency: P0 decision approval. M4.1 sequential completion is verified;
this ticket adds the resumable-frame substrate required by M4.2.

Implemented slice: a TLS `WorkerContext` now owns the LIFO root stack, the
collector snapshots those roots, and poll callbacks maintain a nested task
context. The first managed heap/root/task call claims a process-global owner
thread, and helper-thread GC, root pop and task await exit 70 before touching
managed state. Runtime, integration, conformance and CLI tests plus Clippy are
green. The bounded FIFO runnable queue with coalescing, rollback, queued
cancellation and one-poll dispatch is implemented under the task-table lock.
A verified MIR async-frame description now records payload offsets, the hidden
header, conservative local slots and deterministic resume points (ADR 0036);
the full-frame payload and root descriptor are emitted under ADR 0037.
The runtime `Yield` contract is implemented under ADR 0041, and the
single-worker monotonic timer reactor is integrated under ADR 0043.
Hidden-state dispatch and executable resume are not implemented yet.
The contract is in `docs/24-p1-runnable-queue-contract.md` and the resumable
frame contract in `docs/25-p1-resumable-frame-contract.md`. ADR 0042 now
implements multi-task N=1 dispatch and the first resumable frame path. The
basic N=1 GC-epoch safepoint observation is implemented under ADR 0049.
Internal monotonic cancellation deadlines for parked and running tasks are
implemented under ADR 0052 without an ABI change. ADR 0053 adds the
fail-closed native transition used by the current blocking filesystem and
entropy adapters. ADR 0054 adds ordered direct-resource cleanup to
cancellation/deadline checkpoints. ADR 0055 adds a stable local identity and
Starting/Managed/NativeQuiescent state to the single TLS worker. ADR 0060
adds the public, compiler-recognised `std.task.join2`, `try_join2` and
`timeout` surface under ABI `0.20.0`; timeout admission is now implemented,
while composite resource cleanup remains open. The multi-worker registry and
real rendezvous remain P2. Generated async-loop budget checkpoints are
implemented under ADR 0045, and the P1 scheduler race matrix T-P02 is covered
by `c67a207`.

#### P1 next-slice review gate (state dispatch and parking)

Review of `crates/scatto-runtime/src/task.rs` at `d380c9c`; items 1 and 3-6
were closed by `d170d5e`. Item 7 remains the next runtime budget ticket.

1. Poll status set: `TASK_STATUS_YIELD = 2` and ABI `0.15.0` are implemented
   under ADR 0041. `READY = 0` and `PENDING = 1` keep their values. The done
   resume-state constant for the hidden header (`u32::MAX`) is still
   outstanding at `d380c9c`; `TASK_RESUME_DONE = u32::MAX` and ABI `0.16.0`
   now land with the resumable poll entry.
   Bump checklist, verified at `b57fa12` and applied in the ADR 0041 commit:
   `ABI_VERSION` in `crates/scatto-abi/src/lib.rs`, the version assertions in
   `crates/scatto-cli/src/metadata.rs` and `crates/scatto-cli/tests/cli.rs`,
   the inventory heading in `docs/22-native-adapter-inventory.md`, and the
   `TASK_STATUS_*` references across `scatto-abi`,
   `scatto-runtime/src/task.rs` and `scatto-cranelift/src/backend.rs`.
   The runtime keeps its own `TASK_STATUS_READY = 0` and
   `TASK_STATUS_PENDING = 1`, and `YIELD = 2` must be added in both places.
   Do not make `scatto-runtime` depend on `scatto-abi`: the conformance and CLI
   harnesses compile `scatto-runtime/src/lib.rs` with raw `rustc`, passing only
   `--extern getrandom` (`crates/scatto-conformance/tests/common/mod.rs:6`).
   Adding a dependency breaks both harnesses, and the dependency-light runtime
   is also what generated programs link. Sharing the constants would require
   rewriting those harnesses; the cheaper guard is behavioural, asserting that
   generated code returning the yield status is interpreted as `Yield` by the
   runtime. The C ABI probe
   `crates/scatto-conformance/tests/fixtures/yield_status_probe.c` now calls
   `task_new`/`task_await` directly with a poll that yields twice. The ignored
   `p1_yield_dispatch_microbenchmark` measures 0/1/2/4 yields; raw observations
   are in `benches/raw/p1-yield-dispatch-microbench.md`.
2. `PollOutcome::status()` collapses `Ready` and `Pending` to `0`. That is
   only safe because `task_await` never crosses the ABI with an ambiguous
   value. The native poll callback must keep using the distinct
   `TASK_STATUS_*` constants, and no new caller may read the collapsed
   `task_await` status as a poll result.
3. Closed by `d170d5e`: `scatto_rt_task_await` keeps its worker-stack destination for the legacy
   top-level driver. The waiter path no longer copies or frees a child in the
   child's Ready poll: it retains a `Complete` payload, wakes the parent once,
   and the parent consumes it into its own storage under ADR 0039 (F-11).
   `task_await_into` supplies the frame-offset path for compiler-generated
   parents.
4. The task table now has an explicit generation-checked waiter edge under the
   task-table lock. Nested await registers the active parent before polling;
   self-await, multiple waiters and cycles are rejected; cancellation of a
   non-active waiting subtree removes the edge and queued entries once
   (F-11/F-12/F-13). `notified` remains only for the Wake-during-Running race.
   Closed by `d170d5e`: compiler-generated suspension calls the same runtime
   protocol through `task_await_into`.
5. Closed by `d170d5e`: `task_await` dispatches any queued child through the
   single-worker queue, uses the legacy request only for the root target and an
   internal request for children. The target-only assertion is removed.
6. Closed by `d170d5e`: async bodies are state-dispatched poll functions.
   The hidden header selects the exact resume block, `TaskAwait` stores its
   frame destination, and locals use frame-relative loads/stores.
7. Poll budget currently lives only in `MAX_POLLS_PER_AWAIT`. A per-worker
   budget must be separate state in `WorkerContext`, must not reset on a
   self-yield, and must not be conflated with the await guard.
   Closed by ADR 0044: `WorkerContext` carries 128 units and a 1 ms monotonic
   anchor, samples time every 16 units and keeps a sticky reschedule flag.
   Closed by ADR 0045 for eligible async loops: generated checkpoints call
   `scatto_rt_task_checkpoint`, save exact resume state and return `Yield`.
8. Benchmark provenance: resolved in `ca27948`. `scatto-bench` now writes a
   `compiler` block with path, `--version --json`, ABI, byte size and mtime,
   and the generated Markdown prints the ABI plus an explicit note that
   `revision` is the harness checkout. Reports from older harness builds still
   need both binary hashes stated by hand, as
   `benches/raw/p1-frame-activation-full.md` does.

#### P1 worker-budget ticket (runtime state before codegen checkpoints)

Implemented under ADR 0044. This ticket was deliberately narrower than
compiler-emitted preemption: it establishes the per-worker budget state without
pretending that synchronous code is preemptible.

- Owner: main runtime agent; the integration reviewer may add tests and
  documentation but must not edit `crates/scatto-runtime/src/worker.rs` or
  `task.rs` concurrently.
- Files: `crates/scatto-runtime/src/worker.rs`,
  `crates/scatto-runtime/src/task.rs`,
  `crates/scatto-runtime/tests/` (or the existing task unit-test module), and
  `docs/implementation/multicore/STATUS.md`.
- State: add `remaining_units: u32`, a monotonic quantum anchor, a
  `reschedule_requested` flag, and the existing current-task stack. Start with
  128 work units and a soft 1 ms quantum; these are engineering defaults from
  extension 35, not guarantees.
- Lifecycle: reset the budget only at a new scheduler dispatch, never inside
  the `Yield` completion handler, on a self-wake, or on an already-ready await
  within one poll. A `Yield` is requeued exactly once and remains charged to
  its original task/admission. `Instant`/monotonic time is the only clock.
- Charging boundary: P1 may expose a private runtime charge operation for
  runtime-controlled bounded work and tests. Generated loop backedges and
  library I/O checkpoints use the same operation only after the checkpoint
  ADR/lowering lands; no public source API and no signal-based preemption.
- Checkpoint order, when codegen is admitted: publish roots and observe the GC
  epoch, check cancellation/deadline, evaluate the budget/reschedule flag,
  publish resumable state and return `Yield`, otherwise continue.
- Negative behavior: a full queue on yield is a fail-closed runtime failure;
  an expired budget without a legal resumable boundary is not turned into an
  unsafe suspension or fake cancellation.

Tests for this ticket:

- `worker_budget_new_dispatch_resets_units_and_self_wake_does_not`.
- `worker_budget_charges_128_units_before_requesting_yield`.
- `worker_budget_soft_quantum_requests_yield`.
- `worker_budget_128_units_requests_one_yield_and_new_dispatch_resets`.
- `yield_requeues_one_task_and_preserves_waiter_and_terminal_state`.
- `budget_failure_does_not_mark_a_task_cancelled_or_complete`.
- A foreign-thread budget call exits 70 before mutating managed state.

Benchmark evidence is `benches/raw/p1-worker-budget-microbench.md` plus the
rerun appended to `p1-yield-dispatch-microbench.md`; it records units/second,
charge overhead and the synthetic dispatch regression at `db176f1`. This is
not a multicore speedup claim.

#### P1 resumable await handoff (implemented)

`adr/0042-p1-resumable-await-handoff.md` is implemented in `d170d5e` at ABI
`0.16.0`. Async functions now compile as `(frame) -> status` polls:

- the hidden state selects state 0 or the exact resume block;
- `TaskAwait` records a frame-local destination and calls
  `task_await_into`, which stores no caller-stack pointer;
- the single-worker driver dispatches any ready child while the root is
  parked and reuses a stable internal request for non-root tasks;
- source locals are frame-relative; the frame descriptor covers all non-header
  fields, and local root entries are omitted for async polls;
- Ready, Pending and terminal resume states are distinct, with `u32::MAX` as
  the done marker.

The native suite covers F-01, F-02, F-03, F-04, F-05, F-07 and F-11, including
a managed local across await under GC stress, the C ABI handoff and generated
async-loop checkpoints. ADR 0049 adds N=1 GC-epoch observation at those
checkpoints without changing ABI `0.17.0`. ADR 0054 closes the direct `using`
resources live at a cancellation/deadline checkpoint. ADR 0060 adds
`std.task.timeout` with native zero, completing and expiring cases under ABI
`0.20.0`; the remaining P1 work is composite resource cleanup. ADR 0055
supplies the stable local worker identity/state; the multi-worker registry and
a real rendezvous remain P2. No N>1 mode is enabled.

Step 1 is implemented under ADR 0038: MIR lowering makes every await a CFG
boundary, stores the task handle in a frame-backed temporary, and records the
resume point at instruction 0 of the new block. The verifier enforces the
canonical prefix of one task-handle reload followed immediately by its await,
and rejects internal resume points, replayable prefixes, mismatched operands
or multiple awaits. The remaining steps are the in-place async-body
conversion, frame-relative locals, root publication and the runtime parking
protocol.

#### Test targets for F-01 through F-13

Concrete destinations for the cases named in
`docs/25-p1-resumable-frame-contract.md`. Extend these existing files instead
of creating parallel suites.

| ID | Target | Harness | Oracle |
|---|---|---|---|
| F-01 | `crates/scatto-conformance/tests/native_mir.rs` | native interposer, one `await` on a ready child | one side effect, exact resume block entered, result correct |
| F-02 | same file | two awaits on ready children | reverse state order, both results copied once |
| F-03 | same file | aggregate and nested aggregate across an await | byte-identical value, descriptor still valid |
| F-04 | `crates/scatto-runtime/src/task.rs` | forced collection while the parent is `Waiting` | managed local survives, dead slot reclaimed |
| F-05 | `crates/scatto-runtime/src/task.rs` | nested await driven by the queue | no recursive native drive, no lost wake |
| F-06 | same file | cancel before resume and at a resume edge | cleanup once, child handle released, no replay |
| F-07 | `crates/scatto-runtime/src/task.rs` | task record with `u32::MAX` or unknown state | deterministic failure, not a hang |
| F-08 | `crates/scatto-mir/tests/mir.rs`, `verifier_rejects_tampered_or_missing_async_frames` and `verifier_rejects_replayed_instructions_and_multiple_awaits_in_a_resume_block` | tampered descriptor, uninitialised pointer and replayable resume prefix | verifier rejects before codegen |
| F-09 | same file | frame over the payload cap or over alignment 64 | deterministic `FrameError`, no fallback layout |
| F-10 | `crates/scatto-conformance/tests/native_mir.rs` and `crates/scatto-cli/tests/cli.rs` | existing M4.1 async and aggregate cases | identical output, no N>1 claim |
| F-11 | `crates/scatto-runtime/src/task.rs` | child completes while the parent is `Waiting` | result retained, exactly one wake, consumed once |
| F-12 | same file | parent cancelled while child is parked | waiter edge removed, child cleanup once, stale wake ignored |
| F-13 | same file | self-await and a two-task cycle | rejected before registration, no task lost |

The new verifier rules from the implementation shape need their own negative
fixtures in `crates/scatto-mir/tests/mir.rs`: a resume point whose instruction
index is not zero after block splitting, an async local with no frame field,
and a second waiter registration.

Benchmark for this slice: resume latency at zero, one, two and four awaits,
plus frame bytes and alignment for scalar, aggregate and managed-capture
frames. None of this exists in `benches/scatto-bench` yet, so measure it first
as an ignored native perf test that prints median and p95, and only promote it
to a `scatto-bench` case once the numbers are stable. Report compiler hashes
alongside the numbers, per the provenance rule above.

Runtime:

- Add a TLS `WorkerContext` with stable worker ID, state, current task ID,
  poll budget, cancellation/deadline state, observed GC epoch, and current
  root-stack head.
- Before any managed runtime call, claim a process-global owner thread and fail
  deterministically if roots push/pop, task polling/await or collection arrives
  from another OS thread. A TLS context is not itself a thread-affinity check:
  helper-thread GC must never observe an empty root set while managed roots
  remain live on the owner thread.
- Move root frames from `HeapState` to the current worker context. At N=1,
  assert that exactly one managed context exists and that every push/pop is
  balanced.
- Split task control state from payload storage. Add scope ID, queued and
  notified bits, cancellation generation, poll count, and terminal result
  ownership.
- Replace recursive `scatto_rt_task_await` driving with a scheduler-neutral
  transition API. A task is admitted to a bounded runnable queue, polled once,
  and either completes, parks with a registered wake, yields, or faults.

Compiler/frame:

- Lower each async source body to a state machine with a hidden state slot and
  storage for locals live across suspension.
- Add an internal poll callback form carrying the task frame and worker
  context. The exact ABI is versioned; generated user-facing Scatto syntax
  does not change.
- Add an internal checkpoint operation at `await` and at approved loop
  backedges. It first publishes roots and observes the GC epoch, then checks
  cancellation, then yields if the budget is exhausted, otherwise continues.
- Every suspension edge must report the same root and migration constraints as
  an existing `await`. A legal generated yield must not make an already-safe
  program unsafe.
- Remove the current "body-to-Ready wrapper" only after the state-machine path
  passes exact resume tests.

Await lowering protocol:

1. The expression that produces `Task<T>` stores its generation-checked handle
   in a hidden frame slot.
2. The state slot is set to the resume block before the parent can be
   requeued. The child handle, live locals, partial aggregate operands and
   result slot are frame fields with a precise descriptor.
3. The scheduler operation attempts work-first execution of the child. If the
   child becomes terminal without a native-stack dependency, the parent copies
   the result and continues. Otherwise the parent registers itself as the
   child's single waiter, publishes the frame and returns `Pending`; the child
   remains owned by the parent's scope. Child completion retains the `Complete`
   payload and wakes the parent exactly once. Registration is atomic with
   completion: an already-`Complete` child is consumed immediately, and a
   lazy child is made `Runnable` before the parent parks. Work-first must not
   re-enter the legacy synchronous `task_await`.
4. Poll entry switches on the saved state. The resume block takes the terminal
   child result exactly once, marks the child consumed, removes it only after
   the copy and continues at the exact instruction after the original `await`.
   An unconsumed `Complete` result is consumable; status `4` is reserved for a
   terminal invariant.
5. Cancellation and budget exhaustion at a checkpoint follow the same root
   publication and cleanup path. They do not reuse the `await` result slot
   until cleanup succeeds.
6. At N=1, work-first execution, queue rotation or a guarded dispatch loop must
   prevent a parent from parking while its only runnable child cannot run. The
   test oracle is progress without OS-thread blocking.

The compiler knows the complete frame size and alignment. Retain the existing
bounded task-payload cap unless a reviewed ADR changes it; a frame that cannot
fit is rejected deterministically rather than silently moved to an unrooted
heap allocation. `TaskNew` currently caps alignment at 64 bytes, so a frame
requiring more alignment is a compile-time rejection; raising the cap is an
ABI change. The runtime still validates size, alignment and descriptor metadata
independently.

To avoid an unnecessary churn in the existing ABI conventions, the initial
frame extension should preserve payload field `0` as the result and preserve
the existing argument field order, then append the hidden resume state and
frame slots. A versioned frame type is acceptable if the implementation
prefers state first. In either case, every pointer-bearing slot is initialized
to the null sentinel before the frame is published, all frame slots are
covered by its root descriptor, and `TaskCreate`, `TaskAwait`, the poll
descriptor, and `TaskNew` validation use the same layout definition.

Configuration:

- Add a validated worker-count resolver for the N=1 reference path.
- An absent count may resolve to OS available parallelism only after P2/P3;
  an explicit invalid or unavailable count is an error, not a fallback.
- Define bounded defaults as design values, not measured promises, and keep
  all limits configurable only through the approved surface.
- Define the admission-accounting fields and invariants now, without enabling
  new public limits: live tasks, outstanding children, runnable records,
  retained terminal results and cleanup reservations must have one release
  path per ticket.

Required tests:

- T-P02 wake during poll, repeated wake, stale wake, cancellation versus Ready.
- Nested await and immediate-ready await without recursive blocking.
- Child completes while the parent is `Waiting`; the result remains rooted and
  one wake resumes the parent exactly once (F-11).
- Parent cancellation with a parked child removes the waiter edge, performs
  cleanup once and ignores a stale wake (F-12).
- Self-await and waiter cycles are rejected before registration (F-13).
- Resume at each state-transition edge with exact local restoration.
- Root push/pop balance on normal return, cancellation, failure, and trap
  paths.
- Thread-affinity negative test: roots push/pop, task polling and collection
  from an unregistered helper thread fail without mutating the owner's roots or
  the shared heap. The child-process exit code and diagnostic are deterministic.
- `crates/scatto-runtime/tests/thread_affinity.rs` now also rejects
  `scatto_rt_task_await_into` and `scatto_rt_task_checkpoint` from an
  unregistered helper thread with exit 70 and the same deterministic
  diagnostic. This covers the resumable-parent and generated-checkpoint
  surfaces added after the original affinity test.
- Existing M4.1 native and CLI cases remain byte-for-byte correct.

Exit gate:

- N=1 is fully resumable and queue-driven.
- No production N greater than 1.
- MIR verifier has a negative test for missing roots or missing resume state.

### P2 - Worker registry, synchronized heap, and STW rendezvous

Dependency: P1.

#### P2 pre-review: what the current heap already provides

Audited `crates/scatto-runtime/src/lib.rs` at `859a2cb`. The heap is closer to
multi-worker ready than the "global mutex" summary suggests.

- Objects live in an intrusive linked list with a `mark` bit in the header and
  are swept by unlinking. Sweep never moves a live object
  (`collect_locked`, line 1487). Generated code holds raw payload pointers, so
  a non-moving collector is a hard requirement, and the current design already
  satisfies it.
- Handles are not reused: `head` only advances and there is no free list, so a
  stale handle cannot alias a fresh object. Generational handles are therefore
  unnecessary for heap objects at this stage.
- `objects: HashMap<usize, usize>` maps payload to header and is used for root
  validation during marking. It is the single global structure most likely to
  become the allocation bottleneck, not the object storage itself.
- Allocation, marking and sweeping all run under one
  `static HEAP: Mutex<Option<HeapState>>`, and `with_heap` also claims the
  process-global managed thread. That mutex, not the data layout, is the P2
  blocker.

Minimal P2 path that keeps the collector simple:

1. Keep non-moving mark-sweep and keep marking/sweeping under a single lock.
   Do not introduce atomic mark bits or concurrent marking in P2; the spec
   only requires a worker-safe STW reference.
2. Keep allocation under the global mutex in P2. Extension 36 requires the
   central path as the correctness reference, and extension 39 places actual
   worker-local allocation caches in P6. P2 introduces the typed allocation
   service boundary, accounting and lock-wait measurements instead; a P2
   change must not claim or pre-implement a worker-local allocator.
3. Shard or replace the payload-to-header map, or rely on the header list plus
   an answer cache during marking. Measure before choosing.
4. Extend `root_snapshot` from one worker plus tasks to every registered
   worker, after the rendezvous, with the same descriptor-driven scan.

Explicit non-goals for P2: compaction, moving objects, atomic mark bits,
per-worker generations, and weak references. Any of these changes the ABI
contract that generated code already relies on.

#### P2 integration review at `663e3db`

The live timer/M4.2 merge does not change the P2 blocker, but it adds another
global root source. The next heap change must preserve these concrete
invariants:

- `with_heap` claims the process-global managed thread before taking
  `HEAP`. P2 must replace that claim with registry membership, not simply
  delete it; a helper thread that has not registered must still fail closed.
- `collect_locked` holds `HEAP` while it calls `worker::root_snapshot()` and
  `task::root_snapshot()`. The latter takes the task-table mutex, establishing
  a `HEAP -> TASKS` order. Document that order and prove no task path takes the
  same locks in reverse; add a debug lock-order assertion before sharding.
- Object mark bits are non-atomic and all marking/sweeping is under `HEAP`. P2
  may not let a mutator run while sweep is unlinking objects; a rendezvous
  failure must abort, never sweep after a timeout.
- The payload-to-header `objects` map is used to validate roots and to find
  headers while marking. Moving allocation to worker regions must keep one
  authoritative lookup or a sharded replacement that is fully covered by the
  frozen snapshot; a header list alone is not enough for stale-pointer
  rejection.
- `worker::root_snapshot()` currently snapshots only the calling TLS root
  stack. P2 must enumerate all registered workers plus task roots and frozen
  native transition roots during the epoch.
- `task::root_snapshot()` currently scans the task table, including retained
  `Complete` payloads and timers' tasks. The P2 root inventory must keep both
  terminal results and queued/running frames reachable.
- Do not disable `SCATTO_GC_STRESS` in P2; it is the cheap forced-GC oracle
  for every allocation path while the registry is introduced.

Implementation:

- Add a worker registry with Starting, Managed, ParkedGc, NativeQuiescent,
  IdleQuiescent, and Exiting states.
- Keep separate locking domains for heap allocation, worker registry, root
  publication, task table, queues, and channels. Document and debug-assert
  the global lock order.
- Introduce a collector coordinator mutex/condition variable and monotonic
  epoch. Requests coalesce. A worker that requests collection publishes its
  roots and relinquishes heap access.
- Freeze root mutation for the epoch, enumerate all registered worker stacks
  and runtime root categories, mark, sweep, publish the completed epoch, and
  wake workers. Never sweep after a watchdog timeout.
- Keep one allocation lock as the correctness reference. Wrap allocation in
  an internal service that records reservation, initialization, publication,
  and accounting. Add a debug verifier for every managed reference store.
- Make native entry/exit explicit. A blocking call must enter
  NativeQuiescent before it can no longer be interrupted, and no native code
  may dereference a managed address after that transition.

Required tests:

- T-P04 forced collection before every allocation across multiple workers.
- T-P05 idle worker registration/exit and outstanding native call.
- T-P06 nested aggregate, task result, and channel handoff roots.
- T-P13 failed worker start, allocation failure, stuck safepoint watchdog.
- A-01/A-05 reference allocator/root/store tests where applicable.

Exit gate:

- A simulated multi-worker GC harness passes.
- The collector never reads a changing root stack without the epoch
  protocol.
- The N=1 path remains reproducible and retains the previous conformance
  behavior.

### P3 - Actual managed M:N scheduler and work stealing

Dependency: P2 and the core M4.2 scope/reactor primitives.

#### P3 integration review at `663e3db`

The current N=1 runtime is not a scheduler abstraction with a global queue
bolted on. These global structures must change before enabling a second
worker:

- `TaskTable.active` is a single process-wide vector used by waiter cycle
  checks and removal. `worker::WorkerContext.tasks` is per-thread. At N>1 the
  cycle detector must see the owning worker's active stack, or a
  lock-protected active map; sharing one vector would let one worker's parent
  block another worker's child.
- `TaskTable.runnable` is one `VecDeque` and `TaskRecord.queued` is one bit.
  P3 needs an explicit queue owner plus a global injector and bounded local
  deque; the bit alone cannot represent local ownership, stealing, or a
  wake arriving during migration.
- The timer map is global and `task_await` uses `std::thread::sleep`. P3 must
  keep timers scheduler-neutral, park/unpark workers through a predicate or
  generation loop, and never sleep while holding a scheduler/heap lock.
- `task_await` is still a root target driver. P3 must replace its dispatch
  ownership with worker-local polling and a wake path; the current
  `MAX_POLLS_PER_AWAIT` guard is not a scheduling budget.
- Keep the task-table mutex as the correctness reference initially. Do not
  replace it with atomics until a state-machine model and the seeded race
  suite cover Running transitions, wakes, cancellation and retained results.
- `worker::MANAGED_THREAD` and the heap's global owner claim remain P2 gates.
  P3 must receive a validated worker ID/registry entry, not an implicit
  thread-local fallback.
- `Complete` retention, timers and waiter edges are still owned by the global
  table. They must remain rooted while a task is parked, stolen, or waiting
  for a worker-local completion handoff.

Implementation:

- Start exactly the validated managed worker count, with one native thread per
  managed worker and no thread-per-task design.
- Use a bounded global injector and bounded per-worker local queues. Implement
  owner push/pop and peer stealing with finite probes, backoff, and no
  indefinite spin.
- Add park/unpark generation or predicate loops preventing lost wakeups.
- Add a bounded blocking pool and I/O reactor separate from the managed
  budget. They never execute generated Scatto code.
- Implement scope ownership, admission accounting, cancellation requests,
  sibling cleanup, join, deadline handling, and shutdown.
- Make terminal state transitions exactly once. Complete/Runnable/wake/
  cancellation races must resolve under one transition protocol.
- Add basic metrics and a watchdog reading bounded metadata without
  dereferencing the managed heap.

Required tests:

- The shared P2/P3 model pins local-first deques, bounded injector fallback,
  one-owner removal, oldest-first finite-probe stealing and duplicate
  rejection. This is model evidence only, not T-P03.
- T-P01 actual simultaneous execution on at least two different OS workers.
- T-P03 steep contention, idle park/unpark, and bounded stealing.
- T-P07 cancellation at full scope, timeout, partial CPU result, cleanup
  exactly once.
- T-P15 deterministic reference scheduler versus real scheduler.
- T-P13 and F-01/F-03/F-04 applicable cases.

Exit gate:

- MC01 is passed by executable evidence, not CPU usage inference.
- No test reports a duplicate poll or leaked root.
- A request for N greater than 1 either starts the complete validated pool or
  fails distinctly.

### P4 - Transfer/Share, channels, and task ownership

Dependency: P3 plus the approved capability and grammar ADRs.

Types:

- Add closed derived `Transfer` and `Share` capabilities. They are compiler
  facts, not user-implemented traits.
- Use the diagnostics reserved by ADR 0034: `E8001` non-transferable,
  `E8002` non-shareable, `E8003` non-migratable suspension local, `E8004`
  invalid parallel callback and `E8005` unsupported function/closure form.
  `E5002` and `E5003` retain their existing meanings. No reserved code is
  emitted while the corresponding surface remains staged off.
- Evaluate recursively through finite type graphs with a cycle-safe fixed
  point and existing bounded analysis limits.
- Include capability facts in canonical type/interface metadata, cache keys,
  and diagnostics.
- Reject `File`, `Response`, database connections, transactions, native
  handles, and Task endpoints as Transfer/Share unless a reviewed adapter
  contract says otherwise.
- For every local live across `await`, require migration safety or an
  explicitly scheduler-pinned/approved proxy.

Channels and groups:

- Add bounded homogeneous task groups or an equivalent affine group whose
  operations cannot copy or discard children.
- Add bounded typed channels with affine endpoints, explicit sender
  duplication, FIFO handoff, close semantics, cancellation wakeups, and
  bounded waiter/byte accounting.
- No unbounded queue, select, broadcast, raw mutex guard, or user-managed
  thread handle in the first slice.

Required tests:

- The shared P4 model pins exact-once resolution of each parked sender as
  delivered/woken, closed or cancelled. It is not a substitute for T-P10.
- T-P09 negative source cases with exact spans and stable diagnostics.
- T-P10 close/full/empty/stale generation/dropped receiver tests.
- Saturation and cancellation cleanup tests.
- No production execution of an unrooted affine value across a suspension.

Exit gate:

- Static checking prevents transfer of non-transferable resources.
- The runtime and type checker agree on every channel ownership transition.

### P5 - Named CPU mappers and the initial parallel API

Dependency: P3/P4 and the function-value grammar ADR.

Entry artifacts: the function-type/named-reference grammar ADR, the exact
`std.parallel` API ADR (including option fields, effect bounds and error
selection), and a callback ABI decision. None of the prose signatures in
extension 30 are compilable source until those decisions are ratified.

Compiler:

- Introduce minimally typed noncapturing named function values. No dynamic
  dispatch requirement, no implicit effect widening, and no identifier
  approximation.
- Add function identity plus exact parameter/return/effect metadata to HIR,
  MIR, interfaces, and cache fingerprints.
- Lower a parallel callback to a versioned internal ABI or a compiler
  intrinsic. Do not hide an unchecked function pointer behind a generic
  runtime cast.

API and runtime:

- Implement the approved `std.parallel` shape for `map`, `try_map`, and
  `join`. The exact source syntax, option field names, and generic-bound
  syntax must be ratified before implementation.
- Split input into deterministic bounded chunks. Preserve input order in the
  result. Empty input returns empty output without allocating a worker.
- Use one shared managed pool. Nested parallel joins use work-first scheduling
  and must progress with N=1.
- Do not write two workers into one output slot. Root partially initialized
  output storage until final immutable publication.
- A mapper with a forbidden effect, resource capture, or non-Share argument
  fails compilation; it does not receive a sequential fallback.

Required tests:

- The shared P5 model pins ordered-only publication and first-observed
  application-error selection with admission closure and outstanding-chunk
  cancellation. It is not a substitute for T-P08.
- T-P08 empty, single, uneven, nested, and saturated parallel calls at N=1
  and N greater than 1.
- P-B1/B2/B6/B7 outputs and checksums equal the sequential reference.
- Negative callback fixtures assert stable diagnostics and no executable.

### P6 - Capturing closures, local allocation, sync, and SIMD readiness

Dependency: P5.

Capturing closures:

- Add closure conversion with deterministic free-variable ordering.
- Capture ordinary immutable values by snapshot. Rebinding a local after
  construction must not change the captured value.
- Allocate escaping environments on the managed heap with a precise capture
  descriptor and root the environment for every outstanding invocation.
- Reject affine captures, raw native handles, mutable shared cells, and
  effectful callbacks in the first supported surface.
- The shared model pins recursive immutable-capture acceptance and
  fail-closed paths for affine, native, mutable, non-Share, cyclic and
  effectful captures. This is not C-01-C-05 runtime evidence.
- Implement the C-01 through C-05 fixtures before advertising closures.

Allocator:

- Add segregated small-object size classes and worker-owned bounded caches
  only after P2/P3 measurement identifies allocation contention.
- Keep the global allocation path as the differential reference.
- Flush or reconcile caches at GC rendezvous; never treat free slots as roots.
- Provide A-01 through A-05 evidence and a documented exception if an
  evidence-based optimization is not beneficial.

Synchronization and SIMD:

- Add only trusted sequentially consistent counters/semaphores if their
  semantics are fully specified. No public raw atomics or user-managed locks.
- Define an internal vector MIR/intrinsic representation and scalar
  equivalence plan now. Do not promise public SIMD or automatic
  vectorization without target-specific codegen evidence.

### P7 - Native adapters, sandbox, diagnostics, and platform gates

Dependency: P3/P4 and the relevant M4.3-M4.5 work.

Entry artifacts: a versioned runtime-stats schema, exact configuration
precedence, and a classification for every entry in
`docs/22-native-adapter-inventory.md`. Unknown adapters remain unsupported
under N greater than 1.

- Convert the adapter inventory into tested classifications. Unknown adapters
  remain unsupported under N greater than 1.
- Make network, filesystem, process, environment, and database operations
  inherit the same execution context and permission policy in every worker.
- Add worker/affinity diagnostics, runtime stats schema, doctor reporting, and
  explain recipes derived from actual toolchain availability.
- Add Linux x86_64 CI after the existing M4.5 base. Test ARM64 and x86_64
  memory ordering; do not infer correctness from x86.
- Run O-01 through O-06 and P-B4/B6/B9 where available.

### P8 - Go bridge and database integration

Dependency: X3, M6, P5, and P7.

Entry artifacts: the existing Go/database bridge contract plus an explicit
ownership matrix for cancellation, retries, idempotency, process death and
SQLite/PostgreSQL/Redis. No new bridge operation is introduced by P8 planning.

- Keep Go as a process boundary with framed IPC and no shared GC handle.
- Advertise and enforce per-process worker limits and maximum in-flight work.
- Make cancellation acknowledgment, retries, idempotency, process death, and
  SQLite/PostgreSQL/Redis ownership explicit.
- The shared operations model rejects reused request IDs and forbids retry of a
  timed-out request unless the application supplies an idempotency key. This is
  not T-P14 runtime evidence.
- Run T-P14 and P-B8. Do not claim database parallelism beyond the tested
  adapter and locking model.

## 7. File-by-file implementation map

### Runtime

| File or new module | Required content | Do not do |
|---|---|---|
| `crates/scatto-runtime/src/lib.rs` | Extract heap/root/worker coordination; keep descriptor and adapter validation | Do not add worker code directly into the heap mutex closure |
| `crates/scatto-runtime/src/task.rs` | Evolve task records and state machine | Do not keep recursive await as the production executor |
| `crates/scatto-runtime/src/worker.rs` (existing) | Extend the TLS N=1 context with registry membership, state transitions, poll budget, root-stack head and native transition | Do not scan arbitrary Rust stacks or let a helper thread silently create a second root space |
| `crates/scatto-runtime/src/roots.rs` (new) | Per-worker root frame API and transfer protocol | Do not leave root frames in `HeapState` |
| `crates/scatto-runtime/src/heap.rs` (new) | Collector interface, allocation service, accounting, reference-store inventory | Do not introduce a second collector silently |
| `crates/scatto-runtime/src/scheduler.rs` (new) | Bounded queues, injector, stealing, park/wake, shutdown | Do not create a thread per task |
| `crates/scatto-runtime/src/reporter.rs` (new) | Versioned stats and bounded watchdog metadata | Do not include payloads, secrets, or absolute paths |

### Compiler and type system

| File | Required change |
|---|---|
| `crates/scatto-abi/src/lib.rs` | Versioned symbols and poll/root/frame constants; retain M4 names where possible |
| `crates/scatto-mir/src/model.rs` | Task frame, checkpoint/yield, scope, and callback metadata |
| `crates/scatto-mir/src/lower.rs` | Async state-machine lowering and approved checkpoint edges |
| `crates/scatto-mir/src/verify.rs` | Verify roots, resume states, balanced cleanup, callback capabilities, and no unsupported transfer |
| `crates/scatto-mir/src/layout.rs` | Frame slots, capture environments, chunk/output slots, and stable layout hashes |
| `crates/scatto-cranelift/src/backend.rs` | Frame-aware poll signature, dispatch, safepoints, yield returns, and root updates |
| `crates/scatto-hir/src/model.rs` | Function identity and capture/effect metadata after grammar approval |
| `crates/scatto-hir/src/types.rs` | Transfer/Share derivation hooks and multi-capability type facts |
| `crates/scatto-types/src/checker.rs` | Suspension eligibility, callback checks, channel/task-group ownership, diagnostics |
| `crates/scatto-types/src/layout.rs` | Layout facts for frame and runtime control values |
| `crates/scatto-effects/src/lib.rs` | Preserve the closed effect model; scheduling must not be hidden as a new effect |
| `crates/scatto-diagnostics/src/lib.rs` | Reserve collision-free codes and structured capability fields |

### Build, CLI, and operations

| File | Required change |
|---|---|
| `crates/scatto-build/src/manifest.rs` | Strict `[runtime]` parsing only after configuration ADR |
| `crates/scatto-build/src/project.rs` | Carry runtime configuration into run/test execution without project elevation |
| `crates/scatto-cli/src/lib.rs` | Validate worker flags/settings, separate stats output, no stdout pollution |
| `crates/scatto-cli/src/metadata.rs` | Report ABI/runtime support, not a fake worker count |
| `crates/scatto-cli/src/doctor.rs` | Report actual worker support, GC mode, configuration limits, and unsupported targets |
| `crates/scatto-build/src/runner.rs` | Keep bounded process behavior and test isolation |

### Tests and benchmarks

| File or directory | Required content |
|---|---|
| `crates/scatto-runtime/tests/multicore.rs` | Worker/root/GC/scheduler unit and stress tests |
| `crates/scatto-runtime/tests/multicore_model.rs` | Executable P2/P3 state oracle; model evidence only, not T-P runtime evidence |
| `crates/scatto-runtime/tests/parallel_contract_model.rs` | Executable P4-P6 ownership, capability, channel, chunking and closure contracts; not T-P/C evidence |
| `crates/scatto-runtime/tests/operations_contract_model.rs` | Executable P6-P8 allocator, configuration, stats, bridge and database ownership contracts; not A/O/T-P evidence |
| `crates/scatto-runtime/tests/p_ticket_docs.rs` | Keeps the P7 89-symbol classification and ABI version synchronized with the native inventory |
| `crates/scatto-conformance/tests/multicore.rs` | Native end-to-end T-P tests and source fixtures |
| `crates/scatto-mir/tests/multicore.rs` | Frame/checkpoint/verifier and negative MIR tests |
| `crates/scatto-types/tests/multicore.rs` | Transfer/Share, callback, channel, and diagnostic tests |
| `fixtures/type/fail/multicore_*` | Stable negative diagnostics and exact spans |
| `fixtures/type/pass/multicore_*` | Pure immutable parallel and structured-scope fixtures |
| `benches/scatto-bench/src/multicore.rs` | P-B0 through P-B11 workloads, raw samples, and checksums |
| `schemas/extensions/benchmark-report.multicore.schema.json` | Additive schema; preserve v1 or version incompatibility |

## 8. Test and benchmark gates

### 8.1 Baseline evidence

The following real commands passed on the pinned dirty M4.1 worktree before
this plan was written:

```sh
./scripts/cargo test -p scatto-runtime -p scatto-mir -p scatto-conformance \
  --locked --offline
```

Observed outcome: all selected test binaries passed. Key counts:

- `scatto-conformance`: 8 library tests, 2 HIR, 2 native MIR, 1 native spike,
  3 parse, and 2 type tests passed.
- `scatto-mir`: 4 layout, 7 M2.1, 3 M2.2, 2 M3.2, and 24 MIR tests passed.
- `scatto-runtime`: 53 tests passed, 9 ignored; the ignored tests are
  intentionally spawned regression children.

No performance result is inferred from this suite. Existing benchmark files
remain the only measured performance evidence.

P0 also ran four existing B0/W1 cases on the current dirty commit with the
release compiler, quick profile and five samples:

| Case | Status | Median ms | p95 ms | Peak RSS MiB |
|---|---|---:|---:|---:|
| `w0-check` | ok | 6.430 | 6.881 | 3.8 |
| `w0-run` | ok | 6.425 | 6.473 | 1.6 |
| `w1-10k-check` | ok | 23.559 | 24.254 | 24.5 |
| `w1-10k-build` | ok | 99.604 | 117.669 | 45.5 |

Artifacts:
`benches/raw/multicore-p0-baseline.json` and
`benches/raw/multicore-p0-baseline.md`. This is a regression baseline, not a
multicore speedup claim.

### 8.2 Required test mapping

| Gate | Fixture/oracle | Required stage |
|---|---|---|
| T-P01 | Two managed tasks reach a barrier on different OS worker IDs at N greater than 1; N=1 uses a non-blocking equivalent | P3 |
| T-P02 | Wake/poll/cancel races, exactly one poll owner and terminal result | P1 |
| T-P03 | Park/unpark, bounded stealing, no lost wake, no indefinite spin | P3 |
| T-P04 | Forced GC across worker allocation/poll/steal | P2 |
| T-P05 | Worker registration/exit and native-quiescent call during GC | P2 |
| T-P06 | Nested aggregate and task/channel handoff roots | P2-P4 |
| T-P07 | Scope saturation, timeout, partial result, exactly-once cleanup | P3/P4 |
| T-P08 | Nested/empty/single/uneven parallel calls at N=1 and N greater than 1 | P5 |
| T-P09 | Negative source cases with exact diagnostic spans | P4/P5 |
| T-P10 | Channel full/empty/close/race/guarded endpoint tests | P4 |
| T-P11 | Adapter blocking/cancel/stale handle/shutdown | P7 |
| T-P12 | Child task and adapter deny the same operation as the root | P7 |
| T-P13 | Failed thread, limit, allocation, stuck safepoint | P2/P3 |
| T-P14 | Go process bridge mixed requests, cancellation, process death | P8 |
| T-P15 | Deterministic scheduler versus real scheduler; pure output equality | P3 |
| F-01-F-04 | Resumable loops, forced yields, non-resumable boundaries, dispatch diagnostics | P1 for the frame slice; P3 for actual M:N fairness |
| C-01-C-05 | Capturing closure roots, rejection paths, force GC, cache invalidation | P6 |
| A-01-A-05 | Allocator/reference differential and accounting | P2/P6 |
| O-01-O-06 | Configuration, saturation, watchdog, stats, privacy, overhead | P7 |

Every PR touching scheduler state, GC roots, or task frame layout must include
at least 100 repeated randomized race iterations in the quick suite. Nightly
stress uses a recorded seed and minimized failure artifact.

### 8.3 Verification commands

The ordinary repository gate remains:

```sh
./scripts/cargo fmt --all -- --check
./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
./scripts/cargo test --workspace --all-targets --locked
./scripts/cargo test -p scatto-conformance --locked
```

Add only after implementation exists:

```sh
./scripts/cargo test -p scatto-runtime --test multicore --locked
./scripts/cargo test -p scatto-conformance --test multicore --locked
./scripts/cargo test -p scatto-mir --test multicore --locked
./scripts/cargo test -p scatto-types --test multicore --locked
SCATTO_WORKERS=1 ./scripts/cargo test -p scatto-conformance --test multicore --locked
SCATTO_WORKERS=4 ./scripts/cargo test -p scatto-conformance --test multicore --locked
```

Sanitizer/model-check commands are target-specific and must be recorded with
the exact tool version and limitations. A skipped sanitizer is not a pass.

Benchmark reproduction must use the existing policy:

```sh
./scripts/cargo build --release -p scatto-cli --bin scatto --locked
./scripts/cargo run -p scatto-bench --offline -- run \
  --profile full --scatto target/release/scatto \
  --output benches/raw/p-baseline.json
./scripts/cargo run -p scatto-bench --offline -- report \
  --input benches/raw/p-baseline.json --format markdown \
  --output benches/raw/p-baseline.md
```

Future multicore cases must add N=1, 2, 4, 8/available workers, raw samples,
CPU time, wall time, RSS, thread counts, queue and steal metrics, GC
rendezvous and pause time, cancellation latency, output hash, exact commands,
and hardware facts. A missing value is null with a reason, not zero.

### 8.4 Stage benchmark matrix

The case names below are planned extensions. A case that is not implemented is
reported as unsupported, never as a zero or a pass.

| Stage | Required correctness evidence | Benchmark/regression evidence | Exit condition |
|---|---|---|---|
| P0 | Existing selected suite; negative fixture design; adapter inventory | Existing B0/B1/W4 baseline unchanged and recorded with commit/hardware | No performance claim; baseline artifact reviewable |
| P1 | T-P02, F-01/F-02/F-05/F-11-F-13, exact resume, root balance, foreign-thread rejection; M4.1 compatibility | B0 startup/check/build, a single-worker task poll/yield microcase, checkpoint-deadline and native-transition overhead, and managed alloc/root/object-access claim overhead | No more than the agreed qualified single-worker regression; no N>1 |
| P2 | T-P04-T-P06, T-P13; forced-GC and rendezvous harness | P-B5 GC reference with N=1; allocation lock wait and pause components measured but not tuned | No invalid sweep or lost root; baseline pauses published |
| P3 | T-P01/T-P03/T-P07/T-P13/T-P15 and F-01-F-04 | P-B0 task dispatch; P-B5 shared immutable graph; P-B6 mixed ready-I/O/CPU; report N=1/2/4/8 or available | True simultaneous execution; no duplicate poll; scaling and overhead disclosed |
| P4 | T-P09/T-P10; saturation cleanup; capability negative cases | P-B3 bounded channel sizes 64 B/4 KiB/1 MiB; admission/wake overhead | FIFO/close/cancel oracles pass under stress |
| P5 | T-P08 and ordered-output/checksum tests | P-B1 CPU kernel; P-B2 uneven immutable map; P-B6 CPU+async; P-B7 nested/skewed map and reduction | N=1 and N>1 produce byte-identical ordered results; no silent sequential fallback |
| P6 | C-01-C-05, A-01-A-05, V-01-V-05 if a vector kernel is implemented | P-B5 cache off/on; P-B7 captured environments; P-B10 scalar/vector; P-B11 runtime budget/trace | Allocation and SIMD claims backed by raw evidence; scalar equivalence retained |
| P7 | T-P11/T-P12 and O-01-O-06 | P-B4 local HTTP; P-B6 latency/starvation; P-B8 external adapter cases where available; P-B9 compiler/build/binary size | Supported adapters and targets explicitly listed; sandbox and stats honest |
| P8 | T-P14 and P-B8 | Go orchestrator + Scatto mixed requests and database concurrency | Per-process limits, cancellation acknowledgment, retries and idempotency evidenced |

Benchmark protocol:

- Run release artifacts with the same checks and optimization settings; report
  dev builds separately.
- Warm up, then collect at least 10 measured runs for normal cases. Tail
  latency requires enough events to support the reported percentile.
- Record all raw samples, failure count, timeout, seed, dataset hash, source
  hash, compiler/runtime ABI, target, flags, linker, host, CPU topology,
  thermal/power conditions, and cgroup/affinity limits where applicable.
- Use N=1, 2, 4, 8 and the actual available count only when the runtime can
  create that validated set. Intentional oversubscription is a separate case.
- For compute scaling report `S(N)=T(1)/T(N)` and `E(N)=S(N)/N`. The provisional
  targets are at least 1.6x at N=2 and 2.8x at N=4 on comparable effective
  cores. These are targets, not achieved results.
- The provisional single-worker gate is no more than 10% qualified median
  regression on the existing steady-state suite and no more than 10% on
  compiler/check work. Exceptions require measured analysis and approval.
- GC pause and I/O p99 targets are set after P3 baseline definition. They must
  include rendezvous time and must not hide pauses by excluding them.
- P-B9 records compiler time, executable bytes, runtime archive bytes, startup,
  RSS and cache behavior for minimal, async, and multicore executables.
- A negative result is published as a negative result. It is not converted
  into a success by changing workload semantics or disabling checks.

## 9. MC01-MC11 acceptance map

| ID | Current status | First passing evidence |
|---|---|---|
| MC01 | Blocked | P3 T-P01/T-P15 |
| MC02 | Blocked | P2/P3 T-P04-T-P06 and root verifier |
| MC03 | Blocked | P1/P3 F-01-F-04 |
| MC04 | Blocked | P2 interface and P6 A-01-A-05 |
| MC05 | Blocked | P5/P6 named and capturing callback tests |
| MC06 | Blocked | P5/P6 scalar-equivalence and target-support design |
| MC07 | Blocked | P2 reference-store inventory and GC interface |
| MC08 | Blocked | P1/P3/P7 configuration, limits, affinity diagnostics |
| MC09 | Blocked | P3/P4 saturation and cancellation tests |
| MC10 | Blocked | P3 basic, P7 O-01-O-06 |
| MC11 | Blocked | raw benchmark and negative-test artifacts at every gate |

`docs/implementation/multicore/STATUS.md` is the live source for actual statuses and evidence.

## 10. Coordination rules for the main agent

1. The main owner owns scheduler, heap, MIR, ABI, and type-checker changes.
2. The audit/integration owner owns this plan, the MC ledger, fixture proposals,
   and independent evidence review. It does not edit runtime core code.
3. One reviewer must approve every change to task frame layout, root
   publication, GC rendezvous, or scheduler transition state.
4. Do not merge two agents into the same ABI, GC-root layout, or semantic
   database files at the same time.
5. Keep the current M4.1 worktree uncommitted changes untouched until the main
   owner commits or explicitly asks for integration.
6. Ratify D010/D013 and the diagnostics/grammar/configuration ADRs before
   locking M4.2.
7. Update root `AGENTS.md` and the decision register in one coordinated commit
   after review; this analysis adds only the root `AGENTS.md` link required by
   `docs/implementation/multicore/README.md`. The main owner remains responsible for the decision
   register and implementation commits.
8. Freeze scope after this integration. Further multicore changes require a
   safety, compatibility, or measured-performance justification.

## 11. Definition of done

The multicore integration is complete only when all of the following are
true:

- N=2 or greater executes real managed Scatto work concurrently on distinct
  OS workers, with no hidden single-thread fallback.
- Every live managed reference is rooted under forced GC and migration tests.
- The collector either completes a safe rendezvous or fails closed; it never
  sweeps while a mutator can touch the heap.
- Tasks are resumable state machines; Pending is parked, not busy-polled.
- Work stealing, cancellation, scope cleanup, shutdown, and saturation are
  bounded and tested.
- Transfer/Share and callback checks reject unsafe programs at compile time.
- Parallel APIs return deterministic ordered results and preserve existing
  checked arithmetic and effect behavior.
- Adapters that cannot prove thread affinity are unavailable under N greater
  than 1 and are reported as unsupported.
- Runtime stats, doctor, explain, and search describe only implemented,
  reproducible capabilities.
- Existing compiler/cache performance budgets are measured and no regression
  is hidden by benchmark manipulation.
- Raw artifacts, commit identities, commands, hardware, and known gaps are in
  `docs/implementation/multicore/STATUS.md` and the benchmark evidence.
