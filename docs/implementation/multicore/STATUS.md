# Multicore Status Ledger

Status: P0 accepted for staged implementation by owner direction; P1 is in
progress. No N>1 mode is enabled or claimed.

Pinned analysis commit: `e4649405d5b3dc04278b26cc9b1d3c0368d250b9`

P0 integration commit: `15bdf11faf11ba0d20a01ef76f91bc3544159ec4`.

P0 verification commit: `53628a3`.

M4.1 sequential completion commit:
`1caec43bded6819bbcdf850c4685c65a81441eac`.

P1 evidence commits:
`6c8f1ff` (TLS worker context), `6c18ce9` (immutable poll result slot),
`542a82b` (managed-thread affinity), `cc62022` (P1 regression evidence),
`522af00` (bounded runnable queue core), `98ab2ec` (one-poll dispatch),
`f4ca515`/`7aca309` (waiter handoff contracts), `5e2099c` and `a40cc51`
(Q-B1/Q-B3 baseline and poll accounting; Q-B2 parked-wait blocked), and
`54e97d6` (verified async-frame description), with await-boundary
normalization in `fd795c0`, retained waiter handoff in `042d430`, and the
runtime `Yield` contract in `7291ad2`; the synthetic yield microbenchmark is
`6b2e43a`. The resumable await handoff, generated state dispatch and
single-worker queue driver are implemented in `d170d5e` under ABI `0.16.0`.
The per-worker 128-unit/1 ms execution budget is implemented in `db176f1`
under ADR 0044 without an ABI change. Generated async-loop checkpoints are
implemented in `567a29e` under ADR 0045 at ABI `0.17.0`. Cooperative running
cancellation at eligible checkpoints is implemented in `c8e7862` under ADR
0051 at ABI `0.18.0`. Internal monotonic cancellation deadlines for parked and
running tasks are implemented in `44a9718` under ADR 0052 without an ABI
change. Fail-closed native transition quiescence for the current blocking
filesystem and entropy adapters is implemented under ADR 0053. Ordered direct
resource cleanup at cancellation/deadline checkpoints is implemented under ADR
0054. Stable identity and lifecycle state for the single TLS managed worker are
implemented under ADR 0055 without adding a multi-worker registry.
P1 integration commit: `b6cc23d`.

The worktree was dirty when initially analyzed. M4.1 changes were already
present at that point. After owner direction, the P1 Yield slice added the
runtime/ABI changes in `7291ad2` and the benchmark in `6b2e43a`; the
lowering/backend work remains owned by the main agent. No production
N-greater-than-1 path exists.

## Requirement ledger

| MC | Requirement | Status | Evidence / blocker |
|---|---|---|---|
| MC01 | One managed pool, actual M:N, work stealing, no silent fallback | Blocked | No scheduler, worker pool, or valid N-greater-than-1 configuration exists; P0 ADR and P1-P3 required |
| MC02 | Complete roots and worker-safe STW reference | Blocked | Root frames are TLS worker-owned at N=1, but the heap and collection epoch remain process-global; P2 adds rendezvous |
| MC03 | Budgeted resumable checkpoints, fairness, cancellation distinct from GC | Blocked | Bounded queue dispatch, mandatory Pending wake, resumable frames, the per-worker budget, generated async-loop checkpoints, cooperative cancellation, internal deadlines and the public structured `std.task.timeout` combinator exist under ADRs 0041/0042/0044/0045/0051/0052/0060. Fairness and N>1 evidence remain absent |
| MC04 | Worker-local allocation interface; measured cache | Blocked | Allocation is a global mutex path; no worker-local cache or evidence |
| MC05 | Safe immutable capturing closures | Blocked | First-class function values are rejected; no closure representation exists |
| MC06 | SIMD-ready internal MIR and scalar equivalence plan | Blocked | No vector MIR/intrinsic design; Cranelift-specific path needs review |
| MC07 | Collector interface and classified reference stores | Blocked | No store inventory or collector abstraction beyond the current heap implementation |
| MC08 | Explicit worker configuration, limits, affinity diagnostics | Blocked | Manifest has no runtime table; CLI has no worker flag; doctor does not report worker support |
| MC09 | Bounded admission and terminal progress at saturation | Blocked | Queue-full rejection and rollback are tested; scheduler admission accounting and terminal progress remain absent |
| MC10 | Watchdog, starvation metrics, wait diagnostics, profiling | Blocked | No runtime stats, task wait graph, or profiler event schema exists |
| MC11 | Real performance and negative testing | Blocked | Existing B0/B1/W4 evidence is single-worker only; no T-P/P-B multicore measurements exist |

## Ticket ledger

| Ticket | Status | Note |
|---|---|---|
| P0 | Accepted (staged) | Owner directed continuation after the approval gate on 2026-11-28. ADR 0032/0033/0034, the 54-entry-point inventory and the real single-worker baseline are recorded; release wording remains provisional. |
| P1 | In progress | TLS `WorkerContext`, stable local worker identity/lifecycle state, worker-owned LIFO root stack, nested task-context tracking, immutable request-token polling, the N=1 owner-thread assertion, bounded runnable-queue dispatch, verified MIR async-frame metadata, ABI `0.16.0` frame/await handoff, canonical await resume blocks, the waiter/retained-completion protocol, hidden-state dispatch, frame-relative locals, compiler-generated Pending/resume, the ADR 0044 per-worker execution budget, ABI `0.17.0` generated async-loop checkpoints, ADR 0049 N=1 GC-epoch checkpoint observation, ABI `0.18.0` cooperative running cancellation at eligible checkpoints, ADR 0052 internal monotonic cancellation deadlines for parked and running tasks, ADR 0053 fail-closed native transition quiescence for current blocking filesystem/entropy adapters, ADR 0054 ordered direct-resource cleanup at cancellation/deadline checkpoints, ADR 0055 stable TLS identity/lifecycle state, the public structured `std.task.timeout` surface under ADR 0060 / ABI `0.20.0`, and the P1 T-P02 race matrix are implemented. The internal monotonic wake-timer reactor is integrated under ADR 0043. Resumable-frame and queue contracts are in `docs/25-p1-resumable-frame-contract.md` and `docs/24-p1-runnable-queue-contract.md`. Runtime, integration, conformance and CLI tests plus Clippy pass; C ABI probes cover yields, `task_await_into`, one/two awaits, nested aggregates, managed capture under GC stress, checkpoint resume, cancellation, live-resource cleanup, terminal resume rejection, `join2`, `try_join2` and timeout. Q-B1/Q-B3 have a single-worker baseline; Q-B2 has a real timer wake but no scheduler park or external I/O wake. Composite resource cleanup remains open; the P2 worker registry/STW reference exists, but K=2 is test-only and production N>1 is not enabled. |
| P2 | IN PROGRESS (P2a/P2b/P2c integrated) | Registry/STW reference is integrated: stable worker IDs, published roots, stop epochs, serialized collector, watchdog and coalesced concurrent requests. Commit `20f310c` adds three-OS-worker P2c epoch-progress and abort-without-sweep tests (100 fixed-seed repetitions each); K=3 is test-only. PR #15 adds one source-level native filesystem read/GC rendezvous case for T-P05. Production still permits one managed worker. The global allocation mutex remains the P2 reference; T-P04/T-P06/T-P13 and the rest of T-P05 remain open. |
| P3 | IN PROGRESS (P3a/P3b/P3c integrated) | P3a queue primitives/benchmark and P3b test-only TaskTable wiring/park gate are integrated. P3c adds a test-only worker loop with two real OS threads, per-worker active stacks, timer wake, cancellation, GC rendezvous and actual test-worker exit transfer coverage. PRs #14 and #21 add nonblocking T-P01 barrier-equivalent coverage at N=1 and N=4, complementing the existing N=2 case. PR #26 adds repeated single-task park/wake/steal cycles. Production uses FIFO with one managed worker. The full T-P03 interleaving matrix, repeated P-B0/P-B6 measurement protocols and production worker-pool gates remain open. |
| P4 | Blocked; decisions and model ready | Depends on P3 plus capability, task-group/channel and grammar ADRs. Diagnostic mapping is fixed to ADR 0034 (`E8001`-`E8005`); no syntax is enabled. `parallel_contract_model.rs` covers ownership, capability invariants and exact-once pending-send resolution for wake, close and cancellation. |
| P5 | Blocked; decisions and model ready | Depends on P3/P4 plus the function-value grammar, mapper ABI and exact `std.parallel` API ADR. Chunk planning, ordered publication, first-observed error selection and no-partial-output rules are executable contract tests only. |
| P6 | Blocked; contract models ready | Depends on P5 and measured P2/P3 contention. Recursive immutable capture validation, rejection paths, closure snapshot/root and allocator accounting contracts are executable; worker-local allocation remains gated by A-04 evidence and SIMD readiness is design-only. |
| P7 | Blocked; contracts ready | Depends on P3/P4 and M4.3-M4.5 platform work. The 89-symbol adapter classification is in `docs/implementation/multicore/P7-ADAPTER-CLASSIFICATION.md`; symbol coverage and ABI-version alignment are machine-checked, and configuration/stats contracts are executable. Runtime enablement remains blocked. |
| P8 | Blocked; contracts ready | Depends on X3/M6 plus P5/P7. The process/database ownership matrix is in `docs/implementation/multicore/P8-PROCESS-DB-OWNERSHIP.md`; duplicate request-ID rejection, timeout unknown-outcome, idempotent retry and bridge/lease contracts are executable. Implementation remains blocked. |

