# Implementation plan and readiness review

Status: active implementation plan, 2026-11-29.

This document turns the release roadmap into an execution order with explicit
verification gates. It does not replace the normative language documents. When
this plan and a normative document disagree, the normative document wins and
implementation stops until the conflict is recorded in an ADR.

## Current baseline

Updated 2026-11-29 after M4.5 internal packaging, the M3.5 and M4.2 N=1
closures, the M5.2 typed-hole, semantic-query and MCP slices, X0.1, X0.2, the
X1.1 local audit slice and
the X1.2 public documentation core.
M0.1-M0.3, M1.1-M1.6, M2.1-M2.5, M3.1-M3.4, X0.1, X0.2, X1.1 and the X1.2
documentation generator are verified; M3.5 and M4.2 N=1 are verified, M5.2 has
typed-hole checking plus read-only semantic queries and MCP, and M4.5 has
verified host compile/link/conformance, internal packaging and the first green
hosted release-workflow run. The
workspace now has a reproducible Rust build, isolated
native/source/diagnostic foundations, a lossless Rowan CST, a bounded M1 parser,
resolved HIR, a checked AST and verified MIR for fixed-width scalars and stack
aggregates, bounded first-order generics with monomorphization, deterministic
interface hashes, a verified cross-project executable cache, a public native
`check`/`build`/`run` path, a conservative canonical formatter, bounded manifest
handling, isolated native tests, a safe project generator, a Salsa semantic
snapshot, an initial stdio LSP and a precise non-moving managed heap with the
initial String/Bytes and text surface, immutable Array/Map values and precise
container GC scanning, the closed effect vocabulary, restricted-run permission
preflight, affine file handles, canonical bounded file reads, atomic writes,
clock intrinsics, restricted `std.env.get`, the read-only doctor extension,
local CLI command discovery, the offline package/permission audit and
deterministic public API documentation, bounded secure random and the
five-function `std.json` slice and bounded process arguments. ADR 0030 adds a
local package
registry, canonical lock, verified archives, dependency module loading and
cache limits. ADR 0031 starts M4.1 with lazy `Task<T>` values, async ownership
checking, a bounded runtime state machine, cancellation, precise pending roots,
nested and aggregate native execution, and an async process-entry root.
Resumable source suspension is explicitly M4.2 work under ADR 0035.
M0.4 is complete: `.sctt` is the only source extension across discovery,
packages, tooling, tests and documentation, while `.scatto/` remains metadata.
`std.path` is implemented under ADR 0059. It remains an early compiler: HIR and
checking are still package-wide,
function-level partial checking is not implemented, remote package
registries/signing are absent and the CLI/testkit subset remains blocked by
G025.

The implementation order is:

1. M0.1: reproducible Rust workspace, CLI identity and contract tests.
2. M0.2: Cranelift object/link spike with a real native executable.
3. M0.3: source VFS, byte spans and diagnostic envelope.
4. M0.4: repository-wide `.sctt` source-extension migration with no
   compatibility path for `.scatto`.
5. M1.1-M1.6: scalar language frontend, checks, native backend and toolchain
   loop.
6. M2.1-M2.5: aggregate types, bounded generics, interfaces, cache, semantic
   queries and checked numeric helpers.
7. B0/B1: verified real W0-W3 baseline and performance evidence inside M2.5.
8. X0.1/X0.2/X1.1/X1.2: read-only doctor, command discovery, offline
   local-audit and deterministic public documentation slices.
9. M3.1: managed heap, precise roots and initial text.
10. M3.2: immutable Array/Map and variable-length managed descriptors.
11. M3.3: closed effects and restricted permission preflight.
12. M3.4-M3.6: resources, standard I/O and packages.
13. M4.1-M4.5: structured async, networking and Linux support. M4.1 is
    verified for sequential ready completion. M4.2 now has compiler-generated
    frame-relative polls, exact resume, the internal monotonic timer reactor and
    the single-worker queue handoff under ADR 0042/0043, plus N=1 GC-epoch
    observation at checkpoints under ADR 0049. ADR 0054 adds ordered
    direct-resource cleanup to cancellation/deadline checkpoints. Public
    scope/timeout APIs, sibling cancellation, composite resource cleanup,
    reactor I/O, the multi-worker registry, real GC rendezvous and N>1 remain
    open. ADR 0055 supplies only a stable local TLS worker identity/state.
    Current blocking filesystem and entropy adapters use the ADR 0053 native
    transition. M4.3 has a verified internal transport foundation under ADR
    0066 and executes the compiler-recognised bounded `std.http` GET/body/close
    surface through the opt-in adapter under ADR 0067. The committed local-TLS
    matrix, observable `HttpError` matching, immutable custom request options
    and custom headers are in place under ADR 0083; the remaining HTTP work is
    the advanced `net` surface. M4.5 has passed the
    complete Linux x86_64 workspace, native conformance and release build in
    CI under ADR 0046 and has deterministic internal release/target-kit
    packaging under ADR 0061; public signing and publication remain open.
14. X1/X2/X3/X4/X5 as their documented prerequisites become available.
15. M5-M7: refinements, agent interfaces, rewrite, ecosystem, hardening and
   1.0 readiness.

No later-stage crate or syntax is created merely to make the tree look complete.

## Readiness review

The audited documents agree on the top-level architecture: Rust host compiler,
nominal type system, Cranelift native backend, explicit effects, staged
features, a single semantic engine, value semantics and a small initial
release. No contradiction was found that permits implementing two different
semantics for the same M0.1 behavior.

The following gaps are material and are tracked before their dependent ticket:

