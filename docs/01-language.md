# Language specification

Normative baseline; individual features are enabled only by roadmap phase. A compiler MUST reject unsupported features with E0003 rather than interpret them differently. Examples are Scatto, not Rust. ASCII names and UTF-8 string/comment content initially. No reserved names as identifiers; keywords are case-sensitive. Module paths are lower snake_case; types and variants PascalCase by convention; compiler does not silently rename.

## Files and visibility

UTF-8 without BOM; LF or CRLF normalized for parsing, original byte spans preserved. A source file belongs to the module indicated by its relative path under `src/`: `src/foo/bar.sctt` is `foo.bar`; `src/main.sctt` is entry module. One source file per module initially. No wildcard imports or implicit re-exports. `import std.io` binds `io`; `import foo.bar as baz` binds `baz`. A qualified reference uses dots. Public declarations have `pub`; private visibility is module-local. Imports must precede other declarations. No cyclic module imports; dependency graph reports all members of cycle. Source ordering of functions/types within a module is irrelevant; all declarations are collected first. Local binding declaration order matters. No global mutable variables; constants limited to primitive compile-time literal expressions. No implicit package initialization or side effects from imports.

During `scatto test` analysis, `tests/<relative>.sctt` maps to
`tests.<relative>`. The top-level `tests` segment is reserved; production
sources under `src/tests/` are rejected. Test modules may import public
production modules, but production `check`, `build` and `run` never load test
modules.

## Values and types

| Type | Semantics |
|---|---|
| `Unit` | Single value `()` |
| `Bool` | `true`/`false`; no truthiness |
| `Int`, `I8`, `I16`, `I32`, `I64`, `U8`, `U16`, `U32`, `U64` | Fixed-width signed/unsigned two's complement; `Int` aliases `I64` |
| `Float`, `F32`, `F64` | IEEE floating point; `Float` aliases `F64` |
| `String` | Immutable valid UTF-8 bytes; equality by exact code point sequence, no normalization |
| `Bytes` | Immutable arbitrary bytes; never implicitly a String |
| `Array<T>` | Growable persistent-semantics ordered sequence; initially immutable public API, update returns new array |
| `Map<K,V>` | Immutable mapping; iteration insertion order; hash randomized but iteration stable for same insertions |
| `Option<T>` / `T?` | `Some(T)` / `None` |
| `Result<T,E>` | `Ok(T)` / `Err(E)` |
| `(A,B)` | Ordered tuple, structural type |

No arbitrary size integers initially; no implicit narrowing, widening or float conversion. No universal Object, nil, null, void, dynamic, unchecked numeric cast or uninitialized variable. Decimal integers default Int, decimal floats default Float. Literal expected type can specialize if representable; no general coercion. Negative literal is parsed unary minus with special min-int constant handling. Bool is not Int. Out-of-range literals are errors. Arithmetic on integers is checked in all profiles; overflow/divide by zero trap (E-runtime class), explicit `std.num.checked_add` etc return Result. Signed division truncates toward zero; remainder has dividend sign. Integer min / -1 traps; Float division follows IEEE; NaN unequal to itself and ordering is unordered. Explicit checked conversions return Result. Float-to-int rejects NaN, infinity, fractional or out-of-range values. IEEE semantics maintained, no fast math. No implicit truthiness or equality between differing types. Short-circuit `&&`/`||`, strict left-to-right evaluation everywhere. Assignment evaluates RHS before store. String interpolation `{expr}` within a string is later-stage and restricted to values with explicitly supported formatting; escape `{{` and `}}` for literal braces.

## Bindings and mutation

```rust
let count = 10
let mut total: Int = 0
total = total + count
```

Immutable by default; assignment only to a declared `let mut` local, same exact type. No mutable references, shared mutable field access or pointer arithmetic. Ordinary types have value semantics: assigning/passing an Array/record does not let a caller observe modifications via aliases. Implementation may share immutable heap objects and use copy-on-write only when equivalent. To modify aggregate fields use construct/update API (record update syntax not yet supported); field access is read-only. Parameters immutable. Local shadowing forbidden within a function initially, including outer scopes; sibling scopes may reuse names. `_` wildcard is not a named binding. Unused variables/imports errors, except explicitly `_name` or wildcard; public declarations exempt from unused declaration rule. `let` always initialized.

## Functions and control flow

