# Implementation roadmap and release gates

Stages are dependency gates, not dates. Version proposals: 0.1 M0–M1, 0.2 M2, 0.3 M3, 0.4 M4, 0.5 M5, 0.6 M6, 1.0 M7 after stability. Each ticket requires actual tests and STATUS entry. No big-bang build; implement in sequence. Feature flags are compiler build/development gates, not hidden unstable semantics in production. Read `AGENTS.md`.

| Ticket | Concrete output | Acceptance (minimum) |
|---|---|---|
| M0.1 | Rust workspace, pinned toolchain/lock, CLI version/help, test harness | clean fmt/clippy/test; version JSON; unknown command exit 2 |
| M0.2 | Cranelift native/link spike arm64 macOS | real object/executable returning 42; runtime call; missing linker error |
| M0.3 | VFS, spans, diagnostic JSON schema | CRLF/UTF-8 tests, deterministic order, invalid path handling |
| M0.4 | Repository-wide `.sctt` source-extension migration | all source discovery and generation use `.sctt`; `.scatto` negative tests; metadata paths unchanged; fmt/clippy/tests pass |
| M1.1 | Lexer, CST, Pratt parser, grammar subset | pass/fail snapshots, precedence, malformed input, fuzz smoke |
| M1.2 | HIR, symbol resolution, function signatures | forward declarations, scopes, imports DAG, cycle/private errors |
| M1.3 | Primitive checker + CFG | Int/Bool/Unit, arithmetic, if/while, return, mutation, unused/errors exact codes |
| M1.4 | MIR + verifier + Cranelift scalar lowering | native arithmetic/branches/calls, overflow/trap tests, bad MIR rejected |
| M1.5 | std.io Console intrinsic + build/run/check | hello fixture, pure effect error, failed build never runs stale binary |
| M1.6 | formatter/test runner, initial docs | idempotent formatter, test fixture stdout/exit, `scatto new` compile/run |
| M2.1 | fixed-width primitives, tuples/struct/enum/Option/Result | nominal mismatch, match exhaustiveness, `?` exact error type, native tag/layout tests |
| M2.2 | generic functions/types, bounded instantiation | inference, explicit args, recursive budget error, generic body invalidation |
| M2.3 | interfaces/semantic hashes, cache | body vs signature edit, generic/layout changes, cross-project reuse, corruption handling |
| M2.4 | Salsa query integration + initial LSP | warm incremental equivalence to clean, cancellation, hover/definition, revision tests |
| M2.5 | numeric helpers, B0/B1 benchmark harness | checked conversions, workload W0–W3, raw baseline, phase/RSS/disk evidence |
| M3.1 | GC shadow stack, object descriptors, Strings/Bytes | roots, stress allocations, cycles, malformed UTF-8, native ABI tests |
| M3.2 | immutable Array/Map and text | aliasing semantics, bounds, deterministic iteration, key rules |
| M3.3 | full finite effects + permission requests | transitive/recursive effect violation, no unauthorized adapters |
| M3.4 | affine resources + using/cleanup | move/close on all paths, early error cleanup, no copy/escape |
| M3.5 | FS/path/env/time/random/JSON/CLI/testkit subset | local fixtures, malformed JSON, limits, path policy, deterministic tests |
| M3.6 | package manifest/lock/resolver/cache limits | offline, reproducibility, version conflict, tampered archive, no scripts |
| M4.1 | async sequential Task state machine | await, frame roots, cancellation, dropped task errors |
| M4.2 | resumable frames + reactor + scoped tasks + timeouts | Pending source poll restores exact locals, bounded concurrency, cleanup after failure, backpressure, no shared managed heap |
| M4.3 | native net/http/crypto adapters | verified TLS local fixture, streaming limits, cancellation, no unsafe public pointers |
| M4.4 | initial net/web prototype API | one real CLI HTTP client and local HTTP server; exact phase restrictions |
| M4.5 | Linux x86_64 support and target kits | same conformance, explicit SDK/linker requirements, release packaging |
| M5.1 | distinct/refinement types | static literal rejection, dynamic validation, serialized boundary checks |
| M5.2 | semantic CLI + typed holes + MCP stdio | JSON contracts, stale revision, holes block build, no hidden tools |
| M5.3 | rewrite Go importer + migration IR | inventory without executing source, pure subset golden fixtures, gaps blocked |
| M5.4 | bounded deterministic rewrite verification | source untouched, differential fixtures and failure evidence; optional model-assisted rewriting remains deferred by ADR 0095 |
| M5.5 | std.sql interface/codec and validate | typed values/parameters, explicit schema policy, no invented reflection |
| M6.1 | official config/cli/testkit packages | locked offline sample and release gate |
| M6.2 | IN PROGRESS | `std.sqlite` first source slice executes parameterized open/query/execute with affine close and optional native archive. D162/ADR 0124's bounded reusable affine statement handles are implemented and verified at adapter ABI v4. The wider milestone remains open: schema binding, stale-schema errors, source transactions, migration tests and release archive/size data remain pending |
| M6.3 | web/postgres/redis | local service fixtures, typed errors and concurrency limits |
| M6.4 | crawl/jobs/ai/mcp | authorization, rate/cost/bounds, mock providers, no secret logs |
| M6.5 | strict TS importer, then Rust importer | equivalent golden fixtures; unsupported dynamic/macro/ownership cases explicitly blocked |
| M6.6 | typed Python and C# importer research | bounded supported subset ADR; do not claim complete runtime translation |
| M7.1 | security/reproducibility/registry review | threat model, signed releases, SBOM, critical findings fixed |
| M7.2 | optimizer/generic sharing experiments | measured benefit, equivalence suite; LLVM/VM optional only if justified |
| M7.3 | additional platforms/workers/advanced packages | separate CI and ADR per feature |
| M7.4 | 1.0 stability decision | syntax/edition policy, compatibility matrix, benchmarks, governance and documented gaps |

