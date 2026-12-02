# ADR 0111: offline local Go workspace imports

Status: ACCEPTED; owner-approved on 2026-12-02.

Date: 2026-12-01

## Context

M5.3 currently resolves standard-library imports and recursive source imports
inside one Go module. Cross-module imports are blocked even when a repository
contains several local modules selected by a `go.work` file. D127/D128 prohibit
network access, `go list`, loading the external module graph, and executing
source generators or build hooks. A narrowly bounded workspace resolver could
analyze local modules without enabling external dependencies or build variants.

## Proposal

Allow `scatto-go-importer scan --root DIR` to treat `DIR` as a workspace root
when it contains a regular non-symlink `go.work` file. Preserve current single-
module behavior when the root has `go.mod` and no `go.work`.

The protocol-2 workspace subset accepts only `go`, `toolchain` and `use`
directives. `use` paths must be relative, normalized, non-symlink directories
inside the canonical source root. Each selected directory must contain exactly
one parseable `go.mod`; each module path must be nonempty and unique. Duplicate
uses, paths escaping the root, nested ambiguity and malformed directives fail
closed with a bounded scan diagnostic. `replace`, `exclude`, `godebug`, tool
directives and unknown workspace directives block workspace type resolution;
the importer never interprets them partially. The `go` language version must
not exceed the selected local Go toolchain; a `toolchain` directive must match
the selected toolchain or the workspace is blocked. Scatto never downloads or
switches toolchains automatically.

For `go/types` resolution, a cross-module import is allowed only when it maps
unambiguously to a package in one of the `use` modules declared by that exact
workspace file. Same-module imports and selected standard-library imports keep
their existing behavior. Imports outside the workspace remain blocked as
`external_module_requires_resolution`. Workspace modules not selected by
`use`, missing/ambiguous package directories, cycles, build variants,
generated code, cgo/unsafe and native files retain explicit block reasons. A
cross-module import must also name a module in the importing module's `require`
directives. `replace` and `exclude` directives in selected modules are blocked.
Go `internal` package visibility is preserved; workspace membership does not
grant access to another module's internal subtree.

The importer reads and hashes `go.work` as part of the existing source
snapshot, records it in the existing special-file inventory, and derives the
selected module set deterministically from the file. The manifest/IR schemas
remain structurally unchanged; cross-module `depends_on` edges use the
existing canonical import paths and `conversion_order`. No network, `go list`,
generator, build hook, package download or target project execution is added.

## Alternatives considered

- Resolve arbitrary `go.mod` dependencies from a module cache: deferred
  because it requires version-selection, replacement, checksum and cache
  provenance semantics beyond this local-workspace slice.
- Infer local module membership merely because another `go.mod` exists below
  the root: rejected because the source project may not select that module in
  its workspace.
- Run `go list` to discover workspace/package selection: rejected by D127's
  no-package-loader execution boundary.
- Permit `replace` or `exclude` in this slice: rejected because those
  directives alter module identity and package selection; they require an
  explicit resolver contract.

## Implementation evidence

Implemented in importer protocol 2 without changing the manifest, inventory
or migration IR schema. Importer tests cover local selected-module resolution,
dependency order, undeclared and external imports, `internal` visibility,
unselected modules, cycles, unsupported directives, missing/duplicate/nested
modules, traversal, symlinks, malformed versions and `replace`/`exclude`.
The CLI integration test validates manifest, inventory, IR, plan, report,
conversion and verification schemas; confirms `scan`, `plan`, `report`,
`convert` and `verify`; checks a GO-012 identity candidate in one workspace
module with a local imported dependency; and verifies that editing `go.work`
changes the source snapshot hash.

Verified on macOS arm64 with Go 1.26.1 and SSD-backed Go caches:

```text
GOCACHE=/Volumes/SSD/Codex/scatto/.go-cache GOMODCACHE=/Volumes/SSD/Codex/scatto/.go-mod-cache GOTOOLCHAIN=local GOPROXY=off GOSUMDB=off go test -count=1 ./...
pass

GOCACHE=/Volumes/SSD/Codex/scatto/.go-cache GOMODCACHE=/Volumes/SSD/Codex/scatto/.go-mod-cache GOTOOLCHAIN=local GOPROXY=off GOSUMDB=off go vet ./...
pass

./scripts/cargo test --locked --offline -p scatto-cli --test cli go_workspace_scan_resolves_selected_local_modules_offline -- --exact
1 passed
```

Linux verification used the official Go 1.26.1 `linux-amd64` archive with
SHA-256
`031f088e5d955bab8657ede27ad4e3bc5b7c1ba281f05f245bcc304f327c987a`, mounted
read-only into the existing OrbStack image
`scatto/m43c-linux:rust-1.97.1`. A clean source archive, caches and test target
stayed on SSD.

```text
cd tools/scatto-go-importer && go test -count=1 ./...
pass

cd tools/scatto-go-importer && go vet ./...
pass

cargo fmt --all -- --check
pass

cargo build --locked --offline -p scatto-http-server-adapter --release
pass

SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE=/workspace/scatto/target/release/libscatto_http_server_adapter.a cargo test --locked --offline --workspace --all-targets
78 test binaries; 1123 passed, 0 failed, 34 ignored

cargo clippy --locked --offline --workspace --all-targets -- -D warnings
pass
```

The full `scatto-cli --all-targets` suite and CLI Clippy pass. The full
workspace `--all-targets` suite passes on macOS and Linux x86_64 when the
optional HTTP server archive is built and selected through
`SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE`. On Linux OrbStack at `b32c75c`, the full
workspace reports 1123 passed, 0 failed and 34 ignored across 78 test
binaries; full-workspace Clippy with `-D warnings`, formatter and Go importer
tests/vet also pass. External modules, network access, generators and build
hooks remain blocked; no runtime, ABI or Scatto syntax changes were introduced.

Test-only commit `c584517` extends the workspace integration through `verify`
for a GO-012 candidate in `app` that has an import edge to `shared`. The exact
CLI integration test passes on both macOS arm64 and Linux x86_64; the Linux
targeted run was performed against `main@c584517` after the full-workspace run.

## Impacted specifications

`docs/00-decisions.md`, `docs/08-rewrite.md`, `docs/12-roadmap.md`,
`schemas/extensions/README.md` and `STATUS.md`.