```rust
import std.io

pub fn add(a: Int, b: Int) -> Int {
    return a + b
}
fn main() -> Unit effects [Console] {
    let answer = add(20, 22)
    io.print_int(answer)
}
```

All named functions specify parameter and return types; public functions declare type parameters and effects as applicable. No default parameters, variadic user functions, overload by arity or name. Arguments positional only. `return` with value required for non-Unit on every reachable path; `return` without value or falling off end valid only for Unit. No implicit tail expression in functions. Blocks lexical. `if` statement requires Bool and branches in braces; `else if` allowed. `while`, `break`, `continue` nearest loop only. ADR 0093 enables `for name in expression { ... }` over `Array<T>`. The iterable is evaluated once, its immutable value is retained for the loop, and elements are visited in increasing index order. The binding is immutable and visible only in the loop body. Map iteration and integer ranges remain staged. No C-style for in core. `match` is an expression with arms `pattern => expression` separated by comma; branches must unify exactly. No arbitrary guard expressions initially. Literal patterns restricted Bool, integer, String; wildcard for infinite domains. No implicit fallthrough. `if` as expression deferred; use `match` or explicit return. Expression statements only calls with Unit return; dropping a Result/Option or non-Unit result without an explicit binding is an error. `let _ = ...` discards ordinary values but not Result, resource or Task. Later `std.result.discard_with_reason` is a deliberate explicit audited escape, not a bypass for errors in core.

## Structs, enums, nominal types

```rust
pub struct User {
    pub id: Int,
    pub name: String,
    pub email: String?,
}
pub enum Role {
    Reader,
    Editor,
    Admin,
}
pub enum Message {
    Text(String),
    Quit,
}
pub type UserId = distinct Int
```

Structs nominal, fields named and initialized exactly once: `User { id: 1, name: "Ada", email: None }`; no positional initialization, default fields or implicit values. Outside module only public fields can be read/constructed; all fields must be public to construct externally. Enum variants are scoped `Role.Reader`, `Message.Text("hi")`; Option/Result constructor names in prelude. Payloads positional; no custom discriminants. Match patterns bind payloads immutably. Struct pattern support delayed; no destructors for ordinary values. Recursive types must cross an indirection (e.g. heap Array) or explicitly boxed representation later; infinitely sized value rejected. M5.1 supports `pub type UserId = distinct Int` and the same nominal form over `Bool`, fixed-width integers, `String` and `Bytes`: the constructor accepts exactly the underlying type, `.value` unwraps to it, and no implicit conversion exists. Distinct eligible values may be Map keys with the underlying hash representation. Floats, aggregate and opaque underlying types remain staged. Non-generic transparent aliases such as `type UserId = Int` or `type AccountId = Id` resolve exactly to their target and add no nominal identity or constructor; generic aliases remain staged. Fields and variants cannot be overloaded. Enum variant names unique within enum.

## Error handling and optionals

```rust
fn describe(x: Option<Int>) -> String {
    return match x {
        Some(_) => "present",
        None => "missing",
    }
}
fn twice(x: Result<Int, String>) -> Result<Int, String> {
    let n = x?
    return Ok(n * 2)
}
```

`?` postfix applies only to Result, within function returning `Result<_,E>` with identical E; evaluates operand once, unwraps Ok or returns Err from the enclosing function with resource cleanup. No automatic From conversion; explicitly map errors. `Option` is not a Result; `None` never propagates with `?`. Option access requires match or library function. No unchecked `unwrap` in safe std; `expect` may be added as explicit Trap effect only after review. Traps are unrecoverable process termination in native core; ordinary errors use Result. `return Err` is not exception unwinding. No exceptions or catch; assertions are testing/trap, not input validation.

## Collections, strings and equality

String `.len` is byte count, `std.text.char_count` counts Unicode scalar values; no indexing String directly. Byte slicing requires validation of UTF-8 boundaries and returns Result; user-visible grapheme handling optional library. Array indexing `a[i]` is NOT a core operation: use `std.array.get(a,i)` -> Option<T>; explicit checked access returns Result. Indices Int, nonnegative, bounds checked. Tuples `.0`, `.1` compile-time valid constant fields. `==`/`!=` available for primitives, String/Bytes and types composed entirely of equality-capable values; floats supported but not valid Map keys. No identity-based equality for normal objects; resources and functions never comparable. Map keys initially Bool, Int family, String, Bytes, distinct over eligible types; structural hash later. Array/Map methods are standard module functions (no invented implicit method resolution). Assignment never changes length through aliases. Array and Map iteration capture the collection once. Arrays yield elements in index order, and Maps yield `(K, V)` in insertion order. Each binding is immutable, and affine or Task-bearing elements are rejected. `for i in range(start, end)` evaluates the Int bounds once, then visits the half-open ascending interval. Equal or reversed bounds yield no items. See ADR 0197. First-class functions/closures planned: capture immutable values by value, no capture of mutable local by reference; escaping resource capture prohibited. Function type includes exact parameter/result/effect signature. No higher rank inference.

