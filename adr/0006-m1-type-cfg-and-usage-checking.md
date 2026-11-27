# ADR 0006: M1 primitive type, CFG and usage checking

Status: PROVISIONAL. Required to unblock M1.3; owner review is required before
the 0.1 release.

## Context

M1.2 resolves names and produces HIR for `Int`, `Bool`, `Unit`, scalar control
flow and the `std.io.print_int` built-in. The normative specifications require
exact typing, definite initialization, mutability, return coverage, loop
control checks, unreachable-code detection, unused-local/import errors and
effect compatibility. They do not define the intermediate checked-AST boundary,
the exact CFG treatment of constant loops, or which phase owns effect checking.
ADR 0005 assigns effect compatibility to M1.3, while the roadmap names M1.5 for
the end-to-end pure-effect rejection. Those statements are compatible only if
M1.3 owns semantic checking and M1.5 owns CLI/build integration and execution.

## Decision

### Checked-AST boundary

- A new `scatto-types` crate consumes a name-resolved `scatto_hir::Analysis`.
  It does not read source files or repeat parsing and name resolution.
- `check(&Analysis) -> CheckResult` returns either a complete checked program or
  no program. If HIR or checking reports any error, no typed AST is exposed to
  later phases.
- Checked modules/functions retain HIR function/local IDs and exact spans.
  Checked expressions and statements carry their finalized M1 type; no
  `Error`, unresolved or inferred type can escape.
- The first checked-AST implementation contains only `Unit`, `Bool` and `Int`.
  Later phases extend the type representation through a new ADR.

### Primitive typing

- Decimal integer literals default to `Int` when representable as signed 64-bit.
  An out-of-range literal is E2004 at the literal span. The single negative
  literal `-9223372036854775808` is accepted through the documented min-int
  rule.
- `+`, `-`, `*`, `/` and `%` require `Int` operands and produce `Int`.
- `<`, `<=`, `>`, and `>=` require `Int` operands and produce `Bool`.
- `==` and `!=` require both operands to have the same primitive type and
  produce `Bool`.
- `&&`, `||` and unary `!` require `Bool`. Unary `-` requires `Int`.
- Conditions require exactly `Bool`; no truthiness or coercion is introduced.
- Assignment and `let` initialization require exact type equality. A matching
  annotation is authoritative. An unannotated `let` takes its initializer's
  exact type.
- User and built-in calls validate exact arity and exact parameter types.
  Results use the declared return type.
- Using a named function or built-in module member as a first-class value is
  E0003. Only locals are value paths in M1.

### Mutation, initialization and usage

- Parameters and non-`mut` locals cannot be assignment targets; violation is
  E2008 at the assignment target.
- HIR makes a `let` visible only after its initializer, so no read of an
  uninitialized local can reach the type checker. Assignment reads its RHS
  before the write and requires the exact local type.
- A local whose name starts with `_` is explicitly ignored and exempt from
  unused checks. Other parameters and locals must be read at least once;
  assignment writes do not count as reads.
- A local import must be referenced at least once. HIR records which resolved
  alias supplied a reference so aliases to the same module remain distinct.
- An unused local or import is E2013 at its declaration/alias span.

### Structured control flow

- Every block analysis returns whether execution can fall through to the next
  statement. After `return`, `break`, `continue`, both branches of a terminating
  `if`, or a non-fall-through loop, later statements are E2015.
- `break` and `continue` outside a loop are E2016. Nested loops consume their
  own break and continue edges.
- `if` and `while` conditions must be `Bool`; failure is E2003.
- A non-`Unit` reachable fall-through path is E2012 at the function name.
- Constant `Bool` conditions use structured-flow semantics. The unreachable
  branch or body is checked for independent source validity but contributes no
  effects and its content is E2015 at its block span.
- `while false` does not fall into its body. `while true` falls through only if
  a reachable `break` targets that loop. A nonconstant loop may fall through.
- Unreachable code is still type-checked for source diagnostics but contributes
  no executable effects to its enclosing function.

### Returns and expression statements

