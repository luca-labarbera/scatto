# Effects, permissions, structured concurrency

## Effect system

M1 bootstrap exposes only trusted diagnostic print intrinsic with declared Console effect (checker mandatory before other I/O). M3 finite closed set: `Console`, `Network`, `FileRead`, `FileWrite`, `Database`, `Process`, `Clock`, `Random`, `Env`, `Trap`, `Native`, `Task`. Pure default; deterministic allocation/local mutation not an effect, integer traps remain inherent checked semantics, explicit panic/assert outside tests is Trap. No user-defined effects or algebraic handlers initially. Every public and private function declares effect upper bound; calls must be subset; infer actual union of body operations, compare to declared. Recursive SCC compute finite union; calling function uses declared upper bound, not body hidden effect. Function values include effect set when introduced; no implicit narrowing. Generic instantiations initially cannot accept effect polymorphism; future effect variables must be bounded and separately specified. Compiler checks `?`/cleanup effects too; native std adapter metadata verified against trusted manifest. `Database` does not automatically grant `Network`; adapter may require both. Effect signatures part of interface hash. Unused declared effects warning (not error if deliberate upper bound). Effect names sorted in canonical interface. No effects via const evaluation or imports.

M3.3 implements this finite vocabulary through provisional ADR 0018. The
parser accepts all twelve names and rejects user-defined names with `E0003`;
HIR sorts and deduplicates the set, reporting duplicates as `E1002`. Calls use
the declared callee upper bound, so recursive signatures are finite and a body
change cannot acquire an unreviewed effect without changing its declaration.
Reachable unions populate `actual_effects`; a declared but unobserved effect is
a non-blocking `E3001` warning. Missing caller bounds remain `E3001` errors.

```rust
fn calculate(x: Int) -> Int { return x * 2 }
fn report(x: Int) -> Unit effects [Console] {
    io.print_int(calculate(x))
}
```

A pure caller cannot call report. Tests can use explicit deterministic clock/random adapters; avoid magical mocking of pure functions. Effect checker answers what a function MAY do, not actual behavior or URL-level permissions.

## Permission enforcement

Manifest requests capabilities, never grants itself capability; caller/operator approves with explicit run flags/config. `scatto run --restricted` denies unspecified network/files/process/env; `run` default also denies external capabilities except console and project build operations needed to produce artifact (build separate trust domain). Permission config in 06. Runtime checks at trusted adapter before each effect: canonical paths rooted in allowed directories, resolve symlinks and avoid TOCTOU with descriptor-relative safe OS operations where available; if cannot enforce robustly, reject restricted operation rather than claim sandbox. Network allowlist scheme/host/port, DNS resolution/IP checks and redirect each hop; prevent access to private/local/metadata IPs unless explicitly authorized, validate TLS certificates and hostnames. No credentials in permissions/logs. Process denied by default, explicit executable allowlist + args policy, never shell concatenation. Native effect prohibited in restricted execution unless built-in audited adapter; native executable can call OS directly if compromised. Real hostile code isolation requires OS sandbox/container/VM; language runtime checks alone insufficient. `scatto run` environment access explicitly selected; child inherits no secret env by default. `scatto build` never executes project code or package scripts. Capability check errors typed Result; unapproved permission E3002 before run or runtime error at operation.

M3.3 implements the class-level preflight slice. The optional manifest table
supports the six documented keys, requires non-empty resource lists to count as
requests, and retains their canonical values for later adapters. `scatto run`
is restricted by default; repeated `--allow network`, `--allow network_listen`,
`--allow filesystem_read`, `--allow filesystem_write`, `--allow env` and
`--allow process` grant classes for that invocation. The effective decision is
manifest request plus explicit operator grant. Missing request or grant is
`E3002` before execution. `Database` and `Native` fail closed until an audited
adapter declares concrete underlying capabilities. Child processes start with
an empty inherited environment except the non-secret `SCATTO_GC_STRESS` runtime
test hook. The test runner applies the same default-deny policy without a grant
flag.

Resource-level endpoint, redirect, process and environment enforcement is not
implemented before the trusted M3.5 adapters. M3.3 is a capability gate, not an
OS sandbox; X4.1 and later providers remain required for isolation claims.

