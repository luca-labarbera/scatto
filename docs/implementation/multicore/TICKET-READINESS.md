# P2-P8 Readiness and Ownership

Status: architecture and integration checkpoint.

Snapshot: `663e3db` (`origin/main`), 2026-11-28. P1 is being implemented on a
separate branch and is not claimed complete here. No production N > 1 mode is
enabled.

This document turns `docs/implementation/multicore/INTEGRATION-PLAN.md` into an executable
readiness checklist for P2-P8. It does not replace the normative extensions
27-39. When this document and a normative extension disagree, the extension
wins.

## Rules for advancing tickets

1. Correctness tickets advance in dependency order. A later ticket may prepare
   an ADR, fixture shape or benchmark contract, but it may not enable behavior
   whose lower gate is open.
2. Core implementation has one owner. The integration owner reviews state
   transitions, ABI, roots, unsafe blocks, tests and raw evidence; it does not
   edit the same core files concurrently.
3. A ticket is not passed because code exists. It passes when the required
   native tests, negative tests, stress tests and benchmark evidence exist at
   the pinned commit.
4. No feature flag may bypass registration, root publication, STW or admission
   checks. A requested N > 1 configuration either starts the complete validated
   pool or fails explicitly.
5. The central allocation lock and the serialized task-table state machine
   remain the correctness references until differential and stress evidence
   justifies an optimization.
6. Every new user-visible surface needs the relevant grammar/API ADR. Prose
   signatures in extension 30 are not compilable Scatto.

## Dependency graph

```text
P1 one-worker resumable substrate
  -> P2 worker registry + STW + allocator/root service
       -> P3 managed M:N scheduler + scopes + admission
            -> P4 Transfer/Share + task groups + channels
                 -> P5 named pure mappers + std.parallel
                      -> P6 capturing closures + allocator/SIMD work
            -> P7 adapters + configuration + diagnostics + platforms
                 -> P8 Go process bridge + database integration
```

P7's adapter audit and observability schema may be prepared in parallel with
P3-P4, but runtime enablement remains gated by worker safety and permissions.

## Ticket matrix

| Ticket | Current gate | First implementation slice | Cannot start until | Core owner | Independent reviewer |
|---|---|---|---|---|---|
| P2 | Blocked by P1 | Registry, lock order, frozen root snapshot, central allocator reference, synthetic STW harness | P1 exit evidence and stable ABI commit | Primary runtime agent | Integration reviewer |
| P3 | Blocked by P2 and M4.2 scope API | Deterministic transition model, injector/local queues, park/wake, then real N > 1 | P2 GC/root and worker-registry gate | Primary runtime agent | Integration reviewer |
| P4 | Blocked by P3 and capability/grammar ADRs | Capability fixed point, task-group ownership, bounded MPSC semantics | Approved P4 surface ADR | Type-system owner | Runtime and integration reviewer |
| P5 | Blocked by P3/P4 and function-value grammar | Named callback representation, ordered deterministic chunking | Ratified callback grammar and P-B baseline definition | Compiler owner | Runtime and integration reviewer |
| P6 | Blocked by P5 and measured contention | Closure conversion, A-04 allocator decision, SIMD-readiness audit | P5 representation and P2/P3 measurements | Compiler/runtime owner | Safety reviewer |
| P7 | Partially designable; runtime blocked | Adapter classification, configuration precedence, stats schema | P3/P4 plus relevant M4.3-M4.5 adapters | Platform/runtime owner | Operations reviewer |
| P8 | Blocked | Bridge ownership matrix and protocol ADR | X3/M6, P5 and P7 integration gates | Integration owner | Runtime and security reviewer |

## P2 - Worker registry, synchronized heap, STW

The state table, lock order, STW sequence and root-transfer matrix are in
[`docs/26-p2-p3-scheduler-state-contract.md`](docs/26-p2-p3-scheduler-state-contract.md).

Entry criteria:

- P1 has a committed resumable N=1 path satisfying its full exit gate,
  including F-01/F-02/F-05/F-11-F-13 and foreign-thread rejection evidence.
- ABI and task-frame layout are frozen for the P2 slice.
- Full workspace, Clippy, formatter and conformance commands pass at the P1
  commit.

First slice:

