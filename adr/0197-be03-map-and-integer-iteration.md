# ADR 0197: Direct Map and integer range iteration

Status: implemented under D233 for BE-03.

## Decision

Extend the existing `for name in expression` form. A Map expression is
evaluated once, and the loop holds that immutable value across iterations.
It yields `(K, V)` in insertion order. Replacing a key preserves its
position, and rebinding the source local leaves the current iteration on
its original snapshot.

The contextual form `for i in range(start, end)` evaluates the two Int
bounds once, left to right, and visits `[start, end)` in increasing order.
Equal or reversed bounds produce no items. An existing local, function,
or type named `range` retains ordinary resolution. The contextual form
has no first-class range value.

Both forms retain immutable loop bindings, existing affine checks, async
checkpoints and the cleanup rules for break, continue, return and errors.

## Implementation and consequences

Map iteration reads length once and copies one checked tuple by index into
caller-owned storage. It keeps the Map rooted and builds no intermediate
Array. Runtime ABI 0.62.0 adds the private `scatto_rt_map_entry_at` entry.
The compiler roots each initialized tuple before the next safepoint.

The range path stores only the bounds and current value. It tests
`current < end` before entering the body, increments only on advancing
paths and never computes `end - start`. Every increment starts below an
Int endpoint, so it remains representable even when the end is Int.MAX.
Existing Array iteration keeps its indexed behavior.

## Verification and migration

The native fixture exercises order, replacement, rebind, empty Maps,
managed values across await, signed endpoints, empty ranges and control
flow. Checker coverage includes invalid bounds and immutable bindings.
No existing source migration is required.
