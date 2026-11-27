# ADR 0015: checked numeric helpers and the NumericError prelude

Status: PROVISIONAL. Owner review is required before these helpers are called
stable or the prelude representation becomes a compatibility guarantee.

## Context

`docs/17-library-api.md` defines five M2 numeric helpers:

```text
std.num.checked_add(a: Int, b: Int) -> Result<Int, NumericError>
std.num.checked_sub(a: Int, b: Int) -> Result<Int, NumericError>
std.num.checked_mul(a: Int, b: Int) -> Result<Int, NumericError>
std.num.checked_div(a: Int, b: Int) -> Result<Int, NumericError>
std.num.to_i32(n: Int) -> Result<I32, NumericError>
```

The base language already has trapping checked arithmetic for the `+`, `-`,
`*`, `/` and `%` operators. `NumericError` is listed as a prelude enum with
the minimum variants `Overflow`, `DivisionByZero`, `OutOfRange` and
`NotIntegral`. The source grammar has no declaration-injection mechanism, and
the checker must know the return type before it can resolve calls.

Representing these results as types interned only during a function-body check
would make signatures order-dependent. Creating a synthetic source module
would also change module identity and public APIs. Both choices conflict with
the existing rule that `Option` and `Result` are closed built-in algebraic
types.

## Decision

### Type representation

- `NumericError` is a fixed built-in algebraic type, alongside `Option` and
  `Result`. It has four nullary variants in this stable order:
  `Overflow`, `DivisionByZero`, `OutOfRange`, `NotIntegral`.
- The two documented return types are fixed built-in types:
  `Result<Int, NumericError>` and `Result<I32, NumericError>`.
- The type table installs those identities before source analysis. The normal
  `Result` constructor interns to the same identity, so user-written matches
  and explicit type annotations remain canonical.
- `NumericError` is an ordinary aggregate for layout, equality, matching and
  value semantics. Its native representation is the same four-byte tag used
  by other built-in tagged values.

### Builtin and lowering boundary

- `std.num` is a compiler-provided builtin module. Its five functions have no
  effects and do not accept explicit type arguments.
- The checker uses the exact documented signatures. There are no implicit
  numeric conversions.
- Calls lower to explicit `CheckedNumeric` MIR operations rather than reusing
  the trapping operators. The MIR verifier checks operand count, operand
  types and the exact result type.
- Native code writes a `Result` value into the existing aggregate layout. It
  does not call a new runtime function and does not introduce a separate ABI.

### Error mapping

| Case | `NumericError` |
|---|---|
| add, subtract or multiply overflow | `Overflow` |
| division by zero | `DivisionByZero` |
| `Int::MIN / -1` | `Overflow` |
| `Int` outside the `I32` range | `OutOfRange` |
| integer-to-integer conversion | never `NotIntegral` |

`NotIntegral` remains reserved for a later documented float-to-integer
conversion. Raw operators keep their existing trap behavior; the helpers
never trap for these recoverable numerical errors.

## Alternatives

- Add `NumericError` as a source declaration in every package: rejected
  because it would duplicate a prelude item or silently inject source.
- Intern the result types lazily during checking: rejected because builtin
  signature lookup would depend on prior analysis and could produce duplicate
  identities.
- Reuse the trapping runtime arithmetic functions: rejected because they
  terminate the process instead of returning the documented `Result`.
- Add a packed-result runtime ABI: rejected because the existing aggregate
  construction and call ABI already represent tagged values without a new
  native contract.

## Consequences

`std.num` becomes usable in checked source without syntax changes. Generated
programs gain recoverable overflow and conversion errors, while raw operators
retain their faster fail-fast contract. The fixed prelude types extend the
type-table invariants and must remain stable if the compiler later adds
another builtin enum.

## Tests and migration

- HIR tests cover import resolution, duplicate imports and exact builtin
  signatures.
- Checker tests cover return types, constructor and match exhaustiveness,
  invalid operand types and `?` propagation.
- MIR tests cover verified operand/result types and rejection of malformed
  operations.
- Native conformance tests cover success, overflow, division by zero,
  `Int::MIN / -1`, `to_i32` bounds and source output.
- No source migration is required.

## Impacted specifications

- `docs/17-library-api.md` and `docs/09-stdlib.md`: implementation status
  changes only; signatures remain unchanged.
- `docs/12-roadmap.md` and `docs/19-implementation-plan.md`: M2.5 completion
  evidence.
- `docs/00-decisions.md`: provisional D047.
- `STATUS.md`: measured test and native evidence.
