# 29 — Shared heap, precise GC and memory model

> Revision 1.0: read extensions 35–39 alongside this document. The precedence register in 39 controls changed requirements and production gates.

## Migration from the original GC

Retain current nonmoving mark/sweep and descriptor format unless a concrete ABI issue is found. The bootstrap heap may use a single allocation mutex; optimize with worker-local allocation buffers/free lists only after measuring. All allocation lists and heap accounting are synchronized. Descriptors are immutable after publication, tags and sizes validated. Pointer slots initialized before exposure. Objects under construction never published partially initialized. Allocation itself can initiate GC; never request GC while holding allocator/queue/handle locks needed by the collector or other workers. No collector callback into user code, no finalizers. A shared heap is not equivalent to unrestricted shared mutation.

## Worker registration and roots

Use TLS worker context with stable registry ID, state, observed GC epoch, shadow-stack head, native transition metadata. States: Starting, Managed, ParkedGC, NativeQuiescent, IdleQuiescent, Exiting. Registry operations and transitions coordinated with the GC rendezvous protocol, so a newly registering or re-entering worker cannot escape the current epoch. Remove only after all roots transferred or discharged and no outstanding heap access. Retain the current per-function shadow-stack frame model; each OS worker owns its stack. All live managed refs nested in aggregates, including caller result slots, must be published before potentially allocating/safepoint calls. No raw managed pointer in untracked register across safepoint. Async frame retains any locals live across suspension. Unwind is forbidden at FFI; normal and cancellation returns run required cleanup/pop exactly once.

Root categories (all mandatory):

- Every registered stopped worker's published shadow stack; current task frame and any in-progress result.
- Native control-block table with New/Runnable/Running/Waiting tasks, terminal results awaiting consumers, active scopes and cancellation/timeout registrations retaining payloads.
- Channel buffers, pending send payloads, receiver handoff and completion slots, CPU chunk input/output slots, shared synchronization objects containing managed fields.
- Runtime globals and explicit strong native handles, with generation and correct release. No weak refs in first release.

Establish one authoritative owner for each root, with overlap permitted during transfer. Do not remove old root before new root is visible. Never rely on scanning arbitrary Rust memory or TLS from a running worker. Use descriptor-aware root APIs for non-stack payloads. Runtime queues holding IDs are not roots by themselves: corresponding live table entries must be enumerated. Remove task table entry only after all queue/waker refs are invalidated or generation-checked and payload consumption complete.

## STW protocol (initial implementation)

Use a coordinator mutex + condition variable and monotonic epoch; implement a correctness-first reference model before reducing locking. Design synchronization so collector does not need locks held by parked mutators. Document global lock order and assert it in debug builds.

1. Request: a worker crosses allocation threshold or test requests GC. Elect one collector, publish requested epoch under synchronization. Concurrent requests coalesce. Collector worker publishes its own roots and relinquishes managed access before collecting. No allocation lock held across request/rendezvous.
2. Rendezvous: each managed worker reaches a safepoint, spills/roots live refs, marks ParkedGC for epoch and waits. Idle/native-quiescent workers may count as stopped only if protocol guarantees no managed accesses and stable rooted state; entry to managed code checks current epoch while synchronized. Request wakes idle workers as needed. Do not forcibly suspend at arbitrary instruction.
3. Freeze: all registered mutators accounted for, no new mutator entry, root table mutation and publication quiescent or frozen under protocol. Reactor/blocking pool cannot alter managed roots in native-quiescent state; they append native completions only. Snapshot roots and verify descriptor validity.
4. Collect: iterative precise mark from all roots, sweep unreachable objects, update accounting. No concurrent heap mutation or allocation. Initial collector single-threaded; parallel marking is optional later, not necessary to enable parallel mutators.
5. Resume: publish completed epoch, restore worker state and wake all. All threads acquire synchronized visibility before touching heap. Allocation resumes with live-byte threshold recalculated. Record request-to-rendezvous time separately from mark/sweep and total pause.

A watchdog may report stuck thread, task ID, native adapter and epoch. Never time out the rendezvous and sweep anyway. GC progress requires generated code to reach safepoints and trusted native transitions to be correct. Fatal shutdown on unrecoverable invariant violation, not continuation with potentially corrupt heap.

## Safepoint placement and verifier

At function entry or bounded call interval, allocation, async poll/suspend/return, loop backedges, and all calls potentially allocating/re-entering runtime. For foreign calls that may block use native transition below. Compiler MIR verifier validates safe root publication and balanced root stack on every path including error/cancellation. Backedge poll must survive codegen optimization and cannot be removed as redundant. No safepoint inside critical native initialization unless partial object is rooted and descriptors can scan it safely. Avoid unbounded native loops touching managed refs; split or copy. No full Go-style asynchronous preemption promised. Measure loop-check overhead and GC latency before optimizing placement. GC checks do not imply task-level preemption.

## Native transition protocol

Before blocking: copy needed data to native-owned memory; retain managed objects only via already registered opaque strong handles if necessary; publish stable root state, enter NativeQuiescent under epoch lock. From then on native worker may not dereference managed addresses, allocate managed objects, mutate root table or call generated Scatto. Return native bytes/ID. Re-enter managed state only after epoch gate; materialize result into rooted storage and release handles on managed worker. Short trusted native calls accessing managed refs remain Managed, must be bounded and cannot block indefinitely; classify every adapter explicitly. OS thread-local/affine resources may pin operation to dedicated native owner; never migrate a thread-affine handle just because task frames migrate.

## Publication and memory model

Language ordinary values have immutable deep value semantics. `let mut` changes only local binding; array update creates logical new value. Copy-on-write optimization allowed only if exclusivity proven under concurrency, not by unsynchronized refcount. Publication via spawn/channel/await/parallel output uses release/acquire or common mutex; initialization before publish happens-before consuming reads. A joined completion makes writes to synchronized result storage visible to parent. GC mark bits are only mutated in STW; allocation/header metadata locks or atomic ops explicit. Default atomic semantics for any later public synchronized primitive are sequentially consistent. Never expose relaxed atomics as ordinary data access. Use Rust synchronization primitives and documented ordering; do not assume x86 ordering on ARM64.

No ordinary mutable globals, aliased mutable record fields, raw pointers or user-defined Send/Share override. Trusted native wrappers audited separately. Immutability is transitive through nested types and generic arguments; a struct containing an affine resource or synchronization endpoint is not automatically an ordinary immutable object. See 30. Runtime permission enforcement remains per execution context, cannot be elevated by scheduling on another worker.

## Performance work after correctness

P3 baseline: global heap lock and STW. Measure allocation lock wait, GC rendezvous, pause, throughput, heap high-water and fragmentation. Candidate ADRs only if data justifies: per-worker allocator caches, batched root registration, parallel mark, remembered sets/generational GC or concurrent mark. Each needs new invariants and stress tests. Do not silently switch to ARC or conservative collector. Keep N=1 and N>1 same observable language semantics.
