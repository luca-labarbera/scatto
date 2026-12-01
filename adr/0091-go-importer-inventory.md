# ADR 0091: Go importer syntax inventory protocol

Status: ACCEPTED at the owner's direction on 2026-12-01 for the bounded,
no-execution inventory contract. ADR 0092 separately governs the protocol-2
partial type/IR extension.

Date: 2026-12-01

## Context

M5.3 begins the rewrite pipeline with an inventory that must not execute the
source project. The rewrite contract requires a real Go parser, explicit
unsupported cases, bounded input, stable source identities and an importer
that is not a mandatory compiler dependency. Running `go list`, loading
packages or invoking project build hooks would broaden the execution and
network boundary before Scatto needs semantic dependency resolution.

## Decision

The importer is a separately built `scatto-go-importer` executable using only
Go's standard library. `scatto rewrite scan SOURCE --from go --out NEW_DIR`
resolves that helper from `SCATTO_GO_IMPORTER`, beside `scatto`, or on `PATH`;
it validates a JSON version handshake before invoking it. No shell is used,
and the source path is passed as one argument.

Protocol 1 uses `go/parser`/`go/ast` and writes a manifest with
importer/module/license-file identities and a snapshot hash, plus a syntax
inventory with files, imports, top-level declarations, source byte ranges,
test/build/generated markers, go:generate directives, cgo/unsafe indicators,
native files and parse diagnostics. It does not type-check, load dependencies,
execute source, evaluate build tags or generate a migration plan. ADR 0092
proposes an additive protocol-2 partial type/IR artifact and one preview-only
rewrite rule while preserving these no-execution and fail-closed boundaries.

Input limits are 50,000 Go files, 16 MiB per inventoried file and 512 MiB
total. Symlinks and common VCS, vendor and build-output directories are not
traversed. Source and output trees must not overlap. The destination must not
already exist; completed JSON is staged before the directory is published.

## Alternatives

- A Rust-only lexical scanner would not satisfy the real-parser requirement.
- `go list`/package loading could add build-tag, module and toolchain side
  effects before a sandbox and explicit dependency policy exist.
- Embedding or automatically compiling the Go helper would make Go a hidden
  compiler/runtime dependency and complicate ordinary Scatto installation.

## Consequences

- Go migration scanning requires a separately installed helper; normal Scatto
  compilation does not.
- The protocol-1 inventory can identify syntax and risk markers, but cannot
  claim that a symbol is semantically understood or safely convertible.
- The protocol and artifact schemas can evolve independently of the Scatto
  runtime ABI; version changes require explicit compatibility handling.
- M5.3 remains in progress until broad typed semantic import, complete
  migration IR, deterministic conversion and equivalence evidence are
  implemented.

## Verification

The implementation adds Go tests for deterministic inventory output, parse
errors, generated/build/native markers, safety bounds, overlap and refusal to
overwrite. CLI tests cover language gating, helper protocol validation and
the stated execution boundary. Exact commands and results belong in
`STATUS.md`. The standard-library importer suite passes offline; the recorded
M5.3 CLI checks cover helper identity, protocol validation, language gating,
source/output boundaries and that scanning never executes source code.

## Migration

No Scatto syntax, runtime ABI or source-file format changes. The initial
protocol version is `1`; the schemas are
`schemas/extensions/go-importer-manifest.schema.json`,
`schemas/extensions/go-importer-inventory.schema.json` and
`schemas/extensions/go-importer-summary.schema.json`.

## Impacted specifications

- `docs/08-rewrite.md`
- `docs/12-roadmap.md`
- `docs/00-decisions.md`
- `STATUS.md`
