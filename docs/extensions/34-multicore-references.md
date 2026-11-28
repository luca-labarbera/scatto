# 34 — Research references

> Revision 1.0: read extensions 35–39 alongside this document. The precedence register in 39 controls changed requirements and production gates.

Consulted official documentation on 2026-11-28. These are engineering references, not adopted dependencies or proof that Scatto achieves equivalent performance. Pin versions and audit licensing, platform support, soundness assumptions and binary footprint before selecting crates.

- Go runtime internals, G/M/P model: https://go.dev/src/runtime/HACKING — conceptual separation of logical work, OS threads and execution resources.
- Go scheduler source: https://go.dev/src/runtime/proc.go — scheduler organization and stealing; do not port Go's stack machinery blindly.
- Go GC guide: https://go.dev/doc/gc-guide — throughput, live heap, CPU and latency trade-offs; Scatto initially uses a simpler STW collector.
- Rayon join: https://docs.rs/rayon/latest/rayon/fn.join.html — fixed thread pool and work stealing; reference for CPU join/chunking, not a drop-in managed-runtime scheduler.
- Crossbeam deque: https://docs.rs/crossbeam/latest/crossbeam/deque/ — worker-local deques, stealers and global injector; candidate implementation of audited queue primitives.
- Tokio runtime: https://docs.rs/tokio/latest/tokio/runtime/ — single/multi-thread modes and fairness assumptions; native reactor candidate.
- Tokio blocking jobs: https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html — started blocking work may not be abortable; cap and account independently.
- Rustonomicon Send/Sync: https://doc.rust-lang.org/stable/nomicon/send-and-sync.html — transfer/share distinction, unsafe implementation obligations.
- Rust atomics: https://doc.rust-lang.org/stable/core/sync/atomic/enum.Ordering.html — explicit memory ordering and publication; prefer simple synchronized state initially.

Original Scatto docs/04, 05, 12, 16, 17 and extensions/21–25 were inspected from the provided ZIPs. The live M4.1 repository was not available. No benchmark was executed against Scatto; all new performance figures are proposed targets. No implementation status is inferred from this design.

## Revision 1.0 additional references

- Go preemption implementation: https://go.dev/src/runtime/preempt.go — distinct safe-point and asynchronous preemption mechanisms; not a drop-in for stackless Scatto.
- Go allocator local cache: https://go.dev/src/runtime/mcache.go — inspiration for local allocation caches, not a required Go dependency.
- Cranelift vector types: https://docs.rs/cranelift/latest/cranelift/prelude/types/index.html — vector representation reference; pinned target-specific opcode support must be tested.
- Tokio cooperative budgeting: https://docs.rs/tokio/latest/tokio/task/coop/index.html — reference for bounded task progress, not an implementation mandate.
