# Scatto — Agent tooling, interoperability and performance addendum

Design A1, 2026-11-27. **This is an additive specification, not implemented software.** Extract the contents of `scatto-addendum/` into the existing repository root. Do not replace original files. The base is design 0.1.0; the owner reports work at M2.5, but this addendum has not inspected the live compiler. All example commands and APIs are future contracts unless present and verified locally.

## Integration instructions

Read `AGENTS.md`, `docs/00-decisions.md`, `docs/07-agent-engine.md`, `docs/11-testing-benchmarks.md`, `docs/12-roadmap.md`, then `docs/extensions/AGENTS-ADDENDUM.md` and this extension. Continue the existing roadmap. At M2.5, integrate the benchmark protocol (B0/B1) and measure the baseline. Do not restart the compiler, change language syntax, introduce a model requirement or replace the existing GC/ABI. The owner approves these feature directions; concrete architectural changes conflicting with a LOCKED decision require an approved ADR.

| Document | Purpose |
|---|---|
| `docs/extensions/19-agent-discovery.md` | Search, explain, ask, recipes, schema, skills, local index |
| `docs/extensions/20-doctor-audit-doc.md` | Doctor, audit, docs, safe fixes and verification |
| `docs/extensions/21-bind-native.md` | Native C/Rust/SQLite bindings, SQL schemas, FFI safety |
| `docs/extensions/22-go-orchestration.md` | Typed IPC, Go SDK, Temporal, orchestration, workers |
| `docs/extensions/23-sandbox.md` | Execution policy, OS isolation, limits, denial tests |
| `docs/extensions/24-benchmarks.md` | Benchmark harness, comparisons, baselines, regression gates |
| `docs/extensions/25-roadmap-integration.md` | Dependency gates, acceptance criteria and explicit non-goals |
| `docs/extensions/26-references.md` | Official reference material |
| `schemas/extensions/` | Draft schemas for search results, sandbox plan and benchmark evidence |
| `examples/extensions/` | Illustrative configuration, recipes and bridge IDL |

## Product principle

A human or AI should be able to ask how to do a task using ordinary language and receive actual version-compatible commands, typed APIs, runnable examples and explanations, with source references. Scatto's semantic engine is authoritative. Natural language does not authorize actions. Every optional feature works without a hosted model, and routine compiler builds remain offline. Keep the executable small by design; no dedicated Shrink feature is required.
