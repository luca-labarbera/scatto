# ADR 0007: M1 verified MIR, checked arithmetic and native entry

Status: PROVISIONAL. Required to unblock M1.4; owner review is required before
the 0.1 release.

## Context

The M1.3 checked AST is fully typed and free of recovery values, but no MIR,
verifier, checked arithmetic ABI or executable entry boundary exists. The
specification requires a typed CFG with explicit terminators, evaluation-order
preservation, checked arithmetic and tests that reject malformed MIR before
code generation. It leaves three implementation choices open:

1. how locals are represented while mutation and loops remain in the CFG;
2. how `&&`/`||` become explicit control flow;
3. which stable runtime trap codes and process outcome exist before M1.5 owns
   the public CLI.

The M0.2 spike proves code generation and linking but intentionally hardcodes a
42 program. G004 records the missing trap contract as an M1.4 prerequisite.

## Decision

### MIR boundary

- A new `scatto-mir` crate lowers only `scatto_types::CheckedProgram` into a
  whole-analysis scalar MIR program. It never reads CST text or performs name
  resolution/type inference again.
- Functions receive deterministic program-local IDs from the sorted checked
  modules/functions. A function retains its source/module path, name, typed
  signature, local table and explicit parameter-local IDs.
- Locals use explicit stack-slot semantics. User locals, parameters and
  compiler temporaries each have one fixed scalar type. M1 does not claim SSA
  promotion; a later optimization may promote locals after equivalence tests.
- Instruction results are SSA-like values scoped to one MIR basic block. A
  value may be used only after its definition in that same block; no value
  crosses a block edge. Cross-block state must pass through a typed local.
  This intentionally avoids an unresolved dominance format while making every
  use unambiguous.
- Every block has an explicit `Goto`, `Branch`, `Return` or `Trap` terminator.
  Fallthrough is not implicit. Block/value/function ordering is deterministic.
- Calls target user MIR functions by ID. `std.io.print_int` remains an explicit
  unsupported MIR-lowering error until M1.5; the compiler does not silently
  drop or fake the call.

### Evaluation and CFG lowering

- Statements evaluate left-to-right. Assignment evaluates its RHS, then stores
  into the target local. Function arguments evaluate left-to-right before the
  call.
- `if` and `while` become explicit branch blocks. `break` and `continue` target
  their nearest lowered loop blocks.
- `&&` and `||` lower to branch CFGs with a compiler temporary local holding
  the result. The RHS is evaluated only on the short-circuit path that permits
  it; effects and traps in the skipped path cannot execute.
- A value is block-local. If a later binary operand or call argument introduces
  another CFG region, the earlier value is explicitly stored in a typed
  temporary local and reloaded in the join block. This preserves left-to-right
  evaluation without pretending an SSA value dominates a block edge.
- A non-Unit function is accepted only if every reachable path in MIR returns.
  The M1.3 checker normally proves this first; the MIR verifier independently
  checks terminator/return shape.
- Unit has no machine payload. Unit parameters/returns are omitted from the
  native ABI signature while remaining visible in MIR types; Unit locals and
  values lower to no Cranelift value.

### Verifier

`verify(&Program)` is mandatory inside the codegen boundary and rejects:

- non-contiguous IDs, duplicate locals/functions/values, missing entry blocks,
  invalid target blocks and unreachable blocks;
- wrong operand/result/local/call/return types and wrong argument count;
- a value used before definition, across a block boundary, or defined twice;
- a local load not definitely initialized on every predecessor path;
- a missing/implicit terminator or malformed `return`/`Trap` shape.

Definite initialization uses forward may/must dataflow with intersection at
predecessors. Parameters initialize their local slots at entry.

### Checked arithmetic and traps

- M1 arithmetic is lowered to stable `scatto-runtime` helpers rather than
  unchecked machine instructions. The helpers perform checked add/sub/mul,
  division/remainder and negation. This is the normative
  "checked arithmetic helpers" representation in `04-runtime-abi.md`.
- Valid results return `i64`. Failure calls `scatto_rt_trap(u32)`, which writes
  one bounded deterministic message to stderr and exits with process code 70.
  It never unwinds into generated code.
- Stable trap codes:

| Code | Meaning | Message |
|---:|---|---|
| 0 | internal unreachable edge | `scatto trap: internal runtime failure\n` |
| 1 | integer overflow | `scatto trap: integer overflow\n` |
| 2 | division/remainder by zero | `scatto trap: integer division by zero\n` |
| 3 | `Int::MIN / -1` or `Int::MIN % -1` | `scatto trap: integer overflow\n` |