1. Add a worker registry with the exact states `Starting`, `Managed`,
   `ParkedGC`, `NativeQuiescent`, `IdleQuiescent` and `Exiting`.
2. Replace the one-owner process claim with validated registry membership.
   An unregistered helper thread still fails closed before managed access.
3. Publish and debug-assert one global lock order covering registry, heap,
   task table, queues and root publication.
4. Keep the global allocation mutex as the correctness reference. Introduce
   the typed allocation/root/store service boundary and accounting now;
   worker-local caches remain P6 work.
5. Implement the serialized STW reference: request/coalesce, rendezvous,
   freeze roots, mark, sweep, publish epoch, resume. Never sweep after a
   watchdog timeout.
6. Enumerate all workers, task frames, retained results, timers and native
   transition roots after the freeze.

Ownership and files:

- Core: `crates/scatto-runtime/src/lib.rs`, `worker.rs`, `task.rs` and the new
  `heap.rs`, `roots.rs` modules.
- Tests: `crates/scatto-runtime/tests/multicore.rs` plus targeted unit tests
  in the runtime modules.
- Integration reviewer owns the state-transition table, lock-order audit and
  independent test review.

Required evidence:

- The executable contract model is
  `crates/scatto-runtime/tests/multicore_model.rs`; run it with
  `cargo test -p scatto-runtime --test multicore_model`. It covers worker
  states, epoch/rendezvous/abort, lock order, task transitions, wake/cancel
  races, queue saturation, retained results, child timers and subtree cleanup.
  It also follows a frozen external-root graph through a task frame to a
  retained result and aborts when a root is published after the freeze.
  This is model evidence only and does not satisfy the runtime T-P cases.
- T-P04 forced collection at allocation, poll, steal-equivalent and idle
  worker boundaries.
- T-P05 worker registration/exit and an outstanding native-quiescent call.
- T-P06 nested aggregate, retained task result and channel-shaped root
  fixtures.
- T-P13 failed worker start, allocation failure and stuck rendezvous watchdog.
- At least 100 seeded randomized repetitions for every new lock/state
  transition. Keep the global allocation path as the differential oracle.
- P-B5 N=1 central-lock baseline with allocation lock wait, rendezvous delay,
  mark/sweep time and pause distribution. Do not claim an allocator speedup.

Exit gate:

- No changing root stack is scanned outside the epoch protocol.
- Registry failure never leaves a partially started worker or a leaked root.
- The N=1 observable behavior and binary conformance suite remain unchanged.
- The allocation cache is explicitly still unimplemented; MC04 is not passed.

## P3 - Managed M:N scheduler and work stealing

The task transition table, wake/queue rules and failure matrix are in
[`docs/26-p2-p3-scheduler-state-contract.md`](docs/26-p2-p3-scheduler-state-contract.md).

Entry criteria:

- P2 registry and STW reference are accepted.
- A stable internal scope/deadline/reactor API exists. The P1 timer reactor is
  useful infrastructure but is not by itself the P3 park protocol.
- The serialized task state machine has a written transition table and seeded
  race tests.

State invariants:

- `CancellationRequested` is a flag or generation, not a new task state.
- Exactly one transition into `Running` succeeds for a task generation.
- A `Yield` outcome while `Running` returns the task to `Runnable` exactly
  once; it is distinct from `Waiting`.
- A wake while `Running` records notification; a wake while `Waiting`
  transitions to `Runnable` once; a wake of a terminal task is ignored.
- `Complete` publishes a retained result before the waiter is woken. A
  cancellation cannot overwrite an already published terminal result.
- A runnable queue record is not a GC root. The task-table entry and its
  frame/result remain rooted until queue and waiter references are invalid.

First slice:

1. Build the deterministic reference scheduler and transition model.
2. Add bounded global injector, bounded per-worker deques and queue ownership
   separate from the current `queued` bit.
3. Add generation-based park/unpark with finite stealing probes and bounded
   backoff.
4. Replace target-only `task_await` dispatch with worker-local polling and the
   scope join path.
5. Add admission tickets, cleanup reservations and terminal-progress
   reservations before enabling N > 1.
6. Enable N > 1 only after P2/P3 tests pass on two distinct OS worker IDs.

Required evidence:

