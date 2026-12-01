# ADR 0094 — BE-03 Array emptiness

Status: implemented as a BE-03 library slice.

## Context

BE-03 proposes a pure emptiness predicate alongside the existing length
operation. The predicate applies to any supported element type and does not
inspect an element.

## Decision

Expose `std.array.is_empty<T>(xs: Array<T>) -> Bool`. Use the same type
inference and argument checking as `std.array.len`. Evaluate the argument
once and compare the checked native Array length with zero.

## Alternatives and consequences

A new runtime entry point would duplicate the length check and require an
ABI change. Lowering to the existing ArrayLen and integer comparison MIR
adds no allocation or runtime symbol. The source addition is compatible with
existing projects.

## Tests and impacted specifications

The native fixture covers both an empty and a populated Array of managed
strings and uses both inferred and explicit type arguments. The negative
fixture asserts E2001 at a non-Array argument and E2006 at a call with no
argument. The standard library catalog and signature list record the new
builtin. The CLI immutable-container test invokes the predicate on empty and
populated Int arrays under normal and GC-stress execution. The targeted offline
locked test passed on 2026-12-01 main; D132 remains OPEN pending owner review.
Further BE-03 APIs remain staged.
