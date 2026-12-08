# ADR 0181: Checked immutable Array concatenation

Status: implemented under D217 as a BE-03 library operation.

## Context and decision

`std.array.concat<T>(left: Array<T>, right: Array<T>) ->
Result<Array<T>, CollectionError>` returns all left elements followed by all
right elements. Operands must have the same element type. The operation is pure
and preserves both operands. An empty operand allows reuse of the other array.

`CollectionError` is a closed prelude enum with the single payload-free variant
`Limit`. Concatenation checks the sum of the lengths and the destination size
before allocating. The limit is the existing 64 MiB payload cap, counting the
array header and at least one byte per element when the element layout has
zero size. Exceeding the cap returns `Err(CollectionError.Limit)`. A result
exactly at the cap is accepted.

## Alternatives and consequences

Repeated persistent push copies already accumulated elements. Concatenation
of two nonempty arrays uses one allocation and two contiguous copies with
their shared element descriptor. The typed limit lets the caller handle a
valid operation whose result would exceed the allocation cap.

## Integration and verification

Runtime ABI 0.59.0 adds `scatto_rt_array_concat(Array*, Array*) -> Array*`.
The generated caller roots both operands across allocation and maps null to
`CollectionError.Limit`, whose tag is 0. No new syntax, permission or adapter
is needed.

Focused checks cover operand type and arity spans, MIR lowering, runtime
rejection before allocation, and native input order and GC liveness including
aliased and empty inputs.