Code 0 is an internal compiler edge, not a user-visible language condition.
Unknown runtime trap codes produce the same internal failure message and exit
code. No user source catches or suppresses a trap in M1.

### Native export and entry ownership

- M1.4 does not define the public `scatto run`/process entry contract. The
  Cranelift backend accepts an optional internal `NativeExport` selecting one
  parameterless M1 function and a validated C symbol. The wrapper uses the
  platform C ABI and returns `i64` for Int, `i8` for Bool or void for Unit.
- This export exists for embedding and executable conformance tests. M1.5 owns
  language `main`, Console execution, CLI check/build/run and stale-artifact
  safety.
- Internal function symbols are deterministic `scatto_fn_<id>` names with local
  linkage. The exported symbol is explicit, unique and validated; no symbol is
  inferred from user text.
- Export symbols use ASCII `[A-Za-z_][A-Za-z0-9_]*`, are at most 255 bytes and
  cannot use the reserved `scatto_fn_` or `scatto_rt_` prefixes. The export
  wrapper is the only exported function in an M1.4 object.
- Every MIR program is verified before any object bytes are produced. Backend
  errors never emit a partial executable, and the existing atomic linker output
  rule remains in force.

### Target and code generation

- The first M1.4 target remains `aarch64-apple-darwin`; unsupported hosts are an
  explicit error.
- Cranelift default calling convention is used inside the object. Scalar Int is
  I64, Bool is normalized I8, Unit has no payload.
- Binary comparisons and equality lower inline; checked arithmetic helper
  calls preserve the same checked semantics as the language.
- Function/block/value traversal order and object emission are deterministic.

## Alternatives

- SSA-promote all locals now: rejected for M1.4 because loop joins and mutable
  locals would add a large unverified surface before the first executable
  scalar pipeline. Explicit typed local slots satisfy the documented
  intermediate representation and can be promoted later.
- Keep fixed 42-like generated entry code: rejected because it does not prove
  MIR/verifier semantics and violates the no-fake-implementation rule.
- Define the public Scatto `main` process contract here: rejected because M1.5
  owns end-to-end run/Console behavior and its contract must include effect
  denial and stale artifacts.
- Emit unchecked machine arithmetic with hidden wrapping: rejected; all M1
  integer operations are checked in debug and release.
- Use platform SIGTRAP/SIGILL without a message: rejected because diagnostics
  must be deterministic and actionable.

## Consequences

- M1.4 has a real typed MIR, independent verifier, native object emission and
  executed checked-arithmetic tests before the CLI is exposed.
- Arithmetic helper calls add runtime overhead in M1; replacing them with
  inline checked Cranelift branches requires benchmark and equivalence ADR.
- MIR values are intentionally block-local; aggregate/SSA block parameters can
  arrive with a later ADR without changing M1 scalar semantics.
- Trap process kill cannot guarantee external-effect cleanup; M1 has no
  resources and documents OS reclamation as the boundary.

## Tests

- Lowering of constants, locals, mutation, calls, if/while, break/continue and
  short-circuit boolean CFG; deterministic block/value IDs.
- Regression coverage for multiple CFG-producing operands and call arguments;
  earlier values are stable across the subsequent join block.
- Verifier rejection of wrong types, bad targets, unreachable blocks, duplicate
  definitions, cross-block uses, wrong returns/arity and uninitialized loads.
- Native execution through an external C harness that declares the exact
  I64/I8/void wrapper ABI; arithmetic, branches, loops and cross-function calls
  run in debug and release test profiles.
- Boundary values, overflow, divide-by-zero and min/-1 trap messages/exit code.
- Object determinism, unsupported target, symbol validation and the existing
  native-spike regression.

## Migration

There are no external consumers. Changing MIR shape, local representation,
runtime arithmetic helper names, trap codes or export semantics requires an ADR
update, `STATUS.md`, implementation plan, fixtures and benchmark evidence.

## Impacted specification sections

- `02-types-and-checks.md`: checked arithmetic and definite initialization.
- `03-compiler.md`: MIR shape, verifier and Cranelift lowering.
- `04-runtime-abi.md`: scalar representation and checked helpers.
- `11-testing-benchmarks.md`: malformed MIR and native trap matrix.
- `12-roadmap.md`: M1.4 acceptance and M1.5 ownership.