## Implementation ledger

| Ticket | Status | Evidence |
|---|---|---|
| M0.1 | VERIFIED | Commit `089b2e6`; commands and outcomes in `STATUS.md`. |
| M0.2 | VERIFIED | Commit `2904cb1`; native proof, raw timings and sizes in `STATUS.md` and `benches/`. |
| M0.3 | VERIFIED | Commit `b706fe2`; VFS, CRLF mapping, schema-validated diagnostics and isolated harness. |
| M0.4 | VERIFIED | Commit `cf95ca6`; compiler/tooling/docs use `.sctt`, old-extension negative tests pass and full workspace checks are recorded in `STATUS.md`; ADR 0040. |
| M1.1 | VERIFIED | Commit `71e87ea`; Rowan CST, lexer, Pratt parser, E0003 matrix, golden parser fixtures and recovery evidence in `STATUS.md`. |
| M1.2 | VERIFIED | Commit `dfcc0a5`; HIR, declaration collection, imports, scopes, cycle/private diagnostics and semantic fixtures in `STATUS.md`. |
| M1.3 | VERIFIED | Commit `1e7fc87`; checked scalar AST, CFG reachability, mutation/usage and Console effect checks in `STATUS.md`. |
| M1.4 | VERIFIED | Commit `0f61f05`; verified scalar MIR, malformed-MIR matrix, checked arithmetic helpers, deterministic Cranelift objects, C-ABI harness and exact trap exit behavior in `STATUS.md`. |
| M1.5 | VERIFIED | Commit `aa1a861`; Console lowering, `main` process entry, public check/build/run, runtime sidecar, release path, project lock and stale-artifact safety in `STATUS.md`. |
| M1.6 | VERIFIED | Commit `bc7896d`; bounded manifest, canonical formatter, `tests.*` mapping, isolated per-test native runner, assertions, safe project generation and end-to-end smoke in `STATUS.md`. |
| M2.1 | VERIFIED | Commit `d37c1f7`; fixed-width values, aggregates, exhaustive match, exact propagation, bounded layouts, conformance and native evidence in `STATUS.md`. |
| M2.2 | VERIFIED | Commit recorded in `STATUS.md`; generic functions/structs/enums, local inference, explicit arguments, monomorphized layout/calls, bounded instantiation and native CLI execution under provisional ADR 0011. |
| M2.3 | VERIFIED | Commit recorded in `STATUS.md`; public/layout/private/generic hashes, content-addressed executable cache, compiler/runtime/linker identity, cross-project reuse and corruption recovery under provisional ADR 0012. |
| M2.4 | VERIFIED | Commit `1bfa76b`; pinned Salsa semantic snapshots, per-file parse memos consumed directly by HIR under ADR 0056, stale-revision rejection, cancellation, checked hover/definition and stdio LSP under provisional ADR 0013. Whole-package HIR/check invalidation remains a documented M2 gate. |
| M2.5 | VERIFIED | Commits `8259e2d` and `9cf2cf3`; checked `std.num` helpers, fixed `NumericError` prelude, verified MIR/native lowering, CLI execution, B0/B1 harness and measured baseline. ADR 0014 and ADR 0015 remain provisional. |
| M3.1 | VERIFIED | Commit `ded3f04`; non-moving managed heap, precise shadow roots, descriptor validation, String/Bytes, initial `std.text`, GC-stress/native tests and HIR/type fixtures under provisional ADR 0016. |
| M3.2 | VERIFIED | Commit `dcf489e`; persistent immutable Array/Map, runtime ABI `0.4.0`, fixed `IndexError`, Hash-key validation, managed element/key/value GC scanning, MIR verifier coverage, conformance fixtures, native CLI tests and a quick benchmark smoke under provisional ADR 0017. |
| M3.3 | VERIFIED | Commit `75afc8f`; closed twelve-effect vocabulary, canonical/transitive/recursive checking, non-blocking unused-effect warnings, documented manifest requests, explicit operator grants and deny-by-default `run`/test preflight under provisional ADR 0018. |
| M3.4 | VERIFIED | Commit `1bc7db5`; affine `ReadFile`, `using` cleanup, generation-safe runtime ABI `0.5.0`, type/MIR/runtime/CLI tests and the first permission-gated `std.fs` subset under provisional ADR 0019. |
| M3.5 | VERIFIED | Commits `197e4ff`, `e8cfd73`, `1e2aace`, `387f567`, `230c5ef`, `4783958`, `544bd95`, `e399b55`, `180f918` and the ADR 0059 path implementation; ADR 0020 canonical read roots, ADR 0021 bounded `std.fs.read`, ADR 0022 atomic write, ADR 0023 clock intrinsics, ADR 0024 `std.env.get`, ADR 0027 bounded `std.random.secure_bytes`, ADR 0028 bounded five-function `std.json`, ADR 0029 bounded process arguments and ADR 0059 pure POSIX `std.path` are implemented and tested. The `e399b55` fix makes Rust/Go comparison fingerprints independent of temporary run paths; two full runs matched all 22 cases. Runtime ABI is `0.19.0`. The CLI/testkit subset is moved to M6.1 by owner decision and is not claimed here. |
| M3.6 | VERIFIED | Commit `f0c9d19`; ADR 0030 local registry, exact/caret bounded resolver, canonical lock, verified gzip-tar archives, dependency module mapping, offline check/build consumption, explicit cache access records and LRU 512 MiB soft limit. Package, cache, CLI, conformance, workspace, fmt and Clippy evidence in `STATUS.md`. |
| M4.1 | VERIFIED (sequential) | ADR 0031 and ADR 0035: lazy affine `Task<T>`, parser/HIR/checker support, `E5002`/`E5003`, runtime ABI `0.13.0`, generation-safe task table, cancellation-before-start, precise pending-frame roots, exact payload-root metadata checks, nested-await and aggregate native execution, and an async process-entry root are implemented and tested. Source-level resumable suspension is explicitly M4.2, not silently claimed here. |
| M4.2 | VERIFIED (N=1) | ADR 0042/0043/0044/0045/0049/0051/0052/0053/0054/0055 add the resumable queue driver, monotonic timers and deadlines, generated checkpoints, cooperative cancellation, direct-resource cleanup and local worker identity. ADR 0060 and ABI `0.20.0` complete the approved N=1 structured surface: `await`-only `join2`, `try_join2` and `timeout`, closed `TaskError`, first-observed-error priority, sibling cancellation with terminal cleanup and validated `scatto_rt_task_join`. Arbitrary scope syntax, composite resource cleanup, reactor I/O, multi-worker registry/rendezvous, the 256-child/64-MiB scope limits and N>1 remain separately gated and are not claimed. |
| M4.3 | IN PROGRESS | ADR 0066 verifies the internal `scatto-net` HTTPS transport foundation. ADR 0067 executes compiler-recognised `std.http`; ADR 0083/D120 adds request options/custom headers. M4.3c is VERIFIED with sessions, cookies, pooling, response metadata, task-owned session/stream cleanup and bounded pull streaming under runtime ABI `0.29.0` and client-adapter ABI `5`. Raw TCP/UDP sockets remain staged pending a separate contract; the broader M4.3 milestone remains in progress. |
| M4.3a | VERIFIED (single-worker) | Executable compiler-recognised `std.http.get`/`body_bytes`/`body_text`/`close` with affine `Response`, bounded options, a TLS-free base runtime and opt-in adapter. Runtime tests cover successful completion, timeout, cancellation release, body limits/UTF-8 and close consumption. Native local-TLS tests cover `body_text`, `body_bytes`, `task.timeout` cancellation and the adapter timeout; the timeout fixture uses test-support deadline shortening, not a public options setter. |
| M4.3b | VERIFIED (single-worker) | `HttpError` is a closed ten-variant observable error set with native matching. ADR 0083/D120 adds pure request-options/header builders over bounded immutable byte blobs, custom request headers, runtime ABI `0.24.0` and client adapter ABI `3`. Runtime and native local-TLS tests cover ordering, duplicates, invalid/framing/hop-by-hop rejection, bounded overflow, `HttpError.Protocol` and a real request. Cookies, sessions, streaming and pooling are delivered by M4.3c; raw socket APIs and HTTP version selection remain staged. |
| M4.3c | VERIFIED on macOS arm64 and Linux x86_64 (N=1) | ADR 0090/D126 defines the session/stream profile; owner-approved ADR 0102/D140 and ADR 0103/D141 authorize task-owned session and ResponseStream lifetimes. Runtime ABIs `0.25.0` through `0.29.0` and client-adapter ABI `5` add options, cookies/pooling, session handles, response headers, session requests and bounded pull streaming. Linux `linux/amd64` workspace run: 1080 passed, 0 failed, 34 ignored; native HTTP/TLS 18/18, server 4/4, Clippy clean. ABI `0.29.0` extracted release package smoke passed. Evidence, source commit and SHA-256 values are in `STATUS.md`. Limits: 4096 sessions/process, 300 cookies/256 KiB per jar, 4096-byte Cookie header, 64 streams/session and process, one pull/stream, 1 MiB max chunk and cumulative body cap. N>1 remains disabled. |
| M4.4 | VERIFIED | Owner-accepted ADR 0082/D119 defines a compiler-recognised `std.http_server` with a real IPv4 loopback HTTP/1.1 N=1 server, statically named async Scatto dispatch, bounded native reactor, affine listener lifecycle and a separate `network_listen` capability. Slice 1 fixes the server-adapter ABI/layout, the manifest/CLI/runner `network_listen` contract and bind/stop. Commits `30645af` and `9836618` add the source API, static `run` dispatch, real `next`/`reply`/stop serving, runtime policy enforcement, GC-rooted values, cancellable idle accept, task cleanup, bounded 400/408/413/431 request handling, adapter queue saturation, handler deadline arming and native timeout coverage, disconnect-during-handler cleanup, idle poll/wake counting, optional adapter packaging and extracted server smoke. macOS arm64 and Linux x86_64 native conformance pass. |
| M4.5 | VERIFIED (internal CI; SPDX/notices local, publication blocked) | ADR 0046 verifies host execution and ADR 0061/G029 adds deterministic `scatto-release` toolchain archives and target kits, source-commit/hash manifests, traversal-safe extraction and an extracted smoke test without Cargo/Rust. Release workflow run `46258877158` at `a4c4a78` passed packaging, extracted smoke and artifact upload for Linux x86_64 and macOS arm64. ADR 0089/D125 adds SPDX 2.3 JSON plus deterministic third-party license/NOTICE inventory and bundled texts to both archives; local package hashes and extracted smoke pass, but this slice has not run in hosted release CI. 243/246 packages remain unresolved because NOTICE/COPYRIGHT texts are absent, so publication is blocked pending owner/legal review. Sigstore signing is blocked by private-repo plan entitlement. |
| M5.1 | VERIFIED (documented subset) | ADR 0071/0084/0085 implement nominal distinct types over Bool, the fixed-width integer family, String and Bytes: exact constructor, `.value`, no implicit conversion, underlying layout, delegated managed descriptors and Map-key hashing. ADR 0087/D123 adds non-generic transparent aliases with exact target identity, cycle detection and no MIR declaration. ADR 0088/D124 adds integer refined types (`type Name = Type where ...`), checked `Name.try_from` returning `Result<Name, RefinementError>`, `E2031` for unchecked construction and empty domains, and runtime enforcement of the same predicate. Casts, generic aliases, generic distinct declarations, float/aggregate underlyings and String-length predicates remain explicitly staged with `E0003`. |
| M5.2 | VERIFIED | ADR 0057 implements typed-hole syntax, module-local HIR IDs, contextual `E5001`, poisoned continued checking and build/run blocking. ADR 0058 adds diagnostics schema v2, bounded schema-v1 `inspect-hole` with checked bindings, obligations and deterministic candidates, plus a shared project/semantic revision algorithm and revision-bound pagination. ADR 0063 adds read-only `context`, `inspect`, `references` and `impact` with four schema-v1 contracts; ADR 0064 adds the stdio MCP server. ADR 0065 adds bounded dry-run safe-fix proposals, explicit-path affected-test planning and both read-only MCP tools. Workspace fmt, Clippy and all-target tests pass; the MCP integration test verifies all eight tools. |
| M5.3 | IN PROGRESS | `scatto rewrite scan` writes bounded syntax inventory and partial typed `migration-ir.json`; `plan DIR [--json]` validates the snapshot and reports dependency order; `report DIR [--json]` provides read-only package/symbol readiness; `convert DIR --module ... --source ... --out ... --mode deterministic` stages and type-checks GO-002 and GO-008 through GO-013 candidates in a new library and copies hash-verified license files. D156/ADR 0118 adds GO-002 for one checked `int64` sentinel-error guard, generating `Result<Int, FunctionError>` with a closed sentinel enum; dynamic/wrapped errors remain manual. Importer version is 0.12.0 (protocol 2). D149/ADR 0111 is implemented and verified on macOS and Linux x86_64: offline cross-module imports require selected local `go.work` modules, declared `require` edges and Go `internal` visibility; manifest/inventory/IR/plan/report/conversion/verification schemas, snapshot invalidation and GO-012 verify across a local module edge are covered. Full workspace tests and Clippy passed on both targets at `b32c75c` with the optional HTTP server archive selected (Linux: 78 test binaries, 1123 passed, 0 failed, 34 ignored). The updated GO-012 workspace verify test passes on macOS and Linux at `c584517`. External modules and build hooks remain blocked. D146/ADR 0108 formats candidates and records post-format UTF-8 target spans. Broader Go IR, package resolution and conversion remain open; deterministic differential verification is tracked separately below. |
| M5.4 | VERIFIED (deterministic differential verifier) | `scatto rewrite verify` compares GO-002/008/009/010/011/012/013 candidates with bounded typed fixtures. GO-002 covers all six comparison operators, threshold boundaries and custom expected `ok` values or exact sentinel tag/message; the Go harness confirms sentinel identity and both harnesses compare the message. Reports use structured result objects and report mismatches. CLI all-targets tests and Clippy pass on macOS; the GO-002 end-to-end matrix passes in OrbStack Linux x86_64. The verifier requires `--approve-execution --offline`, rechecks the source snapshot and converted candidate file, and never runs project entrypoints, suites, imports or build scripts. `fixture_passed` is finite evidence, not universal equivalence. Optional model-assisted rewriting remains deferred by ADR 0095; model-assisted ask is separately planned as X2.4. |
| M5.5 | IN PROGRESS | ADR 0105/D143 defines shared `std.sql` codecs; ADR 0106/D144 defines caller-authored typed row decoders; accepted ADR 0107/D145 adds closed `SqlKind` descriptors and exact positional row validation. Generic driver interfaces, declarative record mapping, schema inference and reflection remain open. The codecs' current shared native dispatcher still requires the SQLite adapter archive. |
| M5.6-M7.4 | PLANNED | Not started. |