The detailed entry gates, first slices and required evidence for P2-P8 are in
`docs/implementation/multicore/TICKET-READINESS.md`. A "design ready" status is not an implementation or
availability claim.

## Critical issues

| Issue | Severity | Owner / resolution |
|---|---|---|
| Poll protocol distinguishes internal `Yield`, `Pending` and scheduler `Waiting`; checkpoint order is root publication, GC epoch/rendezvous, cancellation/deadline, budget, then reschedule publication | Resolved in ADR 0033 pending owner review | ADR 0033 defines the protocol; executable MC03 tests remain P3 |
| Root frames and heap state are global | Critical for MC02 | P1 now uses a TLS root stack at N=1; the heap and epoch remain global until P2 |
| Current P1 `WorkerContext` is a single global `Mutex`, not TLS/registered-per-worker | Resolved for the N=1 slice | `WorkerContext` is now TLS with a stable local identity under ADR 0055; the P2 registry remains open |
| TLS does not enforce one managed thread | Resolved for P1 N=1 | The first managed heap, root or task operation claims an immutable process-global owner. Integration tests prove helper-thread GC, root pop and task await exit 70 before touching managed state. |
| Resumable and checkpoint entry points could bypass owner-thread rejection | Resolved for P1 N=1 | Thread-affinity tests cover `task_await_into` and `task_checkpoint`; both exit 70 with the deterministic foreign-thread diagnostic before parent or dispatch lookup. |
| Resource cleanup could be bypassed by nesting a resource in an aggregate | Resolved under ADR 0068 | Type tests reject `ReadFile` in record fields and generic arguments with `E4003`. ADR 0068 (owner-approved 2026-11-29, commit `96f7d9a`) rejects affine resource values live at an eligible checkpoint: ordinary direct resources or `Result<ReadFile, FsError>` remain `E4002` across `await` and async loop checkpoints, while `using` at an async loop header is closed by ADR 0054. Accepted ADR 0093/D131 adds one narrow exception: a direct `HttpSession` owned by the active task may cross `await` because the runtime records and closes it on task completion, cancellation or task removal; it does not enable other resource types or aggregates. |
| The new `Response` resource kind has no reviewed close path | Guard landed; per-kind close symbol pending (P1/P7, M4.3a) | S1a (`88e4d6c`) adds `ResourceKind::Response` as an 8-byte opaque handle, and `is_direct_resource` admits it for `using`. The MIR verifier accepts any `TypeKind::Resource(_)` for `ResourceClose`, and the Cranelift backend always calls `scatto_rt_fs_close_read`, which decodes the handle against the ReadFile table. A `using` binding of `Response` - or ADR 0054 checkpoint cleanup on one - would close a foreign handle. Not reachable yet: S1b (`3a5d31d`) recognises the builtins but stops them in MIR with "not yet executable". The fail-closed closable-kind guard landed in `af09400`: only `ReadFile` is closable (`is_closable_resource`), `using` on any other resource kind is `E4003` and MIR `ResourceClose` on a non-closable resource fails verification. Remaining for the reactor slice: a per-kind close symbol. ADR 0068 coverage of `Result<Response, HttpError>` is automatic. |
| `PollRequest` output is still a native stack destination | Resolved for source suspension | The legacy root `task_await` still copies into the root caller's native frame by design. `task_await_into` stores only a descriptor-validated parent-frame offset and result size; internal child polls use no caller-stack destination. |
| No waiter edge or retained terminal result for resumable await | Resolved | ADR 0039 adds one generation-checked waiter edge, retained `Complete` payload, one-wake handoff, consume-once and rejection of self/multiple/cyclic waiters. ADR 0042 connects it to compiler-generated Pending/resume. |
| Queue Yield exists; multi-task scheduling remains absent | Resolved for N=1 | Bounded FIFO, coalescing, queue-full rollback, queued cancellation, single-worker multi-task dispatch and generated async-loop budget checkpoints are implemented. A parked parent's child is dispatched through the same queue. |
| No per-worker budget or reusable charge operation | Resolved for the runtime state and generated async loops | ADR 0044 installs a 128-unit/1 ms budget at each dispatch, preserves it across self-wakes and `Yield`, samples time every 16 units and requeues a yielded task transactionally. ADR 0045 consumes that budget at empty async-loop checkpoints and resumes exactly before the condition. |
| Resumable frame payload/root descriptor exists; executable resume does not | Resolved for the first slice | ADR 0036/0037 add verified frame metadata and exact frame descriptors. ADR 0038 normalizes resume blocks. ADR 0042 compiles async bodies as state-dispatched polls with frame-relative locals, exact resume and Pending suspension. |
| Recursive await on the caller's native stack | Resolved for compiler-generated await | The generated path uses `task_await_into`; the legacy root driver remains only for process entry and other synchronous root callers. |
| Generated polls execute the body to Ready | Resolved | Generated async polls inspect the hidden state, start at the exact resume block and return Pending/Yield/Ready. M4.1 remains explicitly sequential under ADR 0035. |
| No Transfer/Share, channels, or suspension eligibility | High for MC09/P4 | P4 capability, group and channel contracts |
| Function values and capturing closures are absent | High for MC05/P5-P6 | Grammar ADR, then named mapper, then closure conversion |
| No runtime configuration, stats schema, or watchdog | High for MC08/MC10 | P1 resolver, P3 basic metrics, P7 operational schema |
| Adapter inventory is documented but not executable-tested under N>1 | High for P7 | P7 per-symbol affinity, quiescence, cancellation and denial tests |

## Baseline evidence

Command:

```sh
./scripts/cargo test -p scatto-runtime -p scatto-mir -p scatto-conformance \
  --locked --offline
```

Result: pass.

- `scatto-conformance`: 8 library, 2 HIR, 2 native MIR, 1 native spike, 3
  parse, and 2 type tests passed.
- `scatto-mir`: 4 layout, 7 M2.1, 3 M2.2, 2 M3.2, and 24 MIR tests passed.
- `scatto-runtime`: 55 passed and 9 ignored.
- Doc tests: no failures.

This is a correctness baseline only. No timing in this ledger is a multicore
performance claim.

Adapter inventory coverage check: all 89 `scatto_rt_*` symbols referenced by
`crates/scatto-abi/src/lib.rs` are represented in
`docs/22-native-adapter-inventory.md`; no extra runtime symbol is claimed by
the inventory.

## P-ticket model evidence

The following P-ticket and affinity suites were run from `main`:

```sh
cargo test -p scatto-runtime \
  --test multicore_model \
  --test parallel_contract_model \
  --test operations_contract_model \
  --test p_ticket_docs \
  --test thread_affinity
```

