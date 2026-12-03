# ADR 0036: P1 async frame description

Status: PROVISIONAL. The metadata is implemented and verified. ADR 0037
subsequently activates the full-frame payload and root descriptor; executable
state dispatch and Pending suspension remain absent. Owner review remains
required before this becomes a release claim.

Date: 2026-11-28

## Context

`docs/25-p1-resumable-frame-contract.md` defines the layout required before
the compiler can suspend an async function. The live compiler still emits a
poll wrapper that calls the synchronous MIR body once and returns Ready. It
does not have a place to store the documented source offsets, hidden header,
spilled locals or resume map.

Adding state dispatch and changing the task payload directly would combine an
internal representation change with an unversioned runtime ABI change. It
would also leave the verifier unable to reject stale or malformed metadata.

## Decision

Add an internal, versioned `AsyncFrame` description to every MIR async
function:

- version `1`;
- canonical payload type `tuple(result, parameters...)`;
- source payload size, alignment and `source_end`;
- the 16-byte hidden header represented as four `U32` fields;
- every non-parameter local as a conservatively retained spill slot, ordered
  by local ID;
- resume states assigned in deterministic block/instruction order, starting at
  state 1, with `resume_state_count` excluding start state 0. Each await is a
  CFG boundary: its resume block begins at instruction 0 with one
  frame-backed task-handle reload immediately followed by exactly one
  `TaskAwait` for that value, as normalized by ADR 0038;
- frame size and alignment capped at 1 MiB and 64 bytes respectively.

The MIR verifier recomputes the complete description from the function and
layout table. It rejects a missing frame on an async function, a frame on a
synchronous function, a mismatched payload, tampered offsets or an invalid
alignment. A `TaskCreate` payload must be exactly the target frame payload.

This ADR does not change the task payload, the poll status set or any source
behavior. The current poll wrapper continues to return Ready. Root-descriptor
emission and zero-initialisation are the next implementation step and must use
this metadata rather than infer a second layout.

## Alternatives

- Keep using only the source payload type: rejected because it cannot express
  the hidden header or appended spill slots.
- Infer the frame layout in Cranelift: rejected because it would duplicate
  MIR layout rules and give the verifier no authoritative metadata.
- Extend `TaskCreate` immediately: rejected for this slice because it requires
  a runtime ABI bump and executable resume-state tests before the metadata is
  proven correct.
- Store untyped byte blobs only: rejected because the verifier could not
  validate field types, alignments or pointer-bearing slots.

## Consequences

- The next compiler step can build the zero-initialised header and extended
  root descriptor from one checked description.
- No existing source program changes result, and no public syntax or runtime
  symbol is added.
- The verifier's conservative spill set may reserve storage for locals that
  later liveness analysis can remove. Correctness takes precedence over frame
  size until the exact-resume implementation is benchmarked.
- At the metadata-only stage the runtime ABI remained `0.13.0`. ADR 0037 is
  the first payload-layout change and advances it to `0.14.0`.

## Verification

- `async_frames_preserve_payload_offsets_and_reserve_the_hidden_header`
- `async_resume_points_and_managed_locals_are_deterministic`
- `verifier_rejects_tampered_or_missing_async_frames`
- The existing MIR, runtime, conformance, native and CLI suites remain green.

## Impacted specifications

- `docs/25-p1-resumable-frame-contract.md`
- `docs/12-roadmap.md`
- `docs/19-implementation-plan.md`
- `STATUS.md`
- `docs/implementation/multicore/STATUS.md`