- The shared P2/P3 model test above must remain green; its two-worker case is a
  state-model check, not T-P01 runtime evidence.
- The model pins bounded local deques with injector fallback, one-owner
  removal, oldest-first finite-probe stealing and no duplicate queue handles.
  This is reference-policy evidence, not T-P03 runtime evidence.
- The model also pins the 128-unit budget rule: Yield at exhaustion, reset on a
  new dispatch, and no reset on self-wake or an already-ready await.
- T-P01 simultaneous execution on two worker IDs.
- T-P03 idle park/unpark, steep contention, finite stealing and no lost wake.
- T-P07 scope saturation, cancellation, timeout and cleanup exactly once.
- T-P13 stuck-safepoint/worker-start failure behavior.
- T-P15 deterministic scheduler versus real scheduler with identical output.
- F-01-F-04 applicable resumable fairness cases.
- 100 seeded randomized transition traces.
- P-B0, P-B5 and P-B6 at N=1/2/4/8 where validated; raw samples, queue depths,
  steals, dispatch delay, timer lateness, GC pause and cancellation latency.

Exit gate:

- Acceleration is demonstrated by actual concurrent execution, not CPU usage
  or wall-clock inference.
- No duplicate polls, lost roots, double terminal transitions or unbounded
  spinning.
- N=1 nested work-first scheduling progresses without OS-thread blocking.

## P4 - Transfer/Share, task groups and channels

The capability derivation, group shape and channel ownership proposals are in
[`docs/implementation/multicore/P4-P8-DECISION-PACKET.md`](docs/implementation/multicore/P4-P8-DECISION-PACKET.md). They require an ADR and
are not enabled API.

Entry criteria:

- P3 is accepted.
- ADRs ratify the concrete group/channel surface, endpoint ownership and
  suspension eligibility.

First slice:

1. Implement closed derived `Transfer` and `Share` facts with a cycle-safe
   fixed point and the existing bounded analysis limits.
2. Include capability facts and offending constituent paths in canonical
   interfaces, cache keys and diagnostics.
3. Use the reserved diagnostics from ADR 0034: `E8001` transfer,
   `E8002` share, `E8003` non-migratable suspension local, `E8004` invalid
   parallel callback and `E8005` unsupported function/closure form. Preserve
   `E5002`/`E5003`.
4. Implement an affine `TaskGroup<T>` or the approved equivalent. No ordinary
   array or record may copy, drop or detach its task children.
5. Implement bounded MPSC with one receiver, affine endpoints, explicit sender
   duplication, FIFO delivery, close/cancel races and bounded payload
   accounting.
6. Reject or adapt every non-migratable local live across suspension. No
   runtime fallback is permitted when static eligibility fails.

Required evidence:

- The executable contract model
  `crates/scatto-runtime/tests/parallel_contract_model.rs` covers cycle-safe
  `Transfer`/`Share` derivation, affine `TaskGroup` ownership, bounded MPSC
  FIFO/wake/close/cancel behavior, deterministic chunk planning and ordered
  output publication. It is model evidence only; it does not satisfy T-P09 or
  T-P10.
- The MPSC model also pins that each parked sender resolves exactly once as
  delivered/woken, closed or cancelled, with disjoint terminal outcome sets.
- T-P09 negative fixtures for mutable aliases, non-transferable resources,
  shared captures, lost tasks, duplicate endpoints and effectful callbacks.
- T-P10 channel full/empty/close/stale-generation/cancellation/ownership
  fixtures.
- GC and cancellation tests for pending sends, buffered receives and group
  cleanup.
- Interface/cache invalidation tests when capability facts change.
- P-B3 channel sizes 64 B/4 KiB/1 MiB, with admission and wake overhead.

Exit gate:

- The checker proves ownership before execution; the runtime validates the
  same transition without becoming the primary safety mechanism.
- Every admitted child has exactly one cleanup/join path.

## P5 - Named CPU mappers and `std.parallel`

The function-value grammar and callback ABI proposals are in
[`docs/implementation/multicore/P4-P8-DECISION-PACKET.md`](docs/implementation/multicore/P4-P8-DECISION-PACKET.md).

Entry criteria:

- P3 and P4 are accepted.
- A grammar ADR ratifies function type syntax and named-function references.
- An API ADR freezes `map`, `try_map`, `join`, option fields, effect bounds and
  error-selection rules.