| ID | Gap | Blocks | Resolution |
|---|---|---|---|
| G001 | The exact shape and field names of `scatto --version --json` are not specified. | M0.1 | Provisional bootstrap contract in ADR 0001. |
| G002 | `AGENTS.md` requires `cargo test -p scatto-conformance`, but the roadmap only says "test harness" for M0.1 and does not define that crate's boundary. | M0.1 | Provisional conformance/test boundary in ADR 0001. |
| G003 | M1 enables only `Int`, `Bool`, `Unit` and `Console`, while the grammar also parses staged declarations and expressions. The exact parse-versus-E0003 boundary is not tabulated. | M1.1 | Resolved provisionally by ADR 0004 and `20-m1-feature-gates.md`. |
| G005 | Internal runtime helper names, entry-point convention and object symbol policy are not yet concrete. | M0.2 | Resolved provisionally by ADR 0002; remains open until owner review. |
| G006 | The generated project structure and exact manifest subset for `scatto new` are not specified. | M1.6 | Resolved provisionally by ADR 0009 and exact template/manifest fixtures. |
| G007 | Canonical formatter layout rules are incomplete. | M1.6 | Resolved provisionally by ADR 0009, formatter unit coverage and the M1 golden fixture. |
| G008 | The meaning of the `std` version in M0.1 is ambiguous while no std library exists. | M0.1 | ADR 0001 records it as a contract identifier, not an availability claim. |
| G009 | VFS path, symlink, size-limit and CRLF policies are not specified. | M0.3 | Resolved provisionally by ADR 0003. |
| G010 | Diagnostic JSON does not state whether spans use original or normalized bytes. | M0.3 | ADR 0003 selects normalized UTF-8 bytes with original-range mapping. |
| G011 | `a.b` is syntactically ambiguous between a qualified path and field access; the EBNF does not define a call production or argument trailing-comma rule. | M1.1 | ADR 0004 defines path-attached calls without trailing commas and defers `a.b` disambiguation to M1.2; post-call field access is E0003. |
| G012 | Module-path mapping, HIR ownership, import-alias namespace, built-in `std.io`, local shadowing of module names and missing-module diagnostics are unspecified. | M1.2 | Resolved provisionally by ADR 0005. |
| G013 | The checked-AST boundary, constant-loop reachability, diagnostic ownership and M1.3-versus-M1.5 effect split are unspecified. | M1.3 | Resolved provisionally by ADR 0006; M1.3 performs semantics, M1.5 integrates the public CLI and Console path. |
| G004 | Internal runtime trap identifiers and exact trap behavior are not assigned. | M1.4 | Resolved provisionally by ADR 0007: checked arithmetic helpers, trap codes 1-3, deterministic stderr and exit 70. |
| G014 | The language `main` wrapper, bootstrap project-root subset, Console lowering, runtime sidecar lookup, build/run locking and stale-artifact policy are unspecified. | M1.5 | Resolved provisionally by ADR 0008; owner review remains required. |
| G015 | The executable layout, aggregate internal ABI, literal specialization, analysis budgets and usefulness-matrix form for the M2.1 surface are unspecified. | M2.1 | Resolved provisionally by ADR 0010 and the M2.1 conformance/native fixtures. |
| G016 | Generic syntax, inference domains, instance identity, budget placement, layout substitution and diagnostic-chain form for M2.2 are unspecified. | M2.2 | Resolved provisionally by ADR 0011 and the M2.2 type/MIR/CLI tests. |
| G017 | Interface serialization, executable cache scope, key identity, integrity and separate-compilation boundary for M2.3 are unspecified. | M2.3 | Resolved provisionally by ADR 0012; partial-check reuse remains open after M2.4. |
| G018 | Salsa query granularity, Rowan thread-safety, revision binding, overlay policy, LSP dependency choice and initial protocol surface are unspecified. | M2.4 | Resolved provisionally by ADR 0013; whole-package HIR/check invalidation is explicit. |
| G019 | `std.path` is named as staged, but no function signatures, separator policy, normalization rules or error variants are specified. | `std.path` in M3.5 | Resolved by D093/ADR 0059: seven pure `String` functions, closed `PathError.Invalid`/`TooLong`, POSIX lexical normalization, 1 MiB input/result limits and no filesystem authorization semantics. |
| G020 | `std.env.args()` declares `Env`, but `[permissions] env` contains variable names and an empty list requests nothing. There was no documented way to authorize arguments alone without also exposing an unrelated environment variable. | `std.env.args` in M3.5 | Resolved provisionally by ADR 0029: `[permissions] args = true` is a separate boolean request under the existing `Env` effect and operator `env` grant, with bounded UTF-8 results and fail-closed direct execution. Owner review remains required. |
| G021 | The extension requires `doctor` check IDs, JSON fields and exit mapping, but the base toolchain document defines only a broad command purpose. | X0.1 | Resolved provisionally by ADR 0025 with five read-only checks and schema version 1; owner review remains required. |
| G022 | The general search contract names language, scope, planned and offline flags without defining their behavior for a local CLI-only registry, and no planned-command source exists. | X0.2 | Resolved provisionally by ADR 0026: X0.2 exposes only `--json` and `--limit`, indexes only available commands and leaves unified-search flags to X2.1. |
| G023 | `std.random.secure_bytes` is normative, but `RandomError` variants and the CSPRNG failure policy are unspecified. | M3.5 random | Resolved provisionally by ADR 0027 with `Limit`/`Unavailable`, a 64 MiB pre-allocation bound and no fallback PRNG. |
| G024 | `std.json` is described as using explicit typed codec descriptors with "no dynamic object type", while the JSON design and library signatures expose a recursive dynamic `Value`, `JsonNumber`, `field` access and `JsonError` path/kind. Exact variants, payloads, path grammar, number semantics, default limits and the canonical-sort option are unspecified. | M3.5 JSON | Resolved provisionally by ADR 0028 for the five documented functions: opaque managed `Value`, flat bounded document, six path-carrying errors, RFC 6901 paths, preserved number tokens and fixed limits. Typed codecs remain deferred. Owner review remains required. |
| G025 | The M3.5 acceptance list requires a CLI/testkit subset, but `std.cli` has no concrete signatures for `CommandSpec`, options or parsed values, and deterministic clock/random adapters have no source API or test-manifest contract. | M6.1 CLI/testkit | Moved out of M3.5 by the owner decision of 2026-11-29. No public CLI or deterministic testkit API is implemented or claimed before its M6.1 contract. |
| G026 | `01-language.md` says `main` may return `Result<Unit,E>`, while `02-types-and-checks.md`, the implementation plan and the M1.5 entry gate require `main() -> Unit`. The error-to-exit/stderr contract for a failing `Result` entry is not otherwise specified. | Process entry contract | Current implementation follows the narrower M1.5/02 gate. A future change requires an explicit entry-error contract and tests; M3.5 JSON does not alter process entry. |
| G027 | The package specification names dependencies, a lock, a registry and module aliases but does not define TOML schemas, archive format, local registry layout, requirement syntax or the package-to-module mapping. | M3.6 | Resolved provisionally by ADR 0030: local unsigned registry, exact/caret requirements, gzip tar archives, canonical TOML lock, default-only aliases and virtual `src/<alias>/...` modules. Remote registry/signing remain OPEN. |
| G028 | The M4.1 acceptance text says "sequential Task state machine", while the full async description requires a Pending poll with saved locals; no public yield/sleep/reactor exists at M4.1. | M4.1/M4.2 boundary | Resolved provisionally by ADR 0035: M4.1 is verified only for sequential ready completion and runtime Pending internals; exact resumable frames, wake and reactor are M4.2. Owner review remains required. |
| G029 | M4.5 requires "target kits" and release packaging but does not specify archive names, contents, install layout, SDK/linker verification, signing or publication policy. | M4.5 release packaging | Resolved by ADR 0061 for deterministic host toolchain archives, target kits, component hashes, extraction safety and extracted smoke tests; D169/ADR 0131 defines unsigned tag publication and permits incomplete notice inventories when disclosed. SBOM and notices remain attached, with `NOASSERTION` and `complete=false` preserved. |

