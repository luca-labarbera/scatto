# 30 — Static concurrency capabilities and public APIs

> Revision 1.0: read extensions 35–39 alongside this document. The precedence register in 39 controls changed requirements and production gates.

All APIs here are proposed staged contracts. Existing `Task<T>` and `std.task` signatures take precedence until a migration ADR. No new syntax required for P0–P4; P5 explicitly requires function-value and generic effect/capability syntax review before publishing the CPU APIs. Signatures in text below are interface notation, not compilable Scatto until those features pass.

## Static model

Use compiler-derived capabilities `Transfer` (safe to move/snapshot a value into execution on another worker) and `Share` (safe to alias immutable data or trusted synchronized state on multiple workers). These are closed built-in capabilities, not user-defined traits or a general solver. Share implies Transfer for ordinary shareable values; affine transfer can exist without Share but is deferred except explicitly trusted endpoint types. Capabilities are part of canonical type/interface metadata and cache key. Evaluate recursively through finite type graphs with cycle-safe fixed point; respect original bounded generic instantiation and analysis budgets. No user `unsafe impl` or escape through erased/dynamic type. Missing generic bound fails compilation rather than inserting a runtime cast.

| Type | Initial rule |
|---|---|
| Int, Float, Bool, Unit, other scalar primitives | Share + Transfer |
| String, Bytes | Share + Transfer; immutable managed storage |
| Array<T>, Option<T>, Result<T,E>, tuples, ordinary struct/enum | Share only when every reachable constituent is Share; Transfer only for supported ordinary value types (all constituents Share initially) |
| Map<K,V> | Share when key/value shareable, existing Hash constraints remain |
| Distinct/refined values | Inherit capabilities of valid immutable base; no invariant weakening |
| File, Response, DB connection, transaction, native handle, process | Not Transfer/Share by default; reviewed adapters may opt into internal migration protocol, not implicit cross-task capture |
| Task<T> | Affine; runtime may move its frame between polls if frame eligible; user cannot copy/send it through a channel |
| Channel sender/receiver | Trusted runtime types, affine endpoints initially; explicit sender duplication allowed via typed API and bounded refcount, no unrestricted copy |

Distinguish a task frame migrating between worker threads from an application value sent to a different task. Every local live across await must be migration safe OR task must be explicitly scheduler-pinned; first multicore release chooses reject non-migration-safe live values except approved native proxies, reusing original restrictions on resources across await. Do not reject existing M4.1 safe code without identifying compatibility impact. Synchronous local operations with thread-affine objects can finish on the same thread if no suspension/cross-thread escape. Resource creation/consumption/cleanup on required owner thread enforced by wrapper, not caller promise.

Capability diagnostic proposals E5003 nontransferable value, E5004 unsafe shared capture, E5005 nonmigratable suspended frame, E5006 invalid parallel callback/effect. Check existing registry for collisions, reserve via ADR and document machine-readable fields including offending type and constituent path. Keep E5002 for lost task. No runtime fallback when static capability cannot be demonstrated.

## Structured tasks

Retain lazy creation, consuming await and scoped ownership. Add typed homogeneous gather combinator (name/shape reconciled with existing scope API): `task.all<T>(tasks: ... , limit: Int) -> Task<Result<Array<T>, TaskError>>`. Do not assume Array<Task<T>> is legal: existing ordinary Array has copyable immutable value semantics and Task is affine. Use compiler-recognized affine TaskGroup<T> with consuming builder operations if no existing affine scope container exists. Define concrete API by P4; no ordinary container may copy or discard affine children. Scope close consumes group and ensures all tasks joined. Preserve result order by admission order, regardless of completion order. If T is Result, distinguish application failures from scheduler errors; fail-fast-on-application-error is a separate explicit combinator. Group admission validates limit and global cap, returns typed error and preserves ownership or consumes/cancels input according to a documented failure contract. All task operations declare Task plus propagated child effects. No detached spawn; no implicit `go` keyword.

## Typed channels (P4)

Bounded MPSC first, single receiver; no unbounded channels, select, broadcast or zero-capacity rendezvous initially. Channel creation takes capacity in 1..configured limit and validates size; T: Share initially. Public endpoints affine, sender explicit clone via trusted refcount, each close consumes endpoint, cleanup via using. Receiver closes independently and wakes waiting senders. Last sender closes send side and wakes receiver; buffered messages drain in FIFO admission order, then receive returns None (end of stream). Concurrent producers FIFO per sender, global order is serialized enqueue order, not scheduling prediction. Send to full channel suspends the task, no blocking OS worker. Receive on empty open channel suspends. Pending senders/receivers use bounded queues, cancellation removes registration and payload roots; exactly one of delivery, closed or cancellation wins. No message disappears silently after successful send except documented receiver closure discarding remaining queue. Closing receiver drops buffered references under managed cleanup; values are ordinary immutable, not affine resources. Channel operations that wait borrow endpoint internally for duration and must restore availability on terminal completion. Until safe async borrow/proxy contract exists, expose only reviewed scope-bound channel APIs; do not fake a borrowing feature in core grammar. Endpoints themselves may migrate with owning task via synchronized native control blocks, never be implicitly copied.

