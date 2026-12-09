# Runtime, object model and ABI

## First implementation

M1 scalar-only codegen uses native stack locals, checked arithmetic helpers and print helper; M2/3 extend aggregate types and GC. `scatto-runtime` Rust staticlib linked into programs, small `extern "C"` entry points called by generated code. No Rust `String`, `Vec`, `Result`, trait object, panics or unstable Rust ABI across boundary. FFI boundary must catch internal panic or abort; never unwind into generated code. Internal ABI version increments on incompatible layout changes; compiler, std and runtime must match exactly. Public stable third-party binary ABI deferred. No GC finalizers, weak refs, raw pointer syntax or unmanaged heap API in user language initially.

The M0.2 bootstrap concretization is ADR 0002. Its only runtime symbol is
`scatto_rt_console_print_i64(i64) -> void`; generated `main` returns `i32`.
Symbols and ABI version are owned by `scatto-abi`. This proves the native
boundary without defining aggregate layout, GC or general Scatto entry-point
semantics.

M1.4 concretization (ADR 0007): generated local functions use Bool as
normalized I8, Int as I64 and Unit as no payload. Checked `+`, `-`, `*`, `/`,
`%` and unary negation call the stable helpers `scatto_rt_int_add`,
`scatto_rt_int_sub`, `scatto_rt_int_mul`, `scatto_rt_int_div`,
`scatto_rt_int_rem` and `scatto_rt_int_neg`. Failures call
`scatto_rt_trap(u32)`, which writes one deterministic stderr message and exits
70. Codes 1-3 are source-level arithmetic traps; code 0 and unknown codes are
reported as internal runtime failures. The optional M1.4 export is a
parameterless C-ABI wrapper returning I64, I8 or void; it does not define the
public process contract.

M1.5 concretization (ADR 0008): `std.io.print_int` lowers to
`Inst::ConsolePrintInt` and calls `scatto_rt_console_print_i64(i64) -> void`,
which writes one decimal line. The executable entry is a local parameterless
`main() -> Unit` in `src/main.sctt`; its exported C wrapper has signature
`int32_t main(void)`, calls the generated function and returns 0. Source-level
arithmetic traps still terminate with exit 70 and deterministic stderr. The
runtime archive is a trusted distribution sidecar named
`libscatto_runtime.a`, found beside the compiler or through the explicit
`SCATTO_RUNTIME_ARCHIVE` path.

M1.6 concretization (ADR 0009): test assertions lower to explicit MIR
operations and the stable symbols `scatto_rt_test_assert_eq_i64(i64, i64)` and
`scatto_rt_test_assert_bool(u8)`. A failed assertion writes the specified
deterministic line to stderr and exits only that test process with code 1.
Test executables are temporary native artifacts and do not change the
production entry contract.

## Representation

Target initially 64-bit little endian. Unit no payload (FFI represented void), Bool 8-bit storage normalized 0/1, integers/floats fixed width natural alignment. Tuples/struct fields declaration order with ABI alignment/padding; zero padding before exposing bytes to trusted adapters; do not serialize native memory as wire format. Enum layout = u32 tag (declaration-order numbering) plus aligned largest payload; validate tags at boundary. Option and Result use same tagged representation initially, no niche optimization. Distinct/refined layout identical to base but type identity kept in metadata. Strings/Bytes/Array/Map hold managed reference; object header contains kind/layout descriptor ID, size, mark bit; payload includes length, immutable content/element storage. Strings valid UTF-8 checked at creation, not NUL terminated by contract. No stable identity for value types. GC pointer = opaque managed address on nonmoving heap, only runtime/compiler manipulate it. A descriptor contains size, alignment, pointer field map or typed scanning routine for variable-sized arrays, enum tag-dependent scan; generated descriptors deterministic and validated. Aggregate return via hidden result pointer for non-scalar values initially, generated caller supplies rooted storage; scalars by platform ABI. Use one internal calling convention documented in `scatto-abi`, C bridge wrappers for native; never infer layout from Rust repr defaults.

M5.1's distinct slice adds no runtime symbol or object kind, so it does not bump
the internal ABI. MIR contains verifier-checked wrap/unwrap operations;
Cranelift forwards the declared scalar or managed handle while the type table
retains the distinct declaration identity. Root and container descriptors
recursively delegate to the underlying type, so `distinct String` and
`distinct Bytes` keep the managed pointer on the GC scan path. Map keys use the
underlying key kind.

M2.1 implements the stack-only subset of this representation under ADR 0010.
Enum payload size is the largest complete variant-field sequence and enum
alignment is the maximum variant alignment; `Option` is `None = 0`,
`Some = 1`, and `Result` is `Err = 0`, `Ok = 1`. Aggregate parameters use
borrowed caller pointers, aggregate returns use a hidden result pointer, and
the runtime `scatto_rt_copy_bytes` helper copies non-overlapping frame objects.
ABI `0.2.0` records this boundary. Heap descriptors, managed references and GC
roots remain M3.

M2.2 monomorphization replaces every type parameter before layout and MIR
lowering. Each concrete nominal application has its own declaration identity
and canonical argument list; layout equality never merges instances. Generic
templates have no runtime representation. Native calls target ordinary dense
instance functions, with the same borrowed-parameter and hidden-result-pointer
convention as non-generic aggregates. ABI `0.2.0` remains unchanged because no
runtime symbol or calling convention changed.

M3.1 concretization (ADR 0016): ABI `0.3.0` adds a non-moving, stop-the-world
mark/sweep heap with precise compiler-generated shadow-root frames. Managed
values are 64-bit opaque payload addresses; the runtime owns the allocation
list, payload-to-header map, mark worklist and sweep. Root descriptors use the
documented relative-offset blob with pointer, struct and tagged-enum kinds and
strict depth, size, alignment and offset bounds. Compiler roots cover managed
parameters, locals, temporaries, aggregate fields and every return path.

