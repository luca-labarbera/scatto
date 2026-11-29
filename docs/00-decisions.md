# Decision register

LOCKED = implementation baseline until owner-approved ADR; PLANNED = specified direction, not available before its phase; EXPERIMENT = prototype only, must not become a dependency of core; OPEN = no implementation choice authorized beyond explicit research ticket. Stage definitions in `12-roadmap.md`.

| ID | Status | Decision |
|---|---|---|
| D001 | LOCKED | Scatto, `.sctt`, `scatto`, brand orange #F97316 (source extension amended by `adr/0040-sctt-source-extension.md`) |
| D002 | LOCKED | Rust host compiler; no self-hosting requirement |
| D003 | LOCKED | Native AOT via Cranelift object backend; no mandatory LLVM or VM |
| D004 | LOCKED | Explicit signatures at module boundaries, local inference, no implicit numeric conversions |
| D005 | LOCKED | Algebraic data types, exhaustive match, Option and Result, no null/Any/exceptions |
| D006 | LOCKED | Immutable bindings by default; value semantics for ordinary values; mutation explicit and local |
| D007 | LOCKED | No macros, unrestricted comptime execution, inheritance, operator overloading or recursive trait solving |
| D008 | LOCKED | Bounded generic instantiation and explicit generic arguments when inference insufficient |
| D009 | LOCKED | Module DAG, explicit imports, serialized public interfaces, cache content addressing |
| D010 | LOCKED | Precise nonmoving tracing GC, initially stop-the-world on one managed thread, explicit roots |
| D011 | OPEN | Affine resources with `using` and consuming close; the M3.4 `ReadFile` subset is implemented under provisional ADR 0019, no full borrow checker |
| D012 | LOCKED | Finite explicit effect sets, permissions separate from type checking |
| D013 | PLANNED | Cooperative structured async; isolate-style worker parallelism later |
| D014 | LOCKED | One semantic engine for build/check/LSP/agent, stable diagnostic codes and machine formats |
| D015 | LOCKED | Rewrite is source migration, not promise of full semantic equivalence; report gaps and verify behavior |
| D016 | LOCKED | Standard library layered; advanced optional libraries separately versioned; native adapters prebuilt |
| D017 | LOCKED | Default global cache soft limit 512 MiB, configurable; no per-project multi-GB build tree |
| D018 | PLANNED | Refinements restricted to bounded predicates, no general solver |
| D019 | PLANNED | Generic code sharing after measuring initial bounded monomorphization |
| D020 | EXPERIMENT | LLVM release backend and bytecode runner; neither is necessary for first release |
| D021 | PLANNED | Isolated optional local/remote model for migration; never compiler dependency |
| D022 | LOCKED | No automatic unsafe source interop or native loading by untrusted projects |
| D023 | OPEN | Exact package registry operator, trademark/domain clearance, project license; recommend MIT OR Apache-2.0 for implementation after owner decision |
| D024 | OPEN | Stable third-party binary ABI; internal ABI always versioned, no stability promised pre-1.0 |
| D025 | LOCKED | Native standard-library wrappers may use existing Rust/C dependencies, not expose their language ABI |
| D026 | LOCKED | Public functions declare effects, pure is default; user-facing permission deny-by-default for restricted run |
| D027 | LOCKED | No implicit semicolon insertion ambiguity: explicit newline/semicolon separators specified in grammar |
| D028 | LOCKED | English canonical diagnostics and documentation; optional localized presentation later |
| D029 | PLANNED | `scatto rewrite` uses semantic importers and side-by-side verification; source remains untouched |
| D030 | LOCKED | Do not call unsupported source compile-ready; typed holes block build |
| D031 | PLANNED | Standard `http` simple; `scatto-labs/net` advanced profile-controlled HTTP for authorized compatibility testing |
| D032 | LOCKED | macOS arm64 first, Linux x86_64 second; cross toolchains and SDKs are separate optional components |
| D033 | OPEN | Exact bootstrap `--version --json` contract and M0.1 conformance-package boundary; ADR 0001 is provisional until owner review |
| D034 | OPEN | Exact bootstrap C ABI symbol names and linker invocation; ADR 0002 is provisional until owner review |
| D035 | OPEN | Exact VFS path/symlink policy, source limits and diagnostic span coordinates; ADR 0003 is provisional until owner review |
| D036 | OPEN | Rowan CST foundation and the exact M1 parse-versus-E0003 matrix; ADR 0004 is provisional until owner review |
| D037 | OPEN | M1 module identity, HIR shape, built-in import and name-resolution diagnostic ownership; ADR 0005 is provisional until owner review |
| D038 | OPEN | M1 checked-AST boundary, primitive/CFG/usage rules and M1.3-versus-M1.5 effect ownership; ADR 0006 is provisional until owner review |
| D039 | OPEN | M1 MIR/local representation, verifier, checked arithmetic helpers, trap codes and internal native export; ADR 0007 is provisional until owner review |
| D040 | OPEN | M1 Console lowering, process entry, bootstrap project root, runtime sidecar discovery and build/run locking; ADR 0008 is provisional until owner review |
| D041 | OPEN | M1 minimal manifest, formatter style, test module mapping, `std.test` contract, `scatto test` output and `scatto new` template; ADR 0009 is provisional until owner review |
| D042 | OPEN | M2.1 fixed-width literal specialization, stack aggregate layout/ABI, internal copy helper, pattern coverage and `?` lowering; ADR 0010 is provisional until owner review |
| D043 | OPEN | M2.2 generic syntax, finite inference domains, canonical instance identity, budget placement, layout substitution and specialization-chain diagnostics; ADR 0011 is provisional until owner review |
| D044 | OPEN | M2.3 interface/layout/generic-body hashes, executable cache key, integrity recovery, per-key locking and the deliberate exclusion of partial checking; ADR 0012 is provisional until owner review |
| D045 | OPEN | M2.4 Salsa query granularity, revision-bound snapshots, overlay policy and initial LSP surface; ADR 0013 is provisional until owner review |
| D046 | OPEN | M2.5 benchmark harness ownership, timing instrumentation and additive-extension sequencing; ADR 0014 is provisional until owner review |
| D047 | OPEN | M2.5 fixed prelude numeric result types, recoverable checked-arithmetic lowering and `NumericError` mapping; ADR 0015 is provisional until owner review |
| D048 | OPEN | M3.1 non-moving managed heap, precise shadow roots, relative descriptor blobs, String/Bytes representation and text ABI; ADR 0016 is provisional until owner review |
| D049 | OPEN | M3.2 persistent Array/Map representation, runtime ABI `0.4.0`, fixed `IndexError`, closed built-in Hash keys, deterministic Map insertion order and variable-length GC descriptors; ADR 0017 is provisional until owner review |
| D050 | OPEN | M3.3 closed effect vocabulary, canonical propagation, manifest permission request schema, operator grant tokens, class-level preflight and cleared child environment; ADR 0018 is provisional until owner review |
| D051 | OPEN | M3.4 opaque 64-bit `ReadFile` handles with generation-safe close, runtime ABI `0.5.0`, lexical `using` cleanup, affine path dataflow and the three-function `std.fs` subset; ADR 0019 is provisional until owner review |
| D052 | OPEN | M3.5 internal runner-to-runtime filesystem-read root handoff, canonical file/directory roots and fail-closed path checks without a public environment API; ADR 0020 is provisional until owner review |
| D053 | OPEN | M3.5 bounded whole-file `std.fs.read` adapter, shared canonical read-root policy and runtime ABI `0.6.0`; ADR 0021 is provisional until owner review |
| D054 | OPEN | M3.5 atomic `std.fs.write_atomic` with directory-only write roots, same-directory temp/rename and runtime ABI `0.7.0`; ADR 0022 is provisional until owner review |
| D055 | OPEN | M3.5 process-local opaque monotonic clock, signed Unix milliseconds, `Clock` without a manifest capability and runtime ABI `0.8.0`; ADR 0023 is provisional until owner review |
| D056 | OPEN | M3.5 restricted `std.env.get` with exact manifest-name allowlisting, `EnvError.Denied`, indexed runner handoff and runtime ABI `0.9.0`; ADR 0024 is provisional until owner review |
| D057 | OPEN | X0.1 read-only doctor schema version 1, initial stable check IDs, status/exit mapping and bounded hash/cache inspection; ADR 0025 is provisional until owner review |
| D058 | OPEN | X0.2 CLI discovery schema version 1, live Clap command/flag inspection, bounded deterministic search and explicit side-effect classes; ADR 0026 is provisional until owner review |
| D059 | OPEN | M3.5 secure random bytes with fixed `RandomError` variants `Limit`/`Unavailable`, pinned `getrandom` system entropy, no fallback and runtime ABI `0.10.0`; ADR 0027 is provisional until owner review |
| D060 | OPEN | M3.5 dynamic-but-opaque `Value`, six path-carrying `JsonError` variants, RFC 6901 paths, bounded flat JSON documents and runtime ABI `0.11.0`; ADR 0028 is provisional until owner review |
| D061 | OPEN | Process-entry conflict: `01-language` allows `main() -> Result<Unit,E>`, while the M1.5 gate, `02-types-and-checks` and current code require `main() -> Unit`; the narrower contract remains until a separate error-to-exit/stderr decision is approved |
| D062 | OPEN | M3.5 process-argument access uses `[permissions] args = true`, the existing `env` effect and operator grant, argv without the executable path, UTF-8-only values and a bounded managed `Array<String>`; runtime ABI `0.12.0`; ADR 0029 is provisional until owner review |
| D063 | OPEN | M3.6 uses a local unsigned registry snapshot, gzip tar source archives, exact/caret-only requirements, one version and default alias per package, canonical TOML lock, bounded backtracking, virtual `src/<alias>/...` dependency modules and an LRU 512 MiB soft rebuildable-cache limit; ADR 0030 is provisional until owner review |
| D064 | OPEN | M4.1 exposes lazy `Task<T>`, `async fn`/`await`, a bounded generation-safe runtime task table, explicit poll states, pending-frame GC roots and `E5002`/`E5003`; compiler polls drain Ready in the sequential slice, while resumable suspension is explicitly M4.2 under ADR 0035; ADR 0031 is provisional until owner review |
| D065 | OPEN | D010 extension for one shared precise nonmoving stop-the-world heap across registered managed workers, worker-owned roots, collection epochs and native-boundary quiescence; N=1 remains the only enabled mode and ADR 0032 is provisional until owner review |
| D066 | OPEN | D013 extension for one managed M:N scheduler with bounded queues, work stealing, resumable stackless frames, structured cancellation and explicit admission; no N>1 mode is enabled and ADR 0033 is provisional until owner review |
| D067 | OPEN | Concurrency diagnostics reserve `E8001`-`E8005` for Transfer/Share, suspension eligibility, callbacks and unsupported function/closure forms without changing `E5003` or adding a diagnostic-schema field; ADR 0034 is provisional until owner review |
| D068 | OPEN | M4.1 is verified for sequential ready completion only; source-level resumable frames, a nonblocking poll, wake and reactor are the M4.2 boundary, with no invented `yield`/`sleep` API; ADR 0035 is provisional until owner review |
| D069 | OPEN | P1 async functions carry a versioned MIR frame description with preserved source-payload offsets, a 16-byte hidden header, conservative spill slots, deterministic resume states and verifier recomputation; the metadata-only ADR 0036 phase did not yet activate the payload layout or source suspension and is provisional until owner review |
| D070 | OPEN | P1 codegen activated the verified async frame at ABI `0.14.0`: `TaskCreate` and the async process entry copy a zero-initialised full frame with exact size/alignment and precise root descriptor while preserving source offsets; the Ready-only poll execution described by that slice is superseded by D075, while the frame activation remains; ADR 0037 is provisional until owner review |
| D071 | OPEN | P1 normalizes every await into a distinct resume block whose canonical prefix is one frame-backed task-handle `LoadLocal` immediately followed by its single `TaskAwait`; the verifier recomputes the frame and rejects internal points, replayable prefixes, mismatched operands and multiple awaits, while runtime ABI and Ready-only codegen remain unchanged; ADR 0038 is provisional until owner review |
| D072 | OPEN | P1 task records carry one atomic waiter edge (`waiting_on`/`waiter`) with generation-checked handles, retained Complete payloads, one-wake handoff, consumption exactly once and rejection of self, multiple or cyclic waiters; D075 later connects the protocol to compiler-generated Pending/resume, and ADR 0039 is provisional until owner review |
| D073 | LOCKED | `.sctt` is the only supported Scatto source extension; pre-release `.scatto` sources are not discovered, compiled or packaged, while `.scatto/` remains the project metadata directory and the Scatto command, manifest, lock name and brand are unchanged; ADR 0040 records the migration |
| D074 | OPEN | ABI `0.15.0` adds the poll `Yield` result as status value `2` without renumbering `Ready` or `Pending`; the runtime requeues the same runnable task once, leaves waiter edges untouched and fails closed on queue exhaustion; D078 later connects the first generated async-loop checkpoints, while ADR 0041 remains provisional until owner review |
| D075 | OPEN | P1 resumable awaits use an internal parent-frame handoff that records only a validated parent result offset/size, keeps the existing waiter edge and legacy `task_await` ABI, and requires a single-worker queue driver to dispatch a parked parent's child; no raw parent pointer, source API, N>1 mode or work stealing is introduced; implemented at runtime ABI `0.16.0` with hidden-state dispatch and frame-relative locals in `d170d5e`, while ADR 0042 remains provisional until owner review |
| D076 | OPEN | M4.2 starts with one internal monotonic one-shot timer per task, deterministic due ordering, exactly-once wake through the existing queue protocol, stale-timer cancellation on any wake and timer preservation on queue saturation; no source/API/ABI change and no scheduler claim; ADR 0043 is provisional until owner review |
| D077 | OPEN | P1 keeps one private execution budget per managed worker with 128 work units, a 1 ms soft monotonic quantum, a periodic clock check every 16 units and a reschedule flag reset only by a new dispatch; `Yield` requeue is transactional and preserves waiter/terminal state, with generated checkpoint consumption recorded separately by D078; ADR 0044 remains provisional until owner review |
| D078 | OPEN | P1 emits an empty async-loop checkpoint before each loop condition when no `using` resource is live, stores a deterministic resume state and `resume_reason = 2`, and returns `Yield` after the private 128-unit budget is exhausted; ABI `0.17.0` adds `scatto_rt_task_checkpoint`, implemented in `567a29e`, while safepoints, cancellation, GC-epoch observation, native-boundary quiescence, fairness and N>1 remain open; ADR 0045 is provisional until owner review |
| D079 | OPEN | M4.5 host support is exactly `aarch64-apple-darwin` and `x86_64-unknown-linux-gnu`, host-only, with one Cranelift architecture feature per host; Linux uses ELF/System V, `CC`/`cc`, `--gc-sections` and the staticlib's native libraries; Array/Map allocations zero managed slots before publication and the runtime ABI stays `0.17.0`; Linux CI passes but target-kit/release packaging remains G029 and ADR 0046 is provisional until owner review |
| D080 | OPEN | X1.1 implements only offline `scatto audit [--json] [--strict]`: canonical project lock validation, exact local-registry archive hash and structural checks, read-only cache tree/hash verification and filesystem permission-root checks; advisories, licenses, SBOM, native adapters, effect auditing, network policy and secret scanning remain explicit incomplete coverage; ADR 0047 is provisional until owner review |
| D081 | OPEN | X1.2 implements the deterministic public documentation core: `scatto doc [--json] [--format markdown\|html\|json] [--output DIR]` derives public functions, generic parameters, effects, resource flags, public fields and enum variants from checked HIR, attaches adjacent `///` trivia without a second parser, emits schema-v1 API/search indexes, escapes HTML and writes atomically; doc check/test/diff, deprecation, platform constraints and tested-example metadata remain deferred under ADR 0048 |
| D082 | OPEN | P1 checkpoint safepoints observe a process-global monotonic GC epoch advanced at each collection; the dispatched worker records it at dispatch and `scatto_rt_task_checkpoint` observes it before charging the existing budget unit, with unchanged ABI `0.17.0`; this is not a concurrent rendezvous, cancellation/deadline delivery or native-boundary quiescence, and ADR 0049 is provisional until owner review |
| D083 | OPEN | `scatto doc --check [--json] [--strict]` counts missing documentation for public functions, structs, enums, public fields and variants; advisory mode exits 0, strict mode exits 1, and source errors keep the normal diagnostic path; the initial schema-v1 report marked broken references and stale examples as not implemented; ADR 0050 remains provisional until owner review |
| D084 | OPEN | D083 is extended with validation of local Markdown link and image destinations in attached docs: relative paths resolve from the source `.sctt` directory, `/`-prefixed paths from the project root, query/fragment suffixes are ignored for filesystem resolution, percent escapes are decoded, duplicate targets per item are reported once, and the canonical target must exist under the project root after symlink resolution; external links, pure fragments and stale examples remain outside coverage; ADR 0050 is provisional until owner review |
| D085 | OPEN | P1 running cancellation is cooperative at eligible async-loop checkpoints: `task_cancel` records a sticky request while preserving return `2`, the checkpoint observes the GC epoch before checking it, and generated code returns `TASK_STATUS_CANCELLED = 5` with `resume_reason = 3`; ABI `0.18.0` adds checkpoint result `2`. ADR 0054 later supplies direct live-`using` cleanup, while public deadline admission, composite cleanup, native-boundary quiescence, fairness and N>1 remain open; ADR 0051 is provisional until owner review |
| D086 | OPEN | A task carries one internal monotonic cancellation deadline separate from its wake timer; a due deadline sets the sticky cancellation request, wakes a `Waiting` task through the bounded queue and is observed by a `Running` task at its next eligible checkpoint. Deadline delivery reuses checkpoint result `2`, `TASK_STATUS_CANCELLED = 5` and `resume_reason = 3`, preserves completion-wins and leaves ABI `0.18.0` unchanged. ADR 0054 later supplies direct live-`using` cleanup; no public timeout API, composite cleanup, native-boundary quiescence, fairness or N>1 is introduced; ADR 0052 is provisional until owner review |
| D087 | OPEN | A non-`Send` TLS `NativeBoundary` guard marks the current managed owner native-quiescent, rejects allocation, GC, root mutation and task/runtime entry with exit 70 while active, and refreshes the observed GC epoch on exit. Current blocking filesystem and entropy adapters copy managed inputs to native memory, perform open/read/write/entropy work under the guard and materialize managed results only after exit. ABI stays `0.18.0`; no worker registry, real multi-worker rendezvous, native completion queue, public API or N>1 is introduced; ADR 0053 is provisional until owner review |
| D088 | OPEN | P1 checkpoint terminators carry ordered direct-resource cleanup in reverse lexical creation order. Cancellation or an internal deadline closes each live `using` resource exactly once before writing the terminal resume state; budget `Yield` preserves resources for resume. The verifier requires existing, initialized, unique direct resources, the checkpoint block stays empty, and ABI stays `0.18.0`. Public timeout admission, composite ownership, general destructors, native unwinding and N>1 remain open; ADR 0054 is provisional until owner review |
| D089 | OPEN | The single P1 managed worker receives a nonzero stable `u64` identity on its first successful owner claim and tracks `Starting`, `Managed` and `NativeQuiescent` lifecycle states. Native entry/exit updates that state after owner and reentry checks, remains fail-closed and refreshes the observed GC epoch. This is local TLS context data, not a P2 multi-worker registry: shared root enumeration, GC rendezvous, worker parking, N>1 and public worker APIs remain open; ABI stays `0.18.0`, and ADR 0055 is provisional until owner review |
| D090 | OPEN | Salsa stores each source parse as an immutable Rowan green-tree `ParseSnapshot` and HIR consumes it through `ParsedModuleSource` without lexing or parsing again. `AnalysisStats.syntax_parses` exposes whether the text convenience path parsed. HIR and checking remain package-wide, CLI `check` remains one-shot, and no source syntax, runtime ABI, cache key or public Scatto API changes; ADR 0056 is provisional until owner review |
| D091 | OPEN | M5.2 starts with typed-hole syntax and checking: `??name` parses as an expression, HIR assigns a deterministic module-local `HoleId`, and the checker emits one `E5001` per hole with the contextual expected type when available. Holes are poisoned for continued independent checking, always prevent a checked program, and therefore block build/run without MIR or runtime placeholders. `inspect-hole`, candidate search, semantic patches and MCP remain unimplemented pending explicit payload contracts; runtime ABI stays `0.18.0`, and ADR 0057 is provisional until owner review |

