# ADR 0142: JSON object key snapshots

- Status: implemented for X3.13 as D180.
- Runtime ABI: `0.41.0`.

## Context

`std.json.field` requires a known key. Consumers of dynamic object data need
to discover names and can already traverse an immutable Array. The JSON
document preserves decoded key bytes in the same order used by `stringify`.

## Decision

`std.json.object_keys(Value) -> Result<Array<String>, JsonError>` returns the
decoded names in document order. Empty objects return an empty Array.
Non-objects return `WrongType` at the selected RFC 6901 path, subject to the
existing JSON error-path limit. The returned array owns independent managed
Strings and remains usable after the document is collected.

The compiler passes the `Array<String>` descriptor with the rooted source
Value. The runtime validates pointer-element geometry, roots the output
array as it fills it, and publishes the completed result. The existing
document limits bound the number and decoded size of keys. The function is
pure and reads the document without copying its values.

## Alternatives and consequences

Returning an Array follows the existing `std.map.keys` convention and allows
ordinary array iteration. Returning Object entry pairs or exposing a cursor
would add a separate contract. The snapshot takes linear work and space in
the member count and decoded key bytes.

## Verification and migration

The native CLI fixture covers ordering, escaped and Unicode names, an empty
key, an empty object, wrong-type paths and collection during materialization
and after the source goes out of scope. Checker fixtures assert E2001/E2006
with exact spans. MIR and ABI inventory tests cover lowering and the native
symbol. See `STATUS.md` for observed results. Existing source needs no
migration. The public library API, roadmap and ABI inventories are updated.