## Additive extension ledger

These tickets supplement, rather than renumber, the base milestones. Their
full acceptance criteria and safety boundaries live in
`docs/extensions/25-roadmap-integration.md`.

| Ticket | Dependency | Status | Concrete output |
|---|---|---|---|
| B0 | M2.4 | VERIFIED | Real W0-W3 support audit and raw performance baseline. |
| B1 | B0 | VERIFIED | Cold/warm cache, phase, RSS, disk, startup and comparison evidence. |
| X0.1 | M2.5-M3 | VERIFIED | Read-only doctor extension from actual local state; five implemented checks, explicit unsupported SDK status and missing-cache/linker fixtures. |
| X0.2 | M2.5-M3 | VERIFIED | Live Clap command/flag registry in schema v1 with deterministic local `scatto cli search`. |
| X1.1 | M3.6 | VERIFIED | `scatto audit` schema/rule v1 with offline lock, registry archive-hash/structure, read-only cache and filesystem permission-root checks; explicit incomplete advisory/license/native/effect/network/secret coverage under ADR 0047. |
| X1.2 | M3.6+ | VERIFIED (core) | Deterministic public API docs and local search index from checked HIR under ADR 0048; Markdown/HTML/schema-v1 JSON, public filtering, effects/resources, relative source links and atomic writes. ADR 0050 adds advisory/strict missing-doc checking and local Markdown link/image validation with project-root containment. Doctests, external-link checks, doc diff and richer metadata remain deferred. |
| X2.1 | M5.2 | IN PROGRESS | ADR 0070 implements schema-v1 search over live CLI commands, checked local public API/docs and the shared diagnostic registry. The authored 60-query current-source relevance gate passes at 58/60 overall and 43/45 held-out, with two misses documented in `benches/x2.1-search-relevance.md`; this is not an independent user-query study. Verified task recipes, installed dependency indexes and broader source coverage remain open. |
| X2.2 | M5.2 | IN PROGRESS | `scatto schema COMMAND... [--json]` is implemented from the live Clap registry with schema v1, actual arguments, availability and catalog side-effect classes. `scatto explain CODE [--json]` resolves exact stable diagnostic metadata from the shared diagnostics registry under ADR 0069. ADR 0072 adds `scatto skills show` and Markdown export with explicit atomic output safety under OPEN D109. ADR 0073 adds deterministic retrieval-only `scatto ask QUERY` over shared search evidence, with human stdout, bounded matches, no-match status and read-only follow-ups under OPEN D110; owner review remains open, and model-assisted ask is X2.4. |
| X2.3 | M5.2 | IN PROGRESS | The M5.2 read-only semantic tools include the six under ADR 0064 and two agent-action tools under ADR 0065. ADR 0074 adds `scatto_search`, `scatto_explain` and `scatto_schema`, reusing the existing retrieval function, diagnostic registry and live Clap schema serializer with fixed-root and stale-revision checks. ADR 0075 adds read-only `scatto_doctor` and `scatto_audit`, reusing shared doctor/audit JSON functions and the schema-v1 contracts with fixed-root validation and no mutation. Recipe and ask tools remain future slices; X2.3 is not complete. |
| X2.4 | M5.4 | PLANNED | Opt-in model-assisted ask and A2 evaluation. |
| X3.1 | M3.4 + M4.5 | IN PROGRESS | SQLite adapter ABI v2 has fixed C layouts, safe copied buffers, a scalar integer query, generation-safe opaque resources and status/error tests; broader cross-platform release packaging remains open. |
| X3.2 | M5.5 + M6.2 | IN PROGRESS | First source API uses real prepared statements internally and typed copied codecs; schema/query binding, stale schema checks and source transaction/rollback tests remain open. |
| X3.3 | M3.5 + M4.2 + M4.5 | PLANNED | Framed process bridge and generated Go SDK. |
| X3.4 | X3.3 + M6 | PLANNED | Go orchestrator recipes with explicit retry semantics. |
| X3.5 | M6.3 + X3.2 | PLANNED | PostgreSQL/Redis typed interfaces; other bindings require ADR. |
| X4.1 | M3.3-M4.5 | IN PROGRESS | M3.3 supplies restricted class preflight; sandbox planning, adapter resource enforcement and capability reporting remain open. No isolation label before verification. |
| X4.2 | M4.5 + X4.1 | PLANNED | Linux OS-isolated backend and adversarial tests. |
| X4.3 | X4.2 | PLANNED | macOS isolation provider research; no unsupported claim. |
| X5.1 | M7.1 | PLANNED | Advisory snapshots, SBOM and security review. |
| X5.2 | M7.1 | PLANNED | Full B2-B6/A1-A2 dedicated-runner gates. |

