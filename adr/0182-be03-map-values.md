# ADR 0182: Immutable Map value snapshots

Status: implemented under D218 as a BE-03 library operation.

## Context and decision

`std.map.values<K: Hash, V>(m: Map<K,V>) -> Array<V>` returns a new
immutable array of the Map's values in insertion order. Replacing a key
updates the value at its existing position. Empty maps return an empty array.
Keys and values obey the existing Map type rules. The operation has no effects.

## Alternatives and consequences

`map.keys` followed by lookups would allocate a second array and probe every
key again. The native operation reads live entries sequentially and copies
their value slots into one allocation. The destination's element storage
fits within the already bounded Map payload because each source entry
includes the entire aligned value slot as well as a key.

## Integration and verification

Runtime ABI 0.60.0 adds `scatto_rt_map_values(Map*, ArrayDescriptor*) -> Array*`.
The generated caller roots the Map and supplies the static descriptor for
`Array<V>`. The runtime validates Map geometry and the destination layout.
The copied array retains the value type's descriptor for GC traversal.

Verify checker spans, MIR lowering, the symbol inventory and native
insertion order with empty, replaced, zero-sized and managed values.
No new syntax, permissions or adapters are required.
