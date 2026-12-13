# Toolchain, modules, dependencies, caching

## Command contract

| Command | Behavior |
|---|---|
| `scatto new NAME` | create minimal manifest, src/main, tests; refuse existing nonempty target |
| `scatto check [--json]` | type/effect/resource checking; no codegen/link; exit 0 only clean |
| `scatto build [--release] [--offline] [--locked]` | native artifact, no user code execution |
| `scatto run [--restricted] [--allow ...] -- ARGS` | build then execute current artifact only |
| `scatto test [--affected] [--json]` | isolated test subprocesses; no network unless approved |
| `scatto fmt [--check] [--engine ENGINE]` | canonical formatter, no semantics changes |
| `scatto doc [--json] [--format markdown\|html\|json] [--output DIR]` / `scatto doc --check [--json] [--strict]` | deterministic public API docs and local search index, or read-only public documentation coverage |
| `scatto search QUERY [--json] [--limit N] [--cursor TOKEN]` | unified search over live CLI commands and checked local public APIs |
| `scatto ask QUERY` | deterministic human answer over the same verified search evidence; no model, execution or writes |
| `scatto contract ...` | offline validation, compatibility reports, and artifact generation from a portable service contract |
| `scatto bind bridge plan, generate, check` | validate a local worker IDL, generate typed Scatto and Go callers or workers, or compare generated files with the current IDL |
| `scatto add NAME@VERSION` / `remove` / `update` | explicit resolution changes, atomic manifest/lock |
| `scatto fetch` | verify and populate cache; only network resolution command plus add/update |
| `scatto cache stats/limit/prune` | disk usage, soft limit, safe prune |
| `scatto context/inspect/references/impact/fix/mcp/lsp` | semantic tooling (07) |
| `scatto rewrite ...` | migration pipeline (08) |
| `scatto doctor` | versions, host/target, linker/SDK, ABI, cache; no secrets |
| `scatto audit [--json] [--strict]` | offline lock, archive hash, cache and permission-root audit; no network |

Exit conventions 0 success, 1 user diagnostic/test failure, 2 invalid CLI/config, 3 dependency/network failure, 4 unsupported target/feature, 70 compiler internal error. `run` propagates application exit code after successful build. JSON mode emits only JSON or NDJSON explicitly documented; human diagnostics stderr, executable output stdout. Ctrl-C clean cancellation and temp cleanup. `--locked` refuses lock modification; default check/build require complete matching lock if nonempty dependencies; no implicit fetch. `--offline` no network even if cache miss. Build from root discovers manifest by nearest ancestor; no accidental traversal outside workspace. `--target` explicit triple, installed target kit required. `--release` initially moderate Cranelift opt settings only, never silently slower LLVM. `--version --json` includes compiler, ABI, std, schema and target. `scatto new` targets currently supported phase and must not emit future syntax.

The M1.6 bootstrap implementation (ADR 0008 and provisional ADR 0009) exposes
`check [--json]`, `build [--release]`, `run`, `fmt [--check]`, `test` and
`new NAME`. It treats the current directory as the project root and requires
`scatto.toml` with exactly `[package] name`, `version`, `edition = "2026"`,
`kind = "bin"`, optional `[test] timeout_ms` in `100..=600_000` and, since
M3.3, optional `[permissions]` (provisional ADR 0018). M3.6 adds optional
`[dependencies]` and `scatto.lock` under provisional ADR 0030. There is still
no ancestor search, network registry, build script or target flag; unknown
tables, fields and options are errors.

Source files use `.sctt` only. A project binary requires `src/main.sctt`, tests
are `.sctt` files below `tests/`, and package archives require at least one
`.sctt` source below `src/`. The project metadata directory `.scatto/` and the
`$HOME/.scatto` data root are unrelated to the source extension and are
unchanged.

