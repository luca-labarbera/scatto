# P4-P8 decision packet

Status: proposals for owner/maintainer review. Nothing here is implemented or
ratified. No source syntax, runtime behavior or public API is enabled by this
document.

The purpose is to make the remaining P tickets implementable in dependency
order without inventing contracts during coding. Each decision states the
smallest option consistent with extensions 30-39; alternatives are recorded so
the owner can reject a choice explicitly.

Executable contract models for P4-P6 are in
`crates/scatto-runtime/tests/parallel_contract_model.rs`. The complete P7
adapter classification is in
[`docs/implementation/multicore/P7-ADAPTER-CLASSIFICATION.md`](docs/implementation/multicore/P7-ADAPTER-CLASSIFICATION.md), and the P8
process/database ownership matrix is in
[`docs/implementation/multicore/P8-PROCESS-DB-OWNERSHIP.md`](docs/implementation/multicore/P8-PROCESS-DB-OWNERSHIP.md). These artifacts
reduce implementation ambiguity but do not ratify syntax, APIs or runtime
behavior. The P5 model additionally pins ordered-only output and
first-observed error selection without partial publication; the P4 model pins
exact-once pending-send resolution across delivery, close and cancellation.
The P6 model pins recursive immutable-capture validation and fail-closed
diagnostic paths.

## P4.1 Capability derivation

Decision: implement `Transfer` and `Share` as closed compiler facts.

Recommended rule:

- Scalars, `String`, `Bytes`, and immutable `Array`/`Map`/tuple/record/enum
  values derive `Share` when every reachable constituent is `Share`.
- `Share` implies `Transfer` for ordinary immutable values.
- Affine resources, native handles, database connections/transactions and
  `Task<T>` are neither `Transfer` nor `Share` unless a trusted adapter has an
  explicit reviewed exception.
- The analysis is a cycle-safe fixed point over the finite type graph, using
  the existing bounded type-weight/instantiation limits. A missing fact is
  failure, not a runtime cast or an “assume safe” default.
- Capability facts participate in canonical interfaces, cache fingerprints and
  diagnostic paths.

Codes: ADR 0034 reserves `E8001` (not transferable), `E8002` (not shareable),
`E8003` (non-migratable suspension local), `E8004` (bad callback/effects) and
`E8005` (unsupported function/closure form). `E5002`/`E5003` are unchanged.

Required negative fixtures:

- a `ReadFile` or native handle captured into a parallel task;
- a struct containing a non-shareable nested field;
- a generic type where one substitution makes the value non-shareable;
- a local live across `await` whose migration fact cannot be established;
- unchanged diagnostics when the feature remains staged off.

## P4.2 Task group shape

Decision needed: exact affine `TaskGroup<T>` interface.

Minimal recommendation:

- Keep lazy `Task<T>` and consuming `await` unchanged.
- Add a compiler-recognized affine group type, not an ordinary record/array.
  Ordinary arrays cannot hold affine `Task` values.
- Group creation is bounded and empty-by-default.
- Adding a task consumes both the group and the task and returns either the
  updated group or a typed admission error. A failure contract must state
  whether the input group/task is returned, consumed or cancelled; it cannot
  silently drop either.
- Joining consumes the group, joins every admitted child, and returns results
  in admission order. Scheduler errors are separate from application `Result`
  payloads.
- Scope exit joins or cancels according to one documented fail-fast policy.
- No `spawn`, detached task, implicit goroutine, or ordinary container that can
  copy/drop a task.

Open API choices to ratify before code:

1. `std.task` versus a new `std.scope`/`std.parallel` namespace.
2. Whether the first group builder returns `Result<TaskGroup<T>, ...>` or uses
   a scope-local operation that cannot fail outside admission.
3. Exact spelling of the bounded limit and how the error carries ownership.

## P4.3 Channel endpoint ownership

Decision needed: borrowing versus consuming endpoint API.

The language has no general borrow checker and no async borrow syntax. The
minimal safe choice is therefore a **consuming endpoint-return API** for the
first slice:

- `send`/`recv` consume the endpoint and return it together with the operation
  result; cancellation/error must still return or explicitly discharge it.
- `Sender` may be duplicated only through one trusted bounded operation.
- `Receiver` is single-owner.
- Capacity is `1..runtime_limit`; zero-capacity rendezvous is not in the first
  slice.
- On send-to-full or receive-from-empty, the task becomes `Waiting` with a
  registered wake. It never blocks an OS worker.
- Close is consuming and wakes the opposite side.
- Buffered values are FIFO and rooted until delivery/close/cancellation.
- Pending send payloads and waiter registrations are bounded and counted.

Reject the trusted async-borrow notation until a separate ADR defines exclusive
borrow lifetime across suspension. A consuming API is more verbose but is
implementable without adding a general borrow checker.

## P5.1 Named function value grammar

Decision needed: type/reference syntax for noncapturing named functions.

Minimal recommendation compatible with the existing grammar:

- A function type is an explicit type atom:
  `fn(<types>) -> <type> [effects [<effect>...]]`.
- A named function is referenced by a normal path in a function-type context;
  no new `&`, `::`, closure or lifetime syntax in P5.
- Function identity includes parameter/result types and the exact declared
  effect set. No implicit narrowing or widening.
- Function values are noncapturing only in P5. A referencing path must resolve
  to a named function with an exact type match; unresolved/dynamic dispatch is
  `E0003` until the grammar ADR is ratified and `E8005` after a closure surface
  exists.
- The value is immutable and non-comparable; it cannot be stored in a resource
  or smuggled through an erased generic.

This is a proposal only. The grammar and HIR/MIR interface definitions land in
one ADR before parser changes.

## P5.2 Callback ABI and mapper contract

Decision needed: internal callback representation and exact `std.parallel`
shape.

Recommended minimal contract:

- Internal callback identity is a compiler-generated, versioned descriptor
  containing code identity, arity, parameter/result layouts, effect row and
  (later) capture layout.
- No unchecked `transmute` from a generic Scatto value to a function pointer.
- `map` and `try_map` require `T: Share`, `U: Share` (and `E: Share` for
  `try_map`) and a pure callback. `join` requires both callbacks pure and
  results shareable.
- Chunking is deterministic: fixed bounds from `ParallelOptions`, ordered
  output slots, one writer per slot, no work for empty input.
- `max_workers` is a ceiling within the runtime pool, not a request to create a
  new pool. `max_in_flight_chunks` is bounded by admission.
- Application `Err` from `try_map` is preserved in the documented nested result
  shape; scheduler failure is separate. First observed application error wins
  only after already admitted chunks are joined/cancelled.
- Nested calls use work-first scheduling and must make progress at N=1.
- Any unsupported callback compiles to a stable diagnostic and no executable.

The exact option field names, generic-bound syntax and return nesting must be
ratified with the grammar ADR; extension 30 supplies the proposed fields, not
permission to publish them early.

## P6.1 Capturing closure representation

Decision needed: environment ABI and capture policy.

Recommended minimal representation:

- Closure = typed code identity + immutable environment blob + precise capture
  descriptor.
- Free variables are ordered deterministically by declaration/source position,
  not hash-map iteration.
- Captures are snapshots; rebinding the source local later cannot mutate the
  environment.
- Escaping environments allocate on the managed heap and are rooted for every
  outstanding invocation and parked result.
- Reject for the first supported surface: affine captures, native handles,
  mutable shared cells, effectful callbacks and recursive closure cycles.
- Capture/effect metadata participates in interfaces, cache keys and descriptor
  hashes.
- Captureless closures are exactly equivalent to P5 named function values.

Required fixtures are C-01 through C-05 from extension 37. No closure syntax is
published before the grammar ADR and doctest.

## P6.2 Allocator cache and synchronization

Decision: do not implement a worker-local allocator until P2/P3 measurement and
A-04 evidence justify it.

If evidence justifies it:

- Retain the central allocation path as a differential reference.
- Use segregated small-object classes and bounded worker-owned caches.
- Freeze/reconcile caches at GC rendezvous; free slots are never roots.
- Account committed, reserved, live and cached bytes separately.
- Fail closed on double free, lost accounting, cache corruption or unbounded
  retention.