Future unknowns already marked OPEN, PLANNED or EXPERIMENT in
`00-decisions.md` are not implementation tickets until their roadmap gate is
reached.

## M0 acceptance

### M0.1 Bootstrap

Deliverables:

- pinned Rust toolchain and reproducible `Cargo.lock`;
- workspace containing only the crates needed for this milestone;
- `scatto --help` and `scatto --version`;
- `scatto --version --json` with the ADR 0001 object;
- exit code 2 for invalid command lines and unknown commands;
- cross-crate contract tests plus real subprocess tests;
- honest README quickstart and `STATUS.md` evidence.

Verification:

```sh
./scripts/cargo fmt --all -- --check
./scripts/cargo clippy --workspace --all-targets -- -D warnings
./scripts/cargo test --workspace --locked
./scripts/cargo test -p scatto-conformance --locked
```

`scripts/cargo` pins Rust 1.97.1 and keeps Cargo and Rustup home directories
inside the main checkout's cache shared across its Git worktrees, so routine
builds do not write large artifacts to the user's home directory. Cargo build
output stays in each worktree's `target/` unless `CARGO_TARGET_DIR` is set.

### M0.2 Native backend spike

Deliverables:

- pinned, license-reviewed Cranelift dependency set;
- real object generation for an arm64 macOS target;
- a generated `main` returning 42;
- one call through the documented internal runtime ABI;
- deterministic symbol emission and a meaningful missing-linker diagnostic;
- recorded compiler startup, codegen, link time and binary size.

Verification includes an executed subprocess and exit-code assertion. A mock
object or fabricated success is not acceptable.

### M0.3 Source and diagnostics

Deliverables:

- bounded VFS with root containment and symlink policy;
- byte spans and CRLF/UTF-8 mapping;
- deterministic diagnostic model matching schema version 1;
- human and JSON rendering with exact tests;
- fixture loader with isolated temporary directories.

No parser is started until these contracts are executable.

## M1 acceptance

The scalar language is delivered in dependency order:

| Ticket | Required evidence |
|---|---|
| M1.1 | Feature-gate matrix, token/CST/Pratt tests, malformed recovery, deterministic fuzz smoke. |
| M1.2 | Forward declaration resolution, scopes, import DAG, cycle/private-access diagnostics. |
| M1.3 | Exact Int/Bool/Unit typing, CFG return/initialization checks, mutability and unused checks. |
| M1.4 | Verified typed MIR, scalar native lowering, checked overflow and trap tests. |
| M1.5 | Console intrinsic, end-to-end hello program, effect denial, stale-artifact safety. |
| M1.6 | Formatter idempotence, isolated test runner, `scatto new` project that builds and runs. |

### M1.4 Verified MIR and native lowering

Implementation commit: `0f61f05`. ADR 0007 remains provisional.

Deliverables:

- `scatto-mir` lowers the checked scalar AST to deterministic basic blocks,
  typed stack locals and block-local instruction values;
- the verifier rejects malformed IDs, targets, operand/call/return types,
  duplicate values, cross-block uses and definitely uninitialized loads;
- `scatto-cranelift` verifies before object emission and supports checked
  arithmetic, branches, loops and user calls;
- `scatto-runtime` exposes checked add/sub/mul/div/rem/neg helpers and stable
  exit-70 traps;
- executable conformance covers I64/I8/void exports through a C harness,
  short-circuit skipping and all M1 arithmetic trap classes;
- internal functions stay local symbols and the single optional wrapper uses a
  validated C symbol.

No String value, aggregate, generic, hole, async, resource or package behavior
is accepted in M1 outside the explicit Console and scalar subset.

### M1.5 Console, process entry and build/run

Implementation commit: `aa1a861`. ADR 0008 remains provisional.

Deliverables:

- resolved `std.io.print_int` lowers to `Inst::ConsolePrintInt`, verifies its
  Int/Unit contract and calls the runtime helper;
- `src/main.sctt` exposes a parameterless `main() -> Unit` through an
  `int32_t main(void)` native wrapper returning 0 after the generated function;
- `scatto check [--json]`, `scatto build [--release]` and `scatto run` are
  public commands over the current-directory project subset;
- project discovery sorts `src/**/*.sctt`, rejects symlinks and requires the
  entry source without introducing a manifest or network behavior;
- runtime resolution prefers `SCATTO_RUNTIME_ARCHIVE`, otherwise requires the
  sidecar archive beside the compiler;
- `.scatto/build.lock` serializes builds; `run` retains it through child
  termination and never executes the old `dist/program` after a failed rebuild;
- failed linking preserves the previous artifact for diagnosis but intermediate
  objects are removed.

Verification covers hello stdout/exit, JSON check output, E3001 effect denial,
E6003 entry failures, missing runtime exit 2, release execution, sidecar
discovery under a cleared environment, stale-artifact denial, symlink rejection
and concurrent build serialization. `STATUS.md` contains exact commands, counts
and artifact sizes. M1.6 is verified against provisional ADR 0009.

### M1.6 Formatter, tests and project workflow

Implementation commit: `bc7896d`. ADR 0009 remains provisional.

Deliverables:

- `scatto-fmt` formats the M1 token surface conservatively, rejects syntax
  diagnostics, preserves explicit line breaks/comments and is idempotent;
- project formatting validates all `src/` and `tests/` sources before writing,
  preserves permissions and uses same-directory temporary files plus rename;
- `scatto.toml` accepts only the bounded M1.6 package/test schema and reports
  unknown, duplicate, oversized, non-UTF-8, symlinked or invalid values as
  configuration errors;
- `tests/**/*.sctt` maps to the reserved `tests.*` namespace and production
  commands never load it;