Result: 62 tests passed (`27 + 17 + 10 + 3 + 5 affinity`), 0 failed. The model covers P2/P3
worker/epoch/task state, 256 seeded task and 256 seeded worker/epoch
interleavings, the 128-unit budget contract, bounded local deque/injector
fallback, finite-probe stealing, P4 group/capability/MPSC
contracts, P5 chunking/ordered output, P6 closure/allocator contracts, P7
configuration/stats contracts, P8 bridge/DB ownership and the 89-symbol P7
classification. The P2 model also checks a frozen external-root graph through
a task frame to a retained result and rejects a root published after the
freeze. This is not T-P runtime evidence and does not enable N > 1.

The full workspace suite and lint gate also passed:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

Independent review at `b731fb9`:

- `./scripts/cargo test -p scatto-runtime -p scatto-mir -p scatto-conformance
  --locked --offline` exits 0; `scatto-runtime` reports 66 passed and 10
  ignored, matching this ledger.
- Code inspection confirms the claims behind the P1 "resolved" rows: a
  process-global `MANAGED_THREAD` owner claim in `worker.rs`, thread-local
  worker and task-context state, TLS root frames, queue coalescing for
  `Running`/`Runnable`/`Waiting`, and `dequeue_next` refusing invalid queued
  state.
- The frame A/B evidence was cross-checked against `d380c9c`: round 1 raw JSON
  reproduces the committed summary table exactly. Round 2 is recorded
  separately as `*-r2.json` instead of overwriting it.
- Open P1 items are enumerated in
  `docs/implementation/multicore/INTEGRATION-PLAN.md` under "P1 next-slice review gate".

Recorded compliance gap: the plan requires at least 100 seeded randomized
iterations for any change touching task frame layout. `d380c9c` touched the
frame layout and descriptor but added only deterministic layout and
interposer tests. The waiter/terminal-retention slice closes the gap with
`seeded_waiter_frame_state_registration_and_wake_are_deterministic`, which
runs 256 fixed-seed cases over frame state, waiter registration, retained
completion, one wake and consume-once behavior.

Independent review of `fd795c0` (await boundary normalization):

- `./scripts/cargo test -p scatto-mir -p scatto-conformance -p scatto-runtime
  --locked --offline` exits 0. `scatto-mir` now runs 26 tests (25 before),
  and runtime still reports 66 passed and 10 ignored.
- The prefix rule is not tautological. `describe` always writes
  `instruction: 0`, so `verifier_rejects_replayed_instructions_and_multiple_awaits_in_a_resume_block`
  injects a `Const` before the resume prefix and asserts the exact error
  `async resume block must begin with a task reload and await`. A second case
  injects a duplicate `TaskAwait`.
- The verified prefix is one `LoadLocal` of the frame-backed handle followed
  by the `TaskAwait` that consumes that same value, which matches the
  block-local value model instead of the stricter "await first" wording used
  earlier in this ledger.
- `benches/raw/p1-await-boundary-quick.md` now records compiler ABI `0.14.0`,
  path and byte size through the `ca27948` harness change instead of relying
  on the harness revision. The quick build case is 106.836 ms against the
  99.604 ms P0 baseline, about +7% on 5 samples: inside the 10% gate but not
  a substitute for a full-profile A/B before any release wording.

Independent review of `042d430` (retained waiter handoff):

- The full-profile A/B was recomputed from the raw JSON and matches the
  summary: `w0-check` -1.56%, `w0-run` +0.09%, `w1-10k-check` -0.06%,
  `w1-10k-build` -4.17%, 20 samples per side, all inside the 10% gate. The
  earlier +15% `w0-run` quick outlier was noise from five samples.
- `seeded_waiter_frame_state_registration_and_wake_are_deterministic` exists
  in `task.rs` and runs 256 fixed-seed iterations, closing the randomized
  fixture gap recorded above.
- Both defects were fixed in `3c6245a`. `retain_completion` now reserves the
  wake before mutating and returns `QueueFull` with the waiter edge intact, and
  `poll_running` treats that case as a fail-closed runtime failure instead of
  removing the child. `attach_waiter` rejects any child on the `active` poll
  stack as a cycle. New tests:
  `retained_completion_with_full_queue_leaves_the_waiter_edge_intact` and
  `attach_waiter_rejects_an_ancestor_on_the_active_stack`.
  `2db45f8` adds the seeded randomized coverage that the scheduler-state rule
  requires: `seeded_saturated_completion_never_mutates_waiter_state` runs 128
  fixed-seed iterations across capacities 1-4 and asserts the invariant in
  both the saturated and the successful branch, with a guard that fails if
  either branch is never generated. Runtime tests report 73 passed and 10
  ignored, Clippy is clean.

P0 focused verification (after the diagnostic reservation and inventory
update):

```text
./scripts/cargo test -q -p scatto-diagnostics --locked --offline
5 passed, 0 failed

./scripts/cargo test -q -p scatto-abi --locked --offline
2 passed, 0 failed; runtime symbol inventory matches docs/22

./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked --offline
exit 0; all workspace test binaries passed
```

P0 quick benchmark baseline (release compiler, five samples, current dirty
commit):

| Case | Status | Median ms | p95 ms | Peak RSS MiB |
|---|---|---:|---:|---:|
| `w0-check` | ok | 6.430 | 6.881 | 3.8 |
| `w0-run` | ok | 6.425 | 6.473 | 1.6 |
| `w1-10k-check` | ok | 23.559 | 24.254 | 24.5 |
| `w1-10k-build` | ok | 99.604 | 117.669 | 45.5 |

Raw and generated evidence:
`benches/raw/multicore-p0-baseline.json` and
`benches/raw/multicore-p0-baseline.md`. These numbers are a single-worker
regression baseline, not a parallel-speedup result.

P1 partial slice: TLS N=1 `WorkerContext` with stable local identity/lifecycle
state, worker-owned LIFO root frames, collector snapshot from the worker,
nested current-task
tracking around poll callbacks, and a private `poll_running` dispatch boundary
with one validated, task-bound result request token. A bounded FIFO queue core,
coalescing, queue-full rollback, queued cancellation and one-poll dispatch are
implemented. A process-global owner-thread claim rejects helper-thread GC, root
and task operations. Runtime library tests pass (70 passed, 10 ignored), the
strict affinity integration suite passes (3 passed, 3 ignored),
conformance and the 52-case CLI suite pass, and
`cargo clippy -p scatto-runtime --all-targets -- -D warnings` passes. This is
not a complete P1: ADR 0038 normalizes each await into a distinct replay-safe
resume block, and ADR 0039 supplies the runtime waiter edge, retained result,
single wake and subtree cancellation used by nested await. Hidden-state
dispatch, compiler-generated executable resume, Yield, multi-task scheduling
and the native transition protocol were open at that checkpoint; later ADR
0045/0049 supply Yield checkpoints and N=1 GC-epoch observation. No N>1 mode is
exposed.

ADR 0038 quick B0/B1 regression at `287e012-dirty`, compared with
`benches/raw/p1-thread-affinity-quick.json`: `w0-check` -0.96%, `w0-run`
-13.87%, `w1-10k-check` -2.84%, `w1-10k-build` +5.49%. All four cases are
within the provisional 10% single-worker gate. Raw and rendered evidence:
`benches/raw/p1-await-boundary-quick.json` and `.md`. These are five-sample
quick measurements, not a release baseline or multicore speedup claim.

ADR 0039 full-profile B0/B1 A/B used a temporary SSD worktree at baseline
`c01900b` and the candidate worktree, 20 samples per case. Median deltas were
`w0-check` -1.46%, `w0-run` -0.14%,
`w1-10k-check` +0.04% and `w1-10k-build` -3.25%, all within the provisional
10% gate. A preceding five-sample quick run showed a `w0-run` outlier
(+15.17%); the full-profile median does not reproduce it, so the quick result
is retained as raw evidence but is not used for a performance claim. Files:
`benches/raw/p1-waiter-{baseline,handoff}-full.{json,md}` and
`benches/raw/p1-waiter-handoff-quick.json`.

