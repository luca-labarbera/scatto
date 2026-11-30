<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/logo-dark.svg">
    <img src="brand/logo-light.svg" alt="Scatto" width="280">
  </picture>
</p>

<p align="center">
  <strong>Strict code. Instant feedback.</strong><br>
  A native programming language for humans and AI agents.
</p>

# Scatto.

> Native language design and implementation workspace.

This repository contains the **design specification and a partial implementation, not yet a complete compiler**. Version: design 0.1.0, 2026-11-28. All commands, APIs, examples and performance targets describe intended behavior unless explicitly identified as existing external software. The English specification is intended to be read directly by coding agents. `AGENTS.md` is the starting instruction file. No source code should be generated from assumptions outside these files.

## Product in one paragraph

Scatto combines a Rust-like surface language, a strict nominal type system, exhaustive algebraic data types, explicit failure, immutable value semantics, bounded compilation work, a small native toolchain, shared build artifacts, and a compiler-backed agent interface. It is designed primarily for CLI tools, HTTP services, automation, data processing, developer tools, and safe network applications. It is not a kernel language, a Python interpreter, or a Rust-compatible compiler. The first release is intentionally small; the final architecture is documented so early implementations do not paint themselves into a corner.

## Current build

For the reproducible CLI/runtime-sidecar build, current ABI, executable project
loop and two CI-run programs, start from
[`docs/26-getting-started.md`](docs/26-getting-started.md). The current ABI is
`0.20.0`; `scatto --version --json` remains authoritative for a local build.

## Reading order

| File | Authority and contents |
|---|---|
| `AGENTS.md` | Mandatory agent working rules and acceptance protocol |
| `docs/00-decisions.md` | Decision register; status, phases, non-goals |
| `docs/01-language.md` | Normative language syntax and semantics |
| `docs/02-types-and-checks.md` | Type rules, generics, refinement, diagnostics |
| `docs/03-compiler.md` | Rust workspace, frontend, MIR, native backend, incremental architecture |
| `docs/04-runtime-abi.md` | Layout, garbage collection, resource lifetime, native boundary |
| `docs/05-effects-concurrency.md` | Effect checking, permissions, async and tasks |
| `docs/06-toolchain-packages.md` | CLI, cache, manifests, registry, release distribution |
| `docs/07-agent-engine.md` | Semantic queries, typed holes, patches, MCP and JSON contracts |
| `docs/08-rewrite.md` | Migration from Go, Rust, TypeScript, Python, C#; verification |
| `docs/09-stdlib.md` | Standard library contracts and staging |
| `docs/10-ecosystem.md` | Initial libraries, including advanced HTTP, HTML, DB, AI |
| `docs/11-testing-benchmarks.md` | Conformance, test strategy, benchmarks and budgets |
| `docs/12-roadmap.md` | Implementation tickets, dependency order and release gates |
| `docs/13-security-release.md` | Trust model, sandbox, supply chain and governance |
| `docs/14-research.md` | Sources and tradeoffs |
| `docs/15-examples-guide.md` | Example stages, syntax cross-reference |
| `docs/16-grammar.md` | Core EBNF and parsing decisions |
| `docs/17-library-api.md` | Initial official package API contracts |
| `docs/18-rewrite-recipes.md` | Mapping rules, behavior traps, golden migration fixtures |
| `docs/19-implementation-plan.md` | Milestone execution plan, readiness gaps and verification gates |
| `docs/20-m1-feature-gates.md` | Provisional parse/E0003 matrix for the M1 frontend |
| `docs/21-m2-feature-gates.md` | Provisional M2.1 availability matrix |
| `docs/22-native-adapter-inventory.md` | P0 audit of native entry points and their N>1 safety gates |
| `docs/23-one-worker-context.md` | P1 TLS worker context, root stack and task-context invariants |
| `docs/24-p1-runnable-queue-contract.md` | P1 bounded queue, wake, yield and lost-wake contract |
| `docs/25-p1-resumable-frame-contract.md` | P1 frame layout, poll state, roots and exact-resume contract |
| `docs/26-getting-started.md` | Canonical build, ABI, project-loop and verified getting-started examples |
| `SCATTO-AUDIT.md` | Independent point-in-time audit; live fixes are tracked in `STATUS.md` |
| `AGENTS-ADDENDUM.md` | Additive extension working rules; subordinate to `AGENTS.md` |
| `AGENTS-MULTICORE.md` | Multicore implementation rules; subordinate to the complete revision-1.0 addendum |
| `README-MULTICORE.md` | Multicore design overview and revision map |
| `MULTICORE-INTEGRATION-PLAN.md` | Dependency-ordered P0-P8 integration plan and evidence protocol |
| `MULTICORE-STATUS.md` | Live MC/P ticket ledger; no availability claim without executable evidence |
| `README-ADDENDUM.md` | Additive agent-tooling, interoperability and performance direction |
| `docs/extensions/` | Staged extension tickets, schemas and explicit dependency gates |
| `brand/` | Lightning, outlined logos, identity rules and typography |
| `schemas/` | Draft versioned diagnostic and migration JSON Schemas |
| `examples/` | Illustrative source fixtures, not yet executable |