- `scatto test` discovers sorted parameterless `test_*() -> Unit` functions,
  builds one native executable per test, runs them sequentially under the
  project lock and removes artifacts after the attempt;
- assertion failures, timeouts and nonnumeric exits are isolated test failures,
  while output capture is bounded, escaped and suppressed for passing tests;
- `scatto new NAME` validates names, refuses unsafe/nonempty targets and
  generates the exact M1.6 manifest, source, test and README files.

Verification covers manifest boundaries, formatter goldens and idempotence,
project-wide formatting aborts, E6004 signatures, test ordering and
continuation, timeout/process-group termination, bounded output, cleanup,
exact CLI exits, template bytes and a generated project passing `check`,
`fmt --check`, `test` and `run`. `STATUS.md` records 211 workspace tests,
17 conformance tests, release sizing and the end-to-end smoke.

## M2-M7 gates

M2 starts only after all M1 conformance and native tests pass. Interfaces and
semantic hashes are validated before Salsa is introduced. M3 starts only after
the runtime ABI, shadow roots and trap behavior have reviewed tests. M4 starts
only after the single-threaded managed runtime is stable. M5 starts only after
the semantic database can bind revisions and typed holes reliably. M6 package
work starts only after offline lock/cache verification. M7 release work starts
only after supported targets have continuous conformance evidence.

### M2.1 Fixed-width values and aggregates

Implementation is governed by provisional ADR 0010 and is verified as of
2026-11-27. The ticket enables
fixed-width integer/float primitives, tuples, nominal structs/enums,
`Option`/`Result`, exhaustive `match` and exact postfix `?`. Aggregate values
stay on the native stack; GC, managed references and resource cleanup remain
M3. Evidence is recorded in `STATUS.md`; the following ticket was M2.2.

### M2.2 Bounded generics and monomorphization

Implementation is governed by provisional ADR 0011 and is verified as of
2026-11-27. The ticket enables first-order type parameters on functions,
structs and enums, complete explicit type-argument lists, local finite
inference, canonical monomorphized instances, substituted aggregate layouts and
native calls through ordinary MIR functions. Generic templates emit no machine
code. Limits cover 64 declaration parameters, 64 explicit arguments, 256
instances per definition, 32 specialization levels and 20,000 instances per
package; `E2020` carries the active specialization chain.

Capability bounds, generic methods, defaults, variance, specialization,
higher-kinded types and runtime reflection remain unavailable. Instance keys
are session-local by design; durable interfaces and cross-project cache reuse
became M2.3. Evidence is recorded in `STATUS.md`.

### M2.3 Interface hashes and content-addressed cache

Implementation is governed by provisional ADR 0012 and is verified as of
2026-11-27. `scatto-interface` emits deterministic public-surface, layout,
private-code and generic-body hashes from resolved HIR. `scatto-cache` stores
the final native executable by a key covering source revision, compiler
executable, ABI, target, profile, runtime and linker identity. Entries have a
bounded manifest, per-key lock, atomic durable publication and digest
verification; corruption becomes a safe miss and rebuild.

The cache reuses executables across identical projects but deliberately does
not deserialize interfaces or skip analysis/checking. Therefore this ticket
does not yet satisfy the M2 go/no-go on avoiding downstream checks;
dependency-aware partial invalidation belongs to M2.4. LRU eviction,
`cache stats/prune/limit`, intermediate MIR/object entries and remote cache
remain future work. Evidence is recorded in `STATUS.md`; M2.4 is the next
ticket.

### M2.4 Semantic database and initial LSP

Implementation is governed by provisional ADR 0013 and is verified as of
2026-11-27. Salsa `0.28.6` stores sorted source inputs, a BLAKE3 revision,
per-file immutable syntax snapshots, whole-package HIR, checked AST and M2.3
interface hashes. ADR 0056 stores the Rowan green tree in the parse query and
feeds it to HIR without reparsing; cursor nodes remain outside Salsa. Parse
memos remain valid across unrelated edits; a revision-bound snapshot rejects
stale requests and exposes cancellation. The project check loader uses the same
query graph for its one-shot VFS snapshot and retains no cross-process state.

`scatto lsp` uses `lsp-server` and `lsp-types` over stdio. It accepts bounded
incremental UTF-16 overlays under `src/`, publishes diagnostics, and serves
checked hover and definition. Open/close never writes source; close reloads the
current disk file. The adapter is intentionally single-threaded, so queued
cancellation and Salsa token cancellation are supported, but preempting an
active package-wide check is not claimed.

The M2 go/no-go on avoiding downstream checks remains open: any source edit
still invalidates whole-package HIR and checking. Function-level invalidation,
interface deserialization, MIR/object query reuse and active cancellation need
a later ADR.

### M2.5 Checked numeric helpers and benchmark evidence

Implementation is governed by provisional ADRs 0014 and 0015 and is verified
as of 2026-11-27. The ticket adds the five documented `std.num` helpers, the
fixed `NumericError` result identities, verified MIR/native lowering and the
real W0-W3 B0/B1 benchmark harness. Raw JSON, generated reports and the
reviewed machine baseline are versioned under `benches/`; `STATUS.md` records
the exact commands, host, flags and measured outcomes. The performance results
do not claim equivalence between Scatto and the Rust/Go comparison workloads.

### M3.1 Managed heap, precise roots and initial text

Implementation commit: `ded3f04`. Implementation is governed by provisional
ADR 0016 and is verified as of 2026-11-27. The ticket adds a non-moving
stop-the-world mark/sweep heap,
payload-to-header validation, deterministic allocation and threshold behavior,
precise compiler-generated root frames, relative root descriptor blobs for
pointer/struct/enum layouts and runtime diagnostics for malformed descriptors,
non-object managed pointers, malformed UTF-8 and allocation limits.

The language surface is the documented M3.1 text subset: immutable managed
`String` and `Bytes`, `std.io.print`, `char_count`, half-open `slice_bytes`,
`from_utf8`, `to_utf8` and the fixed `TextError` variants. Native tests cover
locals, temporaries, aggregate/enum fields, recursion, early returns, text
conversion/slicing under GC stress and reclamation of unreachable cycles.
HIR and checked-AST conformance fixtures cover the new builtins and an E2001
String/Bytes mismatch. `STATUS.md` records exact commands, counts and evidence.

Native retained handles, tasks, concurrent collection and liveness-based early
root clearing remain later work. M3.1 does not claim a safe OS sandbox or shared
managed heap across threads.

### M3.2 Immutable Array/Map

