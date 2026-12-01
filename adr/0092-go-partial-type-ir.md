# ADR 0092: bounded Go type facts and preview rule

Status: ACCEPTED at the owner's direction on 2026-12-01 for the bounded
protocol-2 type-facts and GO-008 through GO-012 subset. Broader Go package
resolution, ownership/effect modelling and differential equivalence remain
open.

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
`go/types` only on packages whose imports are standard-library paths under
the selected toolchain's `GOROOT/src` or source packages inside the same Go
module. Packages must have no parse errors, build constraints,
platform-specific filenames, generated files, cgo/unsafe usage or native
source/object files. Standard imports delegate to `go/importer.Default`, which
reads installed compiler export data; Go documents this importer for simple
standard-library cases, while module-aware loading remains deferred. Same-
module imports are resolved recursively from the scanned source; cycles are
blocked. Cross-module and third-party imports are blocked. `scatto` clears the
helper environment, disables `GOPROXY`/`GOSUMDB`, and passes through only an
explicitly set `GOCACHE`; missing export data leaves a package blocked. The
importer does not invoke `go list`, load the target module graph, access the
network or execute source. Successful checks record Go types, constant values,
symbol identities and source byte spans. Test files remain inventoried but do
not participate in package type-checking.

The deterministic rewrite rules are GO-008, GO-009, GO-010 and GO-011 from
`docs/18-rewrite-recipes.md`. GO-008 accepts an exported or private, non-method
function with one `int64` parameter, one `bool` result and a body consisting of one return
of a parameter-to-integer-literal comparison. The preview maps `int64` to
Scatto `Int`, `bool` to `Bool`, and exported names to snake case. It rejects
name collisions, comments, generic functions, arithmetic, multiple statements,
non-decimal/non-Int64 literals, and every other near miss. Comparisons do not
overflow, but the snippet is still only a candidate. The deterministic
`convert` slice may write this exact GO-008 candidate into a new Scatto
staging project after rechecking the source snapshot and type-checking the
output library. It never writes into the source project, and the conversion
report leaves behavior equivalence explicitly unverified. GO-009 accepts one
through four built-in Bool parameters and a return expression composed only
from those
parameters, parentheses, unary `!` and binary `&&`, `||`, `==` or `!=`. The
expression tree is limited to depth 64; calls, literals, extra statements,
comments, methods and target-name collisions remain manual. The importer
parenthesizes every binary node to preserve the Go AST grouping under Scatto's
distinct operator precedence. The supported operators preserve left-to-right
short-circuit behavior, and no candidate expression contains calls or effects.
GO-010 accepts exactly two built-in `int64` parameters, one `bool` result and
one returned comparison between the parameters using `<`, `<=`, `>`, `>=`,
`==` or `!=`. No arithmetic occurs, so the comparison preserves signed
ordering and equality without encountering Go's wrapping integer arithmetic.
Calls, literals, aliases, comments, extra statements and other expressions
remain manual.
GO-011 accepts zero-parameter, non-method, non-generic functions with one
built-in `bool` result and a single return of the predeclared `true` or `false`
constant. It rejects shadowed identifiers, comments, extra statements,
parameters and calls; conversion emits the matching Bool literal.
GO-012 accepts one explicitly declared built-in `int64` parameter and result
and returns the same parameter object. Aliases, named results, arithmetic,
calls, methods, generics, comments and extra statements remain manual. The
identity mapping preserves the complete signed domain to Scatto `Int`.

Each package IR record includes its canonical import path and same-module
`depends_on` edges. `conversion_order` is a deterministic topological ordering
of resolved packages, with dependencies before their importers and lexical
order breaking ties. Blocked packages and cycles are omitted. The order is a
planning hint only; it does not apply rewrites. Protocol-2 responses report
resolved/blocked package counts and candidate counts. The importer handshake
remains an explicit version/protocol check.
No Scatto syntax, runtime ABI or consumer build dependency changes.

## Alternatives

- Running `go list`, loading the module graph or invoking generators would
  expand the execution/network boundary and is deferred.
- Treating syntax-only declarations as typed would misclassify shadowed
  predeclared types and invalid packages.
- Applying a candidate to the original repository would confuse a rule
  preview with equivalence verification and could overwrite user work. The
  implementation therefore writes only to a new library directory.

## Consequences

- Packages with imports or platform/build variants remain blocked until a
  separately bounded resolver can reproduce their selected Go environment.
- The IR is intentionally partial: it does not model ownership, effects,
  control-flow equivalence, dependency APIs or wire-format behavior.
- GO-008/GO-009/GO-010/GO-011/GO-012 do not establish differential equivalence. GO-001 overflow,
  `(T,error)`, pointers, aggregates and all other recipes remain manual or
  blocked.
- M5.3 remains in progress; only the narrow GO-008/GO-009/GO-010/GO-011/GO-012 conversion rules are implemented.
  The broader conversion pipeline and differential verification remain open.
  ADR 0095 adds only finite GO-008/GO-009/GO-010/GO-011/GO-012 fixture evidence; universal
  equivalence and source-project test execution remain open.

## Verification

Go tests cover the GO-008 through GO-012 golden snippets, overflow-sensitive
arithmetic and GO-012 near-misses remaining manual, imports/build constraints
and shadowed builtin types being blocked. Rust tests type-check the generated
library, validate snapshot
freshness, and ensure the conversion report cannot claim equivalence. The
conversion command does not execute the Go source or generated program.
`STATUS.md` records exact commands and outcomes. The importer suite, targeted
conversion/verification CLI tests and integration smoke passed on macOS arm64;
they do not establish equivalence beyond the listed fixtures.

References: [Go importer](https://pkg.go.dev/go/importer#Default),
[Go type checker](https://pkg.go.dev/go/types#Config).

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