M2.3 adds a verified executable cache without adding dependency or lockfile
commands. `SCATTO_HOME` selects `<home>/cache`; otherwise the default is
`$HOME/.scatto/cache`. Cache entries live under `cache/executables/` and are
content-addressed by source/interface hashes, compiler executable, ABI,
target, profile, runtime archive and linker identity. `scatto check` remains
network- and cache-independent. Cache lookup happens only after a successful
source check and entry validation; corruption is a cache miss followed by a
normal rebuild.

M2.4 adds `scatto lsp` as a stdio-only initial language server. It loads the
current project under `src/`, maintains in-memory incremental overlays without
writing source files, publishes compiler diagnostics, and serves hover and
definition from the Salsa-backed semantic database. Positions are UTF-16 on the
wire and compiler spans remain UTF-8 byte ranges. The protocol surface is
limited to initialize/initialized/shutdown/exit, open/change/close,
`publishDiagnostics`, hover, definition and queued request cancellation.
Completion, references, rename, code actions, formatting, semantic tokens,
pull diagnostics, listeners and multiple workspace roots are not available
yet.

M3.3 adds full closed effect syntax and restricted-run preflight. `scatto run`
accepts `--restricted`, repeated `--allow CAPABILITY` and program arguments
after `--`. The capability tokens are `network`, `network_listen`,
`filesystem_read`, `filesystem_write`, `env` and `process`. Run is
deny-by-default for mapped external effects; a manifest request and an operator
grant are both required.
The test runner applies the same class policy without a grant flag. Child
processes inherit no ambient environment except `SCATTO_GC_STRESS`. This is not
an OS sandbox. M3.5 canonical root enforcement currently covers read and
directory-rooted atomic-write adapters; environment and network
resource strings remain staged. `Clock` and `Random` also have no manifest
capability token in the closed permission table; their source APIs require the
declared effect but no operator grant.

X3.12 enforces `process` for `std.process.call`. The restricted launcher
requires an explicit grant and a project-relative executable in the
manifest. After checking its native format and target, it passes its
SHA-256 in the reserved runtime allowlist. The runtime verifies the exact
bytes copied into a private directory before creating the child.
See [the process bridge contract](../adr/0205-local-framed-process-bridge.md).

Use the [typed process bindings](../adr/0210-typed-local-bridge-bindings.md)
to share record definitions and the exact handshake digest between Scatto
and Go. The [example walkthrough](../examples/extensions/go-worker/README.md)
shows generation and offline verification.

M3.6 adds the first package-management path. `scatto add NAME@VERSION`,
`remove`, `update`, `fetch` and `cache stats/limit/prune` are implemented.
`add`, `remove` and `update` resolve against one local registry snapshot and
atomically rewrite the manifest and lock. `fetch` verifies locked archives
and checks any pinned native adapter before installing the package tree.
The commands never run package scripts. `check` and `build` accept
`--offline`/`--locked`, never fetch or rewrite, require a complete matching
lock for non-empty dependencies and read only verified package trees from
`SCATTO_HOME/packages`. Dependency source `src/x.sctt` is exposed to the
compiler as `src/<alias>/x.sctt`, so `import alias.x` resolves. The explicit
alias must currently equal the package's default alias; renaming is deferred.
The local registry root is `SCATTO_HOME/registry`, or the absolute path in
`SCATTO_REGISTRY` when set. `scatto lsp` is not yet package-aware and exposes
only project-local source overlays.

The local `index.toml` is schema version 1 and package archives are gzip tar
with SHA-256 identity. Extraction rejects links, devices, traversal,
backslashes, duplicate or case-colliding paths, executable permission bits and
configured size/count overruns. The one-version resolver uses highest
compatible exact/caret selection with bounded backtracking. The rebuildable
artifact cache records access explicitly, defaults to a 512 MiB soft limit and
prunes LRU entries while skipping active per-key locks. Downloaded package
archives and installed packages are reported outside that eviction budget.