Current ADR 0039 release checks: native MIR 3/3 and the targeted async CLI
case 1/1 passed with `--release --locked --offline`.

Q-B1 and Q-B3 timing evidence was recorded on 2026-11-28 with the release test
profile, three warmup batches and 20 samples. The benchmark covers enqueue,
dequeue and wake at 1/1,000/10,000 tasks and ready-task await at the same
sizes. Queue high-water reached 1, 1,000 and 10,000 with 32, 8,192 and 131,072
bytes of observed `VecDeque` storage. The `pending-wake-requeue` case records
immediate wake/requeue overhead; it is not Q-B2. Q-B2 parked-wait CPU is
blocked until P2/P3 provides a real scheduler park and external wake source.
The CSV poll column records per-sample counts including batch iterations.
Reviewed evidence:
`benches/baselines/aarch64-apple-darwin/p1/p1-queue-bench.md`; raw first and
repeat runs are under `benches/raw/`.

P1 thread-affinity quick regression smoke on commit `542a82b`:

| Case | P0 median ms | P1 median ms | Delta |
|---|---:|---:|---:|
| `w0-check` | 6.430 | 6.567 | +2.13% |
| `w0-run` | 6.425 | 6.652 | +3.54% |
| `w1-10k-check` | 23.559 | 25.057 | +6.36% |
| `w1-10k-build` | 99.604 | 101.275 | +1.68% |

Raw and generated evidence:
`benches/raw/p1-thread-affinity-quick.json` and
`benches/raw/p1-thread-affinity-quick.md`. These are five-sample quick
measurements on the reference host, within the provisional 10% single-worker
regression gate. They are not an isolated claim-overhead measurement and not a
multicore benchmark; the dedicated managed hot-path microcase remains P1 work.

The ABI `0.14.0` full-frame activation A/B used the same four B0/B1 cases in
two full profiles with reversed order and 20 samples per run, twice: a
pre-commit round recorded in `d380c9c` and a post-commit confirmation round.
Pooled 40-sample median deltas versus `fe4ee75` (prior ABI `0.13.0`, sha256
`046fcca7...`, versus ABI `0.14.0`, sha256 `d064326b...`) were -0.70%/+0.16%
for `w0-check`, +1.33%/+0.07% for `w0-run`, +3.43%/-10.77% for
`w1-10k-check` and +0.59%/+2.44% for `w1-10k-build`. The compile-speed case
stays within +2.5% in both rounds; the check case is noise-dominated and must
not drive fine-grained decisions. Everything stays within the one-sided
provisional 10% regression gate. Evidence:
`benches/raw/p1-frame-activation-full.md` and the eight raw JSON reports
beside it. This remains a regression check, not a release baseline or
parallel-speedup claim.

## P1 resumable await evidence

Implementation commit `d170d5e` under ADR 0042 and runtime ABI `0.16.0`:

- Async MIR functions compile as state-dispatched poll bodies. `TaskAwait`
  records a frame-local destination; the verifier checks its type and the
  generated poll stores the exact resume state before returning Pending.
- `scatto_rt_task_await_into` validates the destination against the parent
  frame descriptor, attaches the existing waiter edge, retains a completed
  child and copies the result into the parent frame exactly once.
- The single-worker driver dispatches any queued child while the root is
  parked; non-root polls use an internal request with no caller-stack pointer.
- Native conformance covers one await, two awaits, aggregate and nested
  aggregate results, a managed local across await under `SCATTO_GC_STRESS=1`,
  terminal resume rejection, and the C ABI handoff.
- `cargo test --workspace --locked`, conformance tests, fmt and workspace
  Clippy all exit 0. Runtime: 81 passed, 10 ignored. CLI: 53 passed.
  Conformance integration suite: 21 passed, 1 ignored.

This is still N=1. Native-boundary quiescence, public arbitrary-scope APIs, a
real GC rendezvous and N>1 remain open. `std.task.timeout` later lands under
ADR 0060; generated async-loop checkpoints and N=1 GC-epoch observation are
recorded in the next sections.

### P1 resource-containment negative evidence

- `resources_cannot_be_stored_in_user_aggregates` checks that a `ReadFile`
  field is rejected with `E4003`.
- `resources_cannot_be_used_as_generic_arguments_or_nested_payloads` checks
  that `Box<ReadFile>` cannot be constructed or returned as a resource escape.
- Both pass on the current checker without a semantic or ABI change. A future
  composite-resource ADR must replace these expectations deliberately.

### P1 resource-liveness evidence (ADR 0068, implemented)

- Gap found on 2026-11-29: `let file = fs.open("data.txt")?` and
  `let pending = fs.open("data.txt")` were accepted while live across an async
  `while` header and `await`, and the checkpoint cleanup list
  (`active_using_locals` in `crates/scatto-mir/src/lower.rs`) contains only
  `using` locals, so a cancelled frame leaked the handle until process exit.
- Owner accepted Option 1 on 2026-11-29; commit `96f7d9a` extends the
  suspension rejection to ordinary and composite resources and adds the async
  loop-header check. `using` at an async loop header stays accepted and covered
  by ADR 0054; `using` across `await` keeps its `E4002`.
- Evidence: `crates/scatto-types` green with six new `m4_1` tests;
  `scatto-mir`, `scatto-conformance` and `scatto-cli` suites green; fmt and
  `clippy -p scatto-types -D warnings` clean.
- End-to-end re-run with the rebuilt CLI: the direct and composite probes are
  now rejected with `E4002`; the `using` control still checks clean.

## P1 worker execution-budget evidence

Implementation commit `db176f1` under ADR 0044; no ABI change:

- `WorkerContext` carries a 128-unit budget, a 1 ms monotonic anchor and a
  sticky reschedule flag. `begin_dispatch` resets it; self-wakes and `Yield`
  completion do not.
- The private charge path samples `Instant` every 16 units, reuses a TLS
  managed-thread fast path, and fails closed outside a dispatch or on a foreign
  thread.
- `Yield` requeue validates capacity before mutation. Queue exhaustion leaves a
  task neither `Complete` nor `Cancelled`; waiter and retained-result state is
  preserved across a yielding child.
- Runtime tests: 89 passed, 0 failed, 12 ignored. Workspace tests, fmt and
  Clippy exit 0.
- Three release budget runs: median-of-medians 3.865 ns/unit and
  258,738,488 units/s; the C `Yield` harness rerun is recorded separately.
  Native-boundary quiescence, a real GC rendezvous and N>1 remain open; N=1
  checkpoint GC-epoch observation is added under ADR 0049.

## P1 generated budget-checkpoint evidence

Implementation commit `567a29e` under ADR 0045 and runtime ABI `0.17.0`:

- Each eligible async `while` loop lowers to an empty checkpoint block before
  its condition. Initial entry, the backedge and `continue` target it.
- The initial slice skipped a loop entered with a live `using` resource until
  the cleanup policy was reviewed. ADR 0054 later makes it checkpoint-eligible
  and records ordered direct-resource cleanup.
- Codegen calls `scatto_rt_task_checkpoint`, stores the deterministic resume
  state, writes `resume_reason = 2` and returns `Yield` on budget exhaustion.
- The runtime entry point charges one unit through ADR 0044's private budget
  and fails closed outside a dispatched managed task.
- MIR tests cover exact placement, frame resume metadata, `using` cleanup and
  negative verifier cases.
- A C interposer forces one generated yield and checks the saved state,
  resume reason, exact resume and backedge checkpoint. The `budget-loop` native
  conformance case executes 300 iterations through the real runtime.
- Runtime: 91 passed, 13 ignored. CLI: 54 passed. Conformance: 22 passed,
  1 ignored. Workspace tests, fmt, Clippy and the release build exit 0.

## P1 scheduler race audit

Implementation commit `c67a207`:

- Fixed `task_cancel` to report status `2` for a `Running` task before
  considering its waiter ownership. The previous order returned invalid for a
  running awaited child.
- Added `cancelling_a_running_awaited_child_reports_running`: the cancellation
  request does not mutate state, the ready completion wakes the parent, and a
  later cancellation is invalid.
