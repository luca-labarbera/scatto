# Scatto Rewrite — source migration architecture

## Goal and explicit limits

`scatto rewrite` should make it practical to migrate real libraries and services in stages. It is not a textual search/replace, universal transpiler, or guarantee that arbitrary dynamic code can be represented. It never mutates the source project by default, never silently drops functionality, never claims test equivalence unless observed tests pass. A full rewrite and a native wrapper are distinct strategies; report which one is used per module. Preserve source license/attribution, ask operator to approve external model data transfer, never migrate secrets or production databases by default.

## Current implementation

The first M5.3 slices implement `scatto rewrite scan SOURCE --from go --out
NEW_DIR` through the separately installed `scatto-go-importer`. It writes
versioned `manifest.json`, `inventory.json` and `migration-ir.json` artifacts.
`scatto rewrite plan MIGRATION_DIR [--json]` validates that all three artifacts
share one snapshot and reports resolved/blocked packages, deterministic
dependency-first order, and preview candidates. It rejects missing, symlinked,
oversized or inconsistent artifacts and does not write to the migration
directory.

`scatto rewrite convert MIGRATION_DIR --module IMPORT_PATH --source GO_ROOT
--out NEW_DIR --mode deterministic [--json]` rechecks the Go source snapshot,
converts GO-002 and GO-008 through GO-013 candidates from the selected resolved package
into a new Scatto library, and type-checks it before publishing. The output
directory must be new and outside both input trees. Manual/blocked symbols
are listed in `migration-report.json`, which matches
`schemas/extensions/go-conversion-report.schema.json`; behavior equivalence
stays explicitly unverified. The original Go project is never modified or
executed. D146/ADR 0108 locks conversion report schema version 2: each
candidate is formatted with the Scatto formatter and records a half-open
source byte span plus its corresponding half-open generated UTF-8 byte span in
`src/converted.sctt`, with the rewrite rule ID. The verifier reapplies the
formatter and checks target spans against a fresh scan and the exact generated
source. Version-1 conversion reports must be regenerated before verification;
equivalence remains unverified.

`scatto rewrite report MIGRATION_DIR [--json]` reads and validates the same
snapshot without modifying it. It summarizes package and symbol statuses,
reasons, dependency order and deterministic rewrite candidates. JSON output
matches `schemas/extensions/go-migration-report.schema.json`.

`scatto rewrite verify MIGRATION_DIR --module IMPORT_PATH --source GO_ROOT
--converted NEW_DIR [--fixtures CASES.json] --approve-execution --offline
[--json]` rechecks the Go snapshot and exact converted candidate file, then
compares GO-002/008/009/010/011/012/013 functions on bounded generated fixtures.
GO-002 tests success values and exact sentinel identity/tag/message across all
six accepted comparison operators. GO-011 and GO-013 get one empty-input case
per accepted constant helper. GO-013 results are typed signed `Int` values.
It extracts only the accepted pure candidate declarations; it never runs the
source project entry point, tests, imports, generators or build scripts. The
source project and converted library remain unchanged. The output matches
`schemas/extensions/go-verification-report.schema.json`; `fixture_passed` means
only that the recorded finite inputs matched, not that universal equivalence
was proved. A filtered environment is used, but the runner is not an OS
sandbox. Compilation or execution failures produce a stage-specific JSON report
and stop before fixture comparison; successful reports list compilation and
execution stages separately from per-fixture matches.

Optional `--fixtures CASES.json` adds typed input cases to the automatic edge
and truth-table matrix. The file follows
`schemas/extensions/go-verification-fixtures.schema.json`; each case names one
fresh-scan candidate and supplies only JSON booleans or signed 64-bit integers
matching its parameters. Bool/Int candidates may provide an optional typed
`expected` oracle. GO-002 may instead provide `{kind: "ok", value: Int}` or
`{kind: "error", tag: String, message: String}`; error expectations must name
the candidate's closed sentinel. IDs are restricted to ASCII letters, digits,
`_` and `-`. The file contains no expressions or source code. Per-symbol and
total case counts are bounded, and the report marks every case as `automatic`
or `custom`.

Run the verifier with the optional input file like this:

```sh
scatto rewrite verify ./migration --module example.test/app --source ./legacy-go \
  --converted ./converted --fixtures ./verification-cases.json \
  --approve-execution --offline --json
```