To move a project's locked packages to an offline machine, run
`scatto adapter export-registry --out ./offline-registry` in the project
directory. The output must be a new directory. It contains a local registry
index and the verified archives for every locked dependency, including
packages that contain pinned native adapters. Transfer that directory along
with the project and its `scatto.lock`. Set `SCATTO_REGISTRY` to the absolute
path of the exported registry, run `scatto fetch`, then build with
`scatto build --locked --offline`. Native pins still apply to the target
recorded in the lock.

For each pinned adapter, the exporter checks the manifest, artifact and
any ABI report from a temporary extraction of the copied archive. It
matches those checks to the lock entry before publishing the registry
index. Export uses the local registry, so the export machine can start
with an empty package cache.

A C ABI adapter can include an [ABI probe report](../adr/0187-native-adapter-abi-probe-reports.md).
Add the package-relative `abi_probe` path to the manifest before hashing
it. After running the linked probe, write the report with the manifest,
archive and probe executable SHA-256 digests, the target and bridge ABI.
Include the report at that path in the package archive. Run
`scatto adapter validate` with the package root, target and bridge ABI to
check the report alongside the archive. Add `--require-probe` to require
the report for a C ABI adapter and `--json` for the
[validation report](../schemas/extensions/adapter-validation-report.schema.json).
Pinning, fetch and locked builds use the same offline validator.

`scatto bind doctor [--require-probe] [--json]` checks the current project's
pins against the compiler target and verified package cache. It reports the
locked adapter and archive hashes, C ABI version or process protocol, and
any missing package or invalid pin. `--require-probe` requires reports on
every pinned C ABI adapter. A failed check exits 1. See the [JSON schema](../schemas/extensions/bind-doctor-report.schema.json).

The [C binding tools](../adr/0193-inspect-and-plan-scalar-c-bindings.md) use
`/usr/bin/clang` to inventory scalar prototypes and plan draft metadata from
an explicit TOML policy. The report records header and policy hashes and
uses byte spans to locate unsupported declarations and input errors.
[`bind generate` and `bind verify`](../adr/0194-generate-scalar-c-facades.md)
rebuild that plan to produce or compare the C facade, signature check,
upstream snapshot and draft adapter metadata.
[`bind verify --probe`](../adr/0195-run-approved-native-abi-probes.md)
can compile the signature assertions and run an explicitly approved local
probe tied to the verified adapter archive. Its JSON result records the
exact manifest, archive and executable hashes after success.

Toolchain archives with the outbox package include an offline `registry/`.
Set `SCATTO_REGISTRY` to that directory's absolute path, then run
`scatto add scatto-labs/scatto-outbox@0.1.0` and `scatto fetch`. The package
uses SQLite and requests filesystem access through the calling program.

X0.1 adds read-only `scatto doctor [--json] [--verbose]`. ADR 0025 defines
schema version 1 and the initial stable checks `compiler.identity`,
`toolchain.runtime`, `toolchain.linker`, `toolchain.sdk`, `state.cache` and
`project.manifest`. The doctor resolves the runtime and linker without
executing `CC`, hashes a bounded runtime archive, inspects cache categories
without following symlinks or writing, and reports an optional project
manifest without compiling source. JSON output is deterministic; warnings
alone exit 0 and local errors exit 1. The SDK check is explicitly
`unsupported` because no SDK/sysroot probe contract exists yet.

X0.2 adds deterministic `scatto cli search QUERY [--json] [--limit N]`.
ADR 0026 builds the registry from the same Clap command tree used for parsing:
visible command summaries, usage and every non-hidden argument are read from the
running executable instead of a duplicated flag table. The static catalog
supplies only task keywords, English/Italian aliases and a worst-case side
effect class for each command. Query size is capped at 4096 UTF-8 bytes, limit
at 1-50 with a default of 10, and empty matches return `no_match` with exit 0.
Search is local and read-only, never executes the returned command and accepts
only the flags implemented by this slice. The versioned output is validated
against `schemas/extensions/cli-search.schema.json`.

