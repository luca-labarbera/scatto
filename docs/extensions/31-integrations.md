# 31 — Native adapters, Go bridge, sandbox and diagnostics

> Revision 1.0: read extensions 35–39 alongside this document. The precedence register in 39 controls changed requirements and production gates.

## Adapter contract

Audit every existing native entry point and record classification, owner/thread affinity, blocking behavior, managed pointer use, effect and cancellation behavior. Categories: short bounded managed call; native-only offload using copied data/IDs; thread-affine proxy; unsupported under multicore. Default unknown adapter to unsupported, not thread-safe. Any trusted adapter that exposes mutable external state must synchronize it or use exclusive ownership. A resource must not be closed while an offloaded call still owns/borrows it. Resource close during cancellation waits for acknowledgment or returns a documented failure; fatal process termination is not graceful close.

HTTP/net: reactor handles native connections, TLS, buffers and completion IDs. Maintain connection limits across workers, verified TLS, deadlines, cancellation, redirects and permission checks. Pool ownership explicit. Socket/Response affine; no implicit sharing or leaking response bodies. Use bounded streaming queues and avoid per-request OS thread. SQLite: connection/transaction affine; select reviewed engine thread mode; for first adapter use dedicated native owner with bounded queue and prepared statements, no connection object sent directly between managed tasks. Multiple independent connections may execute according to database locking rules; parallelism does not eliminate SQLite's write-lock contention. PostgreSQL/Redis: pooled connections with explicit lease, backpressure and rollback/close handling; no concurrent use of single connection unless protocol/adapter supports it. Native C/Rust bindings: preserve ABI version and descriptor-based marshaling, validate thread affinity and cancellation; no new callbacks until registered-worker and root lifetime protocol specifically reviewed.

Go orchestration: preserve X3.3/X3.4 local IPC, framed typed messages, timeouts, IDs and explicit idempotency. A Scatto process can execute multiple independent requests concurrently under bounded admission; Go host must respect advertised max in-flight and cancellation acknowledgments. No direct Go runtime linking or passing GC refs; native threads, Go process and Scatto process have separate heaps. Temporal retry behavior belongs to orchestrator, not scheduler. Test one Go orchestrator with multiple Scatto CPU/IO jobs, compare sequential and concurrent outputs; prevent overload when Go starts multiple worker processes each with default N. Operator sets per-process worker limit and total CPU/memory budget. Optional isolate processes remain appropriate for hostile/untrusted code and hard termination, not a required step for normal parallel execution.

## Operator-facing settings

Candidate runtime manifest/CLI settings, reconcile with existing manifest before implementation; names not actual CLI flags yet:

```
[runtime]
workers = 4
max_tasks = 16384
max_channel_capacity = 4096
max_channel_waiters = 4096
blocking_workers = 4
max_blocking_jobs = 256
max_heap_bytes = 268435456
```

These are example limits, not tuned defaults. Define a finite default for every limit and documented maximum. Worker count absent means OS available parallelism. Account for queued work, native bytes, descriptors, completed retained results and channel buffers; checking only live managed allocations is insufficient. CLI `scatto run --workers N` is proposed, plus documented setting for direct execution of AOT binaries (e.g. SCATTO_WORKERS, reviewed before adoption). Operator restrictions override untrusted project requests; cannot raise sandbox limits through env or child tasks. Record actual N in runtime stats, no silent fallback. Direct binary must honor equivalent runtime bounds and permission policy; runtime checks alone are not OS sandbox. Define error when requested worker count cannot be established; do not start a partially initialized pool.

## Security and tooling

`scatto sandbox`: all managed workers inherit the same execution context and restrictions; no new privileges via native pool or Go bridge. Child task may narrow context only. Enforce process-level thread/memory/CPU quotas where supported. OS sandbox backend is independent of task isolation; audit checks for unrestricted native adapters. `scatto doctor` reports compiled runtime ABI, actual CPU/worker support, unsupported target/adapter, benchmark baseline status, configuration limits and GC mode. `scatto explain` documents concurrency diagnostics and fixes; do not suggest unsafe annotation to silence transfer checks. `scatto doc`, `search`, `api search`, `ask`, MCP and `skills` derive signatures from installed toolchain and exact capability stage. Example queries: 'run CPU work across 8 cores', 'why cannot I send a SQLite connection?', 'bounded producer consumer with cancellation', 'measure GC pause with 4 workers'. Each recipe must state availability and pass doctest before advertised.

Propose `scatto run --runtime-stats` or existing instrumentation extension, not a second monitoring command. JSON schema version required; stats include wall time, configured and actual managed worker count, active high-water, native thread counts, tasks/channels/queue high-water, steals, GC epoch count/rendezvous/pause/live bytes, errors and dropped admissions. Privacy: no user payloads, env secrets or filesystem paths. Stats report support/disabled status rather than inventing zero. Keep regular stdout separate from diagnostics/stats.
