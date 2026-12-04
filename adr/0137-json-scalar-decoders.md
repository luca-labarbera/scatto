# ADR 0137: JSON boolean, float, and null access

## Status

Owner-approved on 2026-12-04. D175 locks this X3.13b read-side slice;
broader JSON request and typed-decoding APIs remain separate follow-ups.

## Context

X3.13a adds path-aware access to JSON arrays. The existing scalar decoder
supports strings and signed 64-bit integers, but external API payloads also use
booleans, fractional numbers and null. Scatto needs explicit typed access
without exposing JSON node tags or making conversions implicit.

## Decision

Add these pure source APIs:

```
std.json.as_bool(value: Value) -> Result<Bool, JsonError>
std.json.as_float(value: Value) -> Result<Float, JsonError>
std.json.is_null(value: Value) -> Bool
```

`as_bool` accepts only JSON Bool nodes. `as_float` accepts only JSON Number
tokens that convert to a finite IEEE-754 binary64 value; wrong node types
return `WrongType`, and overflow to infinity returns `Range`, both at the
selected RFC 6901 path. It does not change parsing or serialization: the
document retains the original number token. `is_null` is a predicate and
returns false for every non-null JSON node.

These are synchronous pure operations. Existing byte, depth, node and path
limits remain unchanged.

## Alternatives

- Coerce strings, integers or null to Bool/Float: rejected because API data
  should not silently change type.
- Parse all JSON numbers as Float: rejected because it loses exact integer
  tokens and changes the existing representation.
- Expose a public JSON-kind enum first: deferred; this slice answers the
  immediate typed decoding needs.

## Consequences

Scatto programs can decode the common scalar types returned by JSON APIs while
keeping malformed types and numeric overflow recoverable. JSON constructors,
object/array builders, typed record decoding and request-body generation remain
open X3.13 follow-ups.

## Tests and migration

The implementation adds checker/MIR coverage and an end-to-end fixture for
true/false, null, fractional numbers, wrong types and finite-range rejection,
including GC stress. Three runtime ABI symbols are added; ABI advances to
0.36.0. Existing JSON programs require no migration.

## Impacted sections

docs/00-decisions.md, docs/04-runtime-abi.md, docs/09-stdlib.md,
docs/12-roadmap.md, docs/17-library-api.md, docs/22-native-adapter-inventory.md,
and X3.13 implementation evidence.
