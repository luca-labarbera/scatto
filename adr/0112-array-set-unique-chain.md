# ADR 0112: Proof-gated unique `Array.set` chains

Status: IMPLEMENTED for a narrow Release-only slice; the public Array
contract remains immutable.

Date: 2026-12-01

## Context

`std.array.set` has persistent value semantics. Its current runtime operation
allocates a new array and copies every element. A private local construction
chain can avoid repeated whole-array copies when MIR proves that the buffer is
fresh and no observable alias can see a write.

## Decision

- Release codegen computes a fail-closed MIR side plan for scalar-element
  arrays. A candidate is a non-parameter local seeded by `array.empty` or the
  sole-use result of the existing immutable `array.push`, followed by at least
  one `array.set` operation on a load of that same local.
- The proof rejects array parameters, observable aliases, calls/aggregates or
  returns carrying the candidate, async/frame functions, checkpoint paths,
  `using` locals and resource-bearing functions. Compiler-created aggregate and
  pattern temporaries are followed only when each carried array value has no
  use beyond the same update chain.
- Marked sites call `scatto_rt_array_set_unique`. The runtime validates the
  object descriptor and checked index exactly as the immutable operation does,
  writes only the scalar element bytes, and returns the same object address.
  It does not allocate or alter the array header, capacity, or GC layout.
- Debug builds and all unproven Release sites retain `scatto_rt_array_set`.
  No public syntax, return type, bounds diagnostic or value semantics change.
- The new runtime entry point advances the internal runtime ABI from `0.29.0`
  to `0.30.0`; its symbol is included in `ALL_RUNTIME_SYMBOLS`,
  `docs/22-native-adapter-inventory.md` and the P7 classification.
- The optimization is enabled by default in Release codegen. The resolved
  `SCATTO_OPT_ARRAY_UNIQUE` value is part of the executable-cache identity so
  differential builds cannot reuse one another's artifacts.

## Alternatives

- Mutate every array set in place: rejected because ordinary values may have
  aliases and the public contract remains persistent.
- Copy any loaded local before the first write: deferred because it needs a
  separate proof that the source is not observable and is not required for the
  fresh construction slice.
- Add Array capacity or optimize `Array.push`: deferred; neither is needed for
  unique set chains, and a capacity field would change object layout.
- Use reference counting or copy-on-write in the runtime: rejected for this
  slice because it changes allocation/root paths and does not replace compiler
  proof of non-observability.

## Consequences

Repeated updates of a proven fresh local avoid one allocation and full-array
copy per `set` call after the seed. Inputs that do not fit the proof preserve
the previous immutable operation. The candidate does not include managed
element updates, `Array.push` mutation, runtime capacity changes or Map logic.

No performance result is claimed here: the current benchmark harness does not
measure this exact operation with an equivalent cross-language workload.

## Tests and evidence

The MIR suite covers a fresh multi-set chain, ignored results and results stored
to another local; it rejects observable aliases, array parameters, returned
arrays, async/frame and checkpoint paths, `using` locals and resource-bearing
functions. The runtime unit test verifies same-address replacement and
negative/out-of-range checks. Native conformance compares Debug and Release
results under `SCATTO_GC_STRESS=1`, including fresh chains, ignored/other-local
results and an observable alias case. Exact command outcomes are in `STATUS.md`.

## Migration

Compiler, standard-library metadata and runtime archive must all report ABI
`0.30.0`. Existing immutable binaries are rebuilt or rejected by the existing
ABI match; no source migration is required.

## Impacted specifications

- `docs/04-runtime-abi.md`
- `docs/22-native-adapter-inventory.md`
- `docs/implementation/multicore/P7-ADAPTER-CLASSIFICATION.md`
