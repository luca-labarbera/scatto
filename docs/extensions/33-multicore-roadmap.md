# 33 — Integration roadmap and ownership

> Revision 1.0: read extensions 35–39 alongside this document. The precedence register in 39 controls changed requirements and production gates.

P tickets extend M and X/B without renumbering or declaring completion. Multicore is now a required product capability, but correctness gates are sequential. Maintain existing working M4.1 single-threaded implementation as reference. No risky feature overlap between coding and audit agents.

| Ticket | Dependency / placement | Deliverable and gate |
|---|---|---|
| P0 | NOW during M4.1 | live code/ADR inspection, baseline T-P02 subset and B0/B1, exact affected files, reviewed D010/D013 transition, adapter inventory; no broad rewrite |
| P1 | M4.1 completion / before M4.2 architecture locks | task/frame lifecycle and worker-context abstraction with N=1; root table, wake protocol, explicit native boundary and safepoint hooks; existing conformance passes |
| P2 | P1; before enabling multiple managed workers | worker registration, synchronized heap and root handoff, GC rendezvous reference implementation, MIR verification; simulated/real multi-worker GC harness T-P04–06,13; no production N>1 yet |
| P3 | P2 + core M4.2 scope/reactor | actual managed M:N scheduler, bounded work stealing, cancellation, shutdown; T-P01–03/07/13/15, baseline P-B0/P-B5; expose N>1 only when all safety gates pass |
| P4 | P3 + affine/effects | derived Transfer/Share and suspension eligibility; scoped task group and bounded MPSC channels with ownership contract; T-P09–10; no unsafe shared affine values. Static checking of migration is a prerequisite within P3 for any production code (P3 can initially execute closed safe fixtures); P4 completes general user-facing gates |
| P5 | P3/P4 + reviewed callback grammar | `std.parallel.map`, `try_map`, `join` with noncapturing pure function values, chunking, ordered results and cancellation; T-P08 and P-B1/B2/B6/B7; no silent sequential fallback |
| P6 | P5, independent of later ecosystem | range/chunk/reduction APIs, trusted sync primitives, allocation/scheduler optimization justified by data; P-B3/P-B7 and negative/stress tests |
| P7 | M4.3–M4.5 + P3/P4 as applicable | migrate/validate HTTP, native adapters, Linux x86_64, sandbox policy/runtime stats; T-P11/12; P-B4/B6/B9; no unsupported adapter silently enabled under N>1 |
| P8 | X3/M6 integration + P5/P7 | Go bridge + DB concurrency, package recipes and agent tooling, performance report, production release gate; T-P14 and P-B8 |

### Scheduling rules

P0/P1 are urgent because they prevent design lock-in; do not block unrelated safe M4.1 work. P2/P3 can be implemented immediately after M4.1 baseline and original M4.2 scope primitives are stable, or in one coordinated branch if dependency cycle is documented. Never enable production N>1 before migration safety, complete roots and adapter compatibility checks. If P3 uses synthetic managed fixtures before P4, label test-only and no public feature claim. M4.3 networking work may proceed on known-safe N=1 branch, but multicore adapter audit is mandatory before exposing it under N>1. P5 is required before claiming general CPU parallelism and should be targeted before M5 feature expansion, not buried in M7.3. P6 optimizations can follow evidence; do not delay all M5 work for optional sync primitives. P7 overlaps original platform/network gates, P8 depends on existing Go/database implementation and does not invent packages early. Before 1.0 require P0–P5, essential P7, full applicable tests and benchmark disclosure; P6/P8 deliver as dependencies mature, no claim of unimplemented features. Retain isolate workers as optional independent M7.3 ticket.

### Agent division

Primary agent owns core runtime/MIR/ABI changes and integration commits. Secondary audit agent works on a pinned worktree; writes findings, fixtures/benchmark suggestions, does not alter primary runtime. A benchmark/test agent may own dedicated fixture directories after agreement. One reviewer for every change in GC root layout or scheduler state protocol, with exact commit and compatibility status. No two agents editing same ABI/semantic DB simultaneously. Do not merge based on summary only; run full conformance and negative cases on candidate.

### Acceptance report template

- Ticket, commit, compiler/runtime ABI version, target, actual implemented scope.
- ADRs approved, old decisions superseded and compatibility impact.
- Files touched, invariants and unsafe blocks reviewed.
- Exact tests, commands, outputs, raw benchmark paths and known unsupported features.
- Pass/fail/blocked with concrete evidence, no percentages inferred from roadmap.
- Follow-up issue IDs and whether N>1 is enabled for user code.
