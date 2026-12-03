# Instructions for implementation agents — Multicore

Read the existing instructions and the complete addendum, including 35–39. Revision 1.0 supersedes revision 0.1. Document 39 is authoritative for changed requirements and gates. Preserve all original language guarantees unless a specific superseding ADR says otherwise. Do not create another runtime or rewrite M4.1 just because multiple threads are required.

## Start now

- Inspect current commit, actual M4.1 status, MIR lowering, root stack, task frames, native ABI, allocator, adapters, effect checker and test harness. Record exact paths and commit in `docs/implementation/multicore/STATUS.md` (create only in agreed workspace).
- Run baseline conformance and record real results; coordinate with the independent auditor. Use separate Git worktrees and shared review of ABI changes, not concurrent edits of core files.
- Produce ADR for D010/D013 changes; review with owner/maintainer. Identify migration impacts, unsupported features and blockers. P0/P1 take priority before any irreversible scheduler decisions. Do not mark planned features complete.
- Implement P2/P3 as prerequisites for enabling multiple managed threads. Until then enforce one managed thread with runtime assertion. No feature flag may bypass safety checks.
- Continue per gates in 33. Every unsafe Rust block needs documented invariants, ownership, synchronization, GC/root assumptions, and a reviewer. `unsafe impl Send/Sync` is never a workaround for an error. Never send an unmanaged raw GC address to a foreign worker.

## Hard constraints

Do not replace native Cranelift AOT, value semantics, affine resource checks, effect contracts, or the absence of arbitrary mutable references. No new user-visible syntax except a ratified grammar ADR. Do not require LLVM, Go, Cargo or a model for consumers. No detached tasks, unbounded threads, silent single-thread fallback, runtime-only fake type checking or fake cancellation. Do not claim race freedom for foreign code, deadlock freedom, real-time guarantees or zero-copy everywhere.

Every concurrency ticket requires negative compile fixtures, actual native execution, a race/stress test or justification why inapplicable, and regression results. Performance tests cannot waive safety gates. Preserve the existing benchmark schema or version any extension. Document exact API availability by target/toolchain; `scatto search`, `ask`, `doctor`, `doc` and MCP must not advertise unsupported features as usable.

If a design cannot be implemented safely, stop at the relevant gate, keep the known-safe one-thread mode available, describe the blocker, and propose a narrow ADR. No placeholder implementations, invented metrics or unapproved deletion of existing behavior.

## Final revision instructions

Before closing P0, map MC01–MC11 to the live code and integration plan. Implement budgeted async preemption, safe capturing closures, allocator cache, operator controls, backpressure and observability in their assigned stages. Prepare SIMD and future collectors now without promising or prematurely implementing them. Do not waive mandatory gates without the documented exception process in 39. Freeze scope after integration.
