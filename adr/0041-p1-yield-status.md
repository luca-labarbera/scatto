# ADR 0041: add the poll `Yield` status (ABI 0.15.0)

Status: PROVISIONAL. The status constant and the runtime re-dispatch path are
implemented and tested with a synthetic callback. No generated poll emits
`Yield` yet, because the resumable poll entry is still open. Owner review
remains required before this is described as a working fairness mechanism.

Date: 2026-11-28

Implementation commit: `7291ad2`.

Benchmark commit: `6b2e43a`.

## Context

ADR 0033 defines three distinct control results: `Ready`, `Pending` and
`Yield`. `Pending` means the task is blocked on a wake source; `Yield` means
the task is still runnable but exhausted its per-poll work budget or should
let another task run. Publishing both as the same status would make the
scheduler unable to distinguish "wake me" from "run me again".

ABI `0.14.0` defined only `TASK_STATUS_READY = 0` and
`TASK_STATUS_PENDING = 1`. A poll returning any other value was treated as a
failure and the task was removed.

## Decision

- `TASK_STATUS_YIELD = 2` is added to `scatto-abi` and to
  `crates/scatto-runtime/src/task.rs`.
- The runtime duplicates the constant rather than importing it, because the
  conformance and CLI harnesses compile `scatto-runtime/src/lib.rs` with raw
  `rustc` and only `--extern getrandom`. Adding a dependency breaks both
  harnesses, so the two definitions must stay equal by review and by the
  behavioural test below.
- On `Yield` the runtime requeues the same task exactly once, keeps it
  `Runnable`, does not touch any waiter edge, does not reset the await poll
  guard, and returns it to the driver. A full queue at that point is a
  fail-closed runtime failure, matching the waiter wake policy.
- `READY = 0` and `PENDING = 1` keep their meaning. Nothing is renumbered.

## Consequences

- The runtime ABI advances to `0.15.0`.
- Old runtimes compiled against `0.14.0` would treat `2` as a failure. That is
  why the version is bumped: generated code and runtime must be rebuilt
  together.
- No source-level syntax changes. `Yield` stays internal until the compiler
  emits it at an approved checkpoint.

## Verification

- `crates/scatto-runtime/src/task.rs`: `yield_requeues_the_same_task_until_it_completes`
  drives a synthetic callback that yields twice and then completes; it asserts
  three polls, the correct result and removal of the record.
- `crates/scatto-conformance/tests/fixtures/yield_status_probe.c` and
  `yield_status_requeues_across_the_c_abi` exercise the public C ABI directly:
  a poll yields twice, then returns `Ready`, and `task_await` copies the result
  exactly once.
- `crates/scatto-conformance/tests/native_mir.rs` contains the ignored
  `p1_yield_dispatch_microbenchmark`; raw reference-host measurements are in
  `benches/raw/p1-yield-dispatch-microbench.md`.
- `crates/scatto-abi/src/lib.rs` asserts `TASK_STATUS_YIELD == 2`.
- `cargo test -p scatto-runtime -p scatto-abi -p scatto-conformance` and
  `cargo clippy --workspace --all-targets -D warnings` pass at the
  implementation commit.