```json
{
  "schema": 1,
  "fixtures": [
    {"symbol": "IsAdult", "cases": [{"id": "age_17", "inputs": [17], "expected": false}]},
    {"symbol": "ready", "cases": [{"id": "disabled", "inputs": [false], "expected": false}]},
    {"symbol": "Identity", "cases": [{"id": "int64_min", "inputs": [-9223372036854775808], "expected": -9223372036854775808}]},
    {"symbol": "Less", "cases": [{"id": "signed_extrema", "inputs": [-9223372036854775808, 9223372036854775807], "expected": true}]},
    {"symbol": "Validate", "cases": [{"id": "invalid", "inputs": [-1], "expected": {"kind": "error", "tag": "ErrNegative", "message": "negative"}}, {"id": "valid", "inputs": [18], "expected": {"kind": "ok", "value": 18}}]}
  ]
}
```
For GO-002, report results distinguish `ok` values from sentinel errors; each
error includes the stable enum tag and message, with `message_matches` recording
the exact generated-harness comparison.
The syntax inventory records source hashes, module manifests, license file
names, packages, imports, declarations and byte ranges, tests, build
constraints, generated-file markers, `go:generate` directives, cgo/unsafe
usage, native files and syntax errors. The partial migration IR type-checks
packages whose imports are standard-library packages available in the selected
Go toolchain or local to the same module, and which have no build constraints,
platform-specific files, generated sources, cgo/unsafe or native inputs.
Same-module imports are resolved recursively from the scanned source and
import cycles are blocked.
Cross-module and third-party imports remain blocked; no module loader or
package build is run. Set `GOCACHE` to an existing local Go build cache for
standard-library type facts; Scatto passes only that variable to the importer
and disables Go proxy/checksum network access. Missing export data blocks the
package. Scans without `GOCACHE` still produce the syntax inventory and report
affected packages as blocked.

D149/ADR 0111 is owner-approved. The importer resolves cross-module packages
only when both local modules are explicitly selected by a bounded root
`go.work`, the importing module declares the target in `require`, and Go's
`internal` visibility permits the import. Workspace and selected-module
`replace`/`exclude` directives, external modules and package build hooks remain
blocked. Importer tests plus the CLI scan/plan/report/convert/verify integration
test pass on macOS; full workspace tests pass with the HTTP server adapter archive
selected explicitly. The full workspace test and Clippy gates also pass on
Linux x86_64 at `b32c75c` when its HTTP server adapter archive is supplied. The
updated GO-012 workspace `verify` integration test passes on both hosts at
`c584517`.

GO-002 emits the bounded sentinel-error candidate defined in ADR 0118. It maps
only a direct, immutable package sentinel to a generated closed enum. M5.4
compares bounded success results and the exact sentinel tag/message; finite
fixture success is not a universal equivalence claim. GO-008 through GO-013 emit candidates for the exact pure comparison, Bool
expression, constant Bool/Int64 and integer identity patterns in
`docs/18-rewrite-recipes.md`. GO-009 preserves
the source AST grouping with parentheses and accepts one through four Bool
parameters with only `!`, `&&`, `||`, `==` and `!=` to depth 64. Its automatic
fixture matrix enumerates every Bool input combination. GO-011 emits one
zero-input Bool fixture per accepted constant; GO-013 emits one zero-input Int
fixture per accepted constant. GO-012 adds signed boundary fixtures whose
expected Int results equal their inputs. Candidates are
recorded in the IR and can be staged by `convert`; `scan` does not write
converted source. No Go code,
tests, generators or build scripts are executed, and the candidate is not an
equivalence claim. The IR also records local package dependency edges and a
deterministic dependency-first order for resolved packages; blocked packages
and cycles are excluded from that order. This is planning metadata; it neither
converts source nor establishes convertibility. The importer skips common
vendored/build output directories, does not follow symlinks, enforces file/byte
limits, rejects overlapping source/output trees and refuses to replace an
existing output directory. It uses no network and is not a compiler build
dependency.

The plan command checks that each dependency named by a resolved package is
present and resolved, and that every resolved package appears once in the
order with its local dependencies first. It is still an inventory-level
planning view: it does not select a target module layout or generate files.

Dependency resolution beyond the bounded standard-library subset, the complete
migration IR, source maps and differential verification beyond the GO-008/009/010/011
fixture matrix remain open. Scanning never claims that a package
is translatable just because its syntax parses.

Build the protocol-2 helper from its module directory with
`GOTOOLCHAIN=local GOPROXY=off GOSUMDB=off go build -o
../../target/debug/scatto-go-importer .`. Install it beside `scatto`, put it
on `PATH`, or set `SCATTO_GO_IMPORTER` to its executable path. Scatto checks
the helper's name and protocol before invoking it.

## Planned CLI extensions

The following pipeline slices remain design targets and are not implemented:

```sh
scatto rewrite convert ./migration --module internal/users --mode assisted
scatto rewrite resume ./migration
```

Optional `--from auto` detects manifest/extensions, asks for explicit language if ambiguous. Initial supported language Go; strict TypeScript second; Rust third; typed Python then C#. Mixed repositories use per-module importer with explicit boundaries. Modes: `deterministic` converts only the exact GO-002 and GO-008 through GO-013 rules into a fresh type-checked library; GO-002 verification compares bounded success and exact sentinel tag/message fixtures but does not claim universal equivalence. `assisted` remains a future optional adapter that produces patch candidates using bounded IR and diagnostics; `bridge` proposes native/process boundaries and never secretly embeds the original runtime. `scan`, `plan` and `report` are read only. `convert` rechecks the supplied Go root against the scanned snapshot, writes a new staging tree, type-checks it and reports skipped symbols. Source, migration and target paths must not overlap. `verify` requires explicit `--approve-execution` and `--offline`, runs only generated candidate fixtures in a temporary directory, and reports compile outcomes separately from fixture matches. Output reports statuses per symbol, never fabricated progress.

