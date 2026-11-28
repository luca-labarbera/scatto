# 32 — Multicore validation and performance gates

> Revision 1.0: read extensions 35–39 alongside this document. The precedence register in 39 controls changed requirements and production gates.

Extends original W0–W7 and B0–B6. Do not overwrite existing baseline or benchmark-report schema; add case IDs, version optional fields, retain raw data. Performance claims require actual execution. Correct output, memory safety and semantic equivalence precede timings.

## Test matrix (required)

| ID | Test | Oracle |
|---|---|---|
| T-P01 | N=1 and N=2/4/available; barrier between two independent managed CPU tasks | both reach barrier concurrently with different OS worker IDs in N>=2 test; N=1 uses separate nonblocking equivalent fixture; instrumentation not production API |
| T-P02 | Wake during poll, repeated wake, stale wake after terminal, cancellation vs Ready | no duplicate poll, exactly one terminal result, no leaked root |
| T-P03 | Park/unpark and work stealing under contention | all admitted tasks finish or cancel, no lost wake, no indefinite spin |
| T-P04 | GC every allocation while workers allocate/await/steal | roots retained, dead objects reclaimed; no use-after-free or corrupt descriptors |
| T-P05 | GC while idle worker registers/exits, native call outstanding, channel send/recv suspended | correct epoch participation, stable root table, no native GC access |
| T-P06 | Nested arrays/enums/closures when supported, task result and channel handoff across GC | exact value checks after repeated GC; no lost roots between queues |
| T-P07 | Cancellation while scope full, timeout on channel wait, partial CPU result | ownership cleanup exactly once; task/queue/handle counts return to baseline |
| T-P08 | N=1 and N>1 nested parallel operations, empty/single/uneven arrays | deterministic ordered output; no nested wait deadlock |
| T-P09 | Negative source cases: mutable alias, resource capture, unsatisfied Transfer/Share, lost Task, duplicate endpoint, effectful mapper | stable compile diagnostics and source spans; no executable |
| T-P10 | Channel close races, full/empty, sender duplication, receiver closes, last sender close | FIFO, bounded queue, exactly-once handoff or documented cancellation/closure |
| T-P11 | Foreign adapter blocking/cancel/shutdown, malformed handle, stale generation | no worker starvation due to unbounded pool, no dangling handle, no false close success |
| T-P12 | Sandbox denies network/file/process operation from spawned tasks and native adapters | same enforced policy as root; OS isolation tested separately |
| T-P13 | Fault injection: failed thread start, limit exceeded, allocation failure, stuck safepoint watchdog | fail closed, no unsafe sweep, no claimed success, bounded cleanup or fatal diagnostic |
| T-P14 | Go bridge with mixed requests, cancellation, process death, retry | typed results, no leaked slots, no automatic duplicate side effects |
| T-P15 | Deterministic reference scheduler vs real scheduler and repeated random interleavings | same pure outputs and valid error semantics; differences explicitly diagnosed |

Use Rust unit tests for scheduler primitives, Loom or equivalent model checking for reduced atomic/state-machine models (not claim proof of whole runtime), Miri where compatible for Rust helper code, TSAN where platform/toolchain supports it, ASAN or equivalent for native allocations. Generated Cranelift code may not be instrumented; disclose coverage gaps and use explicit runtime assertions, stress fixtures, descriptor verifier and end-to-end testing. Run long stress in dedicated CI, seed and reproduce failure. CI macOS arm64 and Linux x86_64 after M4.5; test ARM memory ordering, never only x86. Use timeout to detect deadlock; do not count timeout as passed cancellation. Add at least 100 repeated randomized race fixtures per PR in quick suite, larger seeded nightly stress as calibrated. Store minimized failing fixture.

## Workloads

