# ADR 0113: Proof-gated amortized scalar `Array.push`

Status: IMPLEMENTED for a narrow Release-only slice; the public Array contract
remains immutable.

Date: 2026-12-01

## Context

Immutable `array.push` allocates and copies the full prefix on every append.
Building an array in a loop therefore has quadratic copy cost. Release can
avoid that cost for a fresh local scalar array when its single static push site
is in a loop and the result is committed back without exposing an alias.

## Decision

- Release MIR may mark one `ArrayPush` site only for a local seeded by a fresh
  `array.empty`, with scalar non-Unit elements, in a cyclic block. The function
  must be synchronous and free of resource/checkpoint paths; array parameters,
  returns, aliases, and escaping values are rejected.
- The marked push result must have exactly one use: a store directly back to
  the candidate local in the same block, before another load of the old local.
  Any additional push site, ignored result, or result stored elsewhere rejects
  the push optimization for that candidate.
- The private `scatto_rt_array_push_unique` helper mutates in place only when
  capacity is available. At capacity, it allocates a geometrically larger
  array, copies the old scalar elements and appends the new element. The old
  array remains unchanged on the allocating path.
- The second word in `ArrayHeader` records capacity. Legacy zero values mean
  capacity equals length. Runtime validation checks capacity against object
  payload size.
- Growth falls back to exact `new_length` capacity when geometric slack would
  exceed `GC_MAX_ALLOCATION` but the exact allocation fits. Thus the optimized
  path cannot reject an append earlier than immutable push.
- Generated roots keep the source array live across allocation-triggered GC.
  Runtime safety contracts also require the scalar element storage to remain
  readable for the call. Managed-element arrays remain immutable.
- Debug builds and all unproven Release code continue to call immutable push.
  Runtime ABI advances to `0.31.0`, and the new symbol is in the native
  inventory and P7 classification.

## Alternatives

- Mutate every array push: rejected because the persistent public value
  semantics require alias isolation.
- Support managed elements: deferred because growth needs pointer-aware root
  layout and write-barrier handling; this ADR explicitly covers scalar values.
- Always allocate the exact next length: rejected for the proven loop case
  because it retains quadratic copy cost.

## Consequences

Repeated appends through the proven loop site use amortized linear copying;
unproven programs preserve immutable behavior. Capacity becomes part of the
private runtime object header while retaining interpretation of old zero
reserved words.

## Tests and evidence

MIR and native tests cover repeated loop appends, allocation growth, aliasing,
an ignored push after a committed push, a result diverted to another local,
unsupported element kinds, and Debug/Release behavior under GC stress. A
separate paired on/off repeated-push benchmark measured 6.564 ms immutable and
2.515 ms optimized (2.684x paired median speedup) for 4,096 appends on macOS
arm64. The measurement includes process startup and applies only to this
synthetic loop. Raw samples are in
`benches/raw/array-push-paired-ab-2026-12-01.json`; it does not establish general
Array performance.

## Impacted specifications

- `docs/04-runtime-abi.md`
- `docs/22-native-adapter-inventory.md`
- `docs/implementation/multicore/P7-ADAPTER-CLASSIFICATION.md`
- `docs/00-decisions.md`
