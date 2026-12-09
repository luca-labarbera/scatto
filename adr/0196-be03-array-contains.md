# ADR 0196: Array membership with existing equality

Status: implemented under D232 as a BE-03 library operation.

## Context and decision

`std.array.contains<T>(values: Array<T>, needle: T) -> Bool` evaluates its
arguments once, in source order. It reads items in increasing index order
and returns true at the first item equal to the needle. Empty arrays and
misses return false. The element type must support the existing `==`
operation, including eligible tuples, records and enum payloads. Float
comparison inherits `==` behavior for NaN and signed zero. Explicit
type arguments must agree with the operands.

## Implementation and consequences

Lower the scan to existing MIR array reads, comparisons and control flow.
Store the evaluated inputs in typed locals so GC roots and expression
evaluation order follow the usual MIR rules. The scan is synchronous,
including when invoked inside an async function. It uses no additional
managed Array and introduces no runtime symbol, ABI change, new effect
or syntax.

The checker reuses the existing equality capability. Native verification
covers empty, hit and miss cases, managed structural equality, IEEE floats
and operand evaluation order. Rejected calls report operand or call spans.
