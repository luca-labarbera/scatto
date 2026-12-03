# ADR 0038: P1 await boundary normalization

Status: PROVISIONAL. The MIR normalization and verifier invariant are
implemented and tested. Executable resume remains absent and the current poll
wrapper still returns Ready. Owner review remains required before this
becomes a release claim.

Date: 2026-11-28

Implementation commit: `fd795c0` (`feat: normalize await resume blocks`).

## Context

The P1 resumable-frame contract requires every `await` to start a CFG block so
the runtime can re-enter at a recorded state instead of at an instruction in
the middle of a block. The frame descriptor can record `instruction: 0`, but
that value alone is produced by normalization and therefore cannot prove that
the lowered block is safe to replay.

MIR values are block-local and blocks have no parameters. A `TaskAwait` needs
a task value, so it cannot be the literal first instruction after a split
unless the IR or ABI grows block parameters or a local-typed await operand.
The existing lowering instead promotes the task handle to a frame-backed
temporary before the split.

## Decision

Normalize every await into the following canonical shape:

1. The current block stores the task handle in a temporary local.
2. The current block terminates with `Goto(resume_block)`.
3. The resume block begins with exactly one pure `LoadLocal` of that temporary.
4. The next instruction is exactly one `TaskAwait` whose task operand is the
   result of that reload.
5. The resume point records the resume block at instruction `0`.

The verifier recomputes the frame and enforces the complete block prefix, not
just the recorded instruction index. It rejects:

- a resume point whose instruction is not `0`;
- a missing resume block;
- a resume block without exactly one await;
- any instruction before the task-handle reload;
- a first instruction other than that reload;
- an instruction other than `TaskAwait` immediately after the reload;
- a `TaskAwait` that does not consume the reloaded value;
- multiple awaits in one block.

The lowerer promotes values that must survive the split. The existing
block-local verifier therefore fails closed if an expression value crosses the
new edge without a local slot.

## Alternatives

- Require `TaskAwait` to be the literal first instruction: rejected because
  its task operand is block-local and no block parameters exist.
- Add block parameters for task handles: rejected for this slice because it
  changes the MIR execution model and requires a corresponding Cranelift and
  verifier design.
- Change `TaskAwait` to read a `LocalId` directly: rejected because it expands
  the instruction model and codegen surface without removing the need for a
  frame-backed handle.
- Accept any pure instructions before the await: rejected because proving a
  complete purity allowlist would be harder to audit than one canonical reload
  instruction.
- Keep only the `instruction == 0` check: rejected because the descriptor
  normalizes that field and a replayable prefix would still pass.

## Consequences

- A resumed block cannot replay user effects or pre-await value construction.
- The next resumable poll entry can jump directly to the recorded block and
  rely on the canonical reload/await prefix.
- Existing async source semantics, runtime ABI `0.14.0` and Ready-only codegen
  are unchanged.
- The temporary handle slot is conservatively retained in the frame until
  exact liveness and state restoration are implemented.

## Verification

- `async_awaits_start_resume_blocks`
- `verifier_rejects_replayed_instructions_and_multiple_awaits_in_a_resume_block`
- `verifier_rejects_tampered_or_missing_async_frames`
- `async_main_builds_runs_and_preserves_lazy_task_evaluation`
- Full workspace formatter, Clippy and test suites

## Impacted specifications

- `docs/25-p1-resumable-frame-contract.md`
- `docs/implementation/multicore/INTEGRATION-PLAN.md`
- `adr/0036-p1-async-frame-description.md`
- `docs/00-decisions.md`
- `STATUS.md`
- `docs/implementation/multicore/STATUS.md`