| Case | Workload | Compare |
|---|---|---|
| P-B0 | Spawn/await empty task, yield/wake, 1k/10k/100k tasks within configured limits | Go goroutines, Rust Tokio, Scatto N=1/N>1; report semantic differences |
| P-B1 | CPU fixed-width integer kernel on deterministic input, enough work per item; verify checksum | sequential Go/Rust/Scatto and Go worker pool/Rayon/Scatto parallel map |
| P-B2 | Independent buffer transform and immutable array map with uneven chunk work | same input/output, worker counts and memory size; distinguish compute from allocation |
| P-B3 | Bounded producer-consumer 64B/4KiB/1MiB messages | Go channels, Rust bounded channel, Scatto; report copy/share behavior explicitly |
| P-B4 | Local HTTP with fixed body, connection reuse and 100/1k concurrency within bounds | Go net/http, Rust Tokio/hyper, Scatto; matched protocol/TLS settings |
| P-B5 | Allocation-heavy tasks and shared immutable graphs under GC | Go GC and Scatto GC; Rust allocator/ownership baseline clearly marked different semantics |
| P-B6 | CPU work competing with async timer/HTTP, latency and cancellation | p50/p95/p99, max, throughput, starvation observations; no arbitrary preemption claim |
| P-B7 | Nested parallel map/chunks and reduction, balanced and skewed workloads | work-stealing vs sequential and native baselines; no oversubscription |
| P-B8 | SQLite reads/transactions, Go orchestrator + Scatto workers, native blocking calls | matching engine/version, storage and durability; report external limits |
| P-B9 | Compiler/build and binary-size regression from multicore runtime | prior Scatto baseline; minimal binary, async binary, multicore binary; cache/RSS/startup |

For each case use N=1,2,4,8 where supported and actual available worker count; do not fabricate N beyond hardware as hardware scaling. Test intentional oversubscription separately. On M4 Pro record actual CPU model, performance/efficiency core mix as available, OS, thermal/power configuration and CPU load. On Linux record cgroup/affinity restrictions. Record compiler/runtime versions and flags, linker, workload source/hash, dataset seed, input size, exact commands, warmup/repetitions, timeout, failure count. Use release builds with comparable checks and optimizations, also separate dev build where relevant. Report compile time separately from execution. Run local HTTP only with trusted fixtures. Never compare Rust unchecked arithmetic with Scatto checked arithmetic without disclosing. Do not equate Go's full goroutine semantics with stackless Task, or Rust's memory ownership with tracing GC.

Report wall time, CPU time, throughput, p50/p95/p99 latency, max, RSS/heap/native bytes, threads, active managed high-water, queue sizes, steals, allocations, GC rendezvous/mark/sweep/total pause, cancellation latency and output checksum. For compute scaling use speedup S(N)=T(1)/T(N), efficiency E(N)=S(N)/N. Also report ratio vs other languages with confidence/noise and baseline comparability. Repeat at least 10 measured runs after warmup for normal full-suite cases, record raw data; tail latency needs sufficiently many individual events. Distinguish cold/warm, process startup vs sustained workload. Existing B1 regression policy applies to compiler/cache as before.

## Provisional engineering targets (not achieved results)

- Actual simultaneous managed execution on >=2 OS workers proven by T-P01, not only reactor threads or CPU usage inferred from elapsed time.
- P-B1 compute-heavy workload: aim >=1.6x at N=2 and >=2.8x at N=4 on comparable effective cores; lower scaling requires documented analysis (heterogeneous cores, GC, scheduler, memory bandwidth), not automatic fabrication. Dedicated machine before enforcing numerical gates.
- Target >=10,000 parked minimal tasks within measured memory budget, then 100,000 as stretch where memory/config allows; report bytes/task and retained payload separately. No unbounded creation.
- Initial budget: no >10% qualified median regression on prior single-worker steady-state suite; no >10% qualified compiler/check regression. Use existing statistical gate and review exceptions, not noisy laptop runs. Measure executable/toolchain delta; preserve original budgets and explain runtime code size trade-offs. Do not mandate arbitrary hard runtime-size cap without measured baseline.
- Zero correctness failures, duplicate polls/cleanup, leaked handles, invalid root accesses or data-race reports in supported test coverage. No guaranteed zero bugs; evidence and blind spots stated.
- GC pause and I/O p99 targets set after P3 baseline and workload definition, not arbitrary millisecond guarantees. Do not hide STW pauses by excluding rendezvous.

Release artifacts: benchmark JSON/raw files, reproduction README, baseline/candidate commit hashes, conformance logs, negative fixture list, sanitizer coverage and explicit unsupported cases. CI may enforce safety gates immediately; performance regression gates on stable dedicated hardware only after baseline calibration.
