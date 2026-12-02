# ADR 0121: Promote synchronous scalar locals to Cranelift SSA

Status: accepted and implemented as D159 on 2026-12-02. No MIR or ABI change.

## Decision

Represent synchronous scalar `Parameter`, `Let` and `Temporary` locals as
Cranelift SSA variables instead of explicit stack slots. This removes redundant
loads/stores and lets Cranelift construct merge values at CFG joins. Keep Unit,
aggregate, managed, `Using`, async/frame, and any local without a supported
machine scalar on the existing storage path. Parameter ABI indexing and hidden
aggregate return pointers remain unchanged.

The pass applies in Debug and Release because it changes local storage only;
checked arithmetic, traps, ownership, roots, and language semantics are
unchanged. `SCATTO_OPT_LOCAL_SSA=0`, `off` or `false` disables it for paired
comparisons. The effective setting participates in both Debug and Release
artifact-cache identities.

## Evidence

`benches/opt/codegen_switch/run.py` compares identical Release builds with the
switch off and on. The `stats_workload` result and raw samples are stored at
`benches/raw/local-ssa-stats-workload-paired-ab-2026-12-02.json`. The native
conformance test exercises scalar parameters and mutable locals through loops
and branch joins in both Debug and Release, with the pass enabled and disabled.
