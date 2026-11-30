# ADR 0083: proof-gated Map updates and amortized growth

Status: PROVISIONAL. Implementation candidate; runtime owner review and
integration-head reruns remain required.

## Context

Persistent `Map.insert` copies all entries and rebuilds the lookup table for
every update. That cost is avoidable for a narrowly proven local construction
whose map value cannot be observed through another binding. Repeated distinct
inserts also copy the full map each time. The runtime has a collector and
multiple workers, so an optimization must preserve the existing root protocol,
immutable observable behavior and runtime synchronization contract.

## Decision

- In Release code generation, a fail-closed MIR pass marks inserts only for a
  local map built from `map.empty`, with scalar key/value types, and with every
  map load and insert result consumed only by the same local update or a
  scalar `map.get`. Parameters, `using` locals, escaping values, aliases and
  unsupported value types stay on the existing immutable path.
- The new MIR operation lowers to an internal runtime symbol. Replacing an
  existing value writes in place. A new key uses spare capacity in place or
  grows geometrically; observable aliases never select this operation.
- Unique maps allocate entry capacity geometrically. Capacity is derived from
  the validated table offset and entry stride; `MapHeader`, descriptor layout,
  ABI version and public language behavior do not change. The immutable insert
  path remains available and accepts maps with spare capacity.
- Map runtime helpers pass one validated payload size through their internal
  lookup and table rebuild work. Text-key validation remains checked; paired
  text equality resolves both objects together.
- The candidate remains provisional until owner review confirms the new
  in-place write and allocation behavior against the current worker and GC
  protocol. The optimization is disabled in Debug builds and can be disabled
  for controlled Release comparisons with `SCATTO_OPT_MAP_UNIQUE=0`.

## Alternatives

- Mutate all maps in place: rejected because ordinary values may be aliased.
- Add an entry-capacity field to `MapHeader`: rejected because it changes the
  runtime layout and ABI.
- Replace immutable insertion globally: rejected because it changes
  observable alias behavior.
- Use a shared side table or a second map implementation: deferred; derived
  capacity reuses the existing allocation and table layout.

## Consequences

The immutable path remains the fallback for every unproven case. The proven
local path can update existing scalar values in place and amortize distinct
inserts, while grown objects retain spare entry slots. Map reads continue to
validate live managed objects and table bounds. The internal optimization
switch is not part of cache identity; A/B builds must use separate `SCATTO_HOME`
roots or compiler binaries.

## Tests and evidence

`cargo fmt --all -- --check` and `cargo test --workspace --locked` passed on
the implementation branch. The tests cover MIR proof and alias rejection,
runtime geometric growth, immutable differential behavior, and Release native
execution with unique and aliased values. No performance claim is made by this
ADR; existing benchmark reports are historical inputs pending rerun against
the integration head.

## Migration and impacted contracts

No source migration, descriptor change or ABI version bump is intended. The
new symbol is internal and added to the native adapter inventory. A failure in
proof validation leaves the immutable path selected. Revisit this ADR before
release or if the collector becomes concurrent/moving or changes root
publication rules.

Impacted files: `crates/scatto-mir/src/map_update.rs`, MIR model and verifier,
Cranelift lowering, `crates/scatto-runtime/src/lib.rs`, ABI symbol inventory
and P7 classification, runtime and native conformance tests. Related contracts: `AGENTS-OPTIMIZATION.md`,
`docs/extensions/45-opt-runtime-contract.md` and `docs/extensions/47-opt-roadmap.md`.
