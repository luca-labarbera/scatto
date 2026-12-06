# ADR 0167 — Typed JSON decoding

Status: X3.13 typed decoding under D203. Runtime ABI 0.51.0.

## Context

Applications already parse bounded JSON into immutable `Value` documents.
Decoding a response into an application type currently requires handwritten
field, shape and range checks. The backend track specifies a typed decoder
specialized to the concrete Scatto type.

## Decision

`std.json.decode<T>(text: String) -> Result<T, JsonError>` is pure. A caller
supplies one explicit type argument and one String. An ordinary generic
function can call it when a specialization resolves the target to a supported
concrete type. The compiler checks the complete type and emits a read-only
descriptor with native layouts and GC roots.

| Target | JSON representation |
|---|---|
| `Unit`, `Bool`, `String` | `null`, boolean and string respectively |
| Fixed-width signed and unsigned integers | Exact decimal integer token in range. An unsigned target rejects every negative token. |
| `Float`, `F32`, `F64` | Number rounded to the target width. A non-finite result returns `Range`. |
| `Bytes` | String with canonical standard Base64 and required padding. |
| `Value` | Managed view of the selected node in the immutable parsed document. |
| `Array<T>`, tuples | JSON array. A tuple requires the exact length and order. |
| `Map<String, T>` | JSON object in document insertion order. |
| `Option<T>` | `null` for `None`, the payload representation for `Some`. The payload must have no `null` representation of its own. |
| `Result<T, E>` | `{"tag":"Ok","value":...}` or `{"tag":"Err","value":...}` with the corresponding direct payload. |
| Public structs | JSON object with every public field present, including fields of type `Option`. A struct with a private field is unsupported. |
| Public enums | A nullary variant uses `"Variant"` or `{"tag":"Variant"}`. Payload variants use `{"tag":"Variant","value":[...]}` with the exact positional field count. |
| Distinct, refined and transparent alias types | The representation of the underlying type. A refinement checks every declared predicate and returns `Range` on failure. |

The checker rejects unsupported types such as resources, tasks, other opaque
built-ins, recursive shapes, uninhabited enums and non-String map keys.
`Option<Unit>`, `Option<Value>` and nested `Option` are ambiguous. Private
nominal targets are unavailable even to callers in the defining module.
Existing `E2001` and `E2006` identify invalid types and argument counts.

The existing parser reports `Syntax`, `DuplicateKey` and its normal limits.
`MissingField` identifies a required missing member at its would-be path.
An unknown member, incorrect node kind, unknown tag or incorrect tuple/payload
arity returns `WrongType`. `Range` covers numeric, refinement and Base64
errors. Paths retain their original RFC 6901 escaping. The root path is the
empty string. A typed materialization returns one complete value or error.

The parser keeps its input, document, nesting and node bounds. Decoding also
bounds additional managed payload to 64 MiB per call. Type checking limits
the descriptor to a 1 MiB budget and 124 levels of type traversal, leaving
room for the GC result and async frame wrappers. The descriptor uses the
ordinary native layouts. The runtime keeps the input document and partially
initialized values rooted while it allocates managed descendants; decoded
`Value` nodes keep the document alive after the call. Runtime ABI 0.51.0
adds one entry to the base runtime and leaves the adapters unchanged.

## Alternatives and scope

An application can still inspect an opaque `Value` when it needs dynamic
selection or optional fields that are missing on the wire. The typed decoder
uses the compile-time target and adds no reflection, generic encoding or
ServiceContract wire profile. The grammar for explicit generic calls already
admits tuple type arguments. The parser recognizes them in its existing
bounded lookahead.

## Migration and verification

Existing source continues to use the same JSON API. Rebuild compiler and
runtime together for the new ABI. Verify source diagnostics and spans,
concrete layouts and symbol inventories, exact integers and refinements,
managed nested values across GC and suspension, and typed errors with escaped
paths. Record the observed gates for macOS arm64 and Linux x86_64 in
[STATUS.md](../STATUS.md). The affected contracts are the
[standard library](../docs/09-stdlib.md), [API guide](../docs/17-library-api.md)
and [runtime ABI](../docs/04-runtime-abi.md).