## Multicore extension ledger

The revision-1.0 multicore addendum is additive: P tickets do not renumber or
silently complete the original M/X/B tickets. The normative dependencies and
acceptance details are in `docs/extensions/27`-`39`; the live evidence ledger
is `MULTICORE-STATUS.md`.

| Ticket | Status | Dependency and gate |
|---|---|---|
| P0 | ACCEPTED (staged) | Owner directed continuation after the approval gate on 2026-11-28. ADR 0032/0033/0034, complete native-entry inventory and the real single-worker B0/B1 baseline are recorded; release wording remains provisional. |
| P1 | IN PROGRESS | TLS `WorkerContext`, stable local worker identity and lifecycle state, worker-owned LIFO roots, nested task context, immutable request-token polling, process-global owner-thread enforcement, bounded runnable-queue dispatch, verified MIR async-frame metadata, ABI `0.16.0` full-frame payload/root-descriptor emission, the runtime `Yield` status, verifier-checked await resume blocks, the waiter/retained-completion protocol, hidden-state dispatch, frame-relative locals, the first compiler-generated Pending/resume path, the per-worker 128-unit/1 ms budget with transactional `Yield` requeue, ABI `0.17.0` generated async-loop checkpoints, ABI `0.18.0` cooperative running cancellation at eligible checkpoints, internal monotonic cancellation deadlines for parked and running tasks, fail-closed native transition quiescence for current blocking filesystem and entropy adapters, ordered direct-resource cleanup at cancellation/deadline checkpoints, ABI `0.20.0` two-child join/try_join2/timeout, and the P1 T-P02 race matrix are implemented and tested. Q-B1/Q-B3 have a reference-host baseline; Q-B2 parked-wait is blocked. Arbitrary scope admission, composite resource cleanup, multi-worker registry/rendezvous and N>1 remain open. |
| P2 | IN PROGRESS | P2a/P2b add the worker registry, published root handoff, stop epochs, serialized STW rendezvous with watchdog and coalesced requests; P2c rejects coalesced GC with no epoch progress. A three-worker test now covers both real epoch advance and watchdog-abort safety over 100 repetitions per case. Production still permits one managed worker; K=2 is test-only. Real source-level T-P05/T-P06/T-P13 cases and worker-local allocation (P6) remain open. |
| P3 | IN PROGRESS (P3a/P3b/P3c integrated) | P3a integrates bounded work-stealing queues and primitive benchmarks; P3b adds test-only TaskTable wiring and a generation-based park gate; P3c verifies a two-OS-thread loop, queue transfer on test-worker exit, timers, cancellation and GC rendezvous. PRs #14 and #21 add test-only nonblocking T-P01 coverage at N=1 and N=4, complementing the existing N=2 barrier case. Production remains FIFO/N=1; production worker-pool lifecycle, remaining P2 source-level cases, full T-P03 interleavings and repeated P-B0/P-B6 evidence remain open. |
| P4 | BLOCKED | P3 plus source-level Transfer/Share, suspension eligibility and bounded channels; T-P09-P10. |
| P5 | BLOCKED | P3/P4 plus reviewed function-value grammar. `std.parallel` map/join and T-P08/P-B1/B2/B6/B7. |
| P6 | BLOCKED | P5. Range/chunk/reduction APIs, trusted synchronization primitives and measured allocator/scheduler optimization. |
| P7 | BLOCKED | P3/P4 and M4.3-M4.5. Adapter blocking/affinity audit, sandbox policy, stats gate and P-B4/B6/B9. |
| P8 | BLOCKED | X3/M6 plus P5/P7. Go bridge, database concurrency recipes and production multicore release gate. |

