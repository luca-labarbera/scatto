# ADR 0005: M1 HIR and name resolution

Status: PROVISIONAL. Required to unblock M1.2; owner review is required before
the 0.1 release.

## Context

The language specification requires declaration collection, explicit imports,
module-local visibility, acyclicity, forward function resolution and lexical
scopes. It does not specify the HIR ownership boundary, how a source path maps
to a module identity, how the provisional `std.io` import is represented, or
which diagnostic owns each invalid-name case. M1.1 deliberately leaves `a.b`
as a path until name resolution can distinguish an import alias from a value.

## Decision

### Module identity

- Source paths are relative logical paths under `src/`, end in `.scatto`, use
  `/`, and contain no empty, `.` or `..` segment.
- `src/main.scatto` maps to module `main`; `src/foo/bar.scatto` maps to
  `foo.bar`. A `mod.scatto` special case is not introduced.
- Module and function IDs are local numeric IDs scoped to one analysis result.
  They are not persistent across source renames or process runs.
- Analysis accepts logical source snapshots, not filesystem access. VFS and
  build orchestration remain outside `scatto-hir`.

### HIR boundary

- A new `scatto-hir` crate owns declaration collection, module resolution,
  function signatures, lexical scopes and the first HIR expression/statement
  model.
- HIR is produced only from a module whose lexer/parser diagnostics are empty.
  Syntax diagnostics are propagated unchanged and the invalid module exposes
  no declarations. Later phases must not infer semantics from an invalid CST.
- HIR nodes retain exact `Span`s for definitions, references and statements.
- Resolved references use local IDs. Unresolved or staged constructs remain
  explicit invalid HIR nodes and keep the analysis non-successful; they do not
  become fabricated locals or functions.
- `Analysis::diagnostic_report(revision)` converts the deterministic HIR
  diagnostics to the existing schema-v1 report without pretending the
  analysis succeeded.

### Imports and visibility

- Import aliases bind one module name. Without `as`, the alias is the last
  module-path segment.
- Imports are resolved by exact module path against the analysis module table.
  The only built-in module in M1.2 is `std.io`.
- A missing source module is E1001 at the import path. A failed import keeps
  its alias in a failed state to suppress duplicate follow-on diagnostics.
- Duplicate source/module identities, duplicate import aliases, and collisions
  between an import alias and a module function are E1002.
- A cross-module reference to a private function is E1003 at the reference,
  with the declaration as a related span. Calls inside the declaring module
  are not restricted.
- Import cycles, including a self-import, are E1004. Every member of a cyclic
  strongly connected component receives one E1004 at its deterministic first
  edge inside the component, and the message lists every member.

### Functions, types and built-ins

- All functions in a module are collected before bodies are resolved, so
  source order does not affect function lookup.
- Duplicate function names and duplicate parameter names are E1002.
- M1 type names resolve only to `Int`, `Bool` and `Unit`; an unknown type is
  E1001. Function signatures retain `Option<Type>` so an unresolved type is
  representable without inventing an error type that can escape to MIR.
- Effect names accepted by the M1 parser are recorded as the `Console` effect.
  Effect compatibility belongs to M1.3.
- `std.io.print_int` is the single built-in function:
  `print_int(Int) -> Unit effects [Console]`. Calls resolve to a
  `BuiltinFunction::ConsolePrintInt` target; code generation arrives in M1.5.
- Call arity, argument/result types, mutability, definite initialization and
  effect compatibility are not checked in M1.2. They remain M1.3 work.

### Paths and scopes

- A one-segment path resolves local-first, then to a module function. A module
  alias used as a value is E1001.
- A multi-segment path resolves its first segment as an import alias. Exactly
  one member segment is supported in M1. More segments are E0003 nested-member
  field access.
- If the first segment is an active local binding or local function, a
  multi-segment path is E0003 field access, matching ADR 0004.
- An unresolved first segment is E1001.
- Local bindings may reuse names used by module-level functions or imports;
  the local scope wins. This avoids inventing a module-level shadowing ban.
- Active local scopes cannot shadow each other: shadowing an outer active
  binding is E1002. Sibling scopes may reuse a name after the earlier scope
  has ended.
- Function parameters enter the function scope before the body. A `let`
  becomes visible only after its initializer. Wildcard `_` binds nothing.
- Assignment records the resolved value target; rejecting non-locals and
  immutable locals belongs to M1.3.

## Alternatives

- Keep using CST text as symbol identity: rejected because later phases need
  stable local IDs and exact resolved targets.
- Resolve imports lazily during every expression: rejected because module
  cycles, duplicate aliases and visibility must be diagnosed once and
  deterministically.
- Treat `std.io.print_int` as an unresolved external name: rejected because the
  standard signature is normative for M1 and M1.5 needs one target identity.
- Skip name resolution when any module has an error: rejected because
  independent modules and independent functions should still produce useful
  diagnostics.
- Make local bindings unable to shadow module functions: rejected as an
  undocumented semantic restriction; lexical local-first resolution is the
  smaller rule.

## Consequences

- `scatto-hir` becomes the first semantic layer above syntax and the dependency
  for M1.3 checking and M1.4 lowering.
- Invalid source modules produce syntax diagnostics and no declarations.
- HIR consumers must treat `None` signature types and invalid expression nodes
  as non-compile-ready states.
- More than one path segment after an import alias is intentionally staged;
  later record/module APIs need an ADR before extending it.

## Tests

- Forward calls, parameters, local reads, nested scopes and sibling reuse.
- Use-before-declaration, outer shadowing, duplicate functions/params/locals.
- Import aliases, public/private cross-module calls, missing modules and failed
  aliases without cascades.
- Two-module and self-import cycles with one deterministic E1004 per member.
- `std.io.print_int` resolution and signature.
- Unknown types, module aliases as values, field access and staged nested
  members with exact diagnostic spans.
- Syntax-diagnostic propagation without HIR declarations.
- Deterministic module/diagnostic ordering and `DiagnosticReport` generation.

## Migration

There are no external consumers. Changing module IDs, import semantics,
diagnostic ownership or HIR nodes requires updating this ADR, `STATUS.md`, the
implementation plan and all HIR fixtures together.

## Impacted specification sections

- `01-language.md`: module identity, imports, visibility and scope timing.
- `02-types-and-checks.md`: declaration collection and name-resolution codes.
- `03-compiler.md`: HIR boundary and module graph.
- `07-agent-engine.md`: stable analysis-local IDs and source spans.
- `11-testing-benchmarks.md`: HIR fixture and diagnostic schema.
- `12-roadmap.md`: M1.2 acceptance.