D064 implementation note: the first slice now also rejects live `using`
resources across `await`, rejects resource-bearing async payloads, validates
task root metadata before copying, runs callbacks without the task-table lock,
and roots `async fn main` through the runtime task path. These are enforced
consequences of ADR 0031; the remaining resumable-frame work is the M4.2 gate
recorded by ADR 0035.

D065/D066 are migration amendments, not retroactive claims that D010 or D013
already provide multicore behavior. Until both amendments are approved and the
P1-P3 gates have executable evidence, the only supported managed execution mode
is N=1.

On 2026-11-28 the owner directed continuation after the P0 gate was presented.
This accepts D065/D066 for staged implementation under provisional ADRs; it
does not enable N>1, does not make the ADRs release-approved and does not mark
any MC requirement passed.

## Deliberate tradeoffs

Fast checks are not guaranteed fast optimized builds. Native performance competes with GC/runtime overhead, less aggressive optimizations and bounded generics. Strict types do not prove application correctness. Effects are coarse-grained declarations, not a security sandbox. No blanket claims of data-race freedom until concurrency semantics are implemented and tested. A single native binary may depend on platform system libraries, especially macOS; “standalone” means no separately installed Scatto runtime, not zero OS dependencies.

Non-goals before 1.0: kernel/drivers, bare metal, unrestricted C pointer manipulation, browser DOM UI framework, fully compatible Rust/Go/Python/TS runtime, distributed GC, full formal verification, GPU language, general dependent types, macros, package build scripts, self-hosting, complete automatic translation of arbitrary repos.

## Decisions made to remove ambiguity from earlier brainstorming

Choose one initial backend rather than three; delay bytecode/LLVM until core passes. Use precise shadow-stack roots to bootstrap GC instead of requiring native stack maps initially. Start with bounded monomorphization rather than invent a dictionary ABI before measuring. Treat `String?` as sugar for `Option<String>`, and `?` after an expression as explicit Result propagation (no implicit conversion). Use `Int` = signed 64 bit, `Float` = IEEE binary64; platform `usize` is not a public language type. Use value semantics, not unrestricted mutable aliases. Effect checking becomes mandatory before I/O is exposed. Source migration starts with Go, then strict TypeScript, then Rust/Python/C# according to coverage gates. All APIs in later-stage documents are contracts/proposals, not existing libraries.
