# ADR 0120: Managed elements in proof-gated `Array.push`

Status: accepted and implemented as D158 on 2026-12-02. Runtime ABI stays `0.32.0`.

## Decision

Extend the existing unique-array MIR proof so Release `Array.push` may append
recursively copyable, non-affine elements, including managed references. Keep
the existing scalar-only restriction for in-place `Array.set`. Reject
Error, Unit, unresolved type parameters, Tasks, Resources and composites that
contain any of them. The optimizer also retains its existing exclusions for
parameters, observable aliases/escapes, async frames, checkpoints, `using`
bindings and resource-bearing functions. Every unproven path uses immutable
push.

The runtime copies the complete element representation into a slot beyond the
published array length, then advances the length. During capacity growth,
generated roots keep the array and source element alive across allocation and
collection. The current collector is precise, nonmoving and stop-the-world; it
scans array elements only through `length`, so it never observes an incomplete
managed slot. No runtime symbol, object layout or ABI signature changes.

## Future collector constraint

A concurrent or generational collector could observe writes to published
managed arrays and would need an appropriate write barrier. Keep this path
disabled or add a separately reviewed barrier before changing those GC
semantics.

## Evidence

The GC-stress runtime test appends 24 separately allocated Strings and forces
collection during each growth. Native Debug/Release conformance compares
outputs under GC stress and checks the final managed element. The paired 4,096
String workload and raw measurements are in
`benches/opt/array_push_managed/` and
`benches/raw/array-push-managed-paired-ab-2026-12-02.json`.