## Start here

1. Read `AGENTS.md`, `docs/00-decisions.md`, `docs/01-language.md`, `docs/16-grammar.md`.
2. Follow the ledger in `docs/12-roadmap.md`: M3.5 is verified with pure
   `std.path` under ADR 0059 (CLI/testkit moves to M6.1), M3.6 is verified, and
   M4.1 is verified for sequential ready completion under ADR 0031/ADR 0035.
   The M4.1 slice provides lazy
   `Task<T>`, async/await checking, a bounded runtime state machine,
   cancellation-before-start, precise pending roots, nested/aggregate native
   execution and an async process root. M4.2 is in progress with resumable
   compiler frames, a single-worker queue driver, an internal timer reactor and
   generated per-worker budget checkpoints. X0.1, X0.2 and the X1.1 offline
   local audit are verified. The X1.2 deterministic public documentation core
   is implemented under provisional ADR 0048. ADR 0050 adds advisory and strict
   documentation checking for missing docs and broken local Markdown
   references; doctests, doc diff, external-link checking and deprecation
   metadata remain deferred.
   The integrated P1 slice adds cooperative running-task cancellation,
   internal monotonic cancellation deadlines, fail-closed quiescence for the
   current blocking filesystem/entropy adapters and ordered `using` cleanup at
   cancellation/deadline checkpoints under provisional ADR 0051-0054, plus a
   stable local worker identity and lifecycle under ADR 0055; N=1 remains the
   only managed mode.
3. Read the additive extension material only after the original authority
   documents. B0/B1 are measured; X-tickets remain gated by their own
   dependencies.
4. Keep all future features feature-gated. Do not silently relax the specification to make a demonstration compile.
5. Commit a decision record before altering semantics or architecture. Never claim a target has been achieved until measured.

The multicore revision is integrated as an additive P0-P8 track. P0 records the
D010/D013 amendments, the native-entry-point inventory and the concurrency
diagnostic reservation; N=1 remains the only supported managed mode. The
current status and evidence live in `MULTICORE-STATUS.md`.

## Implementation status