Implementation commit: `dcf489e`. Implementation is governed by provisional
ADR 0017 and is verified as of 2026-11-27. The type system adds built-in
`Array<T>`, `Map<K,V>` and the fixed `IndexError` prelude enum. The eight
documented `std.array`/`std.map` functions accept explicit type arguments or
infer concrete types from an expected result or value arguments. Map key
checking is limited to the closed built-in Hash set: Bool, fixed-width
integers, String and Bytes. The internal runtime ABI advances to `0.4.0`
because new runtime symbols and descriptor kinds are part of the contract.

Arrays and Maps have persistent public semantics: update operations allocate a
new object and leave the source value unchanged. Array elements are copied with
their native layout. Map entries retain insertion order; replacement keeps the
original position. The runtime owns a validated `u32` open-addressed index,
per-map randomized seed, collision probing and precise managed scanning of
elements, values and String/Bytes keys. `IndexError.OutOfBounds` uses tag zero.

The compiler emits one managed descriptor per concrete container layout and
extends root descriptors with scalar, variable-length Array and Map kinds.
MIR lowering exposes explicit Array/Map instructions; the verifier rejects
wrong argument types, keys, values and non-Hash-capable Map types. HIR/checked
fixtures cover the positive surface, ambiguous empty constructors, an
unsupported Float key and the exact `IndexError` identity. Native CLI tests
cover persistence, negative/upper bounds, replacement, managed text, nested GC
stress and duplicate Map insertion. Runtime tests additionally force a hash
collision, verify insertion order and reclaim container objects.

Container equality, a public Map iteration API, mutable aliases, array index
syntax, Map literals and structural hashing of aggregates remain unavailable.
Array updates are O(n), and every Map update rebuilds the index, which is the
accepted correctness baseline for this milestone. No performance claim beyond
the recorded quick regression smoke is made.

### M3.3 Closed effects and permission preflight

Implementation commit: `75afc8f`. Implementation is governed by provisional
ADR 0018 and is verified as of 2026-11-27. The compiler now accepts the complete
closed M3 effect vocabulary,
canonicalizes declarations, rejects duplicate/unknown names and checks
transitive and recursive upper bounds. Reachable unions are recorded; a
declared effect with no reachable operation is a non-blocking warning.

The manifest optionally accepts the five documented permission keys. Resource
values are bounded, validated and canonicalized but do not grant access. Run is
deny-by-default: `[permissions]` requests and repeated `scatto run --allow`
operator grants must both cover each reachable external effect class. Missing
authorization is E3002 before code generation/execution. `Database` and `Native`
fail closed until an audited adapter mapping exists. The test runner uses the
same class policy.

Child processes start with a cleared environment except the non-secret GC
stress test hook. Resource-level filesystem, network, redirect, process and
environment enforcement remains with M3.5 adapters and X4.1; no OS sandbox or
isolation claim is made here.

### M3.4 Affine resources and scoped cleanup

Implementation commit: `1bc7db5`. Implementation is governed by provisional
ADR 0019 and is verified as of 2026-11-27. The implemented surface is the
documented `ReadFile` slice: `std.fs.open`, `std.fs.read_chunk` and
`std.fs.close_read`, plus `using` bindings and the affine
`Result<ReadFile, FsError>` boundary.

The checker tracks resource ownership per local and path. It rejects use after
consume (E4001), undisposed resources at return/loop exit/`?` error edges
(E4002), and invalid escape, discard or `using` move (E4003). `if`, `match`
and short-circuit joins require identical ownership on continuing paths; loop
conditions and bodies cannot silently consume outer resources. Exhaustive
`Ok(binding)`/`Err` matches move resource payloads into independent arm scopes.

`ReadFile` is an opaque 64-bit runtime handle with slot generation validation.
The three ABI symbols use caller-provided `Result` storage; a read is bounded
by the existing 64 MiB allocation limit, EOF returns empty `Bytes`, and stale
or invalid handles fail safely. Runtime ABI is `0.5.0`.

MIR adds explicit `ResourceClose` and emits reverse-order cleanup before normal
block exit, return, `break`, `continue` and `?` error propagation. Tests inspect
the lowered close order. A native CLI fixture opens and closes 4,100 resources
under GC stress, exercises `?` error cleanup, explicit close and the manifest
request plus operator-grant permission gate.

M3.4 alone was a capability gate, not an OS sandbox. M3.5 adds canonical path
policy and atomic write; descriptor-relative TOCTOU resistance and `std.path`
remain M3.5/X4.1. There is no user-written borrow syntax, no resource
generic/container/field placement and no concurrent resource table.

### M3.5 Filesystem-read path policy (in progress)

ADR 0020 is the first M3.5 slice. `scatto run` now canonicalizes
`filesystem_read` manifest values and passes them to the runtime through
indexed internal variables only after the operator grants the capability.
Direct execution without that policy fails closed. File roots permit one exact
canonical file; directory roots permit canonical descendants.

The runtime resolves `..`, `.` and symlinks before comparison and opens the
canonical target. Missing children inside a permitted directory return
`FsError.NotFound`; absent policy and outside targets return
`FsError.Denied`. Runner, runtime and native CLI tests cover allowed roots,
outside paths, traversal, symlink escape, absent policy and missing paths.

ADR 0021 (commit `197e4ff`) adds `std.fs.read(path, max_bytes)` under runtime
ABI `0.6.0`. The
adapter checks the limit before opening, shares the canonical-root policy,
reads at most the requested prefix into managed `Bytes`, and creates no
resource handle. HIR/type/MIR, runtime and native CLI tests cover the success,
limit and denial cases.

ADR 0022 (commit `e8cfd73`) adds `std.fs.write_atomic(path, data)` under
runtime ABI `0.7.0`. The
runner supplies separate canonical directory roots for `filesystem_write`; the
runtime resolves the destination parent below one root, rejects a final
symlink, writes a same-directory temporary file, preserves existing file
permissions and renames atomically. The operation uses the normal 8-byte
`Result<Unit, FsError>` layout. Atomic replacement is not a durability or
concurrent-writer serialization guarantee.

ADR 0023 (commit `1e2aace`) adds `std.time.monotonic_ms` and `unix_ms` under
runtime ABI `0.8.0`.
Monotonic time uses an opaque process-local origin; Unix time is signed
milliseconds. `Clock` has no manifest capability. Deterministic clock injection
remains testkit work.

