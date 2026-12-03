# ADR 0037: P1 async frame payload activation

Status: PROVISIONAL. The full frame payload and root descriptor are emitted
and validated, but executable suspension is not implemented.
Owner review remains required before this becomes a release claim.

Date: 2026-11-28

## Context

ADR 0036 introduced verifier-owned `AsyncFrame` metadata while leaving the
runtime payload and Ready-only poll unchanged. The next step in
`docs/25-p1-resumable-frame-contract.md` is to materialize that frame in
codegen so `TaskCreate` and an async process entry use the same size,
alignment, hidden header, spill storage and precise root descriptor.

This changes the bytes copied by `task_new`: they now cover the complete
compiler frame rather than only the source result and parameters. The
resumable-frame contract requires an ABI bump for that layout change even
though the runtime symbol signatures and poll status set are unchanged.

## Decision

- Codegen creates a zero-filled static image for every verified async frame.
- `TaskCreate` copies a stack frame of the exact `AsyncFrame::size` and
  `AsyncFrame::align`, overlays source arguments at their existing offsets and
  passes frame-size, frame-alignment and a frame-specific root descriptor to
  `scatto_rt_task_new`.
- The async `ProcessMain` wrapper performs the same zero-initialised allocation
  and metadata handoff instead of using a null zero-size payload.
- Root descriptors cover every managed result, parameter and conservatively
  reserved local in the frame while declaring the complete frame extent.
- Source result and parameter offsets remain unchanged. Hidden-header and spill
  bytes are initialized to zero by construction.
- The poll wrapper remains Ready-only. It does not read the hidden header,
  resume at a saved instruction, return Pending or claim executable suspension.
- Runtime ABI advances from `0.13.0` to `0.14.0`.

## Alternatives

- Keep ABI `0.13.0`: rejected because `task_new` now receives a different
  payload layout and stale cached binaries must not be mixed with the new
  frame contract.
- Defer frame allocation until Pending is implemented: rejected because it
  would leave root descriptors unexercised and allow zero-size async frames to
  bypass the documented hidden-header contract.
- Keep the source payload and infer extra bytes in the runtime: rejected
  because the runtime does not own source layout and the verifier could not
  reject a mismatched frame.
- Allocate an untyped heap buffer outside the task table: rejected because it
  would require an unrooted extension of the task lifetime and duplicate the
  bounded payload policy.

## Consequences

- Every async task on the native path carries at least the 16-byte hidden
  header, including `async fn main() -> Unit`.
- Task payload copying and GC root validation now exercise the same verified
  frame description used by future resume lowering.
- Compiler/runtime caches keyed by ABI invalidate `0.13.0` artifacts.
- Ready-only behavior, source syntax and public task semantics are unchanged.
- Pending/resume, state dispatch, exact liveness and removal of the Ready-only
  wrapper remain open.

## Verification

- `async_process_entry_runs_lazy_nested_and_aggregate_tasks`
- `async_process_entry_passes_zeroed_verified_frame`
- `async_main_builds_runs_and_preserves_lazy_task_evaluation`
- Existing MIR verifier tests for frame offsets, hidden-header fields,
  deterministic spills and tamper rejection.
- Two reversed-order full B0/B1 A/B runs against `fe4ee75`; pooled 40-sample
  medians remain within the provisional 10% single-worker gate.

## Impacted specifications

- `docs/04-runtime-abi.md`
- `docs/12-roadmap.md`
- `docs/19-implementation-plan.md`
- `docs/22-native-adapter-inventory.md`
- `docs/25-p1-resumable-frame-contract.md`
- `STATUS.md`
- `docs/implementation/multicore/STATUS.md`