X2.2 adds the read-only `scatto schema COMMAND... [--json]` slice. It reuses
the same live Clap registry and static side-effect catalog as `cli search`;
`scatto schema cli search` and `scatto schema "cli search"` address the same
command. The schema-v1 output lists the actual usage, every non-hidden argument,
the catalog side-effect class and availability for one command. Unknown
commands exit 2 and produce no JSON. The output is validated against
`schemas/extensions/cli-schema.schema.json`.

X2.2 also adds read-only `scatto explain CODE [--json]` under ADR 0069. `CODE`
is exactly five ASCII bytes: uppercase `E` followed by four digits. The command
looks up the single diagnostic registry owned by `scatto-diagnostics`; the
schema-v1 output contains only the exact documented code, condition and expected
repair. Malformed and unknown codes exit 2 on stderr with no JSON, while output
is deterministic and never opens a project, executes code, contacts the network
or writes an index. The output is validated against
`schemas/extensions/explain.schema.json`.

X2.2 also adds `scatto skills show` and
`scatto skills export --format markdown [--output FILE]` under provisional
ADR 0072. Both print the same deterministic, versioned, ASCII workflow guide
unless an explicit output file is selected. The guide uses only commands and
flags implemented in this branch and stops before automatic edits. Stdout modes
do not write. Explicit output uses a synced temporary file and atomic rename,
requires an existing real parent directory, and rejects `AGENTS.md`
case-insensitively, symlink destinations or immediate parents, directories and
`..` traversal. The command adds no JSON contract, model, network, shell or
package operation. Retrieval-only `ask` remains open for X2.2.

M5.2 adds read-only `context`, `inspect`, `references` and `impact` semantic
commands under ADR 0063. Each command checks one project snapshot, supports an
optional expected revision, uses opaque page tokens bound to the query and
revision, and caps output at 200 items and 64 KiB. `context` can omit dependency
archive hashes with `--compact`; the other commands accept a canonical symbol
ID or an unambiguous `module.name`. The four schema-v1 outputs are
`schemas/context.schema.json`, `schemas/inspect.schema.json`,
`schemas/references.schema.json` and `schemas/impact.schema.json`.

ADR 0064 adds `scatto mcp`, a stdio-only MCP server with a fixed canonical
project root. It exposes only implemented read-only tools:
`scatto_context`, `scatto_inspect`, `scatto_check`, `scatto_references`,
`scatto_impact` and `scatto_inspect_hole`. The server shares the CLI JSON and
revision checks, rejects out-of-scope roots, and never builds, executes tests,
fetches URLs, spawns shells or applies edits. ADR 0065 adds the read-only
`scatto_propose_fix` and `scatto_test_plan` tools.

ADR 0074 adds the read-only `scatto_search`, `scatto_explain` and
`scatto_schema` tools for the bounded X2.3 parity slice. Search reuses the
internal unified retrieval, applies the 4096-byte query bound, defaults its
limit to 10 with a maximum of 50, validates the optional fixed root and rejects
a stale revision; its output is search-result schema v1, trimmed to 64 KiB
with `truncated` when necessary. Explain returns explain schema v1 from the
shared diagnostic registry, and schema returns CLI-schema v1 from the live
Clap registry for an array or equivalent space-delimited command path.

ADR 0075 adds exactly two more read-only MCP tools, `scatto_doctor` and
`scatto_audit`, for 13 total. Doctor accepts optional `root`/`verbose` and
returns the ADR 0025 schema-v1 object; audit accepts optional `root`/`strict`
and returns the ADR 0047 schema-v1 object with rule version 1, findings and
incomplete coverage. Both validate the fixed root and reuse pure JSON functions
shared with the CLI. Producing `overall = "error"` or `"fail"` is still a
successful MCP call; the CLI exit mapping is unchanged. Neither tool executes
SDKs, project code or package managers, fetches, repairs, writes or mutates
cache/project state. Ask and recipe tools remain future slices.