M3.4 enables the first `FileRead` adapter subset: `std.fs.open`,
`std.fs.read_chunk` and `std.fs.close_read`. These functions require
`FileRead` in the caller contract and both the manifest `filesystem_read`
request and explicit operator grant at restricted run time. `read_chunk`
borrows an affine handle for one call; `open` produces the affine
`Result<ReadFile, FsError>` and `close_read` consumes a non-`using` handle.
`using` cleanup releases scoped handles on normal exit, early return, loop exit
and `?` error propagation. M3.4 itself is a capability preflight, not filesystem
isolation; the M3.5 slice below adds canonical read roots.

M3.5 adds canonical filesystem path policy under ADR 0020, ADR 0021 and ADR
0022. The runner passes separate canonical read roots and write roots through
internal indexed environment channels only after request and grant. Read roots
may name a file or directory; write roots must be directories. The runtime
rejects absent policy, traversal, symlink escape and paths outside every
applicable root with `FsError.Denied`; missing children inside a permitted
directory remain `NotFound`. Atomic write uses a same-directory temporary file
and rename and preserves the existing file's permission bits. Residual
check/open and check/rename TOCTOU windows remain, so this is still not an OS
sandbox. ADR 0024 adds exact-name `std.env.get` policy: only manifest-requested
and operator-granted names are copied through indexed internal channels, values
must be UTF-8, and direct execution denies lookup. ADR 0029 adds bounded
`std.env.args`: `[permissions] args = true` and the same operator `env` grant
authorize arguments without exposing any variable. The executable path is
excluded, values must be UTF-8, and direct execution fails closed with runtime
exit code `70`. Network endpoints and process allowlists remain future work.

ADR 0082 keeps inbound and outbound network authorization separate.
`network_listen` accepts only canonical IPv4 loopback authorities with a fixed
port in 1024..=65535; the runner forwards that bounded tuple through internal
indexed variables only after the manifest request and operator grant match. The
runtime must verify the tuple before bind. An outbound `network` request grants
no listener and `network_listen` grants no outbound request.

`Clock` is a closed effect but has no manifest capability. `std.time` exposes
opaque process-local monotonic milliseconds, signed Unix milliseconds and
cancellable monotonic sleep. These operations do not access the environment,
files or process arguments. Callers declare `Clock`; sleep also declares
`Task`. Deterministic clock injection belongs to the staged testkit.

## Async and tasks (M4)

Cooperative single managed thread reactor; async function invocation creates a lazy affine `Task<T>` (body begins on await/scheduled scope), creation alone does not execute body but caller declares callee effects conservatively. `await` allowed only in async fn; consumes task, returns its T; cancellation is `TaskError.Cancelled` at scope boundary; ordinary result/error unchanged. M4 first substage sequential async, then scoped parallel tasks. Lower async to state machine: frame with state, locals live across await, GC descriptors; poll returns Pending/Ready; waker schedules frame exactly once; task state New/Running/Waiting/Complete/Cancelled, terminal once. No user-defined unsafe Future polling. Runtime reactor may use Tokio internally as trusted native implementation (evaluate binary footprint and scheduling semantics); not expose Rust executor API. Blocking adapter offloads bounded native work with copies, never GC references. Timer uses monotonic clock. No detached tasks, implicit thread spawning, fire-and-forget, shared mutable captures, unbounded task creation by default. Scope owns children, joins before exit, on first error cancellation request siblings, wait for their cleanup, deterministic first error in completion order documented; cancellation cooperative at await/explicit checkpoints, not instantaneous. Deadline and timeout distinct from wall clock. All I/O operations have cancellation/timeout behavior. Resource may cross await only if adapter declares safe suspended state; initial M4 forbids `using` live across await except specifically reviewed async handles. User cannot ignore Task; checker E5002. Structured scope API details in 17; defer closures until grammar ADR, initial combinators accept tasks rather than callback syntax.