## Generics and refinement (M2+/M5.1)

`fn identity<T>(x: T) -> T { return x }`. Type args explicit when insufficient inference: `identity<Int>(1)`. Bounds only enumerated built-in capabilities (`Eq`, `Hash`, `Order`) when enabled; no arbitrary recursive trait search. See 02. M5.1 enables distinct declarations over Bool, fixed-width integers, String and Bytes, transparent aliases and refined integer types declared as `type Name = Type where predicate` (ADR 0088). Generic distinct declarations, generic aliases, String-length predicates and precision casts remain staged with E0003. Refined values use the checked `Name.try_from(value)` constructor; no unchecked conversion.

## Effects, resource, async (M3+)

`effects [Network, Clock]` appears after return type. No effect means pure once effect checker active; local mutation and hidden allocation allowed. M3.4 enables `using name = expression` for the direct `ReadFile` resource; cleanup runs on normal scope exit, early return, `break`, `continue` and the error edge of `?`, in reverse declaration order. `Result<ReadFile, FsError>` is affine: it must be propagated, exhaustively matched, returned or moved to a consuming parameter. `using` bindings may be borrowed by `std.fs.read_chunk` but cannot be moved, returned, stored or explicitly consumed. M3.5 adds canonical root checks, bounded `std.fs.read`, atomic `std.fs.write_atomic`, exact-name `std.env.get`, bounded `std.env.args` and the five documented `std.json` functions; details are in 02/04/05/09. Process arguments require `[permissions] args = true` plus the `env` operator grant; the executable path is excluded and values are UTF-8 only. The remaining filesystem surface is staged. `async fn` and `await` reserved until M4; async invocation yields affine `Task<T>`; awaiting is required or task ownership consumed within structured scope. Main may be `async fn main()` after M4; the target entry contract permits Unit or Result<Unit,E> (print error safely and exit 1), with no arguments. G026 records the current conflict with 02 and the implemented M1.5 gate; until that decision is approved, executable projects require `main() -> Unit`. Process exits 0 on Unit/Ok. No ambient implicit network permission.

## Reserved but not implemented

`async`, `await`, `effects`, `for`, `spawn`, `extern`, `unsafe` (last two reserved for reviewed trusted bridge only), `trait`, `impl`, `class`, `null`, `throw`, `try`, `macro`, `yield`, `switch`, `do`, `defer`. Reserved vocabulary is not authorization to implement. `where` is enabled in a type-declaration predicate, and `in` appears in refinement predicates and `for` statements. No automatic acceptance of Rust syntax such as `::`, lifetimes, macros, `&mut`, or `as` casts. `as` only import alias. Lexical rules and precedence in 16.

## Stage boundary clarification

M1 accepts only Int, Bool, Unit and Console effect, no String literal values in native code until M3; lexer may recognize future literal syntax and emit E0003 at semantic stage. M2 adds fixed-width primitives, tuples, nominal aggregates, generics and Result/Option with scalar/aggregate payloads; String-dependent examples are M3+. M3.1 enables managed immutable String and Bytes values with the documented text subset. M3.3 enables the complete closed effect vocabulary and contract checking; APIs for those effects remain staged by their own milestones. M3.4 enables affine `ReadFile`, lexical `using` and the three documented `std.fs` acquisition/read/close functions; no other filesystem API is implied. M5.1 enables nominal distinct types over Bool, fixed-width integers, String and Bytes with exact constructors/accessors and underlying layout, root and Map-key representations, non-generic transparent aliases, and refined integer types with `try_from`/`RefinementError` (ADR 0088). Floats, aggregate/opaque underlyings, String-length predicates, generic distinct declarations and generic aliases remain staged. Public enum visibility exports all variants; record fields remain separately marked. No new syntax implied by example comments.
