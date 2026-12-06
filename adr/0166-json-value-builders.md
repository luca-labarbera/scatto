# ADR 0166: Typed JSON value construction

Status: X3.13 typed construction under D202. Runtime ABI 0.50.0.

## Context

The existing JSON API reads immutable documents. Scatto programs that build
structured output need a typed way to construct values without escaping and
concatenating JSON strings.

## Decision

All nine functions are pure and return `Result<Value, JsonError>`:

```text
std.json.null_value()
std.json.bool_value(Bool)
std.json.int_value(Int)
std.json.float_value(Float)
std.json.string_value(String)
std.json.array()
std.json.object()
std.json.array_append(Value, Value)
std.json.object_set(Value, String, Value)
```

The first seven functions create scalar values or empty containers. `Int`
keeps its full signed 64-bit value. `Float` accepts finite binary64 values and
uses a round-trippable JSON number token. A non-finite float returns `Range`
at the root. String values and keys retain their exact UTF-8 bytes. The JSON
serializer handles escaping.

`array_append` places the supplied value last. `object_set` compares exact
decoded key bytes. A new key is appended. Replacing a key keeps its position
and creates no duplicate. Both operations return a fresh immutable document
root containing copies of just the selected subtrees. Inputs and their
existing views remain usable. A non-array or non-object target returns
`WrongType` with the target's original RFC 6901 path. Descendants of the new
value use paths relative to the new root.

Construction enforces the existing 128-container nesting, 1,000,000-node and
64 MiB flat document storage bounds. The runtime checks projected storage
while building and returns `Limit` for an oversized result. Existing parse,
stringify, lookup and duplicate-key validation keep their behavior.

One base-runtime ABI entry dispatches the operations. Generated code roots
managed input arguments across the call and receives the existing 24-byte
`Result<Value, JsonError>` layout. No adapter or language syntax is required.

## Alternatives

Constructing JSON text and reparsing it would insert another escaping and
validation step. Mutable builders would introduce identity and aliasing rules
unrelated to the current immutable value. Direct flat-document copying reuses
the parser's storage model and allows either source value to be a subview.
Each append or set rebuilds the selected container. Programs that repeatedly
append to growing containers should account for that copying cost.

## Migration and verification

Existing source needs no changes. Build compiler and runtime with the same
ABI. Verify pure signatures and exact argument diagnostics, native source
construction and escaping, immutable aliases and subtree rebasing, decoded
key replacement order, GC stress and typed wrong-type and limit errors.
Update both ABI symbol inventories and record observed local gates in
`STATUS.md`.