- `return expr` in a non-`Unit` function must match the declared return type.
- `return` without a value is valid only in a `Unit` function.
- The end of a `Unit` function may fall through. The end of a non-`Unit`
  function is E2012 unless every reachable path terminates.
- An expression statement must be a Unit-returning call. Discarding any other
  expression is E2014, except `let _ = value` for ordinary M1 values.

### Effects and diagnostic ownership

- M1.3 computes the actual union of effects from executed calls and requires it
  to be a subset of the caller's declared effect upper bound.
- A missing effect is E3001 at the offending call. Calls use a callee's declared
  upper bound, not its inferred body effects, which keeps recursive and mutual
  calls finite.
- M1.5 owns end-to-end CLI `check`/`build`/`run` integration, Console emission,
  pure-effect rejection through the public command surface, and stale-artifact
  safety. It reuses this checker rather than reimplementing effect rules.
- Unused declared effects remain a non-error concern for the full M3 effect
  system; M1 does not introduce an extra warning contract.

## Diagnostic mapping

| Code | M1.3 condition |
|---|---|
| E0003 | function/builtin used as a value |
| E2001 | mismatched literal annotation, assignment, argument, operator operand or return |
| E2003 | non-Bool `if`/`while` condition |
| E2004 | out-of-range integer literal |
| E2006 | wrong call argument count |
| E2008 | assignment to immutable parameter/local |
| E2012 | reachable non-Unit fall-through |
| E2013 | unused local/parameter/import |
| E2014 | discarded non-call or non-Unit expression result |
| E2015 | unreachable statement or constant-condition branch/body |
| E2016 | `break`/`continue` outside a loop |
| E3001 | call effect absent from the caller's declared effects |

Primary ranges point at the offending expression, assignment target, loop-control
statement, declaration name or block. Type errors may include canonical expected
and actual type strings. Diagnostics are sorted with the same path/start/end/code
key used by HIR.

## Alternatives

- Check directly in `scatto-hir`: rejected because HIR is the name-resolution
  boundary and should remain usable without a successful type check.
- Mutate HIR expressions with inferred types: rejected because it makes invalid
  and compile-ready states indistinguishable.
- Treat every `while` as fall-through: rejected because it rejects sound
  non-returning loops and `while true` programs.
- Infer loop termination from arbitrary expressions: rejected; only the
  documented constant Bool evaluation is used, without symbolic execution.
- Implement effect denial only in M1.5: rejected because typed calls need a
  stable effect contract before MIR and because ADR 0005 already assigns the
  semantic check to M1.3.

## Consequences

- M1.4 receives only fully typed scalar functions when checking succeeds.
- Checked expressions have no hidden inference variables or recovery types.
- Local and import usage metadata are exposed to diagnostics without making
  successful HIR equivalent to a successful program.
- Constant-condition reachability is intentionally structural and does not
  claim general termination analysis.

## Tests

- Exact typing for literals, operators, calls, annotations, assignments and
  returns, including min-int and out-of-range literals.
- Condition, arity, immutable-assignment, missing-return and discarded-value
  diagnostics with exact spans.
- Definite initialization inherited from HIR and read/write usage distinctions.
- Unused parameters/locals/imports and `_name` exemptions; distinct aliases to
  the same module.
- Nested break/continue, `while false`, `while true` with and without break,
  after-terminator reachability and both-branch termination.
- Missing Console effect, satisfied effect upper bounds, recursive calls and
  unreachable effectful calls.
- Clean-HIR-only checked output, deterministic ordering and conformance fixtures.

## Migration

There are no external consumers. Changing the checked-AST boundary, effect
ownership or CFG reachability requires updating this ADR, `STATUS.md`, the
implementation plan and all type fixtures together.

## Impacted specification sections

- `01-language.md`: values, bindings, functions, control flow, effects.
- `02-types-and-checks.md`: typing algorithm, CFG checks and diagnostics.
- `03-compiler.md`: HIR-to-checked-AST boundary and MIR input.
- `05-effects-concurrency.md`: M1 Console upper-bound checking.
- `11-testing-benchmarks.md`: type/CFG fixture strategy.
- `12-roadmap.md`: M1.3 versus M1.5 acceptance.
