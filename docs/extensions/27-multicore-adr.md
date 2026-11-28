# 27 — Multicore architecture ADR

> Revision 1.0: read extensions 35–39 alongside this document. The precedence register in 39 controls changed requirements and production gates.

## Required decision and supersession map

The existing design intentionally limits managed execution to one OS thread. This is safe during bootstrap but not the final product. The following changes require a reviewed ADR linked from the original decision register. Keep prior decisions as historical records, not contradictory simultaneous requirements.

| Original | Multicore target |
|---|---|
| D010 precise nonmoving tracing GC, initially one managed thread | Preserve initial mode and collector type; extend to a shared heap with multi-worker safepoints and complete root enumeration. |
| D013 cooperative structured async, later isolates | Preserve structured stackless async; make native M:N managed workers and work stealing first-class. Keep isolates optional. |
| docs/04 single-thread GC/ABI | Introduce versioned worker registration, synchronized root publication and task migration rules. |
| docs/05 single-thread reactor | Replace execution assumption only after P2/P3 pass; native reactor may stay independent. |
| M4.2 no shared managed heap | Historical requirement until multicore gate; thereafter shared *immutable* managed objects and trusted synchronization are allowed. |
| M7.3 isolates | Remain distinct from managed threads, no heap pointers across isolates/processes. |

D003, D004, D006, D009, D011, D012, D014, D017, D022, D025 and D026 remain in force. No general ownership/lifetime checker, source pointers, implicit mutable sharing, arbitrary native callbacks or changes to stable existing `Task<T>` behavior without explicit compatibility review.

## Target architecture

```
              structured task scope / CPU parallel scope
                        |        |        |
                  runnable task IDs + rooted payloads
                        |        |        |
          +-------------+--------+--------+-------------+
          | managed workers: local deques, work stealing |
          | async polls / bounded synchronous CPU chunks |
          +-------------+--------+--------+-------------+
                        |        |        |
                 shared precise managed heap
                    STW epoch rendezvous
                        |
         +--------------+-------------------+
         | native I/O reactor + bounded blocking pool |
         | opaque IDs / owned native bytes, no raw GC ptr |
         +---------------------------------------------+
```

A task is a resumable state machine, not an OS thread, not a fiber with an independent native stack. It may migrate only between polls, never in the middle of a native call stack. CPU chunks execute as synchronous calls on managed workers; they can execute concurrently with other chunks. All generated Scatto code shares the same total managed-worker budget. Native reactor and blocking workers do not execute user Scatto code by default. Separate accounting for their OS threads and resources is mandatory.

## Choice rationale

- Go runtime G/M/P is a useful conceptual model, not an implementation dependency. Retain the current async lowering rather than introducing stackful goroutines or stack copying.
- Rayon-style work stealing is appropriate for CPU workloads; Crossbeam deque is a candidate for local queues. Use mature primitives, initially favor auditable locks over novel lock-free code.
- Tokio can remain a native reactor/backend candidate. A Rust Future's Send bound does not establish Scatto GC safety. Do not use Tokio `spawn_blocking` to execute arbitrary managed code. Avoid independently sized nested schedulers.
- Shared heap plus immutable values avoids encoding/decoding every large Array, String or Bytes passed to another worker. Copying is still necessary for native boundaries, mutable ownership transfer when needed, and cross-process IPC. No guaranteed zero-copy claim.
- Keep nonmoving STW mark/sweep first, even if its pauses limit throughput. Concurrent/generational collection is a separate ADR after correctness and evidence; no unreviewed write barriers or conservative roots.

## Mandatory invariants

1. At most one poll or synchronous execution owner of each task at any time.
2. Every managed reference reachable from native stack, queued/suspended frame, result, channel, scope, native handle or adapter is rooted until its last possible use.
3. No collector scans unstable roots or sweeps while any managed worker can access the heap. No safepoint held while an uninterruptible native call can touch managed references.
4. Published ordinary values are deeply immutable; their initialization happens-before consumption. Mutable execution locals remain single-owner. Only trusted synchronized primitives can share mutable state.
5. Affine resources are never duplicated, lost or closed while a borrower/operation still uses them. Tasks are joined or terminally cancelled at scope exit, including cleanup.
6. Cancellation is a cooperative request, never forcible thread termination. No claim that a pending foreign call has stopped until acknowledged.
7. Worker, task, queue, message and native budgets are bounded and enforced before allocation or enqueue; permission restrictions apply transitively to all workers.
8. A profile requesting N managed workers either configures them explicitly and reports actual count, or errors. `N=1` is a supported reproducible baseline, not a hidden fallback.

## Non-goals

Go source compatibility, preempting arbitrary native code, arbitrary thread affinity APIs, shared global mutable variables, lock-free data structures in user code, public raw atomics/pointers, hard real-time guarantees, concurrent GC, distributed GC, GPU compute, actor framework or a rewrite of the compiler. These are not blockers to delivering multicore. Do not introduce multiple public task abstractions that overlap without a clear contract.