The workspace implements the M0.1 CLI contract, the isolated M0.2 native
backend spike, the M0.3 source/diagnostic foundations, the M1.1 lexer and
lossless Rowan CST, and the M1.2 parser-to-HIR path with declaration
collection, lexical scopes, imports and visibility checks, followed by the M1.3
checked scalar AST with exact typing, CFG reachability, mutation/usage and
Console effect checks. M1.4 adds verified scalar MIR, an independent verifier
for malformed MIR, checked arithmetic/trap helpers and deterministic Cranelift
lowering exercised through a C-ABI conformance harness. M1.5 completes the
first executable path: lowered `std.io.print_int`, the `src/main.sctt`
process entry, public `check`/`build`/`run`, release selection, runtime sidecar
discovery, project locking and stale-artifact protection. M1.6 completes the
formatter, bounded manifest, isolated test runner and `scatto new`. The first
complete developer loop now creates, checks, formats, tests and runs a native
scalar project. M2.1 adds fixed-width integers and floats, tuples, nominal
structs/enums, `Option`/`Result`, exhaustive `match`, exact postfix `?`, stack
aggregate layout and cross-function value copies. The public CLI builds and runs
these aggregate programs. M2.2 adds first-order generic functions, structs and
enums with local inference, explicit type arguments, deterministic
monomorphization, bounded instantiation and native execution. Generic methods,
bounds and user-defined resource types remain gated. M2.3
adds deterministic public/layout/private/generic hashes and a verified
cross-project executable cache keyed by source, compiler, ABI, target, profile,
runtime and linker identity; corrupt entries are discarded and rebuilt.
M2.4 adds a pinned Salsa semantic snapshot, per-file parse memoization,
revision-bound stale-request rejection, queued cancellation, checked
hover/definition and the initial stdio `scatto lsp` editor server. HIR and type
checking remain package-wide; function-level invalidation is still future work.
M2.5 adds the five documented checked `std.num` helpers, a fixed
`NumericError` prelude, non-trapping native lowering and the reproducible
B0/B1 W0-W3 benchmark harness with a recorded baseline; M3.5 adds W4 managed
data/text/JSON execution. M3.1 adds the first
managed runtime: a non-moving precise mark/sweep heap, compiler-generated shadow
root frames with relative descriptor blobs, immutable `String`/`Bytes` values,
content equality and the initial `std.text` surface (`char_count`,
`slice_bytes`, `from_utf8`, `to_utf8`) together with `std.io.print`. Managed
text is exercised under per-allocation GC stress across locals, aggregates,
recursion and early returns. M3.2 adds immutable persistent-semantics
`Array<T>` and `Map<K,V>`, checked bounds, fixed `IndexError`, narrowed hash
capabilities, deterministic insertion order and precise GC scanning of managed
elements, keys and values. M3.3 adds the complete closed effect vocabulary,
canonical transitive/recursive effect checking, non-blocking unused-effect
warnings, validated manifest permission requests and deny-by-default
restricted-run/test preflight with explicit operator grants. M3.4 adds affine
`ReadFile` handles, lexical `using` cleanup across return/break/continue/`?`,
generation-safe native close, and exactly the permission-gated
`std.fs.open`/`read_chunk`/`close_read` subset. The native CLI stress test opens
and closes more handles than the runtime table capacity under
`SCATTO_GC_STRESS=1`. M3.5 now constrains read opens to canonical manifest
file/directory roots installed by the runner; missing policy, traversal and
symlink escape fail closed. It also provides bounded whole-file
`std.fs.read` and atomic `std.fs.write_atomic` under separate canonical read
and write roots, opaque monotonic and signed Unix clock intrinsics, and
restricted `std.env.get`. It also provides bounded operating-system secure
random bytes with the closed `RandomError` failure type and no fallback PRNG.
The JSON slice provides `std.json.parse`, `stringify`, `field`, `as_string`
and `as_int` over an opaque bounded `Value`, with six path-carrying
`JsonError` variants and insertion-order serialization.
W4 adds a deterministic managed data, text and JSON execution workload in the
benchmark harness; its reviewed full baseline records 28.429 ms median normal
execution and 455.597 ms under per-allocation GC stress on the reference host.
X0.1 adds read-only `scatto doctor` with schema-v1 JSON checks for compiler
identity, runtime archive, linker, SDK status, cache state and the optional
project manifest. X0.2 adds deterministic `scatto cli search` over the actual
command tree and flags. X1.1 adds offline `scatto audit [--json] [--strict]`
for lock consistency, local registry archive hashes and structure, read-only
cache integrity and filesystem permission-root policy, with explicit
incomplete coverage for advisories and later security surfaces. M3.6 adds a
local package registry, bounded resolver,
canonical `scatto.lock`, verified package archives, dependency module loading,
offline check/build consumption and LRU cache limits under provisional ADR
0030. Remote registries and signed package metadata are not implemented. ADR
0016-ADR 0056 remain provisional except the locked source-extension decision
in ADR 0040. X1.2 adds isolated `scatto doc` generation from checked HIR:
deterministic Markdown, HTML and schema-v1 JSON/search outputs, public-field
and variant filtering, adjacent `///` documentation, effect/resource facts,
HTML escaping, relative source links and atomic writes. ADR 0050 adds
`scatto doc --check [--json] [--strict]` for missing public documentation and
broken local Markdown link or image targets. External links and stale examples
remain outside this read-only check and are reported as unsupported coverage.
M4.1 adds lazy
`Task<T>` and `async fn`/
`await` source support, affine task ownership with `E5002`/`E5003`, runtime ABI
`0.14.0`, a generation-safe task table, cancellation, precise pending-frame
roots and `async fn main`. P1 copies a zero-initialised verified async frame,
including its hidden header and spill storage, and passes its precise root
descriptor to the runtime for task calls and the process entry. Native and CLI
tests cover nested awaits, aggregate results, managed captures under GC stress
and lazy execution order. ABI `0.16.0` and ADR 0042 add compiler-generated
Pending/resume at saved source state and the single-worker queue driver. ADR
0044 adds the private 128-unit/1 ms worker budget and transactional `Yield`
requeue. ABI `0.17.0` and ADR 0045 add generated async-loop checkpoints with
exact resume before the condition. ADR 0049 adds N=1 GC-epoch observation at
those checkpoints without changing the ABI. ABI `0.18.0` and ADR 0051 add
cooperative running cancellation at eligible loop checkpoints, including a
sticky request, terminal cancellation status and exact resume metadata. ADR
0052 adds internal monotonic cancellation deadlines for parked and running
tasks while reusing that terminal path. ADR 0054 closes the direct `using`
resources live at a cancellation/deadline checkpoint before the terminal
state. ADR 0053 adds a fail-closed native transition for the current blocking
filesystem and entropy adapters; managed results are allocated only after the
epoch-refreshing exit. ADR 0055 assigns the single TLS worker a stable local
identity and explicit Starting/Managed/NativeQuiescent lifecycle state without
claiming collector registration. ADR 0060 and ABI `0.20.0` add the
`await`-only `std.task.join2`, `try_join2` and monotonic `timeout` intrinsics,
closed `TaskError`, fail-fast sibling cancellation with first-cause cleanup
and a validated native join descriptor. Arbitrary scope syntax, composite
resource cleanup, a multi-worker registry, real GC rendezvous and N>1 remain
open.
M4.5 has deterministic host-only toolchain and target-kit packaging under
ADR 0061, verified locally on macOS arm64 and by the first green
tag/manual-dispatch release workflow for Linux x86_64 and macOS arm64. The
workflow uploaded unsigned internal artifacts; public signing, SBOM and
publication remain separate gates.
M5.2 now parses and checks typed holes under ADR 0057: `??name` receives a
module-local identity, one `E5001` with its contextual expected type, and a
poisoned checker result that blocks `build` and `run` before code generation.
ADR 0058 adds diagnostics schema v2 and bounded `inspect-hole`; ADR 0063 adds
the read-only `context`, `inspect`, `references` and `impact` queries over a
checked project snapshot. ADR 0064 exposes the six semantic queries through
MCP stdio; ADR 0065 adds read-only safe-fix proposals and test plans; ADR
0074/0075 add search, explanation, command schema, doctor and audit. The MCP
surface is 13 fixed-root read-only tools.

