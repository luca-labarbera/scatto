# M1 feature gates

Status: provisional implementation matrix for M1.1, governed by ADR 0004.

The parser recognizes enough syntax to diagnose staged constructs. Recognition
does not make a construct available.

| Construct | M1.1 lexes | M1.1 CST | M1 availability |
|---|---:|---:|---|
| ASCII identifiers and keywords | yes | yes | yes |
| Int decimal literal | yes | yes | yes |
| `true` / `false` | yes | yes | yes |
| `()` Unit value | yes | yes | yes |
| Float literal | yes | E0003 | M2 |
| String literal and escapes | yes | yes | yes (M3.1) |
| Line/block/doc comments | yes | trivia | yes |
| Imports and `as` aliases | yes | yes | syntax yes; resolution M1.2 |
| `pub fn`, parameters, return type | yes | yes | yes |
| Generic parameters/calls | yes | E0003 | M2.2 |
| Effect set with closed M3 names | yes | yes | yes (M3.3) |
| Unknown/user-defined effect names | yes | E0003 | No current release gate |
| `let`, `mut`, assignment | yes | yes | yes |
| `if` / `else`, `while` | yes | yes | yes |
| `break` / `continue` / `return` | yes | yes | yes |
| Qualified function calls | yes | yes | yes |
| Second call on a call result / first-class call | yes | E0003 | No (function values deferred) |
| `a.b` path versus field access | yes | PATH_EXPR | Resolution decides in M1.2 |
| Field access after a call | yes | E0003 | M2.1 |
| Unary/binary operators | yes | yes | documented M1 subset |
| Struct/enum/type/const declarations | yes | E0003 | M2.1 or later |
| Match | yes | E0003 | M2.1 |
| Record literal/field access/tuple | yes | E0003 | M2.1 |
| Postfix `?` | yes | E0003 | M2.1 |
| Holes | yes | HOLE_EXPR | M5.2 check slice; build blocked by E5001 |
| Using/resources | yes | E0003 | M3.4 |
| Async/await | yes | yes | M4.1 parser/HIR/checking/ready-task lowering |
| For, distinct | yes | E0003 | M5 |
| Refinement `where` over integer types | yes | enabled | M5.1 (ADR 0088); float/String-length predicates remain E0003 |
| Trait/impl/class/macros/null/throw/try and other reserved words | yes | E0003 | No current release gate |

M1 accepted type names were exactly `Int`, `Bool` and `Unit`, and the initial
effect set accepted only `Console`. M3.3 expands the implemented effect gate to
the closed canonical set in `05`; an explicitly empty effect set is pure.
Unknown spellings are rejected with E0003 and are never silently treated as
valid.

Amending this matrix is a language-stage change and requires updates to ADR
0004, parser fixtures and `STATUS.md`.