`scatto fix --safe --dry-run --json [--revision H]` emits only compiler-safe,
non-overlapping edits with BLAKE3 source hashes; review fixes are counted, not
emitted. Reports carry revision, completeness and truncation, and are bounded
to 64 KiB. `scatto test-plan --changed PATH... --json [--revision H]` requires
explicit paths. `scatto test --affected --changed PATH... [--plan|--json]`
executes exactly the selected tests only when neither reporting flag is supplied.
Selection and conservative fallback are specified in ADR 0065.

X1.1 adds the local offline subset of `scatto audit [--json] [--strict]`.
ADR 0047 defines schema version 1. The command validates the
project manifest, lock presence/staleness, exact local-registry package
identity, registry archive SHA-256 and structural safety, read-only cache
archive/tree integrity, and canonical filesystem permission roots. It rejects
roots that escape the project, grant the project root, are non-directory write
roots, or overlap `src/` and `.scatto/`.

Audit rule version 2 checks every pinned native adapter whose package is
available in the verified cache. It uses the target in the lock to verify
the manifest, artifact and declared ABI probe report. A mismatch produces
`native_adapter.invalid`. The report lists `pinned_adapter_integrity` as
incomplete when the lock or a pinned package cache entry is unavailable.
See [ADR 0190](../adr/0190-audit-pinned-native-adapter-integrity.md).

The command never contacts the network, executes project or toolchain code,
fetches packages or repairs cache state. Normal mode exits 1 for high-severity
findings and 0 for only medium warnings; `--strict` also fails on any finding
or incomplete coverage. Advisory, license, SBOM, native-adapter trust, effect,
network-policy and source-secret coverage remains explicitly `incomplete` in
the JSON report. Archive inspection shares the bounded extraction scanner and
does not create an extraction tree.

X1.2 adds the deterministic public documentation core. ADR 0048 defines
`scatto doc [--json] [--format markdown|html|json] [--output DIR]`. The
command checks the project, filters to local public functions, types, fields
and enum variants, derives signatures/effects/resource flags from HIR,
attaches adjacent `///` blocks through lexer trivia and HIR spans, and emits a
versioned public API index plus a local `search.json`. Default output is
Markdown on stdout; `--output` writes `index.md`, `index.html` or `index.json`
without deleting unrelated files. Output is byte-identical for repeated
generation and contains relative source links rather than checkout paths.

Doctest execution, API diffing, deprecation/platform metadata, tested-example
extraction and documentation-to-diagnostic explanation integration are not
implemented. ADR 0050 adds
the narrow `scatto doc --check [--json]
[--strict]` slice: it counts public functions, structs, enums, public fields
and enum variants with nonempty attached docs and validates local Markdown
link and image targets in those docs. Relative targets resolve from the source
`.sctt` directory and `/`-prefixed targets from the project root. Query and
fragment suffixes do not participate in filesystem resolution; percent escapes
are decoded. The target must exist and its canonical path must remain under
the project root, including after symlink resolution. Duplicate targets in one
item are reported once. External links and pure fragments are not fetched.
Advisory mode exits 0; `--strict` exits 1 when an item is undocumented or has
a broken local reference. The report marks stale examples as
`not_implemented`. Doctest execution, API diffing and richer metadata still
need explicit source contracts.

X2.1 implements `scatto search QUERY [--json] [--limit N] [--cursor TOKEN]`
over live Clap commands, checked public APIs and their attached `///` docs,
the shared diagnostic registry, and the verified recipe catalog under ADRs
0070, 0123, 0204 and [0219](../adr/0219-locked-dependency-api-discovery.md).
API results use the checked revision of the project and its installed locked
dependencies. Without a project the revision is `null`. Dependency matches
include the locked version and a package-relative source reference.
Search reports an incomplete snapshot on cache errors. Use the explicit
`scatto fetch` workflow to restore missing or corrupt package entries.
JSON pagination uses a bounded cursor tied to the query, limit, compiler
version, checked API revision and full ordered result projection; human search,
`ask` and MCP keep first-page behavior.
Private symbols, standalone Markdown, scope flags, planned results and
broader relevance evaluation remain open X2.1 work.

