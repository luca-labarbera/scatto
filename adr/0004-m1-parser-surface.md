# ADR 0004: M1 parser surface and lossless syntax tree

Status: PROVISIONAL. Required to unblock M1.1; owner review is required before
the 0.1 release.

## Context

M1.1 needs a lexer, lossless CST and Pratt parser, but the roadmap does not
enumerate which staged grammar constructs are parseable versus rejected. The
language document says M1 accepts only `Int`, `Bool`, `Unit` and `Console`.
Without an explicit gate, a parser could accidentally accept String, aggregates,
generics or match syntax.

The compiler architecture recommends Rowan-level structural sharing but does not
pin a version or require it.

The EBNF names qualified references and call expressions conceptually but does
not contain a production for calls or a way to distinguish `module.function`
from field access. M1.1 needs one unambiguous syntactic interpretation because
name resolution is not implemented until M1.2.

## Decision

### CST foundation

- Use stable Rowan 0.16.1 with a Scatto-specific `SyntaxKind` and language type.
- Every source byte, including whitespace, comments and newlines, is represented
  in the CST.
- Public syntax spans remain half-open normalized UTF-8 byte ranges.
- M1 creates only the nodes needed by the M1 grammar. Aggregate, generic, match,
  async and rewrite nodes are not pre-built speculatively.

### Lexical surface

- The lexer recognizes the complete core token vocabulary needed to identify
  unsupported staged syntax: keywords, scalar/string literals, comments,
  delimiters and longest-match operators.
- Numeric literal overflow and representability are semantic checks, not lexer
  rewrites.
- Nested block comments are bounded at 64 levels by default.
- Token count and diagnostic count are bounded. Hitting a bound emits E0004 and
  preserves remaining source in an error token rather than truncating silently.

### M1 parser surface

The M1 parser accepts:

- imports with optional `as` aliases;
- public and private functions without async or type parameters;
- parameters with explicit types;
- return types, including `Unit`;
- optional effect sets whose enabled effect is only `Console`;
- `let`, explicit `mut`, assignment, `if`/`else`, `while`, `break`, `continue`,
  `return` and expression statements;
- integer literals, `true`/`false`, `()`, qualified function calls, unary `-`
  and `!`, and the documented arithmetic/comparison/logical operators;
- the documented call and path postfix forms needed by M1.

### Calls and dotted paths

- A path is one or more identifiers separated by `.`; a call attaches only to
  a path expression and has the form `path([argument, ...])`.
- Call arguments use commas and do not allow a trailing comma in M1. Newlines
  inside the parentheses are trivia.
- A second call on the result of a call, a call on a parenthesized expression
  and other first-class function calls emit E0003; function values are not an
  M1 feature.
- `a.b` remains a path expression at this stage. M1.1 cannot know whether `a`
  is an imported module or a value, so distinguishing field access from a
  qualified reference is deferred to name resolution in M1.2. Field access
  after a call or another non-path expression is unambiguously staged and
  emits E0003.

The following recognized syntax emits E0003 instead of being accepted:

- String and Float values;
- fixed-width numeric types, `String`, tuples, arrays and maps;
- struct, enum, type-alias and const declarations;
- match, record construction, field access, tuples and `?`;
- generics and generic calls;
- typed holes, `using`, async/await, for, refinement/distinct and all deferred
  reserved constructs.

Unknown names are not E0003; they remain unresolved-name work for M1.2.

### Newlines

- One or more newlines or semicolons form a statement/import separator.
- Newlines are ignored after `=`, `->`, comma, colon, binary operators, opening
  `{`, after a completed function signature before `{`, and between `}` and
  `else`.
- Newlines inside `()` and `[]` are trivia.
- A newline before a binary operator terminates the expression; it is not a
  continuation.
- Chained comparisons are rejected explicitly.

### Errors and limits

- Invalid token/string/comment/Unicode escape uses E0001.
- Parse expectation/recovery uses E0002.
- Recognized but unavailable M1 syntax uses E0003.
- Token, nesting, comment and diagnostic bounds use E0004.
- Parser nesting defaults to 256 and diagnostics to 1,000 per file.
- Recovery retains error nodes and synchronizes at separators, `}`, declaration
  keywords or EOF. No CST is produced from invalid bytes.

### Scope

This ADR does not implement name resolution, type checking, effects analysis,
formatting, AST wrappers or later grammar. It does not make an invalid CST
compile-ready.

### Amendment after M3.1

M3.1 opens `String` literals and the documented `String` type for managed text
values. The parser now produces a `LITERAL_EXPR` for string literals and leaves
UTF-8 validity, layout, lowering and GC behavior to the later stages. All other
future constructs in this ADR remain gated unless a later milestone explicitly
opens them and updates the matrix and fixtures.

### Amendment after M5.2 typed holes

M5.2 opens the already-specified `??ident` hole form as `HOLE_EXPR`. This is an
expression parse only: HIR and checking own hole identity, expected-type
recording and the blocking `E5001` diagnostic under ADR 0057. It does not open
const declarations, hole use in signatures or any reserved expression form.

## Alternatives

- Parse the complete future grammar now: rejected because future node shapes and
  stage semantics would be invented before their milestones.
- Reject future tokens only in the type checker: rejected because M1.1 must have
  an executable syntax-level gate and exact E0003 spans.
- Use an ad hoc mutable AST: rejected because comments, formatting and precise
  edits require lossless structure.
- Use an unreleased Rowan alpha: rejected in favor of stable 0.16.1.

## Consequences

- Adding later syntax changes `SyntaxKind`, feature gates, grammar tests and
  documentation together.
- The M1 CST is intentionally smaller than the full EBNF.
- Parser tests can assert both lossless text and structural precedence.
- Unsupported syntax is visible and recoverable instead of being an unexplained
  parse failure.

## Tests

- Every token, longest-match operator, keyword and escape.
- Nested block comments and comment/depth bounds.
- Invalid tokens, unterminated strings/comments and Unicode escape failures.
- Lossless roundtrip of source bytes and trivia.
- Pass/fail CST snapshots for declarations, statements and malformed input.
- Direct path calls, multiline arguments and rejected first-class call chains.
- Dotted-path ambiguity fixtures proving that `a.b` remains syntax while
  post-call field access is gated.
- Pratt precedence, associativity, unary/postfix relation and chained comparisons.
- Exact E0003 spans for every staged syntax class.
- Deterministic pseudo-random parser smoke tests without panic.

## Migration

There are no external consumers. Later stage availability changes update the
feature matrix, ADR, fixtures and `STATUS.md` together.

## Impacted specification sections

- `01-language.md`: M1 lexical and syntactic surface.
- `02-types-and-checks.md`: E0001-E0004 staging diagnostics.
- `03-compiler.md`: Rowan CST and parser structure.
- `07-agent-engine.md`: lossless spans and revisions.
- `11-testing-benchmarks.md`: parser fixtures and fuzz smoke.
- `16-grammar.md`: M1 subset and staged rejection.
