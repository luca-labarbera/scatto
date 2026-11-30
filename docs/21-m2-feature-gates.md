# M2 feature gates

Status: M2.2 implementation verified 2026-11-27. The M3.1/M3.2 rows record the
later managed text and container gates; their matrices remain provisional under
ADR 0010, ADR 0011, ADR 0016 and ADR 0017 pending owner review.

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
| Generic functions/structs/enums and complete type-argument lists | yes | yes | bounded by ADR 0011 |
| Capability bounds and `where` clauses | yes | E0003 | later ADR |
| Type aliases/constants | yes | E0003 | later |
| `String`, `Bytes` | yes | M3.1 managed values and text builtins | - |
| `Array<T>`, `Map<K,V>` | yes | M3.2 managed values and container builtins | no equality or public Map iteration |
| Struct patterns and match guards | no grammar | not claimed | later ADR |
| `distinct Int`, constructor, `.value` | yes | M5.1 partial | - |
| Other distinct underlyings, generic distinct, generic aliases | yes | E0003 | later M5.1 slices |
| Integer refinement `where`, `try_from`, `RefinementError` (ADR 0088) | yes | enabled in M5.1 | float/String-length predicates remain E0003 |
| Managed references and allocation | yes | M3.1/M3.2 descriptors, roots and container payloads | tasks/threads remain later |

`Int` and `Float` are aliases, not distinct types. The M5.1 distinct slice is
nominal and layout-identical to signed 64-bit `Int`; no implicit conversion is
provided. Generic semantics and limits are defined by ADR 0011; aggregate
semantics remain defined by ADR 0010. Amending this matrix requires a new ADR,
grammar review, fixtures and `STATUS.md` evidence.