- Added `wake_during_yield_is_absorbed_by_the_single_requeue`: a wake during a
  yielding poll does not create a second queue slot, and repeated wake attempts
  while queued coalesce.
- Extended terminal wake coverage to both `Complete` and `Cancelled`, and
  checked that cancel removes a queued wake source.
- Current evidence: runtime 93 passed/13 ignored, CLI 54 passed, conformance
  22 passed/1 ignored; workspace, fmt and Clippy exit 0.

This closes the P1 portion of T-P02. ADR 0051 now delivers cooperative
cancellation of Running or Waiting tasks at eligible checkpoints. Deadline
delivery, native-boundary quiescence and N>1 remain open.

## P1 checkpoint GC-epoch evidence

Implementation commit `559a8e0`; ADR 0049, runtime ABI remains `0.17.0`:

- A process-global monotonic `GC_EPOCH` advances at the start of every managed
  collection.
- `WorkerContext` records the epoch at each new dispatch. The generated
  `scatto_rt_task_checkpoint` call observes the current epoch before charging
  its existing work unit and returning the unchanged `0|1` continue/yield
  result.
- The checkpoint remains a forced-link safepoint only for N=1. It does not
  stop a concurrent collector, deliver cancellation, route affine cleanup or
  claim native-boundary quiescence.
- `checkpoint_observes_collection_epoch_without_resetting_budget` forces a real
  `scatto_rt_gc_collect`, verifies the next checkpoint sees the new epoch,
  charges exactly one unit and preserves the budget. A second dispatch records
  the newest epoch.
- `checkpoint_without_dispatch_is_rejected` exits 70 before mutating managed
  state outside a dispatch.
- Targeted runtime checkpoint tests: 3 passed, 1 ignored child-process test.
- GitHub Actions Linux x86_64 run `46170585861` passed for commit `919e322`,
  including serial runtime tests, all-target workspace tests, native
  conformance and the release build.

## P1 checkpoint cancellation evidence

Implementation commit `c8e7862`; ADR 0051, runtime ABI `0.18.0`:

- `TaskRecord` carries a sticky `cancel_requested` flag. Cancelling a running
  or active task records the request and preserves the existing return `2`.
- `scatto_rt_task_checkpoint` observes the GC epoch, checks cancellation, then
  charges the budget only when no request is pending. Results are `0`
  continue, `1` yield and `2` cancel.
- Generated code stores `state = u32::MAX`, records `resume_reason = 3` and
  returns `TASK_STATUS_CANCELLED = 5`. The runtime verifies the request, marks
  the task `Cancelled` and removes it after the poll callback returns.
- Completion wins over a late cancellation request. Deadline delivery and
  cleanup across live `using` resources are not implemented by this slice;
  ADR 0052 and ADR 0054 add them later.
- Runtime test `checkpoint_delivers_running_cancellation_and_consumes_the_task`
  covers request, checkpoint result, terminal removal and `task_await` result
  `2`.
- Native conformance
  `async_checkpoint_cancellation_returns_the_terminal_status` forces result
  `2` in real generated loop code and checks status `5`, state `u32::MAX` and
  reason `3`.
- Targeted runtime suite: 97 passed, 14 ignored; native checkpoint probes:
  2 passed; Clippy all targets passed.

## P1 await ownership cleanup evidence

Integrated into `main` at `364d42e` on top of A03. Final rebased implementation
commits are `35553e4`, `621c336`, `f4e3aa0`, `40e6b25` and `7a0b5fc`; the
contract clarification follows in `bb99a8e`.

- Cancelling a `Runnable` parent after a child has become retained `Complete`
  releases both records. A child handle can no longer survive without the
  parent edge that would consume it.
- A `Ready` task with no structured waiter is consumed instead of remaining
  `Complete` without a consumer.
- A lost wake or pre-resume failure releases the complete await-owned subtree,
  including a child that is still `Waiting`.
- The ownership walk is iterative, so cleanup depth is bounded by the task
  table limit rather than the native stack.
- Regression tests:
  `cancelling_a_runnable_parent_releases_the_retained_child`,
  `internal_ready_without_a_waiter_is_consumed`,
  `lost_wake_releases_the_full_waiting_subtree` and
  `deep_await_ownership_chain_is_removed_iteratively`.
- Release microbenchmark: depth 1/64/512/8192 measured 42/1000/7875/132042 ns
  median removal time, or 15.4-16.1 ns marginal cost per owned task. Raw
  evidence is in `benches/raw/p1-await-cleanup-microbench.md`.
- Runtime suite on the isolated branch: 109 passed, 19 ignored; release
  workspace Clippy, conformance and all-target workspace tests are green.

This slice does not change live `using` cleanup, worker registration, a
multi-worker GC rendezvous or N>1 availability; the public `std.task.timeout`
surface later lands under ADR 0060.

## P1 cancellation contract clarification

`docs/24-p1-runnable-queue-contract.md` now matches ADR 0039, ADR 0051 and the
runtime tests:

- pre-start `New`/`Runnable` cancellation removes the task directly;
- a non-active `Waiting` subtree is removed with its queued entries exactly
  once;
- `Running` or active work records a sticky request and returns status `2`;
- a `Waiting` handle with an external waiter is rejected because P1 has no
  transitive cancellation protocol.

The executable evidence remains
`cancelling_a_waiting_parent_removes_the_waiter_subtree_once`,
`cancelling_a_running_awaited_child_reports_running` and the checkpoint
cancellation tests. No runtime behavior changed in this documentation fix.

## P1 internal deadline evidence

Implementation commit `44a9718`; ADR 0052, runtime ABI remains `0.18.0`:

- `TaskRecord` carries a cancellation deadline separate from its wake timer.
  Re-arming replaces the previous deadline and task removal discards both timer
  entries.
- The bounded timer map distinguishes wake and cancellation deadlines. A due
  deadline sets the sticky cancellation request; `Waiting` work is enqueued
  through the normal bounded wake path, `Runnable` work remains queued and
  `Running` work observes the request at its next eligible checkpoint.
- Queue saturation restores the due deadline entry. `task_await` searches the
  `waiting_on` chain for the earliest timer or deadline and sleeps until that
  monotonic instant without holding the task-table lock.
- Deadline delivery reuses checkpoint result `2`, terminal poll status `5` and
  resume reason `3`. Completion wins if it returns `Ready` before the next
  checkpoint.
- Tests cover parked deadline wake/resume, running checkpoint cancellation,
  completion-wins, replacement/removal and queue-saturation rollback.
- Release microbenchmark: 16.016 ns/checkpoint without a deadline and 25.497
  ns/checkpoint with a future deadline armed, about 9.481 ns/checkpoint
  overhead on the reference host. Raw evidence:
  `benches/raw/p1-checkpoint-deadline-microbench.md`.
- Runtime suite: 101 passed, 15 ignored. Native checkpoint probes: 2 passed.
  Workspace tests, formatter and Clippy exited 0.

## P1 native transition evidence

Implementation commit `26fe18a`; ADR 0053, runtime ABI remains `0.18.0`:

- A non-`Send` TLS guard marks the managed owner native-quiescent. Managed
  allocation, GC, root mutation and task/runtime entry fail closed with exit
  70 while it is active; exit refreshes the observed GC epoch.
- `fs_open`, whole-file/read-chunk reads, atomic writes and secure random use
  the guard. Managed paths and write payloads are copied before entry, and
  managed result allocation occurs only after exit.
- `fs_read_chunk` still holds the native read-file table lock during I/O.
  P7 must move it to an owned blocking/completion path before N>1.
- Tests cover re-entry rejection in a child process, epoch refresh, managed
  access restoration, and transition accounting through filesystem and entropy
  adapters.
- Release microbenchmark: 6.205 ns per enter/exit transition. Raw evidence:
  `benches/raw/p1-native-transition-microbench.md`.
- Runtime suite: 103 passed, 17 ignored. Native checkpoint probes: 2 passed.
  Workspace tests, formatter and Clippy exited 0.

## P1 cancellation cleanup evidence

