# Type system and compiler checks

## Implementation model

Use nominal symbol IDs `(package, module, declaration)` with interned TyId in a session. Primitive aliases canonicalize. Types are `Error`, `Never` (internal only), `Unit`, `Bool`, integer/float kinds, `String`, `Bytes`, tuple, nominal application, function signature, type parameter, inference variable, affine resource and Task when enabled. No public `Error`/`Never` escape from recovery; prevent MIR for unresolved or erroneous modules. Equality of nominal applications requires same declaration and canonical arguments, not layout equality. Unification is first-order structural on type constructors plus nominal identity, with occurs check; finite worklist, no subtyping. Fresh inference variables local to function/call, never serialized unresolved. Numeric literals are constrained by context and default only after constraints settle. Public signatures resolved before bodies. Recursive function calls allowed with explicit return types; mutually recursive types layout checked by graph traversal.

Algorithm: collect declarations; resolve imported interfaces; resolve type names and validate arity/visibility; compute layout dependency cycles; for each function build lexical scopes and type expected arguments, propagate local constraints; unify; check control flow, pattern coverage and effects; finalize concrete types; record dependencies and stable diagnostics; lower only if no errors. Limit recursion depth (256 syntax, 128 nested types initially), max 1,000 diagnostics/file, cancellation checks; on resource limits emit E0004. Limits configurable only within bounded supported range. Compiler errors never masquerade as successful checks.

## Effects (M3.3)

The checker consumes the closed effect set defined in `05`. Calls require
their declared upper bound to be present in the caller contract; missing bounds
produce `E3001` at the call. Recursive calls are finite because the callee
signature is the contract, not an inferred body effect. Reachable calls populate
the checked function's canonical `actual_effects`; unreachable calls and a
proven short-circuited right operand do not. A declaration wider than the
observed reachable union produces a non-blocking `E3001` warning.

Effect checks are not permission checks. Manifest requests, operator grants and
restricted-execution preflight are defined in `05` and `06`.

M3.5 uses the fixed prelude type `EnvError` for `std.env.get`. It has the sole
variant `Denied`. The successful type is
`Result<Option<String>, EnvError>`; an absent authorized variable is
`Ok(None)`, not an error.

M3.5 also uses the fixed prelude type `RandomError` for
`std.random.secure_bytes`. Its closed variants are `Limit` for a negative or
oversized requested length and `Unavailable` when the operating-system CSPRNG
cannot fill the complete buffer. The result is
`Result<Bytes, RandomError>`; no fallback or weak-randomness value is
representable.

## Affine resources (M3.4)

M3.4 implements a deliberately bounded affine subset under ADR 0019. The only
direct resource type is `ReadFile`; the only permitted resource-bearing
composite is `Result<ReadFile, FsError>` at local or function boundaries.
Resources cannot be fields, enum payloads, tuple members, Option payloads,
array/map elements, comparison operands, hash keys or generic type arguments.

The checker tracks `Uninitialized`, `Available` and `Consumed` ownership for
each resource-bearing local. A bound resource becomes Available; moving it to a
new binding, returning it, matching it, propagating it with `?`, or passing it
to a consuming parameter marks it Consumed. A subsequent read or move is
E4001. Ordinary resource locals and parameters must reach a consuming
operation, return or move on every path; `using` bindings are discharged by
their implicit close. A live ordinary resource at return, `break`, `continue`,
the error edge of `?` or lexical exit is E4002.

Branch joins require identical availability for every resource visible on both
paths. A resource-bearing match consumes its scrutinee; each arm has an
independent ownership state and every resource payload binding must be
discharged within that arm. Wildcard or `_` discard of a resource payload is
E4003. Exact round trips through `Ok(resource)` and exhaustive
`Ok(binding)`/`Err` matches are supported.

`using name = expression` requires a direct `ReadFile`; `using _` is rejected.
A `using` binding is borrowed by `std.fs.read_chunk`, cannot be moved,
returned, stored, matched by value or explicitly consumed (`E4003`), and closes
at the end of its lexical scope. Loop bodies and loop conditions may not change
the ownership state of resources declared outside the loop, because execution
count is not proven statically.

M4.3c/ADR 0103 is a narrow exception: a direct `ResponseStream` owned by the
active async task may remain live at `await` and generated async `while`
checkpoints. Budget Yield preserves it; cancellation closes it through its
per-kind cleanup. This does not allow parameters, aggregate storage or other
affine resources across those suspension points.

D168 adds one more resource-specific exception: a direct `Connection` local
opened by the active async task may remain live across `await` and generated
async-loop checkpoints. The runtime binds it to that task and closes it on
completion, cancellation or task removal. `Statement`, `Transaction`,
resource-bearing wrappers, async parameters/results and aggregate storage get
no D168 exception across `await` and remain subject to `E4002`/`E4003`. At an
async-loop checkpoint, D101/ADR 0054 still permits direct `using` cleanup for
the previously supported resource kinds, but SQLite `Statement` and
`Transaction` bindings are rejected. SQLite operations themselves remain
synchronous.