Candidate interface notation:

```
channel.create<T: Share>(capacity: Int) -> Result<ChannelPair<T>, ChannelError>
channel.clone_sender<T>(sender: Sender<T> [trusted borrow]) -> Result<Sender<T>, ChannelError>
channel.send<T>(sender: Sender<T> [trusted async borrow], value: T) -> Task<Result<Unit, ChannelError>>
channel.recv<T>(receiver: Receiver<T> [trusted async borrow]) -> Task<Result<Option<T>, ChannelError>>
channel.close_sender<T>(sender: Sender<T>) -> Unit
channel.close_receiver<T>(receiver: Receiver<T>) -> Unit
```

All operations effects [Task], with cancellation semantics aligned to existing Task contract. ChannelError: InvalidCapacity, Limit, Closed; task-level cancellation at scope boundary; adapter-specific Cancelled only if existing error model requires. ChannelPair is compiler-known affine aggregate with explicit destructuring/consuming split after grammar approval; not ordinary copyable record. Do not implement pair syntax until ownership rules exist. Trusted async borrow means exclusive endpoint access for the operation lifetime, statically enforced (reject simultaneous use/close/escape); if checker cannot express it, choose consuming endpoint-return API with explicit error ownership via ADR. No general borrow checker introduced.

## CPU parallelism (P5)

Expose `std.parallel` as a core module. First feature is parallel map over immutable arrays using a named pure function as mapper, not arbitrary closure. Introduce minimally typed function values: noncapturing named functions only, exact parameter/return/effect types, no dynamic dispatch requirement; source grammar ADR adds function type and reference syntax. Implement callback invocation through versioned internal ABI (function pointer plus static metadata or compiler intrinsic specialization); forbid unsupported captures and effect widening. No unbounded specialization or recursive trait solving. Capturing closures, mutable synchronization callbacks and effect-polymorphic callbacks are later ADRs. Initial pure mapper may allocate and perform local mutation; must not read clock, random, network, external mutable state or create tasks. Task orchestration itself has Task effect. Checked arithmetic trap remains original fatal behavior; use Result for recoverable mapping errors.

Interface notation:

```
parallel.map<T: Share, U: Share>(items: Array<T>, fn(T) -> U pure, options: ParallelOptions)
    -> Task<Result<Array<U>, ParallelError>> effects [Task]
parallel.try_map<T: Share,U: Share,E: Share>(items: Array<T>, fn(T) -> Result<U,E> pure, options: ParallelOptions)
    -> Task<Result<Result<Array<U>,E>, ParallelError>> effects [Task]
parallel.join<A: Share,B: Share>(fn() -> A pure, fn() -> B pure)
    -> Task<Result<(A,B),ParallelError>> effects [Task]
```

These are proposals, not existing grammar. P5 ADR must choose exact named callback parameter syntax, options record fields and generic-bound syntax; do not infer syntax from examples. `ParallelOptions`: max_workers (positive <= runtime N, default N), min_chunk_items (positive), max_in_flight_chunks (positive <= runtime bound); automatic chunk sizing deterministic for a given input/config or explicit. Return ordered outputs, one result per input. Empty input returns empty output, no worker required. Use private indexed slots or chunk result buffers, root all partially initialized outputs, publish final immutable Array only once fully assembled. No writes by two workers to same slot; check no false sharing hot path after measuring. `try_map` stops admitting new chunks after observed error and cancels others, joins before returning first observed application error; document nondeterministic error selection for simultaneous failures. Never expose partial output unless separate explicit API.

P6 adds chunk/range operations for CPU work without intermediate large Array; `reduce_ordered` can map chunks concurrently then fold in defined order; parallel tree reduction only with documented associative contract and stable tree shape, cannot prove associativity for arbitrary function, floating point order differs; never silently change overflow/rounding behavior. Parallel iterator ergonomics can be added after this, not a prerequisite. P5 must work on one worker too, including nested scope progress, no deadlock. CPU jobs can yield between chunks; cancellation latency depends on chunk/function duration.

## Synchronization (P6, not prerequisite for P5)

Prefer channels and immutable data. Optional `std.sync` begins with trusted atomic counters and semaphore for resource throttling; atomics default sequentially consistent, numeric checked operations preserve language overflow semantics (CAS loop or error). Explicit resource ownership, permit released on all paths. No public raw mutex guard/mutable reference. Future mutex-protected cell needs exact capability, snapshot/replace semantics and no lock held across await or arbitrary user callbacks without review. Do not introduce user-managed thread handles. Race freedom does not prevent higher-level logical races, deadlocks, resource contention or inconsistent external DB transactions.
