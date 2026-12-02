# ADR 0119: Release trusted container reads

Status: Accepted and implemented as D157 on 2026-12-02. Runtime ABI: `0.32.0`.

## Context

Checked Array and Map reads resolve the managed object through the heap's
payload-to-header index and perform the ordinary safepoint path. Synchronous
Release code already has compiler-owned roots and exact static descriptors for
these objects. A descriptor-backed helper can validate the object header and
payload layout directly while keeping index and map-entry checks.

## Decision

Add private runtime ABI entry points `scatto_rt_array_len_trusted`,
`scatto_rt_array_get_trusted` and `scatto_rt_map_get_trusted` in ABI `0.32.0`.
They are callable only from generated code that satisfies their unsafe FFI
contract. The caller must pass a live object base held in a compiler root, its
exact readable static descriptor, and run on the managed thread. The runtime
checks the object header, descriptor identity, kind, payload bounds and
container geometry. Array access preserves negative and out-of-range behavior;
Map access accepts only unmanaged scalar keys and preserves lookup semantics.

Release `Array.len/get` uses the trusted helpers by default. Setting
`SCATTO_OPT_TRUSTED_ACCESS=0`, `off` or `false` restores the checked path. Map
`get` needs both the master switch and explicit opt-in via
`SCATTO_OPT_TRUSTED_MAP_ACCESS=1`, `on` or `true`; it remains disabled by
default because measured Map workloads vary. String and Bytes keys always use
the checked helper because hashing/equality can enter managed text handling.
Debug, async and checkpoint paths always use checked helpers.

The compiler emits trusted imports only when a synchronous function needs
them. Effective switches participate in Release artifact-cache identity. The
source API and value semantics do not change.

## Safety and fallback

The compiler roots the container for the call and supplies the descriptor
derived from the exact MIR container type. The runtime helper is unsafe because
an arbitrary native caller could violate that contract; it is not a public
source-level pointer API. It validates metadata and sizes before reading
container contents. Unsupported execution contexts, managed Map keys and
disabled switches retain the existing checked path.

## Performance evidence

Only workload-specific results from the paired trusted-access benchmark may be
claimed. Array and Map results are reported separately; the Map opt-in stays
off by default unless broader evidence supports changing that default.
