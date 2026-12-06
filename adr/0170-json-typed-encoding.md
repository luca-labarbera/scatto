# ADR 0170 — Typed JSON encoding

Status: X3.13 typed encoding under D206. Runtime ABI 0.52.0.

## Context

[ADR 0167](0167-json-typed-decoding.md) reads bounded JSON into concrete
Scatto types. Applications also need to turn those values into request bodies
and structured output using the same wire format.

## Decision

`std.json.encode<T>(value: T) -> Result<String, JsonError>` is pure. A caller
may supply one explicit type argument or let the checker infer it from the
value. The selected type must meet the same finite, concrete, public shape
rules as `decode<T>`. Generic function specializations check the same rule.
The two functions share a compiler-emitted native codec graph.

The encoder emits compact UTF-8 JSON with the representations in ADR 0167.
Records follow declaration order and include every field. Maps preserve
insertion order. Nullary enums use the object form `{"tag":"Case"}`. Payload
enums and `Result` use the same tagged shapes as `decode<T>`. A JSON `Value`
emits the selected immutable subtree with its number tokens and member order.
The encoder escapes strings and keys with the same rules as `stringify`.

Integers retain every bit and use decimal tokens. Each Float is formatted at
its own width for an exact finite round-trip, including signed zero. A
non-finite Float returns `JsonError.Range` at its RFC 6901 wire path. `Bytes`
uses canonical standard Base64 with required padding. The encoder validates
numeric refinements before writing their underlying values.

Output obeys the managed String limit, and the encoder budgets the equivalent
parsed document and decoded allocations using the existing node, depth and
64 MiB limits. Exceeding a limit returns `JsonError.Limit`. An error carries
the affected output path when it fits the existing path bound. The typed
output can be passed directly to `decode<T>` with the same type.

Runtime ABI 0.52.0 adds one base-runtime entry. The compiler passes initialized
native storage and keeps managed input references rooted. The runtime reads
only fields and active sum payloads and allocates its managed result after
traversal. The existing decoder result layout remains unchanged.

## Alternatives and scope

Building an intermediate `Value` document is still appropriate for dynamic
JSON editing. Encoding directly to bounded text allows application types to
reuse the existing descriptor and escaping without building a second managed
document. The ServiceContract wire profile remains separate.

## Migration and verification

Rebuild compiler and runtime together. Existing callers of `parse`,
`stringify` and `decode<T>` keep their behavior. The verification fixture
checks round-trip values and wire order, generic and async calls under GC
stress, output limits, numeric widths, escaping and Base64. The associated
contracts are the [API guide](../docs/17-library-api.md#typed-json-encoding),
[runtime ABI](../docs/04-runtime-abi.md) and [implementation log](../STATUS.md).
