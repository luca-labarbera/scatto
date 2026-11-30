# ADR 0086: proof-gated Map updates and amortized growth

Status: PROVISIONAL. Integrated and verified on current main; runtime-owner
review and the broader performance goal remain open.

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
- Each map operation derives the descriptor layout once and reuses it for the
  source and destination geometry checks instead of recomputing it per step.
- The runtime caches one resolved object view per worker thread, keyed by the
  payload address and the process-wide GC epoch. Every lookup still performs
  managed-worker and safepoint checks. The stop-the-world collector advances
  the epoch before sweeping, invalidating caches on all workers before a freed
  address can be reused.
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

`cargo fmt --all -- --check`, `cargo test --workspace --all-targets --locked`
and workspace Clippy with `-D warnings` passed on the integration head. The
tests cover MIR proof and alias rejection, runtime geometric growth, immutable
differential behavior, cross-worker GC-epoch cache invalidation, and Release
native execution with unique and aliased values. The M4 Pro Map measurements
are recorded in `benches/opt/map_growth/REPORT.md` with raw samples. The
cache-isolated A/B uses adjacent commits `4bcf97f` and `6956cc1`, matching
Scatto compiler binary hashes and differing runtime archive hashes. The
object-view cache reduced paired median process time 15.12% at 4,000 keys,
9.56% at 16,000 keys and 15.22% at 4,000 keys repeated eight times, with 9/10,
9/10 and 10/10 pairs favoring the cache. Scatto remained about 10% slower than
Rust at 4,000 keys, 19% slower at 16,000 and 32% slower in the repeated
workload; no general speed claim is made.

The layout-reuse follow-up at `a80e135` used the same compiler binary as
`cefde74` and different runtime archives, with 30 alternating samples per
workload. It improved paired median wall time 10.67% at 4,000 keys, 16.17% at
16,000 and 13.38% at 4,000 × 8, with 27/30, 28/30 and 30/30 pairs favoring the
candidate. Rust remained faster by about 13%, 22% and 39% for those workloads.
Raw samples are in `benches/raw/map-layout-cache-ab.json`.

The resize path now copies the occupied entry region in bulk after checked
range calculations; it preserves key and value bytes for the normal
descriptor-guided GC scan. A GC-stress test exercises two growth boundaries
with managed String keys. An A/B using the same compiler and different runtime
archives improved paired median time 7.22% at 4,000 keys, 7.45% at 16,000 and
5.19% at 4,000 × 8 over 30 alternating pairs. Raw evidence is in
`benches/raw/map-growth-bulk-copy-ab.json`.

Capacity derived from a power-of-two entry stride now uses a mask and shift;
arbitrary strides retain checked divisibility and division. Tests cover stride
24 and 32. A 20-pair A/B over the bulk-copy runtime improved paired median time
8.98%, 7.28% and 7.98% at the same three workload sizes, with 14-17 pairs
favoring the shift. Raw evidence is in
`benches/raw/map-capacity-power-two-ab.json`.

Together, layout reuse, bulk copy and the power-of-two path improved paired
median process time over the layout-only runtime by 8.53% at 4,000 keys, 7.95%
at 16,000 and 8.28% at 4,000 × 8 across 20 pairs. The combined build remained
about 6%, 16% and 27% slower than Rust on the same workloads. Raw samples are
in `benches/raw/map-growth-final-ab.json`.

Together, layout reuse, bulk copy and the power-of-two path improved paired
median process time over the layout-only runtime by 8.53% at 4,000 keys, 7.95%
at 16,000 and 8.28% at 4,000 × 8 across 20 pairs. The combined build remained
about 6%, 16% and 27% slower than Rust on the same workloads. Raw samples are
in `benches/raw/map-growth-final-ab.json`.

The merged performance and M5.1 head `485ffac` passed formatter, workspace
Clippy with `-D warnings` and `cargo test --workspace --all-targets --locked`
on macOS arm64 and Linux x86_64. Linux used the archive SHA-256
`bc820fc73552bc1699f4156d7d4417440da7ae0dbf0d1bdbc739fea7d0b16221`
and included `release_map_update_keeps_unique_and_aliased_values_correct`.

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

## Decision-register row

| D113 | OPEN | R2 adds proof-gated in-place Map updates with amortized geometric growth, a GC-epoch object-view cache and single-layout reuse inside map geometry checks. Release codegen selects in-place updates only for locally constructed scalar maps whose values and insert results stay in the update chain; aliases, parameters, `using` locals and escaping results keep the immutable path. No Map header, descriptor or runtime ABI layout changes; the internal optimization switch is excluded from cache identity. ADR 0086 is provisional pending owner review, and D114-D118 remain reserved for later performance decisions |
