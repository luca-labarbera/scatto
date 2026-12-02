# Rewrite mapping recipes and golden tests

Each rule is valid only when source type facts and behavioral preconditions hold. Report mismatch otherwise. Stage Go first, strict TS next, Rust next, Python and C# later. Rules in this document are design candidates; implement/test one rule at a time.

| ID | Source pattern | Scatto target | Preconditions / semantic risk |
|---|---|---|---|
| GO-001 | `func add(a,b int64) int64` | `fn add(a: Int,b: Int) -> Int` | Go signed overflow wraps; prove bounded or explicit equivalent wrapping helper (not available core) |
| GO-002 | One direct `int64` validation guard returning `(int64,error)` | `Result<Int, FunctionError>` | D156/ADR 0118 accepts one built-in `int64` parameter, one unnamed `(int64,error)` result, one direct comparison with a decimal `int64` literal, a zero-plus-unexported immutable package-level `errors.New` sentinel arm, and a final parameter-plus-`nil` success return. The target emits a closed enum with the sentinel tag and message. Dynamic, wrapped, typed-nil, reassigned or multiply-used sentinels, partial values, calls and other control flow remain manual; error-result M5.4 verification is not implemented yet, so GO-002 stays equivalence-unverified. |
| GO-003 | pointer optional | `Option<T>` | only if no pointer identity, alias mutation, nil/interface distinction; otherwise blocked |
| GO-004 | struct | nominal struct | exported field mapping, tags and wire schema preserved; zero-value initialization explicit |
| GO-005 | slice/map | Array/Map | Go alias mutation, nil vs empty, map iteration, key semantics differ; prove unobserved or adapt |
| GO-006 | `defer f.Close()` | `using` | LIFO, close error handling, function-scope vs block-scope must match; no recover semantics |
| GO-007 | goroutine/channel/select | scoped Task/worker | not direct mapping, shared memory/select semantics and detached work require review |
| GO-008 | pure `func IsAdult(age int64) bool { return age >= 18 }` | pure comparison function | exact resolved `int64`/`bool` signature, one parameter-to-decimal-integer comparison, no imported calls/build variants/comments/extra statements/target-name collision; may be staged by deterministic convert, but equivalence stays unverified until differential fixtures pass |
| GO-009 | pure Bool identity/negation or a composed expression such as `return (a && b) || !(c || d)` | pure Bool predicate | exact resolved `bool` signature with one to four parameters and one return; AST contains only those parameter identifiers, parentheses, unary `!`, and binary `&&`, `||`, `==`, `!=` to depth 64; calls, literals, comments, methods, generics, extra statements and target collisions stay manual; deterministic staging, equivalence unverified |
| GO-010 | pure `func Before(a, b int64) bool { return a < b }` | pure integer comparison | exactly two built-in `int64` parameters and one `bool` result; one return comparing those parameters with `<`, `<=`, `>`, `>=`, `==` or `!=`; no arithmetic, calls, literals, aliases, comments, methods, generics or extra statements; deterministically staged with equivalence unverified |
| GO-011 | pure `func AlwaysReady() bool { return true }` or `func NeverReady() bool { return false }` | constant Bool predicate | zero parameters, one built-in `bool` result and one return of the predeclared Bool literal; no comments, local statements, calls, methods, generics or target collisions; deterministically staged, universal equivalence unverified |
| GO-012 | pure `func Identity(value int64) int64 { return value }` | identity function | exactly one built-in `int64` parameter and result; one return of the same parameter object; no aliases, comments, methods, generics, extra statements or calls; no arithmetic or overflow; deterministically staged and fixture-tested at signed boundaries, universal equivalence unverified |
| GO-013 | pure `func Limit() int64 { return 64 }` | constant `Int` function | exact resolved built-in `int64` result, zero parameters, one return of a decimal literal or unary-minus decimal literal, representable as signed 64-bit; no named constants, arithmetic, conversions, calls, comments, methods, generics, extra statements or target collisions; deterministically staged and checked with a zero-input Int fixture, universal equivalence unverified |
| TS-001 | strict `T | undefined` or `T | null` | Option<T> | distinguish both when source observes them; absent object key vs explicit null preserved |
| TS-002 | discriminated union | nominal enum | preserve wire tag and payload mapping, structural assignability differs |
| TS-003 | `number` | Float | JS number IEEE; choose Int only with proven integer/range constraints and overflow semantics |
| TS-004 | Promise/async | Task<Result<T,E>> | JS eager Promise vs lazy task, thrown rejection and concurrency ordering; adapt or block |
| TS-005 | `any`, dynamic prototype/reflection, `eval` | blocked | never emit hidden Any or guessed type |
| RS-001 | Rust `Option`/`Result` | corresponding enum | preserve error conversion/From explicitly; no unwrap default |
| RS-002 | struct/enum | nominal data | lifetime/borrow/Drop/unsafe may affect behavior; no layout assumption |
| RS-003 | `Vec<T>` / `HashMap` | Array/Map | mutable alias/iteration/hash semantics reviewed, explicit reassign after update |
| RS-004 | borrowed lifetime | ordinary value or affine bridge | only if borrowing unobservable and resource contract safe; not erase blindly |
| RS-005 | macros, unsafe, proc macro, cfg | manual/blocked | resolved expansion and target provenance required; do not execute build scripts implicitly |
| PY-001 | typed dataclass | struct | default factory, dynamic attributes, validation and mutability examined |
| PY-002 | Python int | Int | arbitrary precision differs; prove 64-bit bounds or blocked until big integer package |
| PY-003 | exceptions, generator, monkey patch | manual/blocked | explicit Result and state machine only after behavior fixtures |
| CS-001 | record/enum | struct/enum | equality, nullable reference, flags, discriminant/wire semantics reviewed |
| CS-002 | `Task<T>`, `using` | Task / affine using | cancellation, disposal, exception and execution timing differ |
| CS-003 | dynamic/reflection/LINQ provider | manual/blocked | not direct AST substitution |

