# 39 — Final integration contract and freeze gates

Revision 1.0 supersedes the earlier Multicore revision 0.1. Documents 27–34 remain normative except where amended in 35–39 and the explicit precedence register below. No new milestone numbering replaces M, X, B or P. This version is a complete replacement for the **Multicore addendum only**; original Scatto specification and first addendum still apply. The actual live repository must be inspected; this is not a declaration of implementation status.

## Decision register (normative requirements)

| ID | Requirement | Stage |
|---|---|---|
| MC01 | Single managed pool, M:N actual multicore, work stealing, no silent fallback | P3 |
| MC02 | Complete roots and worker-safe STW reference, no data race escape | P2–P4 |
| MC03 | Budgeted resumable checkpoints, queue fairness, cancellation and GC distinct | design P1, production P3 |
| MC04 | Worker-local allocation interface, measured cache implementation | interface P2, optimization P6 |
| MC05 | Capturing parallel closures with immutable snapshot semantics | representation P5, acceptance P6 |
| MC06 | SIMD-ready internal MIR/dispatch design, scalar equivalence | P5/P6 design; optional optimization later |
| MC07 | Collector interface and classified reference stores, barrier readiness | P2/P6; generational/concurrent optional later |
| MC08 | Explicit worker configuration, resource ceilings and affinity support/diagnostic | P1/P3 config, P7 platform integration |
| MC09 | Bounded admission, cancellation/terminal progress even at saturation | P3/P4 |
| MC10 | Watchdog, starvation metrics, basic wait diagnostics and profiling | basic P3, complete P7 |
| MC11 | Performance and negative testing, real measurements only | every gate |

## Precedence and intentional changes

- 28's earlier cooperative-only initial behavior remains valid for P1 bootstrap, but P3 requires budgeted **resumable** async yields and chunk fairness per 35. Arbitrary synchronous stacks remain non-resumable until an ADR. Never equate safepoints with preemption.
- 29's global allocation mutex remains reference implementation for P2/P3. 36 now makes local allocation path a P6 production requirement, with documented evidence-based exception only. Collector optimization itself remains deferred.
- 30's noncapturing mapper remains P5 baseline, not final API restriction. 37 adds safe immutable capturing closures by P6; no public syntax until grammar approval. Existing signatures/effect contracts retained.
- 31 settings are still proposals, not existing manifest keys. 38 makes effective CPU budgets, explicit affinity capability, queue backpressure and profiling contracts required.
- 33's statement that P6 optimizations can follow evidence remains valid for optional optimization work only. MC04/MC05/MC06 design/MC07 design and MC10 instrumentation are now production gates (exception for cache as stated). No requirement to implement concurrent GC, signal-driven preemption, stackful fibers, moving heap or public SIMD in first production release.
- 32 benchmark cases remain; additional tests below augment them. The original targets are still provisional, not measured promises. No performance target overrides memory safety.

## Integration sequence

| Ticket | Additional deliverables before closing |
|---|---|
| P0 | Current commit and audit, D010/D013 ADR, mapping all MC IDs to code/status/owners, identify existing semantic conflicts; baseline measurements; approve narrow changes. |
| P1 | Budget/epoch fields, resume reason protocol, one-worker reference, config resolver and admission accounting design, no incompatible ABI lock-in. |
| P2 | Allocator/collector internal boundary, precise store/root inventory, STW and worker root transfer, forced-GC tests A-01/A-05 applicable to reference path. |
| P3 | Actual N>1 behind safety gates, resumable checkpoints, fair scheduling, admission/cleanup reservations, watchdog and basic metrics; F-01–04/O-02/O-03 applicable; no arbitrary sync guarantee. |
| P4 | Static Transfer/Share and migration checks, channel and task ownership; negative cases including saturation and budget-generated suspension. |
| P5 | Named mapper/chunks, approved function/closure representation, scalar CPU baseline; SIMD feasibility plan and closure capability rules. |
| P6 | Safe capturing callbacks C-01–05, local allocation A-01–05, SIMD readiness design and store/barrier inventory; evaluate general sync preemption with evidence; V tests only if optimized kernel implemented. |
| P7 | O-01–06, affinity/limits, full supported adapter audit, profiler/diagnostics/schema/agent tools, macOS ARM64 and Linux x86_64 validation. |
| P8 | Go bridge and DB integration, final benchmarks and documentation evidence under supported configuration; no requirement to finish unrelated ecosystem packages before core test. |

Release gate: original core gates plus MC01–MC11 at their required scope, all applicable T-P and F/A/C/O cases passed, P-B baselines with raw data, explicit unsupported operations and target support. P8 integration required before claiming that integration supported. Optional features must be marked not supported. An exception requires written owner approval, technical rationale, reproducible evidence, risk/limitations and a follow-up ticket; cannot waive correctness, safety, true multicore or truthful diagnostics. Never mark blocked tests passed. Review code and actual binaries, not just generated plans.

## Additional benchmark matrix

Extend P-B6 with mixed ready I/O + CPU at N=1 and N>1, tight resumable loops, ready-await bursts, starvation and cancellation, record dispatch p50/p95/p99/max and timer lateness; separate non-resumable cases. Extend P-B5 with cache off/on, allocation-heavy and low-allocation cases, idle worker retention, cache hit/refill and central lock wait. Extend P-B7 with captured environment sizes and nested closure calls, report allocation and compiler time. Add P-B10 optional SIMD scalar reference vs target feature paths at fixed workers; checksum and checked semantics first. Add P-B11 runtime budget/trace disabled/enabled and saturation recovery, record runtime overhead and binary footprint. Run existing B0/B1 after changes in closure/type lowering and runtime dependencies; no additional mandatory LLVM or embedded LLM. Use pinned commits, comparable Go/Rust semantics, actual effective cores, repeated runs and raw JSON as in 32 and 24. Performance targets for p99, allocator improvement and tracing overhead calibrated against baseline; do not fabricate percentages. Publish negative results with limitations.

## Agent coordination and deliverables

Secondary auditor receives full ZIP first, creates `docs/implementation/multicore/INTEGRATION-PLAN.md` with file-by-file mapping, current status, old/new ADR reconciliation, migration risks, verification commands, ordered tickets and reviewer assignments. Pin commit/worktree; do not edit primary runtime. Primary agent can finish nonconflicting M4.1 work, must review integration plan before locking M4.2 design. One core implementation owner; separate fixtures by agreement. Update root AGENTS links and decision register in coordinated commit. Keep previous 0.1 as Git history only; replace matching paths with revision 1.0 (do not duplicate directories). Add `docs/implementation/multicore/STATUS.md` tracking each MC ID and ticket as planned/in-progress/passed/blocked, evidence commit, command, test logs and actual availability. Review all ABI changes against existing M/X roadmap and document compatibility. Freeze feature scope after this revision: further changes only for safety/correctness, incompatibility or measured performance need via reviewed ADR, not speculative feature expansion. No placeholders, fake metrics or unsupported API advertising.