X2.2 adds retrieval-only `scatto ask QUERY` under provisional ADR 0073. It calls
the same internal unified-search routine and prints a concise human answer over
at most five verified matches with source references and read-only follow-ups.
These include `schema` for commands, `inspect` for APIs, `explain` for
diagnostics and `recipes show` for recipes. A no-match result explicitly
reports `no_match` or `incomplete`,
related matches: none, and the retrieval warnings. The command adds no JSON
contract, model, network, shell, package operation, automatic edit or source
execution, and preserves the 4096 UTF-8 byte query bound. X2.2 and decision D110
remain open for owner review; model-assisted ask is X2.4.

Production analysis loads every regular `.sctt` file below `src/` in sorted
order and requires `src/main.sctt`. Test analysis adds regular files below
`tests/`, maps them to the reserved `tests.*` namespace and rejects symlinks.
The [project formatter](../tools/scatto-formatter/README.md) runs one native
Scatto layout process for projects of at least 512 KiB with a bundled
renderer. Smaller projects and bootstrap toolchains use the built-in Rust
engine. Use `--engine scatto` or `--engine rust` to select explicitly.
The CLI replays snapshots through Rust if the renderer's 64 MiB output
bound is exceeded. `fmt` validates all inputs before atomically replacing changed files; `test`
builds one isolated native process per discovered `test_*() -> Unit`; `new`
creates a complete M1.6 project without future syntax. The build lock is
`.scatto/build.lock`, the stable production artifact is `dist/program`, and
test artifacts are removed after each attempt. Diagnostics and test failures
exit 1, project/manifest/CLI errors exit 2, unsupported targets exit 4, and
linker, codegen, process or other infrastructure failures exit 70.

For distribution, `libscatto_runtime.a` must be beside the compiler executable
or named explicitly through `SCATTO_RUNTIME_ARCHIVE`. `CC`, when present, is a
literal executable path, not a shell command line; otherwise the host `cc` is
used. Missing runtime, linker or target support is reported rather than
silently substituted.

### Portable service contracts

`scatto contract` takes explicit local JSON files in the
[ServiceContract v1 format](backend-production-track/contracts/contract-v1.schema.json).
Use `scatto cli search contract` to discover the commands in the installed
toolchain.

| Command | Output |
|---|---|
| `scatto contract validate FILE` | Schema-v1 JSON validation report on stdout. Invalid contracts exit 1. |
| `scatto contract hash FILE` | Canonical SHA-256 identity on stdout. |
| `scatto contract diff OLD_FILE NEW_FILE [--strict]` | Schema-v1 JSON report for an old client against the new contract. Strict mode exits 1 for breaking changes or changes requiring review. |
| `scatto contract openapi FILE --out OUTPUT_FILE` | OpenAPI 3.1 JSON at the requested path. |
| `scatto contract sdk FILE --out DIR` | TypeScript client and artifact manifest published together. |
| `scatto contract check-sdk FILE --dir DIR` | JSON state `fresh`, `missing`, `stale`, or `unowned_or_modified`. Only `fresh` exits 0. |

Use an existing parent directory for generated artifacts. Identical generation
can be repeated at the same path. Choose a new destination when existing
contents differ. See the [example contract](backend-production-track/contracts/example.service.json).

## Manifest example

```toml
[package]
name = "hello"
version = "0.1.0"
edition = "2026"
kind = "bin"

[dependencies]
"scatto-labs/web" = "^0.1.0"

[permissions]
network = ["https://api.example.com:443"]
network_listen = ["127.0.0.1:8080"]
filesystem_read = ["./data"]
filesystem_write = ["./output"]
env = ["APP_MODE"]
args = true
process = []
```

M3.3 implements the `[permissions]` table above. Unknown keys, malformed
environment names, non-absolute HTTP(S) network endpoints, and absolute or `..`
filesystem/process paths are rejected. Resource keys use arrays of strings;
`args` is the sole boolean and defaults to `false`. Network endpoint paths
remain adapter data, not a completed URL policy. Empty arrays request no
capability. Environment names beginning with `SCATTO_` are reserved for internal
runtime policy and rejected. M3.6 parses `[dependencies]` as described above.