For synchronization, start only with trusted sequentially consistent counters
and a bounded semaphore if their semantics are fully specified. No public raw
atomics, mutable lock guards or user-managed threads.

## P6.3 SIMD readiness

Decision needed: internal vector representation only; public SIMD is deferred.

Recommended:

- Reserve a versioned internal vector type/intrinsic table with lane type,
  lane count, alignment and exact checked arithmetic/float semantics.
- Keep scalar implementations as the semantic oracle.
- Target lowering must check the pinned Cranelift target/CPU feature support.
- No AVX/NEON claim without real codegen inspection and lower-feature fallback
  tests.
- Preserve traps, bounds, tails, NaN/signed-zero behavior and reduction order.

V-01 through V-05 apply only if a vector kernel is actually implemented.

## P7.1 Configuration precedence

Decision needed: exact CLI/manifest/environment names and precedence.

Recommended precedence:

1. trusted operator hard limit (CLI or operator policy);
2. explicit operator environment setting;
3. project manifest suggestion;
4. platform/default value.

Validation rules:

- worker count must be positive and bounded by the supported maximum;
- Linux affinity masks must be subsets of the process mask and fail closed when
  a strict request cannot be verified;
- macOS reports available parallelism and does not claim hard pinning;
- direct AOT binaries honor the same runtime bounds and permission policy;
- no adaptive resizing in the first release;
- a request for N>1 either starts the complete pool or fails distinctly.

The proposed manifest table, CLI flag and environment name remain unenabled
until a config ADR reconciles them with the live parser.

## P7.2 Stats schema and adapter classification

Decision needed: versioned JSON schema and per-symbol support flags.

Recommended:

- Add an additive schema version; keep ordinary stdout separate.
- Report support status (`supported`, `disabled`, `unsupported`, `unknown`)
  separately from counters; never emit fake zeroes for unavailable metrics.
- Include managed/native worker counts, task states, queue depths, steals,
  yields, dispatch delay, timer lateness, GC epochs/pauses, cancellation
  latency, admission rejection, allocator counters and native pool occupancy.
- Include feature/ABI/target metadata and exact effective limits.
- Omit payloads, secrets, absolute paths and native pointers.
- Classify every ABI entry as managed-safe, bounded-managed,
  native-quiescent, thread-affine or unsupported under N>1. Unknown means
  unsupported.

P7 cannot expose `--runtime-stats` or doctor multicore availability before the
support data is real.

## P8 Bridge and database ownership

Decision needed: retain the existing process protocol exactly for v1.

Recommended:

- 4-byte big-endian length + UTF-8 JSON, bounded frame (8 MiB maximum,
  configurable lower), one request in flight, hello/IDL hash handshake.
- No shared GC handle, raw Go pointer, reflection dispatcher or shell string.
- Cancellation, deadline, retry and idempotency are explicit application/transport
  fields; timeout outcome remains unknown unless the protocol proves ack.
- Process death is a transport failure, not a fabricated application result.
- Per-process worker and in-flight request ceilings are advertised and
  enforced.

Database ownership:

| Adapter | First supported ownership |
|---|---|
| SQLite | connection/transaction affine; dedicated native owner queue for the first adapter; no connection object crossing managed tasks |
| PostgreSQL | pooled connection lease; explicit transaction/rollback; no concurrent use of one connection |
| Redis | pool lease with explicit timeout/retry policy; no blind retry of non-idempotent operations |

`T-P14` and `P-B8` are the gates. No database parallelism claim may exceed the
tested adapter and locking model.

## Decision checklist before implementation

- Ratify the grammar/API ADR for each user-visible surface.
- Assign one owner and one reviewer per ABI/state change.
- Freeze limits and error ownership before adding syntax.
- Add a negative fixture and a native execution oracle for every accepted
  surface.
- Update interfaces, cache keys, diagnostics and docs in the same change.
- Record raw evidence and keep unsupported cases unsupported.
