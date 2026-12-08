# ADR 0184: Immutable Map entry snapshots

Status: implemented under D220 as a BE-03 library operation.

## Context and decision

`std.map.entries<K: Hash, V>(m: Map<K,V>) -> Array<(K,V)>` returns a new
immutable array of key/value pairs in insertion order. Each pair uses the
Map’s retained key and current value. Replacing a key updates the pair at
its existing position. Empty maps return an empty array. The operation has
no effects.

## Alternatives and consequences

Building pairs from separate key and value snapshots requires intermediate
arrays. The native operation reads live entries sequentially and writes
the tuple fields into one allocation. Each result tuple fits within one
source entry stride. The original Map and its aliases remain immutable.

## Integration and verification

Runtime ABI 0.61.0 adds `scatto_rt_map_entries(Map*, ArrayDescriptor*) -> Array*`.
The generated caller roots the Map and supplies the exact static descriptor
for `Array<(K,V)>`. The runtime validates Map geometry and the destination
tuple size and alignment. The result descriptor keeps managed keys and
values visible to the collector.

Verify checker spans, MIR lowering, ABI inventory, insertion order, key
replacement and managed references under GC stress. No new syntax,
permissions or adapters are required.