For `filesystem_read`, `scatto run` canonicalizes the requested manifest roots
and hands them to the runtime through internal indexed variables only when the
operator also grants the capability. The runtime enforces canonical file or
directory roots with fail-closed behavior. These variables are not a public
language or environment API. `filesystem_write` uses a separate indexed
channel and accepts canonical directories only; the runtime requires the
destination parent below one of those roots and rejects a final symlink.
For `env`, `scatto run` validates the requested names and copies only the
corresponding present values into the `SCATTO_ENV_ACCESS_*` internal channel
after the operator grant. `std.env.get` performs exact matching against that
channel; missing and denied remain distinct. `args = true` requests only the
process arguments after the executable path. The runner sets the internal
`SCATTO_ENV_ARGS_ALLOWED` marker only after the request and `env` grant, and
never exposes it through `std.env.get`. Direct execution fails closed. Network
endpoints and process allowlists remain adapter policy work.

ADR 0082 adds the separate `network_listen` key for the M4.4 local server. Its
values must be canonical `127.0.0.1:PORT` authorities with a fixed port in
1024..=65535. A manifest request plus `scatto run --allow network_listen`
forwards only the bounded indexed endpoint policy
(`SCATTO_NETWORK_LISTEN_COUNT` and `SCATTO_NETWORK_LISTEN_ENDPOINT_<i>`);
outbound `network` grants do not imply listening and vice versa. The source API
and runtime bind are not exposed by the slice-1 contract.

No scripts, Git hooks, postinstall, dynamic code generation or arbitrary compiler plugins. Unknown keys rejected (except explicitly namespaced metadata). Semver parser exact; support exact, caret ranges initially, no prerelease unless specified. Resolver deterministic highest compatible version from pinned registry snapshot; backtrack bounded; one version per package in first implementation, conflict diagnostic and explicit upgrade, no silent duplicate type identities. Lock entries package identity, version, source registry, archive SHA-256, dependency identities, std/compiler constraints, optional feature set. Lock sorted canonical serialization; no timestamps in reproducibility key. Local path dependency requires explicit workspace containment, content hash for builds; publish rejects unpinned local sources. Optional feature selection explicit, no arbitrary compile-time script. Package/module namespaces: source import `import web.router` resolves dependency alias `web`; alias conflicts explicit in manifest (`{ version = "...", alias = "web" }`). `std` reserved. Package IDs lowercase ASCII `scope/name`, hyphen permitted in registry name but alias valid identifier. Public symbols exposed via modules, no wildcard imports. Package version and identity in type identity.

## Cache

Use platform data directory (`~/.scatto` initially configurable `SCATTO_HOME`): `toolchains/`, `packages/`, `cache/interfaces/`, `cache/objects/`, `cache/runtime/`, `registry/`, `tmp/`. Project holds `scatto.toml`, `scatto.lock`, `src`, `tests`, `dist`; optional tiny metadata under `.scatto/` only, no duplicate artifacts. Key cryptographic hash (BLAKE3 candidate for local keys; SHA-256 for downloaded archive integrity) of canonical source/import hashes, compiler build ID, std/runtime ABI, target, profile, flags, feature set, relevant deterministic environment and linker/SDK identity. Separate keys for semantic/public surface, generic bodies, codegen and final link. Artifact manifest includes hash, length, kind, schema; validate on read. Write temp file, fsync where needed, atomic rename, per-key lock; multi-process readers safe. Corruption -> delete/rebuild from trusted source, no execute corrupt binary. Eviction LRU by recorded access (no reliance on file atime), soft limit 512 MiB by default for rebuildable artifacts, not installed toolchain or downloaded sources; report categories separately, protected in-use files not deleted. `cache prune --dry-run` lists bytes and reason; `limit 512MiB` explicit unit; if one build exceeds limit allow temporary overage and report; never break build to satisfy cosmetic target. Cleanup aborted temp files safely. Bench cold vs warm. Remote cache not initial feature, requires signed trust policy.