M4.1 implements the first provisional slice in ADR 0031. Source async calls
produce affine `Task<T>` values; the body starts at `await`, the caller records
the callee effects, `await` requires `Task`, an async context and the `Task`
effect, `E5003` rejects synchronous await and `E5002` covers lost, discarded,
double-awaited or inconsistently joined tasks. Task parameters/returns,
container placements and unresolved async payloads are rejected. Live `using`
resources and resource-bearing async payloads are rejected until a reviewed
suspension-safe adapter exists. The runtime has real Pending/Ready states,
cancellation-before-start, precise pending-frame roots and generation-safe
handles. M4.1 is the sequential ready-completion slice under ADR 0035; its
compiler-generated poll bodies drain Ready. Source-level Pending/Ready
resumption, a waker and the reactor are the M4.2 gate, not an M4.1 claim.

ADR 0068 extends the suspension rule beyond `using`: an ordinary direct
resource or the acquisition `Result<ReadFile, FsError>` cannot remain live
across `await` or across a loop inside an async function (`E4002`), so an
eligible checkpoint never holds an unowned resource. ADRs 0102, 0103 and 0130
define narrow exceptions for task-owned `HttpSession`, `ResponseStream` and
SQLite `Connection` locals. Their runtime ownership records close the native
resources exactly once when the owning task completes, is cancelled or is
removed. Other affine resources, wrappers, async parameters/results and
aggregate storage receive no D168 exception across `await`. At async-loop
checkpoints, direct `using` bindings retain D101/ADR 0054 cleanup semantics,
except SQLite `Statement` and `Transaction`, which are rejected. SQLite calls
remain synchronous; only the connection lifetime crosses suspension under
D168.

ADR 0060 keeps N=1 and adds the approved M4.2 structured surface:
`await std.task.join2(a, b)`, `await std.task.try_join2(a, b)` and
`await std.task.timeout(task, timeout_ms)`. The three names are compiler
intrinsics with exact task/result shapes, not general task parameters or a new
`scope` grammar. Both join children are admitted before either starts, are
consumed once, and become terminal and disposed before the join returns.
`try_join2` keeps application `Err(E)` distinct from `TaskError`, requests
sibling cancellation after the first observed application failure and waits
for cleanup. The first observed terminal cause is not overwritten by a
sibling cancellation derived from it. Timeout uses a monotonic millisecond
deadline; zero does not start the child, and negative or overflowing
deadlines return `TaskError.InvalidTimeout`. `TaskError` is the closed enum
`{ Cancelled, Timeout, InvalidTimeout, Limit }`. No detached task, implicit
thread, Tokio dependency, composite resource ownership or N>1 mode is added.

The first M4.2 slice now implements an internal monotonic timer reactor under
ADR 0043. A Running or Waiting task may carry one wake timer; due timers use
the existing single-wake protocol, any successful wake cancels that timer, and
queue saturation preserves the due entry instead of losing it. ADR 0052 adds a
separate optional cancellation deadline. A due deadline sets the sticky
cancellation request and wakes a Waiting task; a Running task observes the
request at an eligible generated checkpoint. The two timer kinds are
independent, so an ordinary wake does not cancel a task deadline. `task_await`
sleeps until the earliest timer or deadline on the waiting chain without
holding the task-table lock. ADR 0060 exposes structured timeout. ADR 0153
exposes `await std.time.sleep` in async functions via the existing worker
park and cancellation protocol.

ADR 0053 adds the internal native transition for the current blocking
filesystem and entropy adapters. Managed paths and write payloads are copied
to native-owned memory before entry; during the transition the owner may not
allocate, collect, mutate roots, enter the task runtime or call generated
Scatto code. Managed results are allocated only after the epoch-refreshing
exit. This is a fail-closed single-worker primitive. The worker registry,
native completion queues, console-output policy and a real multi-worker GC
rendezvous remain P2/P7 work.

Later isolated workers: explicit serialize/deserialize typed values, no shared managed heap, resource/Task cannot cross. Use bounded mailboxes, backpressure, join, cancellation. Race-free language-level values by immutability/isolation, but native adapters and external resources still can race; never claim universal race freedom. No goroutine clone or arbitrary shared-memory atomics until separate design.
