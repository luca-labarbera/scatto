# ADR 0092: bounded Go type facts and preview rule

Status: PROPOSED; protocol-2 implementation is staged pending owner review.

Date: 2026-12-01

## Context

The protocol-1 Go importer records syntax but cannot decide whether a parsed
declaration has the type semantics expected by a rewrite rule. M5.3 needs a
typed migration IR and explicit blocked gaps, while preserving the no-source-
execution boundary. Full module/package resolution would require a separately
reviewed dependency and build-variant policy.

## Decision

Protocol 2 keeps the protocol-1 manifest and syntax inventory and adds
`migration-ir.json`, validated by
`schemas/extensions/go-importer-migration-ir.schema.json`. The importer uses
`go/types` only on a package with no imports, no parse errors, no build
constraints, no platform-specific filename, no generated file, no cgo/unsafe
usage and no native source/object files. `types.Config` receives no importer,
so dependency resolution, module loading, network access and package execution
are impossible. Every other package is marked blocked with stable reasons;
symbols in it carry the same block status. Successful package checks record
the Go toolchain version, resolved declared types, constant values, symbol
identity and source byte spans. Test files remain inventoried but do not
participate in package type-checking.

The only deterministic preview rule is GO-008 from
`docs/18-rewrite-recipes.md`: an exported or private, non-method function with
one `int64` parameter, one `bool` result and a body consisting of one return
of a parameter-to-integer-literal comparison. The preview maps `int64` to
Scatto `Int`, `bool` to `Bool`, and exported names to snake case. It rejects
name collisions, comments, generic functions, arithmetic, multiple statements,
non-decimal/non-Int64 literals, and every other near miss. Comparisons do not
overflow, but the snippet is still only a candidate: it is recorded in IR,
never written into converted source, and never described as verified.

Protocol-2 responses report resolved/blocked package counts and candidate
counts. The importer handshake remains an explicit version/protocol check.
No Scatto syntax, runtime ABI or consumer build dependency changes.

## Alternatives

- Running `go list`, loading the module graph or invoking generators would
  expand the execution/network boundary and is deferred.
- Treating syntax-only declarations as typed would misclassify shadowed
  predeclared types and invalid packages.
- Automatically applying the candidate would confuse a rule preview with
  equivalence verification and could overwrite user work.

## Consequences

- Packages with imports or platform/build variants remain blocked until a
  separately bounded resolver can reproduce their selected Go environment.
- The IR is intentionally partial: it does not model ownership, effects,
  control-flow equivalence, dependency APIs or wire-format behavior.
- GO-008 does not establish differential equivalence. GO-001 overflow,
  `(T,error)`, pointers, aggregates and all other recipes remain manual or
  blocked.
- M5.3 remains in progress; the conversion command and verification pipeline
  are not implemented.

## Verification

Go tests cover the GO-008 golden snippet, overflow-sensitive arithmetic
remaining manual, imports/build constraints and shadowed builtin types being
blocked. Rust CLI tests validate protocol-2 summaries and the migration-IR
schema. Native Scatto code is not generated or executed by this slice.
`STATUS.md` records exact commands and outcomes.

## Migration

Protocol 1 consumers keep their manifest/inventory contracts. Protocol 2
requires the new `migration-ir.json` artifact and adds package/candidate
counts to the scan summary. The manifest and syntax-inventory artifact
schemas remain version 1; the scan-summary schema advances to version 2.

## Impacted specifications

- `docs/08-rewrite.md`
- `docs/12-roadmap.md`
- `docs/18-rewrite-recipes.md`
- `docs/00-decisions.md`
- `STATUS.md`
