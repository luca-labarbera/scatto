# ADR 0180: Immutable Array reversal

Status: implemented under D216 as a BE-03 library operation.

## Context and decision

`std.array.reverse<T>(values: Array<T>) -> Array<T>` returns the input
elements in reverse order. The operation is pure and supports the existing
Array element types. Source values and their aliases remain immutable.

The runtime validates the source geometry and allocates an Array with the
same element layout and length. It copies each element once. Empty,
single-element and zero-sized-element arrays can reuse the original value.
The result fits within the source's allocation bound.

## Alternatives and consequences

Repeated persistent insertion copies earlier elements. An in-place operation
would require an ownership proof and a separate native path. Use one fresh
allocation for nontrivial inputs and preserve the existing garbage collector
descriptor.

## Integration and verification

Runtime ABI 0.58.0 adds `scatto_rt_array_reverse(Array*) -> Array*`. The
generated caller roots the input across allocation. This operation adds no
permissions, adapter or syntax.

The focused checks cover compile-time argument errors, MIR lowering,
the native symbol inventory, and a Release program under GC stress with
empty, single-element and nested managed values.
