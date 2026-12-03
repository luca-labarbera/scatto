# Scatto Multicore — runtime and parallelism addendum

Revision 1.0 — final consolidated edition · design specification · not an implementation report.

Scatto must support actual parallel execution on multiple CPU cores, as well as cheap asynchronous tasks for high-concurrency I/O. Both are core capabilities before a production release. The owner explicitly requested multicore; detailed engineering choices below are proposed normative defaults, to be ratified through the repository ADR process after inspecting the current implementation.

This addendum is based on the original `scatto-spec.zip` and `scatto-addendum.zip`. The live repository at M4.1 has not been inspected. Never infer that a milestone has passed just because it is listed here.

## Read order

1. Existing `AGENTS.md`, `docs/extensions/AGENTS-ADDENDUM.md`, docs/00, 02, 04, 05, 12, 16, 17 and extensions/21–25.
2. `docs/implementation/multicore/AGENTS.md`.
3. [27 — ADR, scope and invariants](../../extensions/27-multicore-adr.md).
4. [28 — Scheduler and task lifecycle](../../extensions/28-scheduler.md).
5. [29 — Shared heap, GC and memory safety](../../extensions/29-multicore-gc.md).
6. [30 — Types, channels and parallel APIs](../../extensions/30-parallel-api.md).
7. [31 — Runtime integrations and operations](../../extensions/31-integrations.md).
8. [32 — Tests and benchmarks](../../extensions/32-multicore-benchmarks.md).
9. [33 — Roadmap and merge gates](../../extensions/33-multicore-roadmap.md).
10. [34 — Research references](../../extensions/34-multicore-references.md).
11. [35 — Fairness and preemption](../../extensions/35-fairness-preemption.md).
12. [36 — Allocation and GC evolution](../../extensions/36-allocation-gc-evolution.md).
13. [37 — Parallel closures and SIMD](../../extensions/37-parallel-closures-simd.md).
14. [38 — Operational controls and profiling](../../extensions/38-operations-backpressure.md).
15. [39 — Final gates and precedence](../../extensions/39-final-gates.md). **Read this before implementation; it supersedes conflicting 0.1 provisions.**

These design and implementation files are organized under `docs/implementation/multicore/`; they supplement the original language specification and do not replace completed milestone status. New ticket IDs P0–P8 extend rather than renumber M and X/B tickets.

## What the product should deliver

- M:N stackless task scheduler on native OS workers; true simultaneous execution of Scatto code.
- Work stealing, bounded queues, backpressure, structured scope and cancellation.
- Shared nonmoving managed heap; immutable data shared without mandatory serialization; precise stop-the-world GC with all-worker rendezvous.
- Static transfer/share checks, typed bounded channels, safe synchronization, no general mutable aliasing or general borrow checker.
- CPU parallel map, join, ordered reduction and chunked work; separate capacity for blocking native calls.
- Runtime statistics, reproducible scaling tests against Go and Rust/Rayon, explicit limits and no silent single-thread fallbacks.
- Isolated workers and Go IPC remain useful for fault/security isolation and orchestration, not the primary mechanism of multicore execution.

The first release requires budgeted cooperative preemption at resumable async checkpoints and bounded CPU chunks. Arbitrary synchronous stack preemption is deferred; do not claim Go-compatible preemption, runtime semantics or measured performance. APIs are staged contracts. Examples in this addendum are design fixtures, not runnable programs until the corresponding gates pass.

## Upgrade from revision 0.1

Replace the matching Multicore files and add 35–39; do not extract a second spec tree inside the repository. Retain the original base and first addendum. Revision 1.0 includes the full prior multicore documents plus the required additions and explicit gate precedence. Freeze feature scope after review.
