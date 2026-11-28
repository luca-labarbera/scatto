# ADR 0032: Shared-heap multicore collector amendment to D010

Status: PROVISIONAL. This ADR defines the intended D010 extension for P1-P3.
It does not enable N>1 execution and does not claim an implementation.

Date: 2026-11-28

Owner instruction: continue the multicore work under the revision-1.0 addendum.
Explicit owner approval of this ADR is still required before P1 or P2 is marked
passed.

## Context

D010 currently locks a precise, nonmoving, stop-the-world tracing collector on
one managed thread. The current runtime confirms that baseline: `HEAP` owns a
global mutex, root frames are a global LIFO vector, allocation may collect while
that mutex is held, and task roots are snapshotted through a separate global
task table.

Revision 1.0 requires actual execution on multiple managed workers while
preserving the same language semantics. Per-worker heaps or isolated workers
would not satisfy that requirement. Removing the current collector or enabling
threads before root publication is complete would create an unsound runtime.

## Decision

### Compatibility boundary

- D010 remains the historical specification of the initial collector.
- Scatto keeps one precise nonmoving mark/sweep managed heap per process and
  one logical managed heap, not one heap per worker.
- N=1 remains the default and the only enabled mode until every applicable
  P2/P3 safety gate has executable evidence.
- N>1 must be an explicitly requested mode once available. A request for N>1
  must never silently fall back to N=1.
- Isolates remain an optional later design and are not a substitute for shared
  managed multicore execution.

### Worker and root ownership

- Every managed worker has an explicit registration containing its worker ID,
  root-stack head, current task/frame identity, safepoint state and observed
  collection epoch.
- Root frames become worker-owned. A worker may publish a frame only after the
  heap coordinator can observe the worker as registered and parked or
  safepoint-safe.
- Pending task payloads, scheduler queues, active native boundaries and
  compiler root frames are all part of the complete root snapshot. An unknown
  or unregistered worker makes collection fail closed.
- Root push/pop order is preserved within a worker. Cross-worker root transfer,
  if introduced, must use the explicit frame-transfer protocol approved in P2;
  raw root entries are never copied between workers by convention.

### Allocation and collection

- The first multicore implementation retains one heap lock and one
  stop-the-world reference collector. A global allocator lock is permitted on
  the bootstrap path; worker-local allocators are a later measured optimization.
- Allocation is a safepoint. Poll entry, task scheduling boundaries, managed
  adapter boundaries and loop back edges also expose cooperative safepoints.
- The collector may mark and sweep only after every registered worker has
  acknowledged the collection epoch and no worker can access or mutate managed
  objects. The coordinator owns that invariant.
- A safepoint or registration timeout is a fatal, diagnosable runtime failure.
  The collector must not sweep with an incomplete worker set and must not claim
  success after a failed rendezvous.
- The collector must preserve the existing object descriptors, shadow-root
  descriptor format, nonmoving address identity and finalization/resource
  cleanup rules until a separate ABI ADR replaces them.

### Native boundaries

- Managed pointers may not remain live in native code while another worker may
  trigger a collection. A transition either pins a validated root for the
  duration of the call or copies native data before leaving the managed
  boundary.
- Blocking adapters execute on a bounded native/blocking pool and never hold a
  heap lock or a managed pointer while waiting. Their handles remain opaque and
  generation-checked.
- A native call that has not acknowledged its boundary participates in the
  rendezvous and prevents unsafe collection.

### Synchronization

- The initial design uses mutexes and sequentially consistent atomic handoff
  for worker registration, epoch publication and wake state. Lock-free queues
  are not required for correctness.
- No public atomics, raw mutexes or shared mutable managed references are
  introduced by this ADR.
- Transfer and Share capabilities remain type-system work in P3/P4. A value
  being physically reachable from two workers is not evidence that the source
  language permits sharing it.

## Alternatives rejected

- One heap per worker: changes observable object identity and cannot share
  managed immutable graphs without serialization.
- Isolate-only parallelism: does not provide the requested shared-heap M:N
  model and would be presented as a different feature.
- Concurrent or moving collection now: adds write barriers, relocation and
  cancellation complexity before the STW protocol is proven.
- Per-worker allocators now: postpones the hard root/rendezvous invariants and
  risks unmeasured fragmentation and accounting divergence.
- Enabling N>1 immediately: violates the required sequential safety gates and
  would be an unsupported production claim.

## Consequences

- P1 must extract worker context and root ownership without changing N=1
  observable behavior.
- P2 must prove complete root enumeration, epoch participation, nested task
  roots, native-boundary quiescence, allocation failure and safepoint timeout
  behavior before any N>1 user execution is exposed.
- P3 may add the scheduler and work stealing, but it inherits this collector
  contract. Scheduler changes cannot weaken root publication or collection
  participation.
- Performance work starts after the correctness protocol. Any allocator cache,
  parallel mark or concurrent marking requires measured evidence and a new ADR.

## Required evidence

- T-P04 through T-P06 and T-P13, including every-allocation collection,
  concurrent worker registration, idle-worker exit, outstanding native calls,
  nested task results and repeated descriptor validation.
- A deterministic rendezvous harness with forced interleavings.
- Native stress fixtures on macOS arm64 and later Linux x86_64.
- Explicit records of unsupported instrumentation and any generated-code
  coverage gap; no claim that ASAN/Miri proves Cranelift-generated code.

## Impacted specifications

- `docs/00-decisions.md`
- `docs/04-runtime-abi.md`
- `docs/05-effects-concurrency.md`
- `docs/extensions/27-multicore-adr.md`
- `docs/extensions/29-multicore-gc.md`
- `docs/extensions/33-multicore-roadmap.md`
- `docs/22-native-adapter-inventory.md`