Calls to user-defined functions consume every resource-bearing argument. Only
trusted built-in metadata may declare a borrowed resource parameter; M3.4
exposes exactly one, `std.fs.read_chunk`. There is no user-written borrow
syntax and no full borrow checker.

ADR 0093 and ADR 0197 enable `for name in iterable { ... }` for Arrays,
Maps and contextual `range(start, end)`. Collection inputs are evaluated
once and retained as immutable snapshots. Arrays bind the element type
and Maps bind `(K, V)`. Elements that contain resources or tasks are
rejected because iteration copies values. Range bounds and their immutable
loop binding are Int. All bindings are local to the loop body.

## Generic strategy

M2.2 implements first-order generics on functions, structs and enums. No
generic methods, higher-kinded types, default type parameters, variance,
specialization or arbitrary trait implementations. Expected types, concrete
arguments, constructor fields and complete explicit type-argument lists drive
local finite inference; there is no inference from unrelated downstream calls.
Capability bounds remain unavailable and report E0003. Initial codegen uses
bounded monomorphization: at most 256 instances per definition, 32
specialization levels and 20,000 instances per package; E2020 includes the
specialization chain. Polymorphic recursion that expands type structure is
rejected. The M2.2 key is session-local and contains the template declaration
plus canonical arguments. M2.3 adds body hashes, compiler ABI and target to
serialized keys. Public generic bodies will be serialized separately from
public signatures so changes invalidate only dependent instance code and
required semantic checks. Generic code sharing via a uniform boxed
representation/type descriptor and specialized primitive shapes requires a
separate benchmark-backed ADR. No claim of zero duplication is made.

## Distinct types (M5.1 partial)

This slice accepts distinct declarations over `Bool`, the fixed-width integer
types, `String` and `Bytes`. The declaration is nominal: its HIR/MIR identity
differs from the underlying type and every other distinct type, even though
layout and machine representation are identical to the underlying. The
constructor requires exactly one argument of the declared underlying type;
`.value` is the only supported unwrap and returns that exact type. There is no
implicit conversion in either direction or between distinct types, including
at function, return, assignment, equality and Map-key boundaries. Distinct
managed values delegate root/container descriptors to their underlying String
or Bytes object and use its checked hash representation as Map keys.

The checker reports ordinary mismatches with `E2001`, constructor arity with
`E2006`, `.value` on a non-distinct value or an unknown distinct field with
`E2005`, and duplicate/conflicting declarations with `E1002`. Generic distinct
declarations, float, aggregate or opaque underlying types and casts remain
staged and use `E0003`; they are not silently lowered to the underlying value.
`where` predicates declare refined types as described below; generic distinct
declarations are not part of the M5.1 executable subset.

## Refinements (M5.1)

`type Name = Type where predicate` declares a nominal refined type over an
integer `Type` (`Int` or a fixed-width integer). The predicate uses only the
grammar fixed by 16: conjunctions of `self` comparisons against integer
literals and `self in literal..=literal` membership. `distinct` is not
repeated in this form; `type Name = distinct Type where ...` is rejected.

`Name.try_from(value)` is the explicit constructor. It takes the underlying type
and returns `Result<Name, RefinementError>`, evaluating the same predicate at
runtime. `Name(value)` is rejected with `E2031`, whose message names the
checked constructor. `.value` exposes the underlying value, and there is no
implicit conversion in either direction. Refined types are nominal, so
function parameters, returns, aggregate fields and Map keys behave like the
distinct types above and keep the underlying layout and key representation.
`std.json.decode<T>` also validates the predicate before returning a refined
value when the target type includes one. See [ADR 0167](../adr/0167-json-typed-decoding.md).

An empty domain is rejected with `E2031` after normalising the interval bounds:
`self > 10 && self < 5`, conflicting `self == a && self == b`, and a singleton
excluded by `self != a` are not accepted. `self.len` requires a `String`
underlying; using it on an integer reports `E2005`, and String-length
predicates remain staged with `E0003` until the `String.len` operator is
exposed to MIR. Floats, aggregates and opaque underlyings remain staged.
Pedicate evaluation never calls user code and there is no solver.

## Transparent type aliases (M5.1 partial)

Non-generic `type Name = Type` declarations add a source-level name without a
new nominal identity. Every use of `Name` resolves to the exact target type, so
assignment, function parameters and returns, aggregate fields, Map keys,
equality and layout are those of the target. A transparent alias has no
constructor; `type AccountId = Id` requires `Id(...)` at construction and
accepts the result wherever `AccountId` is expected. Aliases may target
built-ins, tuples, `Option`, `Result`, `Array`, `Map`, `Task`, structs, enums,
distinct types and other aliases. Alias chains are resolved with cycle
detection and a missing or cyclic target is rejected before MIR.

Alias declarations stay visible in documentation and canonical interfaces with
their target type, but the MIR program does not emit them as nominal type
declarations. Generic aliases and casts remain staged with `E0003`; `where`
predicates declare refined types as described next.

## Pattern and flow

