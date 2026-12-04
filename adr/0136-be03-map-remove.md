# ADR 0136: BE-03 immutable Map removal

- Status: ACCEPTED; owner-authorized 2026-12-04 as part of continuing the open
  language gaps.
- Decision: D174.
- Scope: one pure `std.map` operation; BE-03 remains open.
- Runtime ABI: `0.37.0`, following the approved JSON-array and scalar accessors in `0.35.0` and `0.36.0`.

## Context

Scatto provides persistent `Map<K,V>` values with `empty`, `len`, `get`,
`contains_key` and `insert`. The BE-03 collection plan also calls for removing a
key. There is no mutable Map interface or removal operation today.

## Contract

```text
std.map.remove<K: Hash,V>(m: Map<K,V>, key: K) -> Map<K,V>
```

- If `key` exists, return a new Map without that key. The source Map and all
  aliases keep their entries unchanged.
- If `key` is absent, return a value observationally equal to the original Map
  without allocating. No pointer-identity guarantee is exposed.
- Preserve the relative insertion order of every remaining entry.
- The key uses the existing closed Hash-capable domain, normalization and
  equality rules. Repeated keys are impossible; removing one key removes one
  entry.
- The call is pure and adds no language effect. Allocation failure follows
  the existing managed-runtime allocation policy.
- No mutable Map, iteration, key enumeration, value enumeration or new error
  type is introduced.

## Runtime and ABI

Add the checked builtin registry entry and MIR `MapRemove { result, map, key }`.
Codegen passes the exact Map descriptor, key kind and normalized key to
`scatto_rt_map_remove`. The runtime validates the managed Map descriptor and
geometry, locates the key with the existing seeded hash table, and copies the
other entries in insertion order into a new managed Map. If the key is absent,
it returns the original pointer. The source Map must remain rooted across any
allocation; new managed values must be published before the allocation is
exposed to later collection. The base runtime ABI advances to `0.37.0`; there
is no SQLite or other adapter ABI change.

## Verification

- Checker tests infer `K`/`V` from a Map argument, enforce Hash-capable keys,
  return `Map<K,V>`, and reject non-Map or mismatched key arguments with
  `E2001` and exact source spans.
- MIR verifier tests require a Map operand, a key matching its key type, a
  Hash-capable key and a Map result with the same type.
- Runtime tests cover absent and present keys, emptying the final entry,
  replacement-independent cardinality, insertion-order preservation, Int and
  managed String keys, managed values under GC stress and malformed geometry.
- Cranelift emits only the versioned runtime symbol and passes the exact
  descriptor/key kind/key operands.
- CLI `.sctt` tests demonstrate source aliases retain the original Map while
  the returned Map reflects removal and replacement of a missing key is a
  no-op.
- Update the stdlib, API, ABI/native-symbol inventory, decisions register,
  BE-03 roadmap and `STATUS.md` together. Gate formatting, targeted affected
  tests and Clippy locally on the SSD before the workspace integration run.

## Boundaries

D174 closes only Map removal. It does not complete BE-03 or add iteration,
`keys`/`values`/`entries`, ranges, array search, mutation or builder APIs. The
base Map layout and adapter ABIs remain unchanged.
