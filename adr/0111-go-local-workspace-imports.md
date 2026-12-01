# ADR 0111: offline local Go workspace imports

Status: PROPOSED; owner approval required before implementation.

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
generated code, cgo/unsafe and native files retain explicit block reasons.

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

## Tests and verification required

Cover single-module compatibility; workspace roots with one and multiple
selected modules; dependency-first cross-module edges; unused nested modules;
missing, duplicate and ambiguous module paths; malformed/absolute/traversing/
symlinked `use` paths; unsupported directives; unresolved external imports;
cycles; workspace-file snapshot tampering; and unchanged no-network/no-hook
behavior. Validate the existing manifest, inventory, migration IR, plan and
report schemas against the resulting artifacts. Run importer tests, targeted
CLI scan/plan/report/convert tests, formatter, workspace tests and Clippy.

## Impacted specifications

`docs/00-decisions.md`, `docs/08-rewrite.md`, `docs/12-roadmap.md`,
`schemas/extensions/README.md` and `STATUS.md`.