No multicore ticket may be marked VERIFIED from analysis alone. A pass requires
the exact command/test, raw evidence, target and hardware, and an explicit
statement of whether N>1 is enabled for user code.

## First coding sprint (agent checklist)

1. Create only crates needed for M0.1. No GC, async, network, registry or rewrite yet. Add Cargo.lock and rust-toolchain.toml after verifying current stable. CLI version/schema tests and README quickstart for actual features only.
2. M0.2 choose compatible Cranelift pinned release, compile tiny function/object, native linker adapter and test exit. Record object/link timings and binary size. If linker/SDK unavailable, report blocker and do not claim success.
3. M0.3 implement spans/source storage; then M1.1 grammar. Add fixture runner and diagnostics before extending syntax.
4. For each stage open next ticket only when prerequisites pass. Keep later design docs intact; update implementation status explicitly.

## Go/no-go decisions

After M1: can compile/run meaningful scalar program with stable diagnostics? After M2: does separate compilation actually avoid downstream checks? After M3: GC and affine tests under stress, no unsound native boundary? After M4: working native HTTP/async application, measured toolchain size and no false sandbox claim? After M5: migration equivalence demonstrated and agent semantic tools useful? After M6: actual external packages available offline on supported platforms? If no, fix gate or revise via ADR; do not increment version just because code exists. Owner approves public beta and 1.0.