M2.3 implements `cache/executables/` and `locks/` under the cache root. Public,
layout, private-code and generic-body hashes are separate even though the first
stored object is the final executable. Each entry has a schema/key/kind/length/
BLAKE3 manifest; publication uses a per-key lock, temp file, `fsync` and atomic
rename. The cached executable is rehashed on every hit and deleted when any
manifest field or bytes disagree. `SCATTO_HOME` isolation is used by every
build/CLI test.

M3.6 implements `cache stats [--json]`, `cache limit`, `cache prune
[--dry-run]`, explicit access sidecars and LRU eviction. Prune skips entries
whose key lock is held and never deletes installed package sources or the
toolchain. The default soft limit is 512 MiB; a locked or singular oversized
entry can leave the cache over budget, which is reported rather than hidden.

Not yet implemented: `cache/interfaces/`, per-module objects, remote cache and
interface deserialization that skips downstream checks. These limitations are
recorded in ADR 0012 and `STATUS.md`; no separate-compilation claim is made.

## Distribution

Host-specific release tar/zip contains `scatto` executable, runtime archive, std modules/interfaces, manifests, license notices, checksums; no Cargo/Rust installation for users. System linker/SDK may be required until bundled linker kit is proven; doctor reports. `scatto toolchain install VERSION` is an explicit download/install flow planned for later; offline install from file is supported by the archive format. Target kit separately versioned with ABI, linker, sysroot policy; do not redistribute proprietary SDK without permission. macOS arm64 then Linux x86_64; Linux arm64/Windows/Wasm later with CI. Release artifacts verify checksums; signatures and attestations are optional. No curl-pipe-shell requirement. Package registry protocol: index signed metadata, archive by hash, immutable published versions, yank (not deletion) and advisory metadata. Operator and domain OPEN. Start local directory registry for tests, not public service. Archive extraction rejects traversal, symlinks outside root, decompression bombs, duplicate paths/case collisions, executable scripts. See 13.

Optional SQLite adapter archives must match the compiler target and adapter ABI
and include a hash-linked metadata sidecar; package output places the archive
in the host toolchain and target kit. Unknown Cargo license declarations remain
`NOASSERTION`, and incomplete notice inventory keeps the release manifest
incomplete. D169/ADR 0131 permits tag-based release publication with that state
disclosed; it does not mark the inventory complete or establish license
compliance. Local packaging does not sign the sidecar or establish upstream
artifact provenance. Release signatures and attestations remain optional.

### Version-tag releases

Push a `vMAJOR.MINOR.PATCH` tag matching the version in the generated package
manifests to run the release workflow. The Linux x86_64 and macOS arm64 jobs
each run release tests, build the compiler/runtime/SQLite adapter, package the
toolchain and target kit, and smoke-test the extracted toolchain. The smoke
replays a pinned C ABI fixture from an exported local registry using a fresh
package cache and checks that the locked build requires an explicit fetch.
Only after both jobs succeed does the publish job create a GitHub Release and
attach each target's archives, SHA-256 files, SBOM, notices and release manifest. The
asset-preparation step rejects a tag/version mismatch, missing target, source
commit mismatch or archive digest/size mismatch.

After the owner explicitly requests publication, replace `X.Y.Z` with the
version present in the release manifests and run:

```sh
git tag -a vX.Y.Z -m "Scatto vX.Y.Z"
git push origin vX.Y.Z
```

The release is unsigned; Sigstore signature and provenance attestation are
optional. D169/ADR 0131 permits publishing with unresolved notices, but the
assets and release notes must retain and disclose `NOASSERTION`, unresolved
entries and `complete=false`. Manual workflow dispatch builds and uploads
workflow artifacts only. Release access follows the repository's visibility.
