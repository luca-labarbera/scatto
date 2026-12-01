# ADR 0096 — BE-03 Map key membership

Status: proposed implementation slice; D134 remains OPEN pending owner review.

## Context

BE-03 stages common collection APIs. `std.map.get` already performs a checked
hash lookup and returns an optional value. Callers that only need membership
should not have to materialize and root an `Option<V>`.

## Decision

Propose `std.map.contains_key<K: Hash,V>(m: Map<K,V>, key: K) -> Bool`. The
checker uses `Map<K,V>` inference and the same Hash-capability validation as
`map.get`. MIR represents membership explicitly. Native lowering reuses the
existing `scatto_rt_map_get` lookup and checks its null/non-null address result;
this performs no value allocation and adds no ABI entry. The map and key remain
live MIR operands across the call, preserving existing collector-root rules.

## Alternatives and consequences

Using `map.get` at source level would construct an `Option<V>` and may copy or
root a managed value even when callers only need membership. A separate
runtime function would duplicate the lookup and require ABI maintenance. The
proposed lowering keeps lookup semantics and supported key kinds identical to
`map.get`.

## Tests and impacted specifications

Native MIR coverage checks present and absent managed String keys with GC
stress enabled. A negative type fixture checks that a mismatched key is
rejected. The generic builtin registry, checker, MIR verifier/lowering,
Cranelift, standard-library catalog and API signature list are affected.
No migration is required for existing programs. BE-03 and other Map APIs stay
open.