ADR 0024 (commit `387f567`) adds `std.env.get` under runtime ABI `0.9.0`.
`scatto run` validates the manifest `env` name list, copies only present values
into an internal indexed allowlist, and the runtime distinguishes authorized
present, authorized missing and unauthorized lookup. `EnvError` has the sole
variant `Denied`. Non-UTF-8 authorized values are rejected before launch.
ADR 0029 adds `std.env.args` under runtime ABI `0.12.0`. The manifest boolean
`[permissions] args = true` requests process arguments without exposing an
environment name. The existing `env` operator grant is still required.
Arguments after the executable path are copied in order into a managed
`Array<String>`; empty arguments remain present. The runtime rejects non-UTF-8
values, more than 4,096 arguments and more than 64 MiB of combined payload with
exit code `70`. The runner sets `SCATTO_ENV_ARGS_ALLOWED=1` only after request
and grant; direct execution fails closed and `std.env.get` cannot read the
marker.

ADR 0027 (commit `230c5ef`) adds `std.random.secure_bytes` under runtime ABI
`0.10.0`. The fixed `RandomError` has `Limit` for a negative or over-64-MiB
request and `Unavailable` for a complete CSPRNG failure. `getrandom` 0.4.3
supplies operating-system entropy; there is no fallback PRNG or partial
success. Zero-length requests return empty managed `Bytes`. HIR, type, MIR,
runtime and native CLI tests cover the success and closed error paths.

ADR 0028 adds the five documented `std.json` functions under runtime ABI
`0.11.0`. `Value` is an opaque 16-byte managed value backed by one immutable
flat document. `JsonError` is a 16-byte enum carrying an RFC 6901 path.
Parsing preserves number tokens, rejects duplicate decoded keys and enforces
the 64 MiB input/document, 128-container, 1,000,000-node and 1 MiB path
bounds. `stringify` preserves insertion order. HIR, type, layout, MIR, runtime,
Cranelift and GC-stressed native CLI tests cover the slice.

The benchmark harness now includes W4 managed data, text and JSON execution.
It reconstructs the runtime staticlib from every runtime source with the pinned
`getrandom` dependency, verifies a deterministic output oracle, and records a
separate per-allocation GC stress case. The full baseline from clean revision
`544bd95` is stored with raw JSON, generated Markdown and reviewed copies; its
normal median/p95 is 28.429/30.390 ms and GC-stress median/p95 is
455.597/464.165 ms across 20 samples each. W4 does not claim source-level
reference-cycle construction, which the language cannot express yet.

The canonical check/open sequence still has a residual TOCTOU window and does
not replace descriptor-relative enforcement or X4.1 isolation. ADR 0059 and
D093 close the remaining `std.path` gap with seven pure builtins, ABI `0.19.0`
and positive/negative native tests. The CLI/testkit subset is moved to M6.1 by
owner decision and is not part of this closure. M3.5 is therefore verified for
its implemented filesystem/path/environment/time/random/JSON surface. JSON and
process arguments remain governed by provisional ADR 0028 and ADR 0029; the
path contract itself is owner-approved.

### M3.6 Package resolution and cache limits

Implementation commit: `f0c9d19`. Implementation is governed by provisional
ADR 0030 and is verified as of 2026-11-28. The new `scatto-package`
crate validates `scope/name` identities, default aliases and exact/caret
requirements; loads one local registry snapshot; resolves one version per
package with bounded deterministic backtracking; serializes a sorted canonical
`scatto.lock`; and verifies gzip tar archives and extracted trees. Archive
extraction rejects traversal, links, devices, executable bits, duplicate or
case-colliding paths and size/count overruns.

`scatto add/remove/update` atomically rewrite the manifest and lock. `fetch`
verifies every locked archive into `SCATTO_HOME/packages`. `check`/`build`
never resolve or fetch; with dependencies they require a matching lock and a
verified installed tree. Dependency sources enter HIR as virtual
`src/<alias>/...` modules. The first implementation requires the default alias
and globally unique package module roots.

`scatto-cache` now records access in sidecar files, reports category usage,
stores a 512 MiB default soft limit and prunes least-recently-used entries while
skipping active key locks. `cache stats --json` is schema version 1. Package
sources and archives are separate from the rebuildable artifact budget.

Tests cover highest-version selection, conflict backtracking, canonical lock
round trips, stale/unreachable locks, checksum mismatch, tampered cache trees,
unsafe archive entries, LRU dry-run/prune behavior and a native project that
imports a fetched package. Remote registries, signatures, yanks/advisories,
workspace/path dependencies, optional features and alias renaming remain
unimplemented.

### M4.1 Lazy tasks and sequential runtime

Status: verified for sequential ready completion under provisional ADR 0031
and ADR 0035. M4.1 shipped at runtime ABI `0.13.0`; the P1 frame payload
layout was introduced at ABI `0.14.0` under ADR 0037, ABI `0.15.0` added the
runtime `Yield` status under ADR 0041, and ABI `0.16.0` adds the resumable
await handoff under ADR 0042. The first compiler-generated Pending/resume path
is implemented; scoped tasks, public timeouts and N>1 remain open.

Implemented:

- `async fn`, `await` and `Task<T>` parse without trivia leaking into operand
  spans; HIR and checked signatures retain async context.
- Async calls produce affine task locals; `await` consumes them and requires an
  async caller plus the `Task` effect. `E5002` covers discarded, lost,
  double-awaited or branch-inconsistent tasks; `E5003` covers synchronous
  await. Task parameters/returns, async generics and resource-bearing payloads
  fail before MIR. A live `using` resource cannot cross await.
- MIR keeps the source body and adds verified `TaskCreate`/`TaskAwait` plus a
  generated Ready poll wrapper. The verifier rejects direct calls to async
  functions, synchronous TaskCreate targets and malformed task operands or
  payload layouts.
- The runtime owns a bounded, generation-safe task table. Callbacks execute
  outside the table lock; New/Running/Waiting/Complete/Cancelled transitions,
  Pending/Ready, cancellation-before-start, double await, output ranges,
  callback failures, slot reuse, nested await and managed payload roots are
  tested.
- Payload root metadata is validated for exact size/alignment before the copy.
  An async `main` is created lazily and awaited by the process wrapper.
- Native and CLI tests cover lazy side-effect order, nested tasks, aggregate
  results, managed String capture under GC stress and `async fn main`.