First slice:

1. Add minimally typed noncapturing function identity to HIR, MIR, interfaces
   and cache fingerprints.
2. Lower callback dispatch through a versioned internal ABI or a compiler
   intrinsic. No unchecked generic function pointer cast.
3. Implement deterministic chunking, bounded admission, ordered output slots
   and work-first nested progress with N=1.
4. Publish output only after every slot is initialized and rooted.
5. Reject forbidden effects, resource capture, non-Share arguments and
   unsupported function shapes with `E8004`/`E8005`.

Required evidence:

- The `parallel_contract_model.rs` chunk planner and ordered-slot tests are
  model evidence for empty, single, uneven, out-of-order and overlapping
  publication cases. They do not satisfy T-P08 or the native checksum tests.
- The same model pins `try_map` failure selection: the first observed
  application error closes admission, cancels outstanding admitted chunks and
  never exposes partial output. Simultaneous runtime errors still require the
  API ADR and native race tests.
- T-P08 empty, single, uneven, nested and saturated maps at N=1 and N > 1.
- Byte-identical sequential reference checksums for P-B1/B2/B6/B7.
- Negative fixtures with exact spans and no executable output.
- P-B9 compiler time and binary-size impact for the function-value surface.

Exit gate:

- No silent sequential fallback.
- One managed pool only; nested joins cannot deadlock at N=1.
- Public syntax is published only after the grammar ADR and doctests exist.

## P6 - Capturing closures, allocation and SIMD readiness

The closure, allocator and SIMD-readiness proposals are in
[`docs/implementation/multicore/P4-P8-DECISION-PACKET.md`](docs/implementation/multicore/P4-P8-DECISION-PACKET.md).

Entry criteria:

- P5 named callbacks are stable.
- P2/P3 provide measured allocation and scheduler baselines.

First slice:

1. Add deterministic closure conversion with an explicit capture descriptor
   and snapshot semantics.
2. Root escaping environments across construction, publication, suspension,
   invocation, cancellation and consumption.
3. Reject affine/native/mutable/effectful captures unless a later ADR approves
   an exact representation.
4. Decide the allocator cache from A-04 evidence. Keep the central path as the
   differential reference; if a cache is not justified, record the exception.
5. Audit reference stores and define an internal scalar/vector MIR contract,
   but do not publish public SIMD or claim auto-vectorization.

Required evidence:

- The `parallel_contract_model.rs` closure-environment test fixes snapshot and
  root-lifecycle expectations for captured immutable values. It is not a
  closure-conversion implementation and does not satisfy C-01-C-05.
- The same model recursively validates nested immutable captures and reports
  the offending path for affine, native, mutable, non-Share, cyclic and
  effectful captures. This remains model evidence only.
- The `operations_contract_model.rs` allocator tests cover cache refill,
  exact accounting, worker flush, freeze flush and explicit OOM. They are
  accounting contracts, not A-01-A-05 runtime evidence.
- C-01-C-05 closure roots, rebinding, forced GC, rejection paths and cache
  invalidation.
- A-01-A-05 allocator accounting, worker exit/restart, pressure, central/cache
  differential and reference-store inventory.
- V-01-V-05 only if a vector kernel is actually implemented.
- P-B5 cache off/on, P-B7 captured environment sizes, P-B10/P-B11 only when
  the corresponding implementation exists.

Exit gate:

- No closure environment or partially initialized output can escape rooting.
- Any optimizer is selected by evidence and remains differential-testable.

## P7 - Adapters, configuration, diagnostics and platforms

The configuration precedence, stats schema and adapter classification proposals
are in [`docs/implementation/multicore/P4-P8-DECISION-PACKET.md`](docs/implementation/multicore/P4-P8-DECISION-PACKET.md).
The complete 54-symbol classification is in
[`docs/implementation/multicore/P7-ADAPTER-CLASSIFICATION.md`](docs/implementation/multicore/P7-ADAPTER-CLASSIFICATION.md).

Entry criteria:

- P3/P4 worker and ownership semantics are stable.
- Relevant M4.3-M4.5 adapters exist on the N=1 reference path.

First slice:

