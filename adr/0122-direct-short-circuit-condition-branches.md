# ADR 0122: Lower short-circuit conditions directly to CFG branches

Status: accepted and implemented as D160 on 2026-12-02. No syntax or ABI change.

## Decision

When `&&` or `||` is used as an `if` or `while` condition, lower it recursively
to control-flow branches instead of materializing an intermediate Bool value.
Keep the existing value-producing short-circuit lowering when an expression
needs to return a Bool.

The left operand is evaluated first. For `&&`, its false edge skips the right
operand; for `||`, its true edge skips it. Right-side calls, effects and traps
therefore remain confined to the selected CFG path. The MIR verifier still
checks block reachability, types, and branch targets. `SCATTO_OPT_CONDITION=0`,
`off` or `false` selects the previous lowering for controlled comparison. The
setting participates in Debug and Release artifact-cache identity.

## Evidence

MIR-shape and semantic regressions cover `if`, `while`, value context, a
right-side effect and a potentially trapping division on a skipped path. The
paired Digit Squares A/B and raw samples are stored at
`benches/raw/condition-branch-digit89-paired-ab-2026-12-02.json`.