## Pipeline

1. Inventory source manifest/lock, languages, entry points, dependency graph, tests, public API, licenses, generated code, native/unsafe modules, external services. Redact secrets and exclude vendor/build directories. Snapshot hashes and source adapter version.
2. Parse using real language parser; resolve symbols/types with language-native tooling where available. Tree-sitter useful for CST/inventory, insufficient for type resolution. Go: go/packages + go/types/go/ast; TypeScript: pinned compiler API Program/TypeChecker with strict flags; Rust: rust-analyzer or compiler metadata via supported API, detect macros/cfg, never claim syntax AST alone knows borrow semantics; Python: ast plus optional type checker metadata; C#: Roslyn semantic model. Each importer is separately installed tool, version pinned, normalized JSON exchange, not runtime dependency of Scatto. Do not auto-run source generators, plugins, `build.rs`, npm scripts, MSBuild tasks, Python imports. If full semantic loading requires them, explicit approval/sandbox or record unresolved gap.
3. Build migration IR (MIR-Migrate, distinct from compiler MIR). Nodes: source module/symbol ID, source ranges/hash, type with nullability/ownership/mutation/width, CFG, calls, exceptions/error flow, side effects, async/concurrency model, dependency API, wire formats, annotations and provenance. Represent unsupported/unknown explicitly, not Any. Preserve evaluation order and overflow semantics. IR versioned and immutable per snapshot.
4. Construct dependency/mapping graph: classify each symbol `direct`, `adapter`, `manual`, `blocked`, `excluded` with reason; map well-known APIs to exact versioned Scatto signatures; propose module split for cycles; identify external service contracts. Inventory test coverage. Plan DAG order leaf pure functions first, boundary adapters next, integration last. Do not convert an entire repo in one prompt.
5. Deterministic AST-to-AST rules for safe subset; emit source map source span -> generated span and rule ID; format with Scatto formatter. A rule requires preconditions and source/target equivalence fixtures. If semantics differ, emit explicit adapter or migration issue. No textual heuristics alone. Preserve documentation/comments when meaningful. Source remains read-only. Missing dependency becomes blocked; no invented package/API.
6. Assisted pass consumes only unresolved symbol IR, exact available target APIs, relevant tests and diagnostics, allowed effects and approved context. Model outputs patch + assumptions + gaps; apply to staging only if revision matches and compiler validates; max 3 repair attempts per symbol by default, then manual issue. Never remove/disable tests, widen permission, loosen type, invent dependency, substitute constant response, or silently change error handling to make check pass. Model provider configurable, local model preferred when confidentiality required; no upload by default. No dependence on one provider. Log model identifier, prompt hash, tokens, patch hash, decision; redact source/secrets in logs. Human review before promoting assisted patches.
7. Verify: baseline original test suite, captured behavior, generated target test suite, differential fixtures, wire format comparison, error cases and performance. Same inputs and controlled clock/random/network responses. Compare stdout/stderr (specified normalization), exit, structured outputs, side effects and ordering. Never replay live destructive operations. Non-deterministic order compared only if contract explicitly permits. Test failure is a migration failure, not a reason to rewrite expected outputs. No coverage of an important behavior -> mark unverified. Report compile success separately from functional equivalence. Full suite and manual review before switch.
8. Incremental adoption: run old/new side-by-side on synthetic or approved read-only traffic; compare results without double-writing. Keep old as fallback until reviewed cutover; versioned schema/API boundaries, explicit rollback. Do not auto-deploy or replace original repo.

## Artifact structure

```text
migration/
  manifest.json          # source/target/tool versions and hashes
  inventory.json         # modules, dependencies, licenses, tests
  graph.json             # dependency mapping
  plan.json              # deterministic ordered steps + statuses
  ir/                    # normalized typed source IR per module
  maps/                  # source maps and rule provenance
  patches/               # proposed changes, review state
  fixtures/              # sanitized input and expected baseline
  reports/               # compiler, tests, equivalence, unresolved gaps
  review.md              # human decisions and rollback checklist
```

Report schema in `schemas/rewrite-report.schema.json`. Progress counts symbols, not lines; status `unscanned`, `planned`, `converted`, `compile_passed`, `verified`, `manual`, `blocked`, `excluded`; `verified` requires evidence IDs, may be invalidated by revision. Reports state original tests not run/unavailable vs failed separately. No “100% translated” based on file creation. Mapping recipes and golden examples in 18. Migrate std API mapping data separate from compiler, versioned by source library and target std/package version. Rule registry fields `id`, source language/version range, source signature, target signature, preconditions, semantic notes, required adapters, fixtures, known limitations. Only supported version matched; unknown versions require review.
