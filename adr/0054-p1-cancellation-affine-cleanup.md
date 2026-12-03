# ADR 0054: affine cleanup at P1 cancellation checkpoints

Status: PROVISIONAL. Cancellation and internal deadline delivery at eligible
async-loop checkpoints can close the direct `using` resources that are live at
the checkpoint. Public timeout admission, general destructors, native unwinding
and N>1 remain open.

Date: 2026-11-28

Runtime ABI: `0.18.0` (unchanged).

Implementation commit: `635dac4` (`feat: close using resources at cancellation
checkpoints`).

## Context

ADR 0045 introduced a generated checkpoint before every async-loop condition,
but the lowering deliberately skipped the checkpoint when a `using` binding was
live. ADR 0051 and ADR 0052 then reused that checkpoint for cooperative
cancellation and internal deadlines. A loop containing an open file could
therefore continue running without observing either terminal request.

The compiler already has a `ResourceClose` MIR instruction and emits ordered
cleanup on ordinary function return, `?`, `break` and `continue`. The
checkpoint terminator had no representation for cleanup, and the verifier
required its block to remain empty. Adding a second implicit resource scan in
the backend would duplicate ownership information and make the cleanup order
depend on backend local storage.

## Decision

- `Terminator::Checkpoint` carries an ordered list of direct resource locals.
  The list is empty when no `using` binding is live.
- The lowerer records every resource in the active lexical scopes in reverse
  creation order. Inner scopes precede outer scopes; within one scope, later
  bindings precede earlier bindings.
- The MIR verifier requires every cleanup local to exist, to be initialized at
  the checkpoint, to be a direct resource and to occur at most once.
- On checkpoint result `2` (cancelled), generated code closes the listed
  resources in order, then writes `state = TASK_RESUME_DONE` and
  `resume_reason = 3`, and returns `TASK_STATUS_CANCELLED = 5`.
- The close calls reuse the existing generation-checked
  `scatto_rt_fs_close_read` runtime path. No new ABI symbol or source syntax is
  added.
- A budget `Yield` does not run cleanup. The task remains resumable with its
  resources owned by the frame.
- The cancellation request and deadline continue to use the same sticky task
  flag and checkpoint result. Completion that wins before the checkpoint still
  preserves the ordinary result and does not run cancellation cleanup.
- The initial implementation covers direct resource values only. Composite
  resource ownership, general destructors, cancellation during a close failure
  and native cleanup callbacks require a separate contract.
- ADR 0068 closes the non-`using` side statically: ordinary resource values and
  resource-bearing composites may not be live at an eligible checkpoint, so
  this cleanup list stays `using`-only and never needs a non-`using` close.

## Alternatives rejected

- Keep skipping checkpoints with live `using`: rejected because cancellation
  and deadlines could be indefinitely unobservable while a resource is open.
- Scan the frame or runtime resource table in the backend: rejected because it
  would not encode lexical order, could close a resource out of scope and
  would weaken the verifier boundary.
- Use native unwind to abandon the frame: rejected because the runtime has no
  reviewed unwinding ABI and no cleanup proof across native adapters.
- Run cleanup on `Yield`: rejected because the task resumes in the same scope
  and would observe a closed resource.
- Add a general destructor or `defer` feature: rejected because no such source
  contract exists.

## Consequences

- Async loops with live file resources can now observe cancellation and
  internal deadlines at the next checkpoint.
- The MIR terminator is slightly larger because it stores a bounded cleanup
  list. The list is part of verified MIR and is not serialized to users.
- A cancelled task performs each close once and then becomes terminal. It is
  never resumed for ordinary progress after cleanup.
- Resource cleanup still runs without a native unwind. A runtime failure in a
  close path terminates the process under the existing fail-closed policy.
- Checkpoint cleanup does not change the public ABI, frame layout or source
  semantics.

## Verification

- `async_loop_with_a_live_using_binding_checkpoints_with_cleanup` checks that a
  previously skipped loop now has a checkpoint with its live resource.
- `async_loop_checkpoint_cleanup_uses_reverse_lexical_order` checks reverse
  order within one scope.
- `async_loop_checkpoint_cleanup_crosses_nested_scopes_in_reverse_order`
  checks inner-before-outer order across scopes.
- `verifier_rejects_invalid_checkpoint_cleanup` rejects missing, duplicate,
  uninitialized and non-resource cleanup entries.
- `async_checkpoint_cancellation_closes_live_resources_once` compiles real
  generated child code, forces checkpoint result `2`, and asserts one close
  before terminal state, one checkpoint, terminal status `5`, resume state
  `u32::MAX` and cancellation reason `3`.

## Migration

No source or binary migration is required. The checkpoint block remains empty;
the cleanup list is a terminator field and does not alter the public async
frame descriptor. Future resource kinds must extend the verifier and backend
only after their close and ownership semantics are specified.

## Impacted specifications

- `docs/00-decisions.md`
- `docs/04-runtime-abi.md`
- `docs/12-roadmap.md`
- `docs/19-implementation-plan.md`
- `docs/23-one-worker-context.md`
- `docs/24-p1-runnable-queue-contract.md`
- `docs/25-p1-resumable-frame-contract.md`
- `README.md`
- `STATUS.md`
- `docs/implementation/multicore/STATUS.md`