```sh
./scripts/cargo build --locked
target/debug/scatto --version --json
target/debug/scatto --help
target/debug/scatto doctor --json
target/debug/scatto audit --json
target/debug/scatto cli search "run only affected tests" --json
target/debug/scatto cache stats --json
target/debug/scatto new hello
cd hello
../target/debug/scatto check
../target/debug/scatto fmt --check
../target/debug/scatto test
../target/debug/scatto run
cd ..
./scripts/cargo test -p scatto-conformance --test native_spike --locked
./scripts/cargo test -p scatto-conformance --test native_mir --locked
```

Supported hosts are `aarch64-apple-darwin` and
`x86_64-unknown-linux-gnu` (glibc). Builds are host-only; cross-compilation,
musl, Linux arm64 and Windows are not supported. Linux needs Rust 1.97.1, a C
compiler selected by `CC` or `cc`, and the glibc development toolchain.
Native objects, runtime archives, the workspace suite, conformance tests and
the release build are continuously verified on Ubuntu 24.04. Packaged
consumers do not need Rust or Cargo, but still need the platform C linker for
native builds. The extraction smoke test runs without Cargo, Rust or a runtime
archive override.

The generated M1 project contains `scatto.toml`, `src/main.sctt`,
`tests/smoke.sctt` and a README. From inside the project, the debug build
places `libscatto_runtime.a` beside the compiler and supports:

`.sctt` is the only supported source-file extension. `.scatto` files are not
discovered or compiled. The hidden `.scatto/` project directory remains
metadata storage and is not a source extension.

```sh
/absolute/path/to/scatto/target/debug/scatto check --json
/absolute/path/to/scatto/target/debug/scatto run
```

Current projects use the current directory as the project root. Ancestor manifest
discovery, remote package registries, signed registry metadata and
dependency-aware partial checking are not yet implemented. `--offline` and
`--locked` are accepted on check/build; both confirm the current no-fetch,
no-lock-write behavior. A dependency project must be resolved with `scatto
add`/`update` and populated with `scatto fetch` before check/build. `std.env.get` is
available only through an explicit manifest request and operator grant.
`std.env.args` reads the UTF-8 arguments after the native executable path when
the manifest sets `[permissions] args = true` and the operator grants `env`;
`scatto run -- ...` forwards those arguments.

`scripts/cargo` keeps Cargo's registry cache and the pinned Rust toolchain under
the workspace `.cache/` directory, which is ignored by Git. Set
`SCATTO_CACHE_ROOT` to move that cache to another location. The wrapper requires
Rustup and downloads nothing by itself.

The exact metadata contract and current gaps are recorded in
`docs/19-implementation-plan.md`, `adr/0001-bootstrap-cli-metadata-and-conformance.md`
and `STATUS.md`.

The brand name is selected by the project owner. Trademark, domain and registry name availability are still unverified. Suggested open-source licensing is a proposal, not a grant of a license to third-party material.
