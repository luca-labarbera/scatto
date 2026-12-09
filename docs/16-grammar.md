# Grammar (core EBNF)

Normative syntax alongside 01. `[]` optional, `{}` repetition, quoted tokens literal. `SEP` is one or more significant newlines or semicolons. EOF may terminate last declaration/statement where a separator is expected. Inside `()` and `[]`, line breaks are trivia. Elsewhere newline significant except after a token that requires a continuation: comma, binary operator, `=`, `=>`, `->`, dot, colon; lexer/parser recognizes these contexts, and parser explicitly skips newlines between a completed function signature and `{`, between `}` and `else`, after `{`, and before `}`. A line break before a binary operator is not continuation. In type argument lists parser ignores newlines; no lexer heuristic on `<`/`>` (comparison outside type grammar). Blank lines/comments preserve newline separators. One-line block permits final simple statement before `}` without SEP. No mandatory semicolon for ordinary newline-separated statements. Same-line successive simple statements require `;`. No indentation-sensitive syntax. For record/enum declarations comma required between fields/variants even across lines, trailing comma allowed. This choice intentionally differs from informal examples omitting field commas.

```ebnf
file        = {SEP}, {import, SEP}, {decl, {SEP}}, EOF ;
import      = "import", path, ["as", ident] ;
path        = ident, {".", ident} ;
decl        = ["pub"], (function | struct | enum | type_decl | const_decl) ;
function    = ["async"], "fn", ident, [type_params], "(", [params], ")", "->", type, [effect_set], block ;
params      = param, {",", param}, [","] ;
param       = ident, ":", type ;
type_params = "<", ident, [":", ident], {",", ident, [":", ident]}, ">" ;
effect_set  = "effects", "[", [path, {",", path}], "]" ;
struct      = "struct", ident, [type_params], "{", [field, {",", field}, [","]], "}" ;
field       = ["pub"], ident, ":", type ;
enum        = "enum", ident, [type_params], "{", [variant, {",", variant}, [","]], "}" ;
variant     = ident, ["(", type, {",", type}, ")"] ;
type_decl   = "type", ident, "=", ["distinct"], type, ["where", predicate] ;
const_decl  = "const", ident, ":", type, "=", expr ;
type        = type_atom, ["?"] ;
type_atom   = path, [type_args] | "(", type, ",", type, {",", type}, ")" ;
type_args   = "<", type, {",", type}, ">" ;
block       = "{", {SEP}, {statement, SEP}, [statement], {SEP}, "}" ;
statement   = let | assign | ret | if_stmt | while_stmt | for_stmt | using | "break" | "continue" | expr ;
let         = "let", ["mut"], (ident | "_"), [":", type], "=", expr ;
assign      = ident, "=", expr ;
ret         = "return", [expr] ;
if_stmt     = "if", cond_expr, block, ["else", (if_stmt | block)] ;
while_stmt  = "while", cond_expr, block ;
for_stmt    = "for", ident, "in", expr, block ;
using       = "using", ident, "=", expr ;
expr        = pratt_expression ;
primary     = literal | path_expr | "(", [expr, {",", expr}], ")" | match | record | hole ;
path_expr   = path, {call} ;
call        = "(", [expr, {",", expr}], ")" ;
record      = path, "{", [ident, ":", expr, {",", ident, ":", expr}, [","]], "}" ;
match       = "match", cond_expr, "{", arm, {",", arm}, [","], "}" ;
arm         = pattern, "=>", expr ;
pattern     = "_" | literal | ident | path, ["(", pattern, {",", pattern}, ")"] | "(", pattern, ",", pattern, {",", pattern}, ")" ;
hole        = "??", ident ;
```

`for name in expression { ... }` accepts Array and Map expressions. The
iterable is evaluated once and retained as an immutable snapshot. The binding
is immutable and scoped to the body. Map items are `(K, V)` tuples in insertion
order. A direct unqualified `range(start, end)` in the iterable position denotes
a half-open ascending Int range unless `range` resolves to an existing local,
function or type. See ADR 0093 and ADR 0197.