## Golden example: pure Go

Source `func IsAdult(age int64) bool { return age >= 18 }` -> `pub fn is_adult(age: Int) -> Bool { return age >= 18 }` (name mapping recorded). Cases -1, 0, 17, 18, 19, min/max int64. Compare booleans. No arithmetic overflow issue. Original and target compile and run independent harnesses. If original environment unavailable report unverified.

Example Go `func Add(a,b int64) int64 { return a+b }` is NOT equivalent to checked Scatto addition over full domain. Golden case max int64 + 1 wraps in Go but traps in Scatto. Rule must block unless explicit wrapping API or precondition validated and approved; never alter tests to hide difference.

TS discriminated union `{kind:'ok', value:number} | {kind:'error', message:string}` may map to enum Outcome { Ok(Float), Error(String) }; serialization adapter preserves exact object shape, property names and JS number behavior. Test zero, -0, NaN handling at serialization boundary, missing fields, unknown tag. If JS property access semantics observable, don't claim equivalence.

Rust file handle conversion: `Drop` may perform custom behavior; `using` only equivalent if cleanup order and error behavior match. Test normal exit, early return, failed operation, explicit finish, trap limitation. Native adapter if no pure equivalent; document source license and prebuilt archive.

## Migration quality gate

For each rule, positive fixture, negative near-miss, edge cases, preserved source ranges and target compiler test. `scatto rewrite verify` exercises finite boundary/truth-table fixtures for GO-008/009/010/011/012/013 candidates and accepts optional typed Bool/Int64 case inputs through `--fixtures`; all execution still requires `--approve-execution`. GO-013 contributes one zero-input expected-Int case per candidate. GO-002 error-result fixture comparison is a separate open gate; conversion remains equivalence-unverified until its tagged error output is observed. It does not run the source project suite or claim universal equivalence. Report converted/fixture-passed/blocked symbols, original suite availability and coverage. Reviewers approve changed public API, wire format, timing, errors, permission or performance; otherwise preserve behavior. Avoid fake equivalence scores; tests provide evidence only for tested inputs. Never auto-deploy migrated code.
