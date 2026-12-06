# ADR 0149: Reuse confirmed regex misses

Status: implemented under D187. The runtime ABI remains 0.44.0.

## Context and decision

The regex engine already retains its compiled literal finder. Workloads
that match, find and replace against the same immutable log text can
repeat the same failed search. Each worker may retain one confirmed miss
for an eligible input of 512 bytes through 16 KiB. Repeated confirmed
misses on the same pair of address hints admit a snapshot. The admitted
snapshot is an owned copy of the validated input from the completed
negative search. A weak reference gives access to the validated source of
the compiled pattern without retaining the compiled regex.

Each call still resolves every managed operand and checks kind, liveness
and byte bounds. To reuse an entry, the regex must still be live and both
current operands must compare byte for byte with their validated sources.
Exact equality establishes UTF-8 validity and the negative result.
Address hints alone never establish either. A failed comparison uses the
normal validation and search path. The replacement operand is always
validated and its length limit still applies.

## Alternatives and consequences

A second literal finder would duplicate the engine's work. A cache keyed
only by address and GC epoch cannot detect writes through the raw ABI.
An exact-match snapshot keeps the current checks and caps retention at
16 KiB of input per worker. The snapshot can remain until another miss is
admitted or the worker exits. The optimization is intended for repeated
searches of the same subject.

## Verification

Runtime regressions exercise mutation of a cached subject, mismatch and
expiry of the compiled pattern, and an oversized replacement on a hit.
Benchmarks repeat the existing three-language workload and separately
exercise alternating no-match and near-match subjects. See the
[benchmark record](../benches/regex/README.md).
