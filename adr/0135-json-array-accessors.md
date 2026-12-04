# ADR 0135: Typed JSON array accessors

## Status

Owner-approved on 2026-12-04. D173 locks these source-level signatures and
semantics; X3.13 remains in progress until implementation gates pass.

## Context

The existing `std.json` parses bounded documents and supports object fields
and scalar string/integer decoding. External APIs also commonly return arrays;
without typed array traversal a Scatto program cannot consume a typical list
response safely.

## Decision

Add two compiler-recognised pure operations:

```text
std.json.array_len(value: Value) -> Result<Int, JsonError>
std.json.array_get(value: Value, index: Int) -> Result<Value, JsonError>
```

Both operate on the selected node in its shared immutable document. They do
not copy the document or materialize an array. A non-array produces
`JsonError.WrongType` at that node's RFC 6901 path. A negative or out-of-range
index produces `JsonError.MissingField` at the attempted child path
`<array-path>/<index>`, matching existing missing-member semantics. The
returned child `Value` retains the document through its existing managed root
descriptor.

The operations are synchronous, pure and require no new effect or adapter.

## Alternatives

- Return zero or a sentinel on wrong types/bounds: rejected because it hides
  malformed external data.
- Copy each selected subtree: rejected because the document already supports
  shared immutable views and managed GC roots.
- Add generic reflection over all JSON values: deferred; this slice only
  enables bounded array traversal.

## Consequences

JSON response arrays can be traversed in a loop using existing integer ranges
and `array_len`. Constructing JSON requests, decoding booleans/floats and
typed records remain separate X3.13 follow-ups. The exact signatures are
proposed pending owner review.

## Tests and migration

The slice adds type and MIR checks for signatures and argument errors, runtime
coverage for empty/non-empty arrays, nested arrays, GC stress, negative and
out-of-range indices, non-array inputs, exact error tags and paths, and an
end-to-end Scatto program. The ABI gains two base-runtime symbols and increments
the runtime ABI version. Existing JSON programs require no migration.

## Impacted sections

`docs/00-decisions.md`, `docs/09-stdlib.md`, `docs/12-roadmap.md`,
`docs/17-library-api.md`, `docs/04-runtime-abi.md`, ABI symbol inventory,
JSON conformance tests and X3.13 implementation ticket.