Implementation commit `635dac4`; ADR 0054, runtime ABI remains `0.18.0`:

- `Terminator::Checkpoint` now carries an ordered direct-resource cleanup
  list. Lowering records active `using` bindings in reverse lexical order
  across nested scopes.
- The verifier rejects missing, duplicate, uninitialized and non-resource
  cleanup entries. Checkpoint blocks remain empty.
- Generated cancellation and deadline paths close each listed resource before
  writing the terminal resume state. Budget `Yield` leaves resources open for
  resume.
- MIR tests cover the previously skipped loop, same-scope and nested-scope
  ordering, and all negative cleanup forms.
- `async_checkpoint_cancellation_closes_live_resources_once` runs a natively
  generated child poll, forces checkpoint cancellation, and checks exactly one
  close, the close occurring before the terminal state, state `u32::MAX`,
  reason `3`, one checkpoint and terminal status `5`.
- Verification: workspace all-target tests passed; runtime serial reported 103
  passed and 17 ignored; `scatto-conformance` native MIR reported 8 passed and
  1 ignored; formatter and full-workspace Clippy exited 0.

## P1 worker identity and state evidence

Implementation commit `88b0a10`; ADR 0055, runtime ABI remains `0.18.0`:

- The first successful managed owner claim assigns a nonzero stable `u64`
  identity to the TLS `WorkerContext`; repeated calls and native transitions
  retain it.
- The local lifecycle is `Starting`, `Managed` or `NativeQuiescent`. Native
  entry/exit validates the expected state after owner, reentry and non-`Send`
  guard checks.
- The P2 multi-worker registry is not implemented. No helper thread can acquire
  the identity, no roots are enumerated from a registry and N>1 remains
  disabled.
- Verification: workspace all-target tests passed; runtime serial reported 105
  passed and 17 ignored; `scatto-conformance` native MIR reported 8 passed and
  1 ignored; formatter and full-workspace Clippy exited 0.

## P1 managed-runtime fast-path benchmark

Implementation commit `d005158`. The release microbenchmark covers
already-claimed owner validation, a balanced non-empty root frame, managed
String access and five-byte managed String allocation:

| Operation | Median ns/op |
|---|---:|
| Baseline function | 0.332 |
| Managed-thread claim fast path | 2.252 |
| Root push plus pop | 7.161 |
| Managed String length | 32.440 |
| Managed String allocation | 28.825 |

Three consecutive runs of the same release executable were stable. Forced
collection is outside the timed allocation interval and the sample stays below
the collection threshold. Raw commands, executable SHA-256, environment and
all observations are in `benches/raw/p1-runtime-fastpath-microbench.md`. This
is not an N>1, application-throughput or GC-pause claim.

## P1 integration verification

The six P1 commits were merged into `main` at `b6cc23d`; the N=1 limitation
and all open gates remain unchanged. On the merged tree:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked
exit 0

./scripts/cargo test -p scatto-runtime --lib --locked -- --test-threads=1
103 passed, 0 failed, 17 ignored