1. Convert the 54-entry adapter inventory into explicit classifications:
   managed-safe, bounded-managed, native-quiescent, affinity-required or
   unsupported under N > 1.
2. Add configuration precedence and validation: project suggestion, operator
   override, effective CPU budget and explicit affinity capability. Unsupported
   affinity requests fail closed.
3. Version the runtime stats schema and separate support status from counters.
4. Add doctor/explain output derived from actual support, not planned features.
5. Add Linux x86_64 CI and ARM64/x86_64 memory-ordering stress.

Required evidence:

- The P7 classification must stay exactly synchronized with
  `docs/22-native-adapter-inventory.md`; run
  `cargo test -p scatto-runtime --test p_ticket_docs`.
- The same gate must match the compiled `ABI_VERSION` in both the inventory and
  classification, so an ABI bump cannot leave P7 documentation stale.
- The `operations_contract_model.rs` configuration and stats tests pin
  precedence, hard caps, unsupported affinity and non-fabricated stats
  support. They do not implement CLI/manifest settings.
- T-P11 blocking/cancel/stale-handle/shutdown adapter cases.
- T-P12 permission and sandbox parity on child workers.
- O-01-O-06 configuration, saturation, watchdog, stats, privacy and overhead.
- P-B4 local HTTP, P-B6 mixed workloads and P-B9 binary/runtime footprint.

Exit gate:

- Unknown or unclassified adapters are explicitly unavailable under N > 1.
- Stats and diagnostics never fabricate zero values for unsupported features.

## P8 - Go bridge and database integration

The bridge and database ownership proposals are in
[`docs/implementation/multicore/P4-P8-DECISION-PACKET.md`](docs/implementation/multicore/P4-P8-DECISION-PACKET.md).
The proposed process/database ownership matrix is in
[`docs/implementation/multicore/P8-PROCESS-DB-OWNERSHIP.md`](docs/implementation/multicore/P8-PROCESS-DB-OWNERSHIP.md).

Entry criteria:

- X3/M6, P5 and P7 are accepted.
- The process bridge and database ownership contracts are ratified.

First slice:

1. Keep Go as a framed process boundary with no shared managed handle.
2. Enforce per-process worker and in-flight request ceilings before payload
   admission.
3. Define cancellation acknowledgement, retry/idempotency, process death and
   resource ownership for SQLite/PostgreSQL/Redis.
4. Expose the supported concurrency only through narrow adapter contracts.

Required evidence:

- T-P14 mixed requests, cancellation, timeout, retry, idempotency and process
  death.
- The `operations_contract_model.rs` bridge lifecycle and SQLite/pool lease
  tests pin one in-flight request, timeout-unknown, process failure, owner
  serialization and exactly-once lease release. They also reject request-ID
  reuse and allow retry after timeout only with an application idempotency key.
  They are model evidence only.
- P-B8 with exact adapter, pool, transaction and locking configuration.
- Negative tests for limits, stale responses and cancellation races.

Exit gate:

- No shared GC handle crosses the process boundary.
- No database parallelism claim exceeds the tested adapter contract.

## Cross-ticket review checklist

Every P2-P8 change review must answer:

- Which task/worker state transition changed, and what proves it is exactly
  once?
- Which root owns each managed value across the new boundary?
- Which lock order applies, and is it debug-asserted?
- Can admission saturate without losing wake, cleanup or terminal progress?
- Does an unsafe block document ownership, synchronization and GC invariants?
- Are positive, negative, stress and native tests present?
- Does the benchmark report unsupported values honestly and include raw data,
  commit, ABI, target and hardware?
- Does any command or document now claim a feature not actually enabled?

## Immediate safe actions

- P2: finalize the registry/STW transition table and lock-order test plan after
  the P1 commit is frozen.
- P3: finalize the deterministic scheduler state model without touching the
  active P1 runtime.
- P4: draft the capability and task-group/channel ADR; do not add syntax.
- P5: draft the function-value grammar and mapper ABI decision packet; do not
  add syntax.
- P6: prepare closure/root and allocator evidence contracts; do not implement
  the cache before A-04 data exists.
- P7: classify the adapter inventory and draft the stats/configuration schema.
- P8: document the process-boundary ownership matrix; implementation remains
  blocked by its upstream gates.