Finite constructors (Bool, enum, tuple recursively) use usefulness/exhaustiveness matrix, constructor specialization; infinite literal domains require wildcard/binding; recursively expanded patterns budgeted. Duplicate/subsumed arm error. Each arm bindings distinct and visible only in its expression. Guard support deferred to avoid pretending guarded arms cover all cases. Branch result unification exact, internal Never unifies with any reachable result. CFG blocks have explicit terminators. Every reachable non-Unit function exit returns; detect statements following return/break/continue, constant Bool conditions and unused locals; avoid unsound claims about arbitrary loops. Definite initialization from `let` and explicit CFG; no read before binding. Unused expression results are errors; discarding with `_` only ordinary types. Boundaries validate type/error/effect of foreign adapters too.

## Refinements beyond M5.1

Predicates restricted to conjunction of comparisons against integer/finite Float constants and String byte length, inclusive/exclusive interval or membership in finite literal set. No user calls, loops, division, cross-variable constraints or solver. Normalize intervals; reject empty domains, NaN and ill-typed predicates. Prove literals, constants, and simple interval propagation for checked `+`/`-` only when no overflow possible. Otherwise emit E2031 with suggested `Type.try_from`. Constructor `try_from` returns `Result<Type, RefinementError>`; runtime same predicate; preserve invariant across serialization, FFI and rewrite. Arithmetic on refined values returns base type via `.value`, never silently refined. No proof from arbitrary `if` initially (flow narrowing optional). A refined String is immutable so invariant cannot be invalidated through aliases. No claim of full dependent types.

M5.1 implements this contract for integer underlyings and the documented
predicate grammar (ADR 0088). Float predicates, String byte-length predicates,
finite literal-set membership, static literal proof and interval propagation,
and boundary preservation for serialization/FFI/rewrite remain open and are
not silently accepted.

## Diagnostic registry (initial codes reserved)

| Code | Condition | Expected repair |
|---|---|---|
| E0001 | invalid UTF-8/token | replace invalid input |
| E0002 | parse error | insert expected token |
| E0003 | unsupported staged feature | remove or enable supported compiler phase |
| E0004 | analysis resource limit | simplify input |
| E1001 | unresolved name | import/declare |
| E1002 | duplicate declaration/shadow | rename |
| E1003 | private access | use public API |
| E1004 | module cycle | split shared module |
| E2001 | type mismatch | explicit conversion or correct value |
| E2002 | type inference ambiguous | annotate |
| E2003 | non-Bool condition | compare explicitly |
| E2004 | invalid numeric literal/conversion | correct type/value |
| E2005 | invalid field/variant | inspect declaration |
| E2006 | wrong argument count | inspect signature |
| E2007 | illegal recursive layout | use supported indirection |
| E2008 | immutable assignment | let mut or refactor |
| E2010 | nonexhaustive match | add missing patterns |
| E2011 | unreachable pattern | remove/reorder |
| E2012 | missing return | return on all paths |
| E2013 | unused local/import | use or explicit ignore |
| E2014 | discarded value/result | handle or bind |
| E2015 | unreachable statement | remove |
| E2016 | illegal break/continue | move inside loop |
| E2017 | `?` error type mismatch | explicitly map error |
| E2018 | invalid pattern | fix pattern |
| E2020 | generic limit | refactor instantiation |
| E2021 | unsatisfied capability | constrain type |
| E2031 | unproven refinement | checked construction |
| E3001 | undeclared effect | change contract or refactor |
| E3002 | permission denied | explicitly configure allowed operation |
| E4001 | resource copied/used after consume | move ownership |
| E4002 | resource not discharged | use/close on all paths |
| E4003 | invalid resource escape | return explicitly or close |
| E5001 | typed hole | implement required expression |
| E5002 | task lost/not joined | await or use scope |
| E5003 | `await` outside async function | make the enclosing function `async fn` |
| E6001 | missing/invalid package | resolve explicitly |
| E6002 | lock mismatch/hash failure | update or restore |
| E6003 | missing/invalid executable entry | define one parameterless `fn main() -> Unit` in `src/main.sctt` |
| E6004 | invalid test function | use a parameterless `test_*() -> Unit` function in `tests/` |
| E7001 | unsafe migration gap | review source semantics |
| E8001 | value is not transferable to another managed worker | use a transferable value or keep it on the current worker |
| E8002 | value cannot be shared across managed workers | remove the shared capture or use an approved shared value |
| E8003 | non-migratable value is live across a suspension point | shorten the lifetime or use a reviewed suspension-safe adapter |
| E8004 | parallel callback has an invalid effect or shape | use a noncapturing pure callback with the required arity |
| E8005 | function-value or closure form is unsupported at this stage | use a named function or the documented replacement |
| E9001 | internal compiler failure | report reproducible fixture |

Diagnostics are sorted file, start byte, code; primary range required for source errors, related spans for expected vs actual. Use error recovery with poisoned types to suppress cascades, but no successful build if any primary error. Warnings only non-safety/style suggestions; strict rules above are errors across debug/release. Stable codes not tied to message text; retire rather than reuse. Native runtime trap codes separate from compiler diagnostics. Test each code with positive counterpart and exact span; include CRLF, Unicode and overlapping errors.