The M4.1 poll body executed the source body to Ready. The M4.2 first slice now
compiles async bodies as state-dispatched polls, keeps locals in the frame,
returns Pending after registering `task_await_into`, and resumes at the exact
await block after the child completion. The runtime Pending and conformance
tests cover one and two awaits, nested aggregates, a managed local across an
await under GC stress, and the C ABI handoff. Scoped tasks, public timeouts,
reactor I/O, sibling cancellation and N>1 remain open. ADR 0044 adds the
private per-worker budget. ADR 0045 and ABI `0.17.0` add generated budget
checkpoints before eligible async loop conditions; codegen saves the exact
resume state, records `resume_reason = 2` and returns `Yield`. ADR 0054 makes a
live `using` at loop entry checkpoint-eligible and closes the active direct
resources on the cancellation/deadline branch before the terminal state.
ADR 0051 and ABI `0.18.0` add cooperative running cancellation at eligible
checkpoints, with checkpoint result `2`, `resume_reason = 3` and terminal poll
status `5`. ADR 0052 adds internal monotonic cancellation deadlines for parked
and running tasks while reusing the same terminal path and ABI. ADR 0053 adds
a fail-closed native transition for blocking filesystem and entropy adapters:
managed inputs are copied before entry and managed results are materialized
after the epoch-refreshing exit. ADR 0055 adds the stable local worker identity
and Starting/Managed/NativeQuiescent state; it does not add the P2 multi-worker
registry. ADR 0060 and ABI `0.20.0` add the approved N=1 public combinators
`await std.task.join2`, `try_join2` and `timeout`, the closed `TaskError`,
first-observed-cause priority, sibling cancellation with terminal cleanup and
the validated `scatto_rt_task_join` descriptor. Arbitrary scope syntax,
composite resource cleanup, the 256-child/64-MiB scope limits and a real
multi-worker rendezvous remain open.

### X0.1 Read-only doctor

ADR 0025 defines schema version 1 for `scatto doctor [--json] [--verbose]` and
the initial checks `compiler.identity`, `toolchain.runtime`,
`toolchain.linker`, `toolchain.sdk`, `state.cache` and `project.manifest`.
The command does not execute `CC`, source code, package managers or network
requests. It hashes a bounded runtime archive, resolves the linker through
`PATH`, measures cache categories without following symlinks, and validates the
optional current-directory manifest. SDK compatibility remains explicitly
`unsupported`.

Warnings alone exit 0, local errors exit 1 and invalid flags exit 2. JSON checks
use stable IDs and deterministic order. Tests cover a missing linker, an absent
cache root, an invalid cache root, a healthy project, repeated deterministic
JSON, verbose output and execution outside a project.

### X0.2 CLI command discovery

ADR 0026 defines `scatto cli search QUERY [--json] [--limit N]` and schema
version 1 in `schemas/extensions/cli-search.schema.json`. The registry is
derived from the live Clap tree after build, including command summaries,
rendered usage, generated help and every non-hidden argument with long/short
names, value names, arity, repetition and hyphen-value policy. The static
catalog holds only keywords, English/Italian aliases and side-effect classes.

The completeness test enumerates every visible leaf command and fails when a
command is not catalogued. CLI tests validate the JSON schema, exact `run`
flags, deterministic output, English/Italian ranking, `no_match`, query and
limit bounds and usage exits. Search never executes a result, contacts the
network or writes an index.

### X1.1 Offline local audit

ADR 0047 defines `scatto audit [--json] [--strict]` for the X1.1 local slice.
The command validates the project manifest, `scatto.lock` presence, canonical
parse and manifest reachability, exact registry package identity and archive
SHA-256, cache entry/tree/archive integrity, and canonical filesystem
permission roots. It rejects roots that escape the project, grant the project
root, use a non-directory write root or overlap `src/` and `.scatto/`.

Registry archive inspection shares the extraction scanner and remains
read-only. It rejects links, devices, traversal, duplicate/case-colliding
paths, executable bits, configured size/count overruns and packages without a
manifest or `.sctt` source. The command does not refresh a registry, execute
project or linker code, fetch packages, repair caches or use the network.

Schema version 1 and rule version 1 are in
`schemas/extensions/audit-report.schema.json`. Normal audit exits 1 for a
high-severity finding and 0 for no findings or medium warnings. `--strict`
fails any finding and always fails while coverage is incomplete. Advisory,
license, SBOM, native-adapter, effect, network-policy and source-secret checks
remain listed as not performed rather than silently passing.

Tests cover deterministic schema-valid output, no cache mutation, strict
coverage failure, missing lock, malicious registry symlink archive, cached
archive hash corruption without repair and a symlink permission-root escape.
Existing package tests retain traversal, executable-bit, duplicate/case
collision and checksum-mismatch archive coverage.

### X1.2 Deterministic public documentation core

ADR 0048 defines the implemented X1.2 generator slice:
`scatto doc [--json] [--format markdown|html|json] [--output DIR]`. It loads
and type-checks the project once, then derives the public API from checked HIR.
Only local modules are included. Functions expose checked parameter and return
types, generic names, effects, resource-bearing status, documentation and a
source line. Public structs and enums expose their public fields, omitted
private-field count and enum variants.

Adjacent `///` blocks are attached through lossless lexer trivia and HIR spans;
blank lines, ordinary comments and inner comments do not attach. There is no
second parser, execution, reflection or model call. Stable IDs are
`package::module::kind::name`, and all module/function/type collections are
sorted.

The API index is schema version 1 in
`schemas/extensions/public-api.schema.json`; the companion local search index
is schema version 1 in `schemas/extensions/doc-search.schema.json`. Markdown is
the stdout default, `--json` selects structured stdout, and `--output` writes
the selected index plus `search.json`. Writes are atomic, the output path must
not be a symlink, and source links use relative paths. HTML and Markdown
render user-derived content without trusting it as raw HTML.

Tests cover filtering private declarations, generics, effects, resources,
fields, variants, HTML escaping, symlink rejection, schema validity and
byte-identical repeated generation.

ADR 0050 adds `scatto doc --check [--json] [--strict]`. The read-only check
counts public functions, structs, enums, public fields and variants whose
attached docs are empty. It also validates local Markdown link and image
targets attached to those items: relative paths use the source `.sctt`
directory, `/`-prefixed paths use the project root, query/fragment suffixes are
ignored for filesystem lookup, percent escapes are decoded, duplicates are
collapsed per item, and the canonical target must exist under the project root
after symlink resolution. External links and pure fragments are ignored.
Advisory mode exits 0; strict mode exits 1 when docs are missing or a local
reference is broken. The schema-v1 report in
`schemas/extensions/doc-check.schema.json` marks broken local references as
complete and stale examples as `not_implemented`. Doctest execution,
`doc diff`, deprecation/platform metadata and tested-example extraction remain
deferred because their source contracts do not exist.