./scripts/cargo test -p scatto-conformance --locked
exit 0; native MIR 7 passed, 1 ignored
```

## Integrated revision-1.0 files

- `AGENTS.md` (root link to the multicore authority)
- `docs/implementation/multicore/AGENTS.md`
- `docs/implementation/multicore/README.md`
- `docs/extensions/27-multicore-adr.md`
- `docs/extensions/28-scheduler.md`
- `docs/extensions/29-multicore-gc.md`
- `docs/extensions/30-parallel-api.md`
- `docs/extensions/31-integrations.md`
- `docs/extensions/32-multicore-benchmarks.md`
- `docs/extensions/33-multicore-roadmap.md`
- `docs/extensions/34-multicore-references.md`
- `docs/extensions/35-fairness-preemption.md`
- `docs/extensions/36-allocation-gc-evolution.md`
- `docs/extensions/37-parallel-closures-simd.md`
- `docs/extensions/38-operations-backpressure.md`
- `docs/extensions/39-final-gates.md`
- `examples/extensions/multicore-recipes.md`

Byte-identity check at `384108a`: all 16 files above hash-match their originals
under `/Volumes/SSD/Codex/scatto/scatto-multicore-final/`. `AGENTS.md` in the
repository root points at `docs/implementation/multicore/AGENTS.md` as the multicore authority, so
the staged integration did not alter or reword any supplied specification.

## Open decisions

1. D010 shared-heap multi-worker collector amendment: accepted for staged
   implementation by owner direction; `adr/0032-d010-shared-heap-multicore-collector.md`
   remains provisional for release wording.
2. D013 first-class managed M:N scheduler amendment: accepted for staged
   implementation by owner direction; `adr/0033-d013-managed-mn-scheduler.md`
   remains provisional for release wording.
3. ABI `0.15.0` and the runtime `Yield` contract in ADR 0041: the runtime
   requeue and conformance evidence exist, and ADR 0045 connects generated
   async-loop checkpoints; owner review remains open.
4. Concurrency diagnostics: proposed `E8001`-`E8005` in
   `adr/0034-concurrency-diagnostic-reservation.md`; `E5003` unchanged.
5. Grammar for named function values, options, and later capturing closures.
6. Canonical `std.parallel` API shape.
7. Runtime configuration precedence and direct-binary controls.
8. Runtime metrics schema and benchmark schema extension.
9. P1 await-boundary normalization in ADR 0038: canonical reload/await prefix,
   replay rejection and verifier ownership; release approval remains open.
10. P1 waiter handoff in ADR 0039: one retained completion, one wake,
    consume-once and waiting-subtree cancellation are connected to the
    compiler-generated await path; release approval remains open.
11. P1 resumable await handoff in ADR 0042: parent-frame offset, single-worker
    queue driver, hidden-state dispatch and frame-relative locals are
    implemented at ABI `0.16.0`; owner review remains open.
12. P1 worker execution budget in ADR 0044: 128 units, 1 ms soft quantum,
    periodic clock observation and transactional `Yield` requeue are
    implemented at `db176f1`; owner review remains open.
13. P1 generated budget checkpoints in ADR 0045: empty async-loop checkpoints,
    exact checkpoint resume, `resume_reason = 2` and runtime ABI `0.17.0` are
    implemented; ADR 0049 adds N=1 GC-epoch observation at the checkpoint.
    Owner review, a real multi-worker rendezvous and native-boundary quiescence
    remained open at that point; public task timeout is later added by ADR 0060.
14. P1 checkpoint cancellation in ADR 0051: running cancellation is
    cooperative at eligible async-loop checkpoints under ABI `0.18.0`, with
    terminal poll status `5` and resume reason `3`; live `using` cleanup
    remains open at that point.
15. P1 internal deadline in ADR 0052: parked and running tasks receive
    monotonic cancellation requests at eligible checkpoints under unchanged
    ABI `0.18.0`; live `using` cleanup remained open at that point.
16. P1 native transitions in ADR 0053: blocking filesystem and entropy adapters
    reject managed access while native-quiescent and materialize results after
    exit; multi-worker registration and a real rendezvous remain P2.
17. P1 checkpoint cleanup in ADR 0054: cancellation and internal deadlines
    close live direct `using` resources in reverse lexical order before the
    terminal state; composite resource cleanup and the P2 multi-worker
    registry remain open.
18. P1 worker identity in ADR 0055: the single TLS managed worker has a stable
    nonzero identity and explicit Starting/Managed/NativeQuiescent lifecycle.
    This is local context state; the P2 multi-worker registry, shared root
    enumeration, GC rendezvous and N>1 remain open.
19. M4.2 structured tasks in ADR 0060: `std.task.join2`, `try_join2` and
    `timeout` are compiler-recognised public intrinsics under `await`, with
    ABI `0.20.0`, native success/error/timeout cases and bounded N=1 cleanup.
    Arbitrary scopes, composite resource cleanup and N>1 remain open.
19. P4 task-group/channel surface: exact affine API, endpoint ownership and
    suspension-eligibility ADR.
20. P5 callback surface: function-type grammar, named-function reference
    syntax, internal callback ABI and exact `std.parallel` API.
21. P7 configuration/stats: precedence, supported affinity requests and
    versioned runtime-stats schema.
22. P8 process boundary: cancellation acknowledgement, retry/idempotency and
    database ownership contract.

## P2a worker registry and STW reference branch evidence

Status: implemented on the isolated `p2/worker-registry` branch, pending owner
integration and review. Production still permits exactly one managed worker;
the two-worker configuration exists only under `cfg(test)`. No ABI change.

- `worker.rs` now has a process-wide registry with stable worker IDs and the
  states `Starting`, `Managed`, `ParkedGC`, `NativeQuiescent`,
  `IdleQuiescent` and `Exiting`. The production fast path remains TLS-cached
  after the first claim; a second unregistered production thread fails closed.
- GC requests coalesce through a serialized collector lock. The collector
  publishes its own roots, requests an epoch, waits for registered
  `Managed` workers to park, snapshots every published root plus the task
  table, then takes the global heap lock for mark/sweep. A watchdog aborts
  before sweep and clears the stop request.
- Native-quiescent and idle-quiescent workers count as stopped. A worker that
  tries to re-enter managed execution during an active epoch waits at the
  epoch gate.
- Allocation pressure is checked with atomics before taking the heap lock, so
  the collector is not entered while the heap lock is held. The global heap
  lock remains the P2 correctness reference.

Evidence on this branch:

- P2 unit tests: `p2_worker_registry_registers_two_test_workers_and_rejects_a_third`,
  `p2_native_quiescent_worker_is_stopped_for_the_rendezvous`,
  `p2_idle_quiescent_worker_is_stopped_and_can_reenter`,
  `p2_stw_preserves_a_root_published_by_a_second_worker`,
  `p2_stw_watchdog_aborts_without_sweeping`,
  `p2_two_workers_allocate_under_gc_stress_without_deadlock`.
- The allocation-stress test forces a collection before every allocation on
  both test workers and passed 500 consecutive runs after the idle/barrier
  transitions were made explicit.
- Runtime library: 129 passed, 0 failed, 19 ignored.
- Runtime integration: `multicore_model` 27 passed; operations, parallel
  contract and thread-affinity suites passed.
- Full workspace `--all-targets`: passed.
- Release fast-path microbenchmark: claim 2.295 ns, root push/pop 7.143 ns,
  allocation 32.579 ns versus the recorded 2.26/7.16/28.83 ns P1 reference.
  Root and claim are unchanged within noise; allocation is about 13% slower
  on the reference path and remains a P2/P6 optimization target. Raw command
  and output are in `benches/raw/p2a-stw-fastpath.md`.
- Fresh quick B0/B1 comparison against `dfcb5bc` with the same harness:
  `w0-run` +5.52%, `w3-budget-check` +0.76%, `w4-data-run` +1.81% and
  `w4-gc-stress-run` +16.45%. The forced-GC case is the expected P2 reference
  cost and a P6 target. Build and Go-compiler deltas in the same report are not
  used because `cmp-go-compile` moved -38.68% without any P2a change, proving
  host/cache variance. Raw evidence is `benches/raw/m4.3b-p2-quick.json`,
  `m4.3b-p2-quick-compare.json` and `m4.3b-p2-quick.md`.

Open after P2a: real T-P04/T-P05/T-P06/T-P13 native/source cases beyond the
unit harness, composite resource cleanup, worker-local allocation (P6), the
real M:N scheduler and work stealing (P3), and a production worker-count
surface (P7).

Do not mark any MC requirement passed until the corresponding executable test
and raw evidence exist.

## P2b worker lifecycle rendezvous evidence

Status: prepared on the isolated `p2b/worker-lifecycle` branch above P2a. The
change adds executable lifecycle coverage only; production still permits
exactly one managed worker. This does not close the source-level T-P05 case.

- `worker_exit_completes_an_active_rendezvous` makes a registered `Managed`
  worker exit after an epoch request. The collector must wake, observe the
  removed registration, finish without a watchdog error, and clear the stop
  request.
- `worker_entering_native_quiescence_completes_an_active_rendezvous` makes a
  registered `Managed` worker enter a native boundary during an epoch. The
  collector must treat it as stopped, snapshot safely, and let the native
  boundary return to managed execution after the epoch clears.
- Both cases passed 500 consecutive runs with `--test-threads=1`.
- `exiting_worker_roots_remain_in_frozen_gc_snapshot` holds an idle worker in
  quiescence while the collector freezes its published root snapshot, then
  exits the worker before collection completion. The frozen snapshot retains
  the root after registry removal; the runtime test passed with the full
  single-threaded runtime suite (184 passed, 22 ignored).
- `native_worker_roots_stay_frozen_until_gc_releases_the_boundary` keeps a
  worker inside `NativeBoundary` with a published root while GC freezes the
  snapshot, then attempts to return from native code during the active stop.
  A test-only counter signals from inside the boundary's stop wait, avoiding a
  scheduler-timing inference from a pre-drop message. The root remains present
  and the boundary returns only after `finish_gc` releases the rendezvous.
  Targeted command passed:
  `cargo test -p scatto-runtime native_worker_roots_stay_frozen_until_gc_releases_the_boundary -- --nocapture`.
- Runtime library: 131 passed, 0 failed, 19 ignored.
- Current runtime library suite after the native-root lifecycle case:
  `cargo test -p scatto-runtime --lib -- --test-threads=1` — 185 passed,
  0 failed, 22 ignored.
- `cargo fmt --all -- --check` passed.
- Full workspace `--all-targets`, formatter check and Clippy with
  `-D warnings` passed on the branch.

## T-P05 source native-read rendezvous case (PR #17)

PR #17 adds
`p2_native_fs_read_completes_gc_while_reading_fifo` in
`crates/scatto-runtime/src/lib.rs`. A registered helper calls the real
full-file filesystem adapter on a FIFO. Test-only synchronization waits for
the adapter's `File::open` to complete while the worker is
`NativeQuiescent`, collects garbage, then releases the exact payload and
verifies bytes and worker deregistration. The FIFO writer remains open until
the read completes, so the open handshake is distinguished from the pending
read. A child process imposes an eight-second hard deadline.

The focused test, runtime Clippy and formatter passed on macOS arm64. GitHub
run 46871450463 on the original PR candidate was cancelled after earlier P2
tests failed because the worker registry reported `Limit`; the new native-read
case itself reported `ok` in that run. A later full Linux workflow-dispatch
run 46887922492 passed on `dfd1805452c3fadaf4a2e0ecbf9ed1e9b500183f` with
217 serial runtime tests and the complete workspace suite; it also logged this
native-read case as passed.

This covers the filesystem full-read plus GC portion of T-P05. Channel
suspension, worker registration/exit during a native call, worker limits and
process-level failure handling remain open. T-P05 as a whole remains open.

## T-P06 nested Array roots across workers

`p2_stw_preserves_nested_string_arrays_from_a_second_worker` adds a source-
level root-graph case. A second registered worker builds `Array<Array<String>>`
under allocation stress, clears the intermediate String and inner-Array root
slots, and publishes only the outer Array before entering `IdleQuiescent`. The
main worker completes a real collection, then the helper resumes and reads the
original String through both Array objects. This exercises the descriptor
chain, worker-root snapshot and GC-stress allocation path together. The test
runs in a child with an eight-second hard deadline so a failed rendezvous
cannot leave the runtime test process or worker registry stuck.

Verification on the local macOS arm64 host:

```text
./scripts/cargo test --locked --offline -p scatto-runtime --lib -j1 -- --test-threads=1
exit 0; 220 passed, 26 ignored, including the nested second-worker case.

./scripts/cargo clippy --locked --offline -p scatto-runtime --all-targets -j1 -- -D warnings
exit 0

