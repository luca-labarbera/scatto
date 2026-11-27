# M2 feature gates

Status: M2.1 implementation verified 2026-11-27; the matrix remains provisional
under ADR 0010 pending owner review.

| Construct | M2.1 lexes/parses | M2.1 availability | Later gate |
|---|---:|---:|---|
| `Unit`, `Bool`, `I8`-`I64`, `U8`-`U64` | yes | yes | - |
| `F32`, `F64` | yes | yes | - |
| `Int`, `Float` aliases | yes | yes, canonical `I64`/`F64` | - |
| Tuple type/value with 2+ elements | yes | yes | - |
| Nominal struct declaration/construction/field read | yes | yes | - |
| Nominal enum declaration/variant/pattern | yes | yes | - |
| `Option<T>` and `T?` type sugar | yes | yes | - |
| `Result<T,E>` | yes | yes | - |
| Exhaustive `match` | yes | yes | - |
| Postfix `?` | yes | yes | - |
| User generic declarations/calls | yes | E0003 | M2.2 |
| Type aliases/constants | yes | E0003 | later |
| `String`, `Bytes`, `Array`, `Map` | yes | E0003 | M3 |
| Struct patterns and match guards | no grammar | not claimed | later ADR |
| Distinct, refinement, `where` | yes | E0003 | M5 |
| Managed references and allocation | no grammar | not claimed | M3 |

`Int` and `Float` are aliases, not distinct types. All other spellings and
diagnostic semantics are defined by ADR 0010. Amending this matrix requires a
new ADR, grammar review, fixtures and `STATUS.md` evidence.
