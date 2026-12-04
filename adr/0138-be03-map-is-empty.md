# ADR 0138: BE-03 Map emptiness

- Status: ACCEPTED at the owner's direction on 2026-12-04.
- Decision: D176.
- Scope: one pure `std.map` predicate; BE-03 remains open.
- Runtime ABI: unchanged at `0.37.0`.

## Context

`std.map.len` exposes the logical number of distinct keys, but a common caller
question is whether a Map contains any key. `std.array.is_empty` already
provides this direct predicate for immutable arrays. The type checker and MIR
already support generic Map operations and the runtime already validates and
returns logical Map length.

## Decision

```text
std.map.is_empty<K: Hash,V>(m: Map<K,V>) -> Bool
```

- Return true exactly when the Map's logical distinct-key count is zero.
- Evaluate the Map expression once.
- Infer `K` and `V` from the argument or accept both explicit type arguments,
  matching the existing generic container-call rules.
- Reject a non-Map argument with `E2001`, a wrong arity with `E2006`, and a
  non-Hash key type with the existing `E2021` check.
- The operation is pure and allocates nothing.

The lowerer emits the existing `MapLen` instruction followed by a comparison
with the integer zero. No new MIR instruction, runtime symbol, ABI version,
Map layout or language effect is introduced.

## Alternatives and consequences

- Require callers to write `map.len(m) == 0`: rejected because the direct
  predicate is clearer and mirrors the existing `array.is_empty` API.
- Add a native runtime entry: rejected because the checked length operation
  already validates the Map and returns the exact logical count.
- Test table capacity: rejected because capacity is not observable Map
  cardinality and may be nonzero for an empty container.

## Tests and impacted specifications

- HIR tests confirm the pure generic builtin registry signature.
- Type tests cover inferred and explicit type arguments, Bool return type,
  non-Map rejection and exact arity/type diagnostic spans.
- MIR tests require one `MapLen` and equality with integer zero, then run the
  verifier.
- The `.sctt` CLI fixture checks empty, populated and post-removal empty Maps
  under GC stress.
- Update the stdlib, public library API, decisions register, M3.2/BE-03
  roadmap and `STATUS.md` together.

## Boundaries

D176 adds no Map iteration, key/value enumeration, integer ranges, mutation,
or new runtime/adapter ABI. BE-03 remains open.