### M5.2 Typed holes and agent semantic foundation (in progress)

ADR 0057 opens the documented `??name` expression without claiming the full
M5.2 ticket. `HOLE_EXPR` preserves the source name, HIR assigns a deterministic
module-local `HoleId`, and checking records the contextual expected type.
Exactly one `E5001` is emitted per hole; independent checking continues with a
poisoned placeholder. Any hole prevents a checked program, so ordinary
`build` and `run` fail before MIR or native lowering and no default value is
emitted.

The parser rejects a missing name with `E0002`. Contextual checking covers
annotations, returns, calls, conditions and the opposite operand of a binary
expression; an unannotated hole reports explicitly that its expected type is
unknown. Generic template/instance visits deduplicate by `HoleId`. Formatter
and editor handling preserve `??name` and the LSP receives the same diagnostic
through the existing semantic snapshot.

ADR 0058 now implements the approved inspection contract: schema-v2
`check --json` carries a bounded hole inventory, and `inspect-hole
MODULE#ORDINAL --json` returns checked bindings, moved state, allowed effects,
resource/task obligations, deterministic exact-type candidates, explicit
completeness and opaque revision-bound pagination. Project checks and semantic
workspaces share the same revision algorithm and dependency-scope fingerprint.
Responses are capped at 64 KiB and 200 candidates; stale revisions and cursors
fail explicitly.

ADR 0063 adds schema-v1 `context`, `inspect`, `references` and `impact`
queries. They share the checked project snapshot, canonical symbol IDs,
64 KiB/200-item bounds and revision-bound page tokens. ADR 0064 adds a
stdio-only MCP server over `rmcp` 3.12.0 with a fixed canonical root and exactly
the six implemented read-only tools. The integration test launches the real
binary and calls every tool, including a typed-hole inspection and an
out-of-scope root rejection.

ADR 0065 adds compiler-safe dry-run fixes, explicit-path affected-test plans,
and their read-only MCP tools. Selection traverses checked call and module
import edges; uncertain inputs select the full suite. ADR 0074/0075 add
read-only search, explanation, command schema, doctor and audit. M5.2 is
verified: the MCP integration test exercises all 13 tools, and workspace
format, Clippy and all-target tests pass.

### Multicore integration fence

Revision 1.0 of the multicore addendum is integrated as a separate dependency
track, without changing the original M/X numbering. `docs/implementation/multicore/INTEGRATION-PLAN.md`
contains the detailed P0-P8 implementation order; `docs/implementation/multicore/STATUS.md` is the
live evidence ledger.

P0 now records ADR 0032 (D010 shared-heap collector amendment), ADR 0033
(D013 managed M:N scheduler amendment), ADR 0034 (reserved concurrency
diagnostics), and `docs/22-native-adapter-inventory.md`. These are
decision/audit artifacts, not implementations of N>1. The only supported
managed execution mode remains N=1 until the resumable-frame, worker-root,
rendezvous and scheduler gates pass. A failure to enable N>1 must be reported
as a failure, never hidden by a sequential fallback.

P1 has started with a TLS `WorkerContext`, worker-owned LIFO root frames,
collector root snapshots, nested task-context tracking and a process-global
owner-thread assertion at N=1. Helper-thread GC, root and task operations fail
closed before touching managed state. The context, result-slot binding and
affinity rule are documented in `docs/23-one-worker-context.md`. The bounded
FIFO queue, wake coalescing, rollback, queued cancellation and one-poll
dispatch are implemented under the task-table lock. The dispatch, wake, Yield
and lost-wake contract is in
`docs/24-p1-runnable-queue-contract.md`; the frame state, root and exact-resume
contract is in `docs/25-p1-resumable-frame-contract.md`. The first compiler-
generated Pending/resume path and multi-task single-worker dispatch are
implemented under ADR 0042. ADR 0044 adds the per-worker 128-unit/1 ms budget,
private charge operation and transactional `Yield` requeue. ADR 0045 adds
generated async-loop checkpoints and ABI `0.17.0`, including exact checkpoint
resume and hidden-header reason `2`; ADR 0054 later makes loops with a live
outer `using` checkpoint-eligible. ADR 0051 and ABI `0.18.0` add cooperative running
cancellation at eligible checkpoints, with checkpoint result `2` and
`resume_reason = 3`. ADR 0052 adds internal monotonic cancellation deadlines
for parked and running tasks without changing that ABI. ADR 0054 closes the
direct `using` resources live at a cancellation/deadline checkpoint. ADR 0053 adds the
internal native-quiescent guard used by the current blocking filesystem and
entropy adapters; managed allocation, GC, roots and task operations are
rejected while it is active. ADR 0055 adds a stable local TLS identity and
lifecycle state but no collector registration. Arbitrary scope admission,
composite resource cleanup, the multi-worker registry and a real multi-worker
rendezvous remain open, so P1 is not verified. ADR 0060 adds the bounded
two-child join/try_join2/timeout surface under ABI `0.20.0` but does not
generalise scopes. ADR 0036 adds
the versioned MIR
frame description; ADR 0037 adds the payload and root emission. ADR 0038
normalizes awaits into replay-safe resume blocks. ADR 0039 adds the runtime
waiter edge, retained completion, single wake and waiting-subtree cancellation.
Hidden-state dispatch and compiler-wired executable resume are implemented.
Q-B1 and Q-B3 now have reference-host queue evidence, while Q-B2 parked-wait
remains blocked. The P1 managed claim/root/object-access/allocation evidence is
recorded in `benches/raw/p1-runtime-fastpath-microbench.md`; safepoint,
checkpoint-deadline and native-transition overhead are recorded in their
respective `benches/raw/p1-*.md` reports. Public timeout admission, composite
resource cleanup and the P2 multi-worker registry remain open.

The existing W0-W3, W4 and B0/B1 measurements remain the single-worker
baseline. They are not multicore speedup evidence. P-B0 through P-B9 and
T-P01 through T-P15 remain gated by their declared dependencies.

## Change control

- A language change updates its normative document, grammar, diagnostic
  registry, fixtures, ADR, examples and `STATUS.md` together.
- A provisional clarification is never described as implemented language
  behavior.
- Tests are added with the behavior, not after a release claim.
- Performance numbers are recorded only with hardware, toolchain, command,
  cache state and raw samples.
- A ticket with an unmet acceptance item remains open.