`call` attaches initially to a path only; a call chain on its result is staged
and emits E0003 in M1. Call arguments do not permit a trailing comma in M1.
`a.b` is parsed as `path_expr`; M1.2 resolves whether it names an imported
module member or a field, because M1.1 has no symbol information. A field
access after a call is unambiguously staged.

The EBNF describes staged constructs including effects, generics and holes; frontend must issue E0003 when a stage is unavailable. `using` is enabled for the M3.4 direct-resource subset and still requires HIR/type validation. Module-level const/type aliases require SEP unless EOF; block-ending declarations may be adjacent with SEP preferred. `cond_expr` disables unparenthesized record literals in the top-level condition/scrutinee to disambiguate `{`; parenthesize a record if required. Tuple with one element not supported; `()` Unit; parentheses otherwise grouping. Plain capitalized variant path resolved by checker; lowercase unqualified identifier is binding, capitalized identifier is constructor (prelude variants), qualified path is constructor. Negative integer patterns permitted as a single signed literal syntactic form. Generic call `<...>` recognized by bounded speculative parse immediately after identifier/qualified reference when complete type list is followed immediately by `(`; otherwise `<` comparison. Ambiguous source like `a < b > (c)` must parenthesize comparison; chained comparisons rejected. No expression statement assignment nested. No array literal in M1; use array API M3. No array indexing or arbitrary record update in grammar. `fn` types and lambdas deferred; when introduced via ADR, update EBNF before implementing.

An explicit type argument may contain a tuple type, as in
`json.decode<Array<(Int, String)>>(text)`.

M5.1 enables `pub type Name = distinct Type` and `pub type Name = Type`
transparent aliases (the `pub` modifier is optional), plus refined
declarations `pub type Name = Type where predicate` for integer `Type`
(ADR 0088). `Name(value)` and `name.value` are type-checked as the exact
nominal wrapper and its explicit scalar unwrap; a refined `Name` requires
`Name.try_from(value)` and rejects `Name(value)` with `E2031`. Generic
distinct declarations, generic aliases, float/aggregate/opaque refined
underlyings and String-length predicates remain E0003-stage constructs.

Effect paths resolve only against the closed M3 set in `05`; there are no
user-defined effects or qualified effect names. Unknown names are E0003.

## Pratt precedence (high to low)

| Binding | Operators | Associativity |
|---|---|---|
| 90 | calls, field access `.`, postfix `?` | left |
| 80 | unary `-`, `!`, `await` | right |
| 70 | `* / %` | left |
| 60 | `+ -` | left |
| 50 | `< <= > >=` | nonassoc |
| 40 | `== !=` | nonassoc |
| 30 | `&&` | left |
| 20 | `||` | left |

Assignment only statement. `await task?` is parsed as `await (task?)`; write `(await task)?` to propagate result after await. No bitwise operators until numerical std supports explicit operations. Ranges `..=` only refinement predicate initially. `predicate` = `self in literal ..= literal` or comparisons of `self` / `self.len` with literal, joined `&&`; no general expression. Literal lexing: decimal integer digits with optional `_` between digits; float digits `.` digits with optional exponent, or digits exponent; leading minus unary; no hex/binary until ADR. Keywords exact identifier match; identifiers `[A-Za-z_][A-Za-z0-9_]*`; `_` reserved wildcard. Double-quoted strings, escapes `\n \r \t \\ \" \u{hex}` with Unicode scalar validation; no unescaped newlines; interpolation staged M3 and parsed with nested balanced expression segments. `//` line comments, `/* */` nested block comments with limit 64. `///` docs as trivia attached to following declaration. Reject illegal controls outside strings/comments. Longest match for `??`, `?`, `>=`, `->`, `=>`, `..=`; parser splits adjacent `>` naturally because no `>>` operator. Recovery sync at SEP, comma, `}`, declaration keywords; retain missing/error nodes; never generate native code from invalid CST.
