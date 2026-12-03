# ADR 0133: BE-03 Map length

- Status: ACCEPTED; owner-authorized 2026-12-03 as part of the direction to
  continue implementing the open language gaps.
- Decision: D171.
- Scope: one read-only `std.map` operation; BE-03 remains open.
- Runtime ABI: `0.34.0`.

## Context

Scatto already exposes `std.map.get`, `contains_key`, and `insert`, and the
runtime stores the logical number of entries in each opaque Map header. The
BE-03 language plan lists `map.len` as a basic collection operation. Callers
currently have no way to inspect cardinality without tracking it separately.

## Contract

```text
std.map.len<K: Hash, V>(m: Map<K, V>) -> Int
```

- Return the number of distinct keys currently present in `m`.
- An empty Map returns zero. Inserting a new key increases the count by one;
  replacing the value for an existing key leaves the count unchanged.
- Read the logical entry count, never hash-table capacity or allocated bytes.
- The call is deterministic, pure, non-allocating and adds no effect.
- Preserve the existing Map identity, Hash constraint, key normalization,
  iteration order, equality and persistence semantics.
- Do not add iteration, removal, key/value enumeration or mutable access.

## Runtime boundary

Add `scatto_rt_map_len(*const u8) -> i64` to the versioned base runtime symbol
inventory. It reads the validated opaque Map header, checks that the logical
length fits Scatto `Int`, and fails closed on malformed object geometry. The
compiler and runtime must ship with the exact ABI `0.34.0`; there is no
standalone descriptor parameter and no adapter ABI change.

## Required verification

- HIR/type tests enforce one Map argument, preserve key/value type inference
  and reject Array or non-Map arguments.
- MIR and Cranelift tests verify a typed `MapLen` operation and the exact
  runtime symbol call.
- Runtime tests cover empty maps, insertion, replacement, Int and managed
  String keys, malformed geometry and GC-stress use.
- A `.sctt` CLI fixture checks and runs the public operation under GC stress.
- Update the stdlib, library API, runtime ABI inventory, decisions register,
  BE-03 roadmap and `STATUS.md` together.
- Formatter, focused affected tests and workspace Clippy with warnings denied
  pass on macOS. Full workspace tests are reserved for the next integration
  gate rather than repeated per edit.

## Boundaries

This operation does not complete BE-03. Map iteration/removal, integer-range
iteration, array slicing/concatenation/reversal/search and other collection
APIs remain separate tranches. It does not expose Map capacity or change the
Map object layout.
