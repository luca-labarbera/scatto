# ADR 0178: Checked immutable Array slice

Status: implemented under D214 as a BE-03 library operation.

## Context and decision

Add pure `std.array.slice<T>(values: Array<T>, start: Int, end: Int) ->
Result<Array<T>, IndexError>` with the same element restrictions as
`std.array.get`. Bounds are half-open and must satisfy
`0 <= start <= end <= array.len(values)`. Equal bounds produce an empty
array, including at the end of the source. Invalid bounds return
`IndexError.OutOfBounds`.

A successful slice copies only the selected elements in order into a fresh
managed Array with the same element descriptor. Both arrays retain immutable
value semantics. The runtime validates bounds before allocating, then copies
the range once. The result's capacity is its length and its storage is bounded
by the already validated source geometry.

## Alternatives and consequences

A view would keep the complete source allocation alive and require a second
array representation. A loop using repeated persistent push can perform
quadratic copying. The native operation allocates once and copies only the
selected range.

## Integration and verification

Runtime ABI 0.57.0 adds `scatto_rt_array_slice(Array*, i64, i64) -> Array*`.
The generated caller roots the source across allocation and maps null to
`IndexError.OutOfBounds`. It reuses the result layout used by `array.set`.
No new syntax, permissions or adapter are required.

Verify diagnostic codes and spans, rejection of malformed MIR, half-open and
empty bounds, extreme signed indices, and nested managed values under GC
stress in Debug and Release. Keep the ABI inventory, standard-library
reference and BE-03 ledger in sync.
