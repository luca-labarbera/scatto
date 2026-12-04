# ADR 0139: BE-03 immutable Map key snapshots

- Status: ACCEPTED at the owner's continuing direction on 2026-12-04.
- Decision: D177.
- Scope: one pure `std.map` operation; BE-03 and Map iteration remain open.
- Runtime ABI: `0.38.0`.

## Context

The immutable Map representation stores entries in insertion order, but source
code cannot yet inspect its keys. The approved Map contract makes ordering
deterministic, and `Array<K>` already provides an immutable, GC-described value
for returning a bounded snapshot. Map iteration syntax and callback APIs remain
staged.

## Decision

```text
std.map.keys<K: Hash,V>(m: Map<K,V>) -> Array<K>
```

- Return a new Array of all distinct keys in Map insertion order.
- An empty Map returns an empty Array.
- Replacing a value keeps its original key and entry position in the snapshot.
- The Map, its aliases, and its stored entry order remain unchanged.
- Infer key/value types from the Map argument or accept both explicit generic
  arguments, matching other Map operations.
- Reject non-Map, wrong-arity and non-Hash key cases with the existing
  `E2001`, `E2006` and `E2021` diagnostics and exact source spans.
- The operation is pure and makes no language effect.

The runtime receives the exact Map and Array descriptors. It validates their
object kinds and compatible key-element layout, validates the source Map
geometry and managed text keys, allocates a zero-initialized `Array<K>`, and
copies the insertion-order key words into initialized element slots. The
compiler roots the source Map across this single managed allocation; the
result's Array descriptor lets the collector trace `String` and `Bytes` keys
after the source Map becomes unreachable.

Runtime ABI advances to `0.38.0` with `scatto_rt_map_keys`. Map layout and
SQLite/network adapter ABIs do not change.

## Alternatives and consequences

- Expose a `for key in map` form now: rejected because it needs a separate
  iteration/control-flow contract and would mix syntax with this bounded API.
- Return `Array<(K,V)>`: rejected because the requested operation is key
  enumeration; adding entries would impose a larger managed aggregate layout
  and value-copy contract.
- Return keys in hash-table order: rejected because it is not deterministic
  across per-Map hash seeds and is not the documented logical order.
- Add one Array containing runtime-word-sized slots without a typed
  descriptor: rejected because managed keys require precise GC scanning and
  native memory must match the source `Array<K>` layout exactly.

The call allocates O(n) output, validates each managed key, and copies each
key once. It does not expose mutable storage or promise identity with stored
key objects; immutable managed String/Bytes handles are copied as references.

## Tests and impacted specifications

- HIR/type tests verify generic inference, exact Array element types,
  non-Map/mismatched/hash-ineligible diagnostics and spans.
- MIR verifier tests assert `MapKeys` has `Array<K>` result and a Map operand.
- Runtime tests cover empty Maps, integer and managed String keys, insertion
  order, replacement retaining the original key, descriptor mismatch,
  malformed geometry, and managed keys after the source Map is collected.
- CLI `.sctt` fixture checks empty and populated maps, String and scalar keys,
  retained source values and insertion order under GC stress.
- Update ABI inventory/P7 count, metadata ABI expectations, docs 04/09/17,
  decision register, M3.2 roadmap and STATUS.
- Verify workspace all-targets tests, Clippy, formatter, and Linux/amd64
  emulation when available; distinguish emulation from native Linux.

## Boundaries

D177 adds only a key snapshot. It does not add Map iteration syntax,
`entries`/`values`, a Map builder or mutation, or user-defined `Hash`.