String and Bytes are immutable managed objects containing a byte length and
payload bytes; String creation validates UTF-8 and no NUL terminator is
implied. The implemented text ABI is `std.io.print`, `std.text.char_count`,
`std.text.slice_bytes`, `std.text.from_utf8` and `std.text.to_utf8`. Slices are
half-open byte ranges with `InvalidUtf8`, `InvalidBoundary` and `OutOfRange`
failures. The initial allocation threshold is 4 MiB. Setting
`SCATTO_GC_STRESS=1` collects before every allocation. Each sweep sets the next
allocation threshold to twice the live set with a 4 MiB minimum. The
[root-task executor](#gc-algorithm) can also collect before long timed waits.

M3.2 concretization (ADR 0017): runtime ABI `0.4.0` adds the container symbols,
object kinds and descriptor kinds described below. `Array<T>` and `Map<K,V>` are
immutable managed objects whose public update operations allocate a new object.
Array payloads
contain a length and aligned contiguous elements. Map payloads contain a length,
insertion-ordered entries, a per-object hash seed and a `u32` open-addressed
index; duplicate insertion replaces a value in place. The runtime validates
container descriptors, value/element layout, entry stride, table bounds and key
kinds before access.

Object kind `Array` uses root descriptor kind `Array`, and object kind `Map`
uses root descriptor kind `Map`. Both reference one child descriptor compiled
for the concrete element or value layout. GC scans every array element and
every map value through that child; managed `String`/`Bytes` map keys are marked
as pointer slots before their bytes are hashed or compared. Reserved
`IndexError.OutOfBounds` uses tag `0`. Container equality remains unavailable,
as does a public Map iteration API; insertion order is retained for the future
iteration contract. Managed task frames, native retained handles and concurrent
collection remain later work.

The current persistent representation copies the existing array or map payload
on each update. One `array.push` or `map.insert` is therefore O(n), and a loop
of n appends is O(n^2) in time and allocation. This preserves immutable
aliasing and is the measured first implementation; structural sharing or a
transient builder needs an ADR and benchmark evidence before changing the
observable value semantics or runtime ABI.

M3.4 concretization (ADR 0019): runtime ABI `0.5.0` adds the three filesystem
symbols `scatto_rt_fs_open(path_result, output)`,
`scatto_rt_fs_read_chunk(file, max_bytes, output)` and
`scatto_rt_fs_close_read(file)`. A `ReadFile` is an opaque 64-bit handle; zero
is never valid, the low 32 bits identify a table slot and the high 32 bits carry
a nonzero generation. Closing or reading a stale, invalid or already-closed
handle is safe: close is a no-op and read returns `FsError.IO`. The runtime
owns `std::fs::File` values behind a mutex; generated code never receives a Rust
type or an OS descriptor.

The fallible filesystem adapter calls receive caller-provided 16-byte result
storage. The result tag is at offset 0 (`Err = 0`, `Ok = 1`), the aligned
payload is at offset 8, and an `Err` writes the nested `FsError` tag at offset
8. `ReadFile` uses the payload as an `i64`; `Bytes` uses the payload as a
managed object address. The fixed `FsError` tags are `NotFound = 0`,
`Denied = 1`, `Limit = 2`, `InvalidPath = 3`, `IO = 4`.

`open` accepts a managed `String` path. `read_chunk` rejects negative limits and
requests above the 64 MiB managed-allocation limit with `Limit` before
allocating; EOF returns an empty managed `Bytes`, never a fabricated error
value. The adapter allocates a bounded native read buffer and then copies into
the managed object. Close is best-effort and infallible at the language
boundary. A trap or process termination still cannot guarantee cleanup.

MIR has an explicit `ResourceClose` instruction. The lowerer records lexical
`using` scopes and emits reverse-order closes before normal block exit, every
`return`, every `break`/`continue` leaving the binding scope, and the error edge
of `?`. Only `using` bindings are closed implicitly; ordinary resources require
an explicit consuming operation.

M3.5 path-policy slice (ADR 0020): `scatto run` installs indexed internal
environment variables `SCATTO_FS_READ_ROOT_COUNT` and
`SCATTO_FS_READ_ROOT_<n>` only when the manifest requests `filesystem_read` and
the operator grants it. Roots are canonical absolute file or directory paths.
The runtime resolves the requested path, compares the canonical target against
the roots, and opens that canonical target. A directory root permits
descendants; a file root permits exactly that file. Symlink and `..` escapes
return `FsError.Denied`. An absent or malformed policy fails closed. The
canonical-check/open sequence still has a residual TOCTOU window and is not an
OS sandbox; descriptor-relative enforcement and X4.1 isolation remain future
work.

M3.5 whole-file read (ADR 0021): runtime ABI `0.6.0` adds
`scatto_rt_fs_read(path, max_bytes, output)`. It validates the limit before
opening or allocating, resolves the managed path through the ADR 0020 roots,
reads at most the requested prefix from the canonical target and returns the
existing managed `Bytes` result layout. It creates no `ReadFile` handle. A
zero limit returns empty `Bytes`; negative and over-64-MiB limits return
`FsError.Limit`.

M3.5 atomic write (ADR 0022): runtime ABI `0.7.0` adds
`scatto_rt_fs_write_atomic(path, data, output)`. `scatto run` installs
`SCATTO_FS_WRITE_ROOT_COUNT` and indexed `SCATTO_FS_WRITE_ROOT_<n>` values only
after the manifest requests and the operator grants `filesystem_write`. Write
roots must be canonical directories. The runtime canonicalizes the destination
parent, requires it below a write root, rejects a final symlink or non-file, and
atomically renames a same-directory temporary file over the destination.
Existing regular-file permissions are preserved. The adapter does not fsync or
serialize concurrent writers.

`Result<Unit, FsError>` uses its normal 8-byte aggregate layout here, not the
pointer-bearing 16-byte filesystem result slot. The `u32` result tag is at
offset 0 and an `FsError` tag is at offset 4.

M3.5 clock intrinsics (ADR 0023): runtime ABI `0.8.0` adds
`scatto_rt_time_monotonic_ms() -> i64` and `scatto_rt_time_unix_ms() -> i64`.
Monotonic time starts at a process-local opaque `Instant` origin on the first
call and never decreases. Unix time is signed milliseconds from the epoch,
including pre-epoch values. Value overflow is a deterministic runtime failure,
not wrapping. These symbols expose no manifest capability; callers still
declare `Clock`.

M3.5 environment lookup (ADR 0024): runtime ABI `0.9.0` adds
`scatto_rt_env_get(name, output)`. The runner installs
`SCATTO_ENV_ACCESS_COUNT`, indexed `SCATTO_ENV_ACCESS_NAME_<n>` and, only when
present, `SCATTO_ENV_ACCESS_VALUE_<n>` after a manifest request and operator
grant. The runtime performs exact name matching and reads only this internal
allowlist; `SCATTO_GC_STRESS` and other ambient variables are not visible.
Absent or malformed policy denies every lookup. A non-UTF-8 authorized value is
rejected before process launch.

`Result<Option<String>, EnvError>` uses the normal 24-byte aggregate layout:
the outer `Result` tag is at offset 0, the inner `Option` tag at offset 8 and
the managed `String` pointer at offset 16. `EnvError` is a tag-only enum with
`Denied = 0`. An authorized absent variable is `Ok(None)`; an unauthorized
name is `Err(EnvError.Denied)`.

M3.5 secure random (ADR 0027): runtime ABI `0.10.0` adds
`scatto_rt_random_secure_bytes(length: i64, output)`. The runtime validates the
length against the 64 MiB managed-allocation limit, obtains bytes from the
operating-system CSPRNG through pinned `getrandom` 0.4.3, and writes
`Result<Bytes, RandomError>` using the normal 16-byte aggregate layout. The
outer result tag is at offset 0, the managed `Bytes` pointer at offset 8 and
the error tag also at offset 8. `RandomError` is tag-only with
`Limit = 0` and `Unavailable = 1`. Zero length returns empty managed `Bytes`
without calling the source. Source failure is never replaced by a fallback,
partial buffer or truncated result.

M3.5 JSON (ADR 0028): runtime ABI `0.11.0` adds
`scatto_rt_json_parse(input, output)`,
`scatto_rt_json_stringify(value, output)`,
`scatto_rt_json_field(value, name, output)`,
`scatto_rt_json_as_string(value, output)` and
`scatto_rt_json_as_int(value, output)`. `Value` occupies 16 bytes: a managed
document pointer at offset 0 followed by a 32-bit root-node index at offset 8.
The JSON document is one immutable managed object with a private tagged node
table, data pool and reference table; it contains no additional managed
pointers and is kept alive through the `Value` root descriptor. `JsonError`
occupies 16 bytes with a 32-bit variant tag at offset 0 and a managed path
pointer at offset 8. The function results use the normal 24-byte result
aggregate. `parse` and `field` return `Result<Value, JsonError>`;
`stringify` and `as_string` return `Result<String, JsonError>`; `as_int`
returns `Result<Int, JsonError>`. All five calls are pure and declare no
effect.

M3.5 process arguments (ADR 0029): runtime ABI `0.12.0` adds
`scatto_rt_env_args(descriptor)`. The compiler supplies the object descriptor
for `Array<String>`. The runtime reads arguments after the executable path,
validates UTF-8 and the 4,096-argument/64-MiB bounds, allocates a persistent
managed array and roots it while constructing each managed `String`. The
result is an 8-byte managed pointer. The function is callable only when the
runner has set the internal `SCATTO_ENV_ARGS_ALLOWED=1` marker after an
`args = true` manifest request and an operator `env` grant. Direct execution
fails closed with exit code `70`. The marker is not readable through
`scatto_rt_env_get`.

M4.1 tasks (ADR 0031): runtime ABI `0.13.0` adds
`scatto_rt_task_new(poll_fn, payload, payload_size, payload_align,
root_descriptor) -> i64`, `scatto_rt_task_await(handle, output,
result_offset, result_size) -> i32` and `scatto_rt_task_cancel(handle) -> i32`.
A task handle is a nonzero low-32-bit slot plus one and a nonzero high-32-bit
generation. `task_new` copies an aligned payload of at most 1 MiB, validates
the payload root descriptor against the exact size and alignment, and returns
zero on invalid metadata or table exhaustion. The callback returns
`TASK_STATUS_READY = 0` or `TASK_STATUS_PENDING = 1`; ABI `0.15.0` adds
`TASK_STATUS_YIELD = 2` (ADR 0041).

The bounded table holds at most 65,536 live tasks. `New`, `Runnable`, `Running`,
`Waiting`, `Complete` and `Cancelled` transitions are monotonic; terminal
handles are consumed. A callback runs without the task-table lock so it may
await a child task or trigger GC. Pending payloads remain precise GC roots until
the task is consumed. A `Pending` callback must publish an internal wake before
returning; a missing wake is a bounded protocol failure, not permission to spin.
Cancellation succeeds only before execution starts and returns 2 for a running
or waiting callback; a cancelled slot is consumed and a later await reports an
invalid handle. `task_await` returns 0 on success, 1 for an
invalid/consumed/double-awaited handle, 3 for callback, lost-wake or
result-range failure and 4 for a terminal-state invariant failure.

The sequential first compiler slice creates a lazy `TaskCreate`, copies
arguments into a typed payload and drives it with `TaskAwait`. Nested awaits,
scalar and aggregate results and managed captures are native-tested. The
process wrapper roots an async `main` as a task and awaits it. Generated poll
functions return Ready only in the M4.1 sequential slice under ADR 0035; the
nonblocking poll, saved resume state and exact local restoration are the M4.2
runtime/frame gate. The internal Pending callback tests do not claim a public
suspension API.

P1 frame activation (ADR 0037): runtime ABI `0.14.0` keeps the task symbols
and Ready/Pending status values unchanged but extends the payload copied by
`task_new` to the complete verified async frame. `TaskCreate` and the async
process-entry wrapper both allocate `AsyncFrame::size` at `AsyncFrame::align`,
zero the hidden header and spill slots, preserve the source result/parameter
offsets, and pass the target-specific root descriptor. `async fn main() -> Unit`
therefore has a non-empty frame. The generated poll still executes the
verified body as a state-dispatched poll under ADR 0042: the hidden header
selects the start or exact resume block, locals are frame-relative, and a
parked parent returns Pending without replaying the prefix of its await block.

P1 yield status (ADR 0041): runtime ABI `0.15.0` adds
`TASK_STATUS_YIELD = 2` without renumbering Ready or Pending. On `Yield` the
runtime requeues the same task once, keeps it runnable, leaves waiter edges
untouched and does not reset the await poll guard; a full queue at that moment
is a fail-closed runtime failure. ABI `0.17.0` adds the first generated
checkpoint consumer below; it has no N>1 or fairness guarantee. The runtime
keeps its own copy of the constant because the conformance and CLI harnesses
compile it standalone with `rustc` and only `--extern getrandom`.

P1 resumable await (ADR 0042): runtime ABI `0.16.0` adds
`scatto_rt_task_await_into(child, parent_result_offset, result_size) -> i32`.
The active parent is obtained from the worker task context; the operation never
retains a caller stack pointer. It validates the destination against the
parent's exact frame descriptor, attaches the existing single waiter edge,
returns `TASK_STATUS_PENDING = 1` after queueing a lazy child, and copies a
retained completion into the parent frame before returning
`TASK_STATUS_READY = 0`. `TASK_STATUS_FAILURE = 3` is the internal failure
result. The single-worker queue driver dispatches child handles while the root
is parked; `task_await` retains its legacy signature for process entry and
other root callers. No source API or N>1 mode is added.

P1 async loop checkpoints (ADR 0044/0045): runtime ABI `0.17.0` adds
`scatto_rt_task_checkpoint() -> i32`. An async `while` loop gets an empty
checkpoint block before its condition. The initial entry, backedge and
`continue` target that block. The generated poll charges one work unit; result
`1` means the poll stores the checkpoint resume state, writes
`resume_reason = 2` and returns `TASK_STATUS_YIELD = 2`, result `0` continues.
The checkpoint block is empty and resumes before the loop condition, so no
effect or expression is replayed. ADR 0054 makes a live `using` at loop entry
eligible by carrying its direct resources in the checkpoint terminator for the
cancellation/deadline branch; a budget `Yield` preserves them for resume. The
hidden header's `resume_reason` is `1` for await and `2` for a budget yield;
`state = u32::MAX` remains the completed marker. The function fails closed
outside a dispatched managed task. Under ADR 0049 the checkpoint also observes
a process-global monotonic GC epoch before charging its work unit. N=1 has no
concurrent collector, so this is not a stop-the-world rendezvous; public
deadline admission, composite cleanup and native-boundary quiescence remain
separate open gates.

P1 checkpoint cancellation (ADR 0051): runtime ABI `0.18.0` extends
`scatto_rt_task_checkpoint() -> i32` with result `2`, meaning the current task
must terminate as cancelled. Cancelling a `Running` or active task records a
sticky request and keeps the existing return value `2`; it does not mutate the
running task immediately. At an eligible checkpoint the runtime observes the GC
epoch, checks the request, then charges the budget only when no cancellation is
pending. Generated code writes `state = u32::MAX`, writes
`resume_reason = 3`, and returns `TASK_STATUS_CANCELLED = 5`. The runtime
verifies the request, marks the task `Cancelled` and removes it after the poll
callback returns. Checkpoint result `0` continues and `1` is the existing
budget `Yield`. Completion still wins over a late cancellation request.
ADR 0054 makes loops with a live `using` resource checkpoint-eligible:
cancellation closes the listed direct resources in reverse lexical order
before writing the terminal state. Composite affine ownership and native
cleanup callbacks remain open.

P1 internal checkpoint deadlines (ADR 0052): runtime ABI remains `0.18.0`.
`TaskRecord` carries one optional absolute monotonic cancellation deadline,
separate from the internal wake timer. A due deadline sets the same sticky
cancellation request, wakes a `Waiting` task through the bounded runnable
queue and is observed by a `Running` task at its next eligible checkpoint.
The generated code consequently reuses `TASK_CHECKPOINT_CANCELLED`,
`TASK_STATUS_CANCELLED = 5` and `TASK_RESUME_REASON_CANCEL = 3`; no new
terminal status or resume reason is introduced. Completion still wins if the
task returns `Ready` first. Deadline admission is internal-only: no C ABI
symbol or public timeout API is exposed. ADR 0054 supplies direct live-`using`
cleanup before the same terminal state; composite cleanup, public
scope/timeout admission, the P2 multi-worker registry, a real rendezvous,
fairness and N>1 remain open.

P1 native transition quiescence (ADR 0053): runtime ABI remains `0.18.0` and
no new entry point is added. The current blocking adapters
`scatto_rt_fs_open`, `scatto_rt_fs_read`, `scatto_rt_fs_read_chunk`,
`scatto_rt_fs_write_atomic` and `scatto_rt_random_secure_bytes` copy managed
inputs to native-owned memory and enter an internal TLS native transition
before blocking. While active, managed allocation, GC, root mutation and task
operations fail closed with exit 70. Exit refreshes the observed GC epoch
before managed result materialization. This is a single-owner transition
primitive, not a P2 worker registry or a real multi-worker rendezvous. Console
output, JSON safepoints, owned native completion queues and N>1 remain open.

M3.1 has no source-level constructor for arbitrary invalid Bytes. The runtime
validates malformed UTF-8 and `from_utf8` maps it to `InvalidUtf8`, but a Scatto
program can currently observe that variant only when a later Bytes API supplies
invalid input.

## M3.5 pure path builtins (ADR 0059)

Runtime ABI `0.19.0` adds seven pure entry points:
`scatto_rt_path_normalize`, `scatto_rt_path_join`, `scatto_rt_path_parent`,
`scatto_rt_path_file_name`, `scatto_rt_path_extension`,
`scatto_rt_path_stem` and `scatto_rt_path_is_absolute`.

Each input is a live managed String. The output layout is the compiler's normal
tagged `Result` layout: string results contain the `String` pointer at offset
8; optional-string results contain the nested `Option` tag at offset 8 and its
pointer at offset 16; boolean results store the tag at offset 0 and the bool at
offset 4. `PathError` is tag-only (`0 = Invalid`, `1 = TooLong`). The runtime
does not expose a Rust enum layout.

The implementation is lexical and POSIX-only. It performs no filesystem,
environment, symlink or cwd lookup and requires no capability. Empty/NUL input
is `Invalid`; inputs and results are capped at 1 MiB with checked arithmetic
and `TooLong`. Lexical normalization does not replace the canonical path checks
or grants used by `std.fs`.

## M4.2 structured task combinators (ADR 0060)

Runtime ABI `0.20.0` adds `scatto_rt_task_join(i64, i64, *const
TaskJoinSpec) -> i32`. The compiler builds and validates a version-1 internal
descriptor containing the mode (`join2`, `try_join2` or `timeout`), timeout,
parent-frame result slots and the nested Result, tuple and error offsets. The
runtime validates every destination against the parent root descriptor before
starting either child.

Both join children enter before either is polled and are consumed once. The
operation drains nested task transitions, requests cancellation of a live
sibling after the first `try_join2` application error or deadline, and waits
for all children to become terminal. The first observed terminal cause wins;
derived sibling cancellation cannot replace an application error. `join2`
writes `Ok((A, B))`, `try_join2` writes `Ok(Ok((A, B)))` or `Ok(Err(E))`, and
`timeout` writes `Ok(T)` or the corresponding closed `TaskError` tag.

Timeout is monotonic and cooperative. Zero returns `Timeout` without starting
the child; negative values and deadline overflow return `InvalidTimeout`.
The existing task limits and N=1 scheduler remain in force. No arbitrary
scope, composite resource ownership, Tokio dependency or N>1 claim is added.

## M4.3a reactor completion ingress (ADR 0067)

Runtime ABI `0.21.0` adds `scatto_rt_reactor_post(i64, u32, u32) -> i32` and
`scatto_rt_reactor_drain() -> i32`. `reactor_post` is callable from any thread
(the network adapter's reactor thread) and pushes one bounded completion into
the process-global `ReactorInbox`; it never touches the task table. It returns
`0` on success, `1` when the inbox is full and `2` for an invalid target (zero
handle or zero generation).

`reactor_drain` runs on the managed thread under the task table lock. It drains
the inbox and settles each completion against the matching task under a
generation check: a completion whose decoded generation does not match the
record, an unknown handle and a terminal task are discarded without touching
managed state, so a stale or cancelled completion cannot write a freed frame.
An applied completion records the status for the waiting poll and wakes the
task through the existing queue. It returns the number of completions applied.

The default runtime stays TLS-free; `reactor_post` is the integration point for
the opt-in `libscatto_net_adapter.a` (packaging option 2). No source syntax,
scheduler N>1 mode or public API is added.

## M4.3a HTTP values and lazy tasks (ADR 0067, S3f/S4)

Runtime ABI `0.22.0` adds the compiler-recognised `std.http` execution surface:

```text
scatto_rt_http_defaults() -> i64
scatto_rt_http_get_task(url: i64, options: i64, submit: usize,
                        root_descriptor: usize) -> i64
scatto_rt_http_body_task(response: i64, max_bytes: i64, mode: u32,
                         root_descriptor: usize) -> i64
scatto_rt_http_close(response: i64) -> i32
scatto_rt_http_complete(request_id: u64, error: u32, http_status: u32,
                        body: *const u8, body_len: usize) -> i32
```

`http_defaults` creates the immutable managed-Bytes `RequestOptions` payload
(`timeout_ms: u64`, `max_redirects: u32`, `max_body_bytes: u32`). A `Response`
is a generation-checked scalar table handle. `http_close` consumes it and
returns `0`; a stale handle returns `1`.

The HTTP task payload is exactly 24 bytes: the 16-byte source `Result` (tag at
offset 0, payload at offset 8) followed by the runtime request id at offset 16.
`http_get_task` copies the URL and options, creates a lazy task with the
runtime poll and invokes the adapter submit function pointer. The adapter
copies its inputs, returns without blocking, and later calls
`http_complete`, which copies the response body and posts a generation-checked
reactor completion. `body_*` tasks consume the response immediately and produce
their body or the documented `BodyLimit`/`InvalidUtf8` error on the managed
thread.

`HttpError` is a scalar tag in the Result payload (`InvalidUrl = 0` through
`Cancelled = 9`), never a managed pointer. The top-level await loop drains
reactor completions before checking task state and waits on the reactor inbox
condition variable when no timer is armed, so the managed task poll performs no
network I/O and does not block.

Adapter ABI `2` adds `scatto_net_adapter_submit`; adapter-owned symbols remain
outside `ALL_RUNTIME_SYMBOLS`. The runtime has no link-time reference to the
adapter or TLS.

## M4.3b request options and custom headers (ADR 0083)

Runtime ABI `0.24.0` adds three pure managed-value builders:

```text
scatto_rt_http_options(timeout_ms: i64, max_redirects: i64,
                       max_body_bytes: i64) -> i64
scatto_rt_http_header(name: i64, value: i64) -> i64
scatto_rt_http_with_header(options: i64, header: i64) -> i64
```

`RequestOptions` version 2 is a managed `Bytes` payload. The first 32 bytes
contain `timeout_ms: u64`, `max_redirects: u32`, `max_body_bytes: u32`, format
version `2`, flags (`0` valid, `1` invalid), header count and a zero reserved
word. Header records follow as `u32 name_len`, `u32 value_len`, name bytes and
value bytes. `Header` uses the same single-record encoding.

Limits are 64 headers, 128 name bytes, 4096 value bytes and 16 KiB of total
record bytes. Names must be non-empty ASCII tokens and values printable ASCII
or tab. `Host`, `Content-Length`, `Transfer-Encoding`, `Connection`,
`Keep-Alive`, `TE`, `Trailer`, `Upgrade`, `Proxy-Authenticate` and
`Proxy-Authorization` are rejected before submission. `with_header` preserves
insertion order and marks the result invalid when a bound is exceeded; the
runtime then fails closed as `HttpError.Protocol`.

Adapter ABI `3` changes `scatto_net_adapter_submit` to carry borrowed header
records. The adapter validates and copies them before returning. No managed
pointer is retained beyond the call and the base runtime remains TLS-free.

## M4.3c session options slice 1 (ADR 0090)

Runtime ABI `0.25.0` adds the two pure `SessionOptions` builders:

```text
scatto_rt_http_session_options(max_idle_connections: i64,
                               max_idle_connections_per_host: i64,
                               max_idle_age_ms: i64,
                               cookie_jar: i64, output: *mut u8) -> i32
scatto_rt_http_with_redirect_origin(options: i64, origin: i64,
                                    output: *mut u8) -> i32
```

Both write the compiler's 16-byte `Result<SessionOptions, HttpError>` layout
(`tag` at offset 0, success handle or error tag at offset 8). `SessionOptions`
version 1 is a pointer-free managed `Bytes` payload. Its 32-byte header stores
format version `1`, flags, the two pool counts, idle age in milliseconds, the
cookie-jar flag, the origin count and a zero reserved word. Each origin record
is a little-endian `u16` byte length followed by the canonical
`https://host[:port]` bytes.

Pool counts are bounded to `0..=64` and `0..=16`; idle age is `1000..=300000`
ms. Invalid pool values or an origin-count overflow return
`HttpError.Protocol`. Origin input may be a bare HTTPS authority or the same
authority with one trailing `/`; canonical output drops that `/`. Hosts are
lowercased, DNS labels are bounded and validated, bracketed IPv6 is parsed with
Rust's standard parser, and the default port `443` is removed. Non-HTTPS input,
userinfo, wildcards, other paths, queries, fragments and malformed ports return
`HttpError.InvalidUrl`. Duplicate canonical origins are idempotent; at most 32
distinct origins of 2048 bytes each are accepted. The runtime revalidates every
stored origin and the reserved word, so a forged managed payload fails closed.

At this slice the optional network adapter remains ABI `3`: these builders only
create immutable values and add no adapter symbol or session I/O.

## M4.3c adapter-owned session lifecycle (adapter ABI 4)

The optional `libscatto_net_adapter.a` advances to adapter ABI `4` and adds:

```text
scatto_net_adapter_session_open(session_id: u64,
                                options: *const u8, options_len: usize) -> i32
scatto_net_adapter_session_close(session_id: u64) -> i32
scatto_net_adapter_session_submit(session_id: u64, request_id: u64,
                                  url: *const u8, url_len: usize,
                                  timeout_ms: u64, max_redirects: u32,
                                  max_body_bytes: usize,
                                  headers: *const u8, headers_len: usize,
                                  complete: usize) -> i32
```

The adapter reparses the versioned `SessionOptions` payload, rejects invalid
pool bounds, reserved fields, malformed origins and trailing bytes, then owns
one configured `scatto_net::Client` per session. Its persistent bounded pool,
redirect allowlist and optional RFC 6265 cookie jar are scoped to that client.
Session requests use the same bounded reactor as ordinary requests; closing a
session shuts down its client, cancels in-flight requests and clears its cookie
jar. Adapter-owned symbols remain outside `ALL_RUNTIME_SYMBOLS`.

## M4.3c source session handles (runtime ABI 0.26.0)

Runtime ABI `0.26.0` adds the compiler-recognised session lifecycle:

```text
scatto_rt_http_session(options: i64, adapter_open: usize,
                       output: *mut u8) -> i32
scatto_rt_http_session_get_task(session: i64, url: i64, options: i64,
                                adapter_submit: usize,
                                root_descriptor: usize) -> i64
scatto_rt_http_session_close(session: i64,
                             adapter_close: usize) -> i32
```


## M4.3c response headers (runtime ABI 0.27.0)

Runtime ABI `0.27.0` added a non-consuming response-header accessor:

```text
scatto_rt_http_response_header_values(response: i64, name: i64,
                                      array_descriptor: usize) -> i64
```

The opt-in adapter reports response headers in a first completion phase using
the existing callback ABI, then publishes the bounded body completion. The
runtime copies and validates up to 64 response header records, each with a
128-byte name and 4096-byte value, under a 16 KiB aggregate cap. The accessor
matches names case-insensitively and preserves repeated values in observed
order. It returns an `Array<String>` allocated with the exact compiler
descriptor; pointer slots are zeroed before allocation, and the array is rooted
while strings are materialized. `Response` remains live and can then be
consumed by `body_bytes`, `body_text` or `close`.

## M4.3c task-owned session cleanup (runtime ABI 0.28.0)

Runtime ABI `0.28.0` adds the adapter close callback to session creation so
the runtime can register it with the active async task. Each generation-checked
session is task-owned; explicit close, generated checkpoint cleanup, task
completion and deferred task removal consume the handle once. Adapter shutdown
runs outside the task-table lock. The process cap is 4096 live sessions. An
enabled cookie jar is capped at 300 cookies and 256 KiB estimated storage;
overflow returns `HttpError.Protocol` without committing response cookies. The
generated Cookie header cap is 4096 bytes. Client-adapter ABI remains `4`.

## M4.3c bounded ResponseStream (runtime ABI 0.29.0)

Runtime ABI `0.29.0` adds the compiler-emitted entries
`scatto_rt_http_session_stream_task`, `scatto_rt_http_stream_next_task`,
`scatto_rt_http_stream_status`, `scatto_rt_http_stream_header_values` and
`scatto_rt_http_stream_close`. Adapter ABI `5` adds the matching stream-open,
stream-next and stream-close callbacks. The runtime keeps only generation-
checked stream/session/request IDs and copies callback bytes before waking the
task. The 32-byte task payload stores the request ID after the 24-byte
`Result<Option<Bytes>, HttpError>` result layout.

The optional adapter admits at most 64 streams per process and per session.
Each stream uses its own bounded worker and isolated transport agent; session
cookie/redirect state is shared, while closing one stream interrupts only its
read and leaves sibling requests usable. Each stream has at most one pending
pull; chunks are bounded to 1 MiB and the existing cumulative body limit still
applies. EOF remains stable and does not implicitly consume the affine handle.
ADR 0103/D141 permits only a direct task-owned ResponseStream local across
await and generated async `while` checkpoints. Budget Yield preserves it;
cancellation cleanup uses the per-kind close entry. Runtime cleanup removes
task/request ownership under locks, then closes and joins the adapter worker
outside the task-table and stream-table locks. Stream-cap overflow completes
the lazy task with `HttpError.Protocol`.

This slice remains N=1 and TLS-free in the base runtime. Verification passed
on macOS arm64 and Linux x86_64. The Linux `linux/amd64` OrbStack run used a
clean source archive at `de5f5f0988191791e022865e2877cadd89ca2613`, an ancestor
of `main` `908ed9c` with no later M4.3c code changes. Workspace tests passed
(1080 passed, 0 failed, 34 ignored); native HTTP/TLS passed 18/18 and native
HTTP server 4/4. Workspace Clippy passed with `-D warnings`. An ABI `0.29.0`
Linux release package and target kit were extracted and smoke-tested
successfully (`PACKAGE_SMOKE=PASS`). Their SHA-256 values are recorded in
`STATUS.md`. This package smoke does not clear the separate M4.5 publication
blockers for third-party notice completeness and signing entitlement.

## HTTP request client (runtime ABI 0.49.0, adapter ABI 6)

`scatto_rt_http_request_task` replaces the three request constructors for
buffered GET, session GET and session stream open. The 24-byte task payload
still stores a generation-checked request ID after the affine result.
Its first poll passes a borrowed `HttpSubmit` descriptor to
`scatto_net_adapter_submit_request`. The descriptor contains the method,
bounded byte ranges, response limits, session and stream IDs, plus completion
and liveness callbacks. The adapter copies the byte ranges before returning.
The descriptor's layout and callback signatures live in `scatto-abi`.

Adapter ABI 6 publishes the final URL as a 32-bit little-endian length and
UTF-8 bytes followed by the existing header records. The runtime validates
the bounds and consumes that metadata before accepting terminal success.
`scatto_rt_http_value` reads response metadata and constructs form and URL
values. Its cookie operations invoke a synchronous adapter callback with
one runtime-owned buffer. The runtime validates the returned count before
publishing any managed bytes.

## M4.4 HTTP server adapter ABI 1

ADR 0082 reserves a separate opt-in TLS-free
`libscatto_http_server_adapter.a` with independent adapter ABI `1`. The fixed
C function table, operation/status tags, little-endian wire envelope, bind,
next and reply layouts, limits and indexed `network_listen` policy are
specified in `27-http-server-abi-v1.md` and checked by `scatto-abi` golden
layout tests.

Runtime ABI `0.23.0` adds the compiler-recognised `std.http_server` value and
task entry points, including the structured `run` driver. The runtime validates
the indexed `network_listen` grant before submitting a bind, keeps server
operations generation-checked, roots temporary managed values across
allocations and retains the listener until the adapter acknowledges stop. The
optional `scatto-http-server-adapter` static library implements ABI `1`
bind/next/reply/stop on a real fixed IPv4 loopback listener with a bounded
queue, cancellable idle accept and copied completion data. The server adapter
symbols are outside `ALL_RUNTIME_SYMBOLS`, exactly as the client adapter
symbols are.

## Historical: M6.2 SQLite adapter ABI 2

The optional `libscatto_sqlite_adapter.a` handshake is ABI `2`. It adds
`scatto_sqlite_adapter_query_int(handle, sql, sql_len, parameters,
parameters_len, value_out)` and the `SQLITE_STATUS_NOT_FOUND` status. The
scalar operation prepares one read-only statement, checks the parameter count
and one-column shape, steps only to the first row, and writes an `i64` only
when SQLite reports INTEGER storage class. It does not allocate or return an
adapter-owned result buffer. The runtime validates the ABI handshake before
dispatch; mismatches map to `DbError.Sqlite` and fail closed. General query
continues to use the copied result-buffer ABI; both paths share the adapter
registry, parameter bounds, authorizer and panic boundary.

ABI 3 is also historical. It adds `query_int2` with direct two-integer
bindings and the runtime `VALIDATE_ROW` operation for the closed `SqlKind`
descriptor set. The current ABI 4 retains these operations and adds reusable
statement handles.

## M6.2 SQLite statements and transactions (current adapter ABI 6)

The current optional `libscatto_sqlite_adapter.a` contract is adapter ABI `6`.
The runtime calls `scatto_sqlite_adapter_abi() -> u64` and requires an exact
match to `SQLITE_ADAPTER_ABI_VERSION = 6` before dispatch. A mismatch fails
closed and maps to `DbError.Sqlite`; the runtime entry point and runtime ABI
version do not change. Adapter ABIs `2` through `5` are historical. ABI `4`
added reusable statement handles; ABI `5` added source transaction lifecycle
operations; ABI `6` retains those features and adds a prepared scalar query.

The D162 statement exports and runtime operation tags, retained from ABI 4,
are:

| Source operation | Adapter export | Runtime op |
|---|---|---:|
| `prepare` | `scatto_sqlite_adapter_prepare(connection, sql, sql_len, statement_out)` | 27 |
| `statement_query` | `scatto_sqlite_adapter_statement_query(statement, parameters, parameters_len, buffer_out, length_out)` | 28 |
| `statement_execute` | `scatto_sqlite_adapter_statement_execute(statement, parameters, parameters_len, changes_out)` | 29 |
| `close_statement` | `scatto_sqlite_adapter_statement_close(statement)` | 30 |

D163 adds these transaction exports and operation tags:

| Source operation | Adapter export | Runtime op |
|---|---|---:|
| `begin` | `scatto_sqlite_adapter_transaction_begin(connection, transaction_out)` | 31 |
| `commit` | `scatto_sqlite_adapter_transaction_commit(transaction)` | 32 |
| `rollback` / implicit cleanup | `scatto_sqlite_adapter_transaction_rollback(transaction)` | 33 |

D164 adds one prepared scalar operation in adapter ABI v6:

| Source operation | Adapter export | Runtime op |
|---|---|---:|
| `statement_query_int2` | `scatto_sqlite_adapter_statement_query_int2(statement, first, second, result_out)` | 34 |

D166 adds runtime-only codec dispatcher operations for `std.sql`; these are
not adapter C exports and do not change the SQLite adapter or runtime ABI:

| Source operation | Runtime op |
|---|---:|
| `nullable_kind` | 35 |
| `as_optional_int` | 36 |
| `as_optional_float` | 37 |
| `as_optional_text` | 38 |
| `as_optional_blob` | 39 |
| `as_optional_bool` | 40 |

The optional decoders return `Result<Option<T>, DbError>` in a three-word
internal result slot: outer Result tag, inner Option tag, and scalar or
managed-handle payload. `nullable_kind` retains the existing scalar `SqlKind`
representation with an internal nullable bit; `validate_row` accepts the
declared kind or Null when that bit is set.

## Pure SQL codec runtime entry (ABI 0.33.0)

Runtime ABI `0.33.0` adds `scatto_rt_sql_value_call` for the pure value,
nullable decoder, `SqlKind` and row-validation operations. It accepts only the
codec operation tags and returns failure for database operation tags. The
entry has no SQLite adapter references, so programs using only `std.sql` link
with the base runtime archive. Cranelift routes these pure builtins to this
entry; actual `std.sqlite` database calls continue through
`scatto_rt_sqlite_call` and require the optional adapter archive. Source
signatures, value encoding and SQLite adapter ABI v6 are unchanged. The new
runtime symbol is listed in `docs/22-native-adapter-inventory.md`.

## Map logical length (ABI 0.34.0)

Runtime ABI `0.34.0` adds `scatto_rt_map_len(*const u8) -> i64` for
`std.map.len`. The runtime validates the live managed object's descriptor,
Map geometry, entry/table bounds and logical length before returning it as
Scatto `Int`. The result is entry count, never spare entry or hash-table
capacity. The call allocates nothing and introduces no effect or adapter ABI
change.

## JSON array accessors (ABI 0.35.0, owner-approved ADR 0135/D173)

Runtime ABI `0.35.0` adds `scatto_rt_json_array_len(Value*, output)` and
`scatto_rt_json_array_get(Value*, Int*, output)`. Both receive a selected
managed `Value` view. Length returns `Result<Int, JsonError>`; item access
returns `Result<Value, JsonError>` and shares the original document/root
descriptor without copying. A non-array returns `WrongType` at the selected
path. A negative or out-of-range index returns `MissingField` at the attempted
child path, including the signed index. No new effect, adapter or object layout
is introduced.

## JSON scalar accessors (ABI 0.36.0, owner-approved ADR 0137/D175)

Runtime ABI `0.36.0` adds `scatto_rt_json_as_bool(Value*, output)`,
`scatto_rt_json_as_float(Value*, output)` and
`scatto_rt_json_is_null(Value*) -> u8`. The first two return
`Result<Bool, JsonError>` and `Result<Float, JsonError>`; wrong node kinds
return `WrongType` at the selected path. Float overflow to a non-finite
binary64 value returns `Range`, while the immutable document retains the
original number token. The null predicate returns 1 only for a JSON Null node.
All operations are pure and add no effect or adapter dependency.

## Map removal (ABI 0.37.0, owner-approved ADR 0136/D174)

Runtime ABI `0.37.0` adds
`scatto_rt_map_remove(map, descriptor, key_kind, key_word) -> map`. The
runtime validates the managed Map descriptor and geometry, then returns the
source pointer unchanged when the key is absent. When present, it copies the
remaining entries in insertion order into a new managed Map and rebuilds the
hash table. Generated code passes the exact descriptor and key kind; the
source Map remains rooted across allocation. The Map layout and adapter ABIs
do not change.

## Map key snapshots (ABI 0.38.0, owner-authorized ADR 0139/D177)

Runtime ABI `0.38.0` adds
`scatto_rt_map_keys(Map*, map_descriptor*, array_descriptor*) -> Array*` for
`std.map.keys`. It validates the source object and both exact compiler-emitted
descriptors, copies the keys in insertion order into a new managed Array, and
returns the immutable snapshot. The source Map must remain rooted across the
Array allocation; managed String/Bytes keys are validated and copied as
handles, and the result descriptor makes the collector scan those elements.
The call adds no language effect or adapter ABI change.

`SqliteStatementHandle` is a copied opaque `u64` token carrying a slot and
generation, never a native pointer. The adapter owns the copied SQL and
resolves the statement against its live parent connection for every call.
`prepare` does not execute SQL. Query and execute copy their bounded parameter
wire input; query returns an adapter-owned result buffer which the caller must
release with `scatto_sqlite_adapter_free_buffer` and its exact returned
length. Execute writes the affected-row count. Close consumes the Scatto
handle; connection close invalidates child statement handles. These calls are
synchronous adapter-boundary operations on the managed owner thread and do
not retain managed references across the native call.

Status tags remain stable: `OK=0`, `INVALID_ARGUMENT=1`,
`INVALID_HANDLE=2`, `LIMIT=3`, `SQLITE=4`, `TYPE=5`, `INVALID_UTF8=6`,
`PANIC=7`, `NOT_FOUND=8`, and ABI-v4 `CLOSED=9`. A previously issued token
used after explicit statement close, parent connection close or generation
reuse returns `DbError.Closed`. Malformed, foreign, out-of-range or
future-generation tokens return `DbError.InvalidHandle`.

`SqliteTransactionHandle` is a copied generation-checked `u64` token, never a
native pointer. One transaction may be active per connection; operations on
that connection and its prepared statements participate in it. Commit and
rollback consume the token. If commit fails, the adapter confirms rollback or
retires the parent connection; an untracked active transaction is never
returned. `ResourceClose` performs best-effort rollback and ignores only
`Closed` for SQLite handles already invalidated by parent close. Transaction
cleanup may also ignore `Sqlite` only after the adapter confirms autocommit
or retires the parent connection. The source transaction resource cannot
cross `await`. `statement_query_int2` borrows the same generation-checked
statement handle, binds exactly two `Int` values, and returns the first
single-column INTEGER directly without allocating copied result rows. It uses
the same `Database`, `FileRead`, and `FileWrite` effects and retains the
approved authorizer and WAL/SHM sidecar policy.

D162's adapter, runtime dispatcher and source resource lowering are verified.
D163's adapter, runtime and compiler implementation pass local macOS Debug and
Release plus local `linux/amd64` emulation; native x86_64 hardware remains
untested. D164's scalar statement path passes local macOS Debug/Release, the
20x20 cross-language run, and the source/adapter suites under OrbStack
`linux/amd64` emulation; native x86_64 hardware remains untested. The generic
`statement_query` path trails Rust; the scalar
`statement_query_int2` path is at parity with Rust `prepare_cached` and faster
than Rust `query_row` in this workload. Focused test and tool results are in
[STATUS.md](../STATUS.md); raw benchmark artifacts are in `benches/raw`. No
general performance claim is made. M6.2 remains in progress.

## Managed-thread affinity (P1)

The first managed heap, root-stack or task operation claims one process-global
owner OS thread. Subsequent root push/pop, task creation/await/cancel, allocation
or collection from another thread exits with runtime failure code `70` before
the shared managed state is touched. A TLS `WorkerContext` is not by itself an
affinity check. ADR 0055 assigns that context a stable nonzero identity on its
first successful claim and tracks `Starting`, `Managed` and
`NativeQuiescent`; native entry/exit changes only this local lifecycle state.
Native-only adapters that do not access the managed heap are outside this
claim. The local identity is not a P2 GC registration record. Enabling more
than one managed worker requires the P2/P3 registry, epoch and rendezvous
gates; no override exists.

## GC algorithm

Precise nonmoving stop-the-world mark/sweep, initially exactly one managed thread. Allocate through `rt_alloc(descriptor,size)`; checked size arithmetic and max allocation; zero initialize pointer slots before publishing. Trigger at heap threshold (start configurable 4 MiB, grow based on live bytes, stress every allocation mode). Maintain allocation list, iterative mark worklist, scan precise descriptors and registered roots, sweep unreachable blocks. Root sources: explicit shadow stack, globals only runtime-owned roots, pending task frames, native handle table. No conservative scanning; no pointer-to-integer trick. Runtime has `rt_roots_push(frame)` / `rt_roots_pop(frame)` with compiler-generated fixed slots and initialized null sentinel internal only. Every live managed reference, including nested aggregate fields, is in rooted slots before any allocation/call that may allocate/safepoint. Clear dead slots after last use when safe. Push at function entry before allocation, pop on all returns, root caller's result slot across call; no trap unwinding (process exits). MIR verifier validates root operations and allocation points; liveness pass computes root slots; stress tests catch mistakes. Nonmoving means addresses stable only while alive. Native bridge must register handles for any value retained across call. Borrowed native slices valid only during call, cannot be retained or modified. GC must scan closures/task frames once introduced. Native allocations accounted separately; enforce limits, no unbounded retained handles.

Under [ADR 0176](../adr/0176-resident-memory-and-unicode-regex.md), the
sequential root-task executor can also collect before a timed wait of at
least one second when the heap has grown at least 512 KiB since its last
sweep. It calls the same collector with the task-table lock released
and rechecks scheduler events before parking.

M3 single-thread cooperative scheduler only; no concurrent GC, atomic barriers or shared managed objects between OS threads. Background blocking I/O worker receives owned native byte copy and returns owned native buffer/ID via completion queue, never managed pointer. M4+ isolate workers with independent heaps and explicit serialization. Full concurrent/generational collector or ARC optimization is separate benchmark-driven ADR; no premature claim of real-time behavior. Heap allocation failure emits deterministic runtime fatal error, never returns fabricated value. User-requested input validation uses Result instead. OOM can abort; document OS kill limits.

## Resource lifetime (M3)

Affine resources are opaque runtime handles, one logical owner. `using file = fs.open(path)?` auto-closes when scope exits normally, return, break, continue, `?`. Close order reverse declaration. No copy, equality, generic collection, closure capture, shared resource alias, ordinary struct field or implicit finalization in first implementation. Moves only explicit consuming API parameters or return of resource from ordinary `let` (not using binding). Read/write operations receive a temporary non-escaping borrowed handle via trusted std API signature metadata; user-defined borrow syntax absent. Dataflow tracks Available/Consumed for each path, requires identical state at join or compiler error, no use-after-consume. `using` binding cannot be moved or explicitly consumed by user; for operations requiring explicit fallible completion use ordinary resource binding and consuming method, all paths discharge. Automatic close is best-effort infallible cleanup at language boundary; flush/commit errors require explicit `finish`/`commit` returning Result, never hidden by auto-close. Transactions with `using` roll back if unfinished. Explicit close of ordinary resource consumes even on Err (close state defined by API). Trap/process kill cannot guarantee cleanup, OS reclaims handles but external effects may remain. No destructor execution from GC. Native wrappers ensure handle type, generation and ownership (invalid handle fails safely).

## ABI spike and test matrix

Record offsets and alignment for every primitive/aggregate; roundtrip `Option<Int>`, nested enums, struct with strings across runtime adapter; min/max values; malformed tags/UTF-8; retain/release native handles; GC roots across nested calls, arrays, early return, recursion, error paths and stress every allocation; check unreachable cycles reclaimed; guard allocation sizes against overflow. Native runtime with ASan where supported, fuzz boundary descriptor validation, Rust Miri for safe-compatible components; sanitizer tests are evidence, not proof. Test platform ABI on every target before release. Artifact ABI manifest contains compiler ABI version, target triple, pointer width, endian, layout version, runtime archive hash. Reject mismatch at build/link rather than executing corrupted code.

## Release-only unique `Array.set` (runtime ABI 0.30.0)

Runtime ABI `0.30.0` adds `scatto_rt_array_set_unique`. Release codegen emits
this internal symbol only for a MIR-proven chain on a local `Array<T>` with a
scalar element type. The local is freshly seeded by `array.empty` or by the
single-use result of the existing immutable `array.push`; later writes are
`array.set` operations on that same local. Array parameters, observable aliases,
returned or otherwise escaping values, async/frame functions, checkpoint paths,
`using` locals and resource-bearing functions are rejected by the proof.

The helper validates the live object descriptor, preserves negative and
upper-bound failure as a null result, and writes the checked scalar element at
the existing element offset. It performs no allocation, modifies no header or
capacity, and needs no managed-pointer write barrier. Debug codegen and every
unproven Release site keep calling the immutable `scatto_rt_array_set`; public
Array value semantics and bounds errors do not change.

## Release-only amortized scalar `Array.push` (runtime ABI 0.31.0)

Runtime ABI `0.31.0` adds `scatto_rt_array_push_unique` and uses the existing
array header's second machine word as capacity. A zero value remains the
backward-compatible encoding for `capacity == length`; newly allocated arrays
store their explicit capacity. Release codegen selects the helper only for a
fresh `array.empty` scalar-element local with exactly one static push site in a
cyclic block, when that push result is stored directly back into the same local
before any further read. Aliases, ignored or diverted results, non-scalar
elements, parameters, async/checkpoint and resource paths use immutable push.

The helper appends into spare capacity or allocates a geometrically larger
array when full. It keeps the old object intact during growth. If doubled
capacity would exceed `GC_MAX_ALLOCATION` while exact `new_length` capacity
fits, it allocates the exact capacity so the optimization does not reject an
append accepted by immutable push. The source remains rooted by the generated
MIR local across allocation-triggered collection; Debug builds keep the
immutable operation.

## Release trusted Array and Map reads (runtime ABI 0.32.0)

ABI `0.32.0` adds `scatto_rt_array_len_trusted`,
`scatto_rt_array_get_trusted` and `scatto_rt_map_get_trusted`. Synchronous
Release code passes the live container base together with its exact static
descriptor. The helpers check managed-thread affinity, object header and kind,
descriptor identity, payload size and container geometry. Array reads retain
the checked negative/out-of-range behavior. Trusted Map reads accept only
unmanaged scalar keys.

`SCATTO_OPT_TRUSTED_ACCESS` controls the Release Array fast path and defaults
to enabled; `0`, `off` or `false` disables it. Map reads also require
`SCATTO_OPT_TRUSTED_MAP_ACCESS=1|on|true`, which defaults to disabled. The Map
opt-in remains separate because performance varies between workloads. String
and Bytes keys always use checked hashing/equality. Debug, async and
checkpoint code use checked helpers. The compiler declares trusted imports
only when a synchronous function needs them, and includes both effective
switches in the Release artifact-cache identity.

These are internal compiler/runtime entry points, not a Scatto pointer API.
Generated code roots each object across the call. A caller that cannot prove
the root, descriptor or thread contract must use the existing checked helper.
ADR 0119 records the contract.

## Managed elements in proof-gated `Array.push`

The existing `scatto_rt_array_push_unique` symbol now supports recursively
copyable, non-affine elements, including Strings and aggregate values that
contain managed references. Debug/async and MIR-unproven sites continue to use
immutable push. The helper copies the full element bytes before advancing the
array length. Generated code roots both the source array and element while a
growth allocation can collect. `Array.set` remains restricted to scalar
elements. This extends the compiler/runtime contract without changing the
symbol signature, object layout or runtime ABI `0.32.0`; ADR 0120 documents the
collector constraint.

## Synchronous scalar-local SSA and direct condition branches

Cranelift may keep eligible synchronous scalar locals in SSA values, and MIR
may lower short-circuit conditions directly to CFG edges. Both transformations
preserve the checked arithmetic/runtime contract and add no ABI symbols or
layouts. `SCATTO_OPT_LOCAL_SSA` and `SCATTO_OPT_CONDITION` control their
respective internal experiments; resolved values are part of build-cache
identity. ADRs 0121 and 0122 define their fallback scopes.

## JSON object field presence (ABI 0.39.0, owner-authorized ADR 0140/D178)

Runtime ABI `0.39.0` adds
`scatto_rt_json_has_field(Value*, String*, output)` for
`std.json.has_field(Value, String) -> Result<Bool, JsonError>`. The runtime
checks the selected node's path, rejects non-objects with `WrongType`, and
returns false for an absent exact decoded key. It scans the existing immutable
object table and allocates no managed JSON node. The document layout, `field`
missing-member behavior, effects and adapter ABIs remain unchanged.

## JSON object length (ABI 0.40.0, owner-authorized ADR 0141/D179)

Runtime ABI `0.40.0` adds `scatto_rt_json_object_len(Value*, output)` for
`std.json.object_len(Value) -> Result<Int, JsonError>`. It returns the member
count for an object, including zero for an empty object; a non-object returns
`WrongType` at the selected RFC 6901 path. The runtime reads the immutable
document and does not expose keys, copy a subtree or allocate on success.

## JSON object key snapshots (ABI 0.41.0, ADR 0142/D180)

Runtime ABI `0.41.0` adds `scatto_rt_json_object_keys(Value*, ArrayDescriptor*, output)`.
The caller supplies the static `Array<String>` descriptor and writable 24-byte
result storage. The existing Result layout stores either the Array pointer or
a `JsonError`. The caller roots the document and the runtime roots the
zero-initialized array while it copies the decoded names.

## Bounded charset decoding (ABI 0.42.0, D181)

`scatto_rt_text_decode(Bytes*, String*, output)` reads two rooted managed
operands and writes the existing 16-byte String result layout. The error
payload uses tags 0 (UnknownEncoding), 1 (InvalidSequence) and 2 (Limit).
The caller roots both operands across the String allocation. No adapter changes.

## HTTP Content-Type charset decoding (ABI 0.55.0, D210)

`scatto_rt_text_decode_http(Bytes*, Array<String>*, output)` reads rooted
managed bytes and a rooted array of response field values. It writes the same
16-byte String result and CharsetError tags as `scatto_rt_text_decode`.
The caller keeps both operands live across allocation. This entry point adds
no network capability or adapter requirement.

## Bounded HTML charset discovery (ABI 0.56.0, D213)

`scatto_rt_text_decode_html(Bytes*, Array<String>*, output)` has the same
rooted operand and String result layout as `scatto_rt_text_decode_http`.
Without a BOM or transport charset, the runtime searches the initial HTML
head within a 1,024-byte prefix using the existing inert parser.

## Managed HTML (ABI 0.43.0, D183)

The compiler roots managed input operands and emits these calls:

| Runtime entry | Arguments |
|---|---|
| `scatto_rt_html_parse` | String pointer, Result storage |
| `scatto_rt_html_select` | HtmlDocument pointer, String pointer, static `Array<HtmlNode>` descriptor, Result storage |
| `scatto_rt_html_text` | HtmlNode pointer, Result storage |
| `scatto_rt_html_attribute` | HtmlNode pointer, String pointer, Option storage |

Result storage is 24 bytes. An `Ok` stores a managed pointer at offset 8.
An `Err` stores the HtmlError tag at offset 8 and the byte offset at 16 for
`InvalidSelector` (tag 4). Attribute Option storage is 16 bytes with the
`Some` String pointer at offset 8. The runtime keeps the result array rooted
while materializing nodes, and the collector traces each node's document.

## Bounded regular expressions (ABI 0.44.0, D184)

`scatto_rt_regex_compile`, `scatto_rt_regex_is_match`, `scatto_rt_regex_find`
and `scatto_rt_regex_replace_all` take managed String or RegexPattern
operands followed by a writable Result slot. The pattern uses the managed
String layout and carries no native engine pointer. Slot sizes are 16, 8,
24 and 16 bytes respectively. The 8-byte Boolean result has payload offset
4; the other payloads start at 8. The Find success payload is
`Option<String>` with its String pointer at outer slot offset 16.

## Bounded TOML configuration (ABI 0.45.0, D190)

`scatto_rt_toml_parse(String*, output)` parses and publishes a managed,
immutable TOML snapshot. `scatto_rt_toml_get(TomlDocument*, String*, op, output)`
reads String (1), Int (2) or Bool (3) at a checked path. Both return through
a 24-byte Result slot with a u32 tag at byte 0 and payload at byte 8. The
error payload has a u32 tag and an optional i64 Syntax offset at byte 16
of the outer result. Generated callers root managed operands. Object kind
8 has a pointer-free snapshot payload. The ABI does not expose its bytes.

## Cancellable monotonic sleep (ABI 0.46.0, D191)

`scatto_rt_time_sleep(i64) -> i64` allocates a lazy native task for a
millisecond delay. The result uses the existing 8-byte layout
`Result<Unit, TaskError>` at the start of its private frame. Generated code
awaits the handle through the checked task protocol. Polling arms a
monotonic timer and parks. Task removal clears the timer.

## TOML scalar schemas and defaults (ABI 0.47.0, D193)

`scatto_rt_toml_apply_schema(TomlDocument*, String*, output)` reads a
TOML snapshot and explicit schema source. It writes the resulting document
or a `TomlSchemaError` through the 24-byte Result slot. The result tag is a
u32 at byte 0. Success stores the document pointer at byte 8. Error stores
its u32 tag at byte 8 and an i64 Syntax offset or managed String path at
byte 16 where applicable. The result descriptor traces only the document
for success or the path for an error that carries one.

## Buffered HTTP response status (ABI 0.48.0, D196)

```text
scatto_rt_http_response_status(response: i64) -> i64
```

The runtime reads the captured status from a live generation-checked buffered
`Response`. The accessor borrows the handle, performs no managed allocation
and leaves the response available for its body accessor or explicit close. An
invalid or stale handle fails closed at the runtime boundary. The optional
network adapter ABI is unchanged.


## Typed JSON construction (ABI 0.50.0, D202)

```text
scatto_rt_json_build(operation: u32, first: u64, second: u64,
                     third: u64, output: *mut u8)
```

The operation tags are in `scatto_abi::json`. The output is the existing
24-byte `Result<Value, JsonError>` slot. Empty constructors use zero argument
words. Scalar operations use the first word for Bool (`0` or `1`), signed
Int bits, binary64 Float bits or a rooted String pointer. Append takes two
rooted 16-byte `Value` aggregate addresses. Set takes the target aggregate
address, a rooted managed key String pointer and the replacement aggregate
address. Unused words are zero. Successful results own a fresh flat document
and use the existing `Value` root layout. The input values remain rooted
until the call returns.

## Typed JSON decoding (ABI 0.51.0, D203)

```text
scatto_rt_json_decode(input: *const u8, descriptor: *const u8, output: *mut u8)
```

The input is a rooted managed `String`. The code generator supplies one
read-only little-endian decoder graph per concrete target and a new writable
`Result<T, JsonError>` slot matching its native size and alignment. The
versioned header links the result's GC descriptor and contains both variant
payload offsets. Container nodes link the existing managed `Array` and `Map`
descriptors. Node and record sizes and tag assignments are defined in
`scatto_abi::json_decode`.

GC scans the zero-initialized result and freshly allocated container slots
through the existing root machinery. The active sum tag is written before
recursive child allocation. On error the native result is cleared before a
path allocation, and the only published result is `Err(JsonError)`. The
decoder descriptor and managed payload have separate bounds. This entry is
part of the base runtime. See [ADR 0167](../adr/0167-json-typed-decoding.md).

## Typed JSON encoding (ABI 0.52.0, D206)

```text
scatto_rt_json_encode(input: *const u8, descriptor: *const u8, output: *mut u8)
```

`input` is the address of the initialized native `T`. It may be null for a
zero-sized layout. Managed values inside it remain rooted across the call.
`output` points to a separate 24-byte `Result<String, JsonError>` slot. The
encoder walks the same typed graph as the decoder, reading only scalar leaves,
discriminants and selected fields. Bytes 16 through 39 of the header contain
the optional decoder result layout and are zero for encode-only types.
Traversal uses Rust-owned scratch memory. The final managed allocation
produces the complete JSON String or the error path. See
[ADR 0170](../adr/0170-json-typed-encoding.md).

## Bounded gzip and zlib (ABI 0.53.0, D208)

```text
scatto_rt_compress_call(operation: u32, input: *const u8, max_output: i64, output: *mut u8)
```

`input` is a rooted managed `Bytes`. The caller supplies initialized, writable
result storage for `Result<Bytes, CompressError>`, with a `u32` tag at offset 0
and its payload at offset 8. The runtime checks limits before native access.
It passes owned buffers to the optional adapter during the native-quiescent
transition. `scatto_compress_adapter_abi_v1` identifies the static adapter's
separate ABI. `scatto_compress_v1` receives an operation, input bytes, a bounded
output buffer and an output length slot. Operations 0–3 are gzip compress,
gzip decompress, zlib compress and zlib decompress, respectively.

## ServiceContract typed JSON (ABI 0.54.0, D209)

```text
scatto_rt_json_encode_service(input: *const u8, descriptor: *const u8, output: *mut u8)
scatto_rt_json_decode_service(input: *const u8, descriptor: *const u8, output: *mut u8, response: u32)
```

The descriptor, rooted operand and result layouts follow the corresponding
ordinary typed codec entries. Encode produces `Result<String, JsonError>`.
Decode produces `Result<T, JsonError>`. The decoder's final word selects
strict requests (0) or additive responses (1). See
[ADR 0173](../adr/0173-service-contract-json-codecs.md).

## Checked Array slices (ABI 0.57.0, D214)

`scatto_rt_array_slice(Array*, i64 start, i64 end) -> Array*` validates the
live source array and bounds before allocation. The caller roots the source
through the call. A null result maps to `IndexError.OutOfBounds`. A successful
result uses the source's static element layout and descriptor, copying only
the requested half-open range.

## Immutable Array reversal (ABI 0.58.0, D216)

`scatto_rt_array_reverse(Array*) -> Array*` validates the source layout and
returns the elements in reverse order. The caller roots the input through
the call. The result uses the same element descriptor, and trivial inputs
can reuse the original value.

## Checked Array concatenation (ABI 0.59.0, D217)

`scatto_rt_array_concat(Array*, Array*) -> Array*` validates the two live
array payloads and their shared descriptor. The caller roots both operands
through allocation. A null result maps to `CollectionError.Limit` (tag 0).
The payload cap is checked before allocation, counting at least one byte
per element for a zero-sized layout.

## Map value snapshots (ABI 0.60.0, D218)

`scatto_rt_map_values(Map*, ArrayDescriptor*) -> Array*` validates the live
Map geometry and checks value size and alignment against the destination
descriptor. The caller roots the Map throughout allocation and supplies the
exact static descriptor for its value Array, including the GC root layout.
Only the value slots of live entries are copied, in insertion order.

## Map entry snapshots (ABI 0.61.0, D220)

`scatto_rt_map_entries(Map*, ArrayDescriptor*) -> Array*` validates the live
Map geometry and tuple size and alignment. The caller roots the Map through
allocation and supplies the exact static descriptor for `Array<(K,V)>`.
The runtime copies each retained key and current value into its tuple field
in insertion order.

## Direct Map iteration (ABI 0.62.0, D233)

`scatto_rt_map_entry_at(Map*, i64 index, TupleStorage*)` checks the rooted
Map and its insertion index, then writes the exact `(K, V)` layout into
caller-owned storage. Generated code roots the result before its next
safepoint. The helper allocates no managed storage. Integer range loops
use existing MIR and introduce no runtime symbols.

## Local framed process calls (ABI 0.63.0, D241)

`scatto_rt_process_call(String*, String*, String*, String*, i64, RootDescriptor*) -> i64`
creates a lazy task from the executable name, interface digest, method,
JSON payload and timeout in milliseconds. The caller roots the strings
through the call. The runtime takes bounded copies before the first
native poll and returns the task handle.

The 40-byte task storage starts with `Result<String,(ProcessError,Int,String)>`
at offset 0. It has a four-byte tag (Err 0, Ok 1), with payload at offset 8.
Ok roots the reply String at offset 8. Err stores the `ProcessError` tag
at 8, signed status at 16 and detail String pointer at 24. The 64-bit
native call identity at offset 32 is unmanaged. The compiler supplies
the exact 40-byte descriptor with both result root alternatives.

The worker owns only copied data. It posts completion through the
generation-checked reactor, and result publication occurs on the managed
worker. Task removal queues cancellation and reaping outside the task
table lock. See [the process bridge contract](../adr/0205-local-framed-process-bridge.md).