./scripts/cargo fmt --all -- --check
exit 0
```

This is one nested-root fixture, not the retained task-result or channel-root
coverage required by T-P06; the ticket remains open and production remains N=1.

## P3a bounded work-stealing queue core

Status: integrated queue module at `81c2612`, above the integrated P2a/P2b
baseline. This is queue infrastructure only: the P1 driver still uses its FIFO
reference queue, no worker pool is started, and production remains at N=1.

- `crates/scatto-runtime/src/scheduler.rs` provides bounded per-worker deques
  and a bounded global injector. Owner pop is local newest-first; injector pop
  is FIFO.
- Admission is one-owner-only: duplicate handles and invalid handles fail
  closed, local overflow falls back to the injector, and total saturation
  returns a typed capacity error without partial ownership.
- Stealing takes the oldest entry from the first non-empty victim within a
  finite probe window. A deterministic round-robin cursor is available for the
  real scheduler's victim rotation.
- Removal identifies the owning local queue or injector. Worker unregistration
  returns only that worker's local handles for transfer or cleanup.
- Nine scheduler tests cover ordering, fallback, saturation rollback, one-owner
  removal, unregister, finite probes and deterministic victim rotation. A
  256-seed by 600-operation seeded test checks single-owner invariants.
- Runtime library: 140 passed, 0 failed, 19 ignored. The multicore model passes
  27/27. Full workspace `--all-targets`, formatter check and Clippy with
  `-D warnings` passed on the branch.
- Release microbenchmark on Apple M4 Pro: median 9.303 ns local push/pop,
  10.621 ns injector push/take and 19.944 ns per successful one-probe steal
  across 20 measured samples after three warmups.
  The command and raw output are in `benches/raw/p3a-work-stealing.md`.

At the P3a snapshot the next step was TaskTable wiring; that work is recorded in
the following P3b section. The P3a primitive benchmark is not T-P01 or T-P03
evidence.

## P2c coalesced collection progress

Status: integrated in main by PR #3 at `4a40a42` after rebase to `529a433`.
No ABI change and no production worker-count change.

- `collect_garbage_with_timeout` now records `GC_EPOCH` before entering the
  rendezvous. A `Coalesced` result is successful only when the epoch advanced
  after the request.
- If the coalesced request waits out an aborted collection and the epoch is
  unchanged, it returns `StwError::CoalescedWithoutProgress`; allocation and
  the public GC entry point fail closed with a distinct runtime error instead
  of pretending that a collection succeeded.
- The deterministic abort mapping is covered by a focused unit test. A real
  two-worker case verifies that a coalesced request succeeds only after the
  active worker completes a collection.
- Both cases passed 500 consecutive runs. Runtime library: 142 passed, 0
  failed, 19 ignored; multicore model 27/27; full workspace `--all-targets`,
  formatter and Clippy `-D warnings` passed.

Resolved by `20f310c` on 2026-12-01: K=3 is enabled only inside the new
test-scoped limit guard; production remains N=1. The successful case runs 100
fixed-seed rendezvous iterations and checks epoch advance plus roots from all
three workers. The abort case runs 100 iterations and checks unchanged epoch,
live-byte count and unrooted probe bytes, intact roots, and cleared stop state.
Focused tests passed 2/2; the full runtime library passed 178/178 with 22
ignored. Source-level T-P04/T-P05/T-P06/T-P13 remain open.

## P3b TaskTable queue wiring and park gate (PR #4)

This staged slice adds an optional `WorkStealingQueues` backend to `TaskTable`
behind test-only configuration. The production P1 path remains FIFO and no
worker pool is started.

- Queue admission, wake, `Yield`, waiter completion, subtree cleanup and
  dispatch use the selected backend. Capacity remains bounded and queue-full
  behavior is unchanged.
- `ParkGate` uses a generation counter: after observing no work, the caller
  snapshots the generation, releases the task-table lock, and parks. A racing
  wake advances the generation and is not lost.
- Tests cover work-first local order, injector fallback, total-capacity
  rejection, coalesced wake, park timeout, wake-after-check and wake from a
  blocked thread.
- After rebasing PR #4 onto `0e6f5d7` (main with PR #2 merged), the serial
  runtime suite passed 148 tests with 20 ignored; workspace `--all-targets`,
  formatter and Clippy `-D warnings` passed. PR #4 was integrated at `3be9e86`.

At the P3b snapshot, the real worker loop, active-stack/root transfer,
timer-aware parking, T-P01 and T-P03 remained separate follow-up gates. Those
are addressed partly by the following test-only P3c slice; full production and
P2 gates remain open.

## P3c worker-loop functional slice (integrated)

PR #5 integrated the worker loop at `35916bb`. PR #7 integrated queue
transfer on test-worker exit at `0604a2a`. The worker loop and N=2 dispatch
fixture are compiled under `cfg(test)`. Production uses the FIFO
reference path and one managed worker.

- The test worker loop runs two actual OS threads with distinct managed worker
  IDs and verifies simultaneous barrier progress, exact task ownership and one
  poll per task.
- Additional runtime tests cover park/enqueue races, 100 deterministic wake
  cycles, global monotonic timer wake, running cancellation, a real GC
  rendezvous while a task is active, and the idle-worker check-before-park
  enqueue race. Reactor completions are retained when queue capacity is full;
  a GC request wakes workers parked on the scheduler gate despite a distant
  timer.
- After rebasing on `3be9e86`, runtime serial tests pass 163/163 with 22
  ignored; workspace tests, formatter and Clippy pass. Commands use Homebrew
  Rust/Cargo 1.97.1 because this worktree-local rustup cache lacks the pinned
  toolchain required by `scripts/cargo`.
- The following are historical single-run release smokes. Their N=1
  serial-await and N=2 batch P-B0 workloads were not directly comparable.
  P-B0 N=2/1000 showed a
  216,319,083 ns first-park/startup outlier; N=2/10000 completed in
  18,175,042 ns. Both workers participated and every task was polled once.
  The P-B6 sample cancelled its target before the first poll, so its zero latency
  is not a running-cancellation measurement. These are single-run smokes only.
  Later P-B0 runs add the same batch workload at N=1 and N=2. P-B6 now labels
  pre-start cancellation as `not_running` with no checkpoint latency. The
  later raw output and commands are in
  `benches/raw/p3-worker-loop-smoke.md`. These remain shared-host reporting
  smokes, not repeated performance evidence.

### T-P01 functional barrier matrix

Status: VERIFIED as test-only behavior for N=1, N=2 and N=4.

- N=1: `task::tests::one_worker_completes_two_independent_barrier_equivalent_tasks` (PR #14).
- N=2: `task::tests::two_os_workers_execute_managed_tasks_concurrently_with_exact_ownership` (PR #5).
- N=4: `task::tests::four_os_workers_execute_independent_managed_tasks_at_a_barrier` (PR #21). It runs twenty bounded repetitions, raises the worker limit only inside a test guard, and checks distinct OS worker IDs, exact task completion, stack ownership and queue drain.

Linux x86_64 workflow-dispatch run 46890737693 passed on PR #21 head
`2f37748a084663dd5a6bfd90c53a65b17ea7202d`. Its serial runtime suite passed
217 tests with 26 ignored and logged all three barrier cases as passed. The
full workspace suite and Release build also passed.

This closes T-P01's functional test matrix. P-B1 performance evidence and
production worker-pool lifecycle are separate P3 gates. Production continues
to use one managed worker.

A test worker's OS-thread guard unregisters its scheduler ownership before
registry exit; queued handles transfer atomically to the injector, and active
frames or a saturated injector reject exit without partial mutation. This
covers the test lifecycle, not production worker-pool startup/shutdown.
T-P03's full interleaving matrix and repeated P-B0/P-B6 protocol remain open.
P2's remaining source-level cases and worker-start failure gates remain
prerequisites to any production N>1 enablement.

## T-P03 repeated single-admission park/wake case (PR #26)

`parked_worker_repeatedly_steals_each_single_admission` makes the test helper
reach the scheduler park before each of 100 single-task admissions. The task is
admitted to the main worker's local deque, then the test checks that the helper
wakes, steals and polls exactly once, retires the task, drains scheduler state,
and parks again. The focused case passed twenty executions on macOS arm64,
covering 2,000 cycles. This is correctness smoke evidence on the shared host,
not the complete T-P03 interleaving matrix or a performance result.
