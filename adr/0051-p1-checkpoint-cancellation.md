# ADR 0051: cooperative cancellation at P1 checkpoints

Status: PROVISIONAL. Runtime and generated async-loop checkpoint delivery are
implemented and tested. Internal deadline delivery is added by ADR 0052.
Native transition quiescence for current blocking adapters is added by ADR
0053.
Public timeout admission, composite resource cleanup, worker
registration/rendezvous, fairness and N>1 remain open. ADR 0054 later adds
direct `using` cleanup at cancellation checkpoints.

Date: 2026-11-28

Runtime ABI: `0.18.0`.

Implementation commit: `c8e7862` (`feat: deliver cancellation at async
checkpoints`).

## Context

ADR 0033 requires running cancellation to be cooperative at compiler-approved
checkpoints. ADR 0045 introduced generated async-loop checkpoints but they only
distinguished continue from budget `Yield`. `scatto_rt_task_cancel` returned
`2` for a running task without recording a request, so a running callback had
no cancellation state to observe.

At the time of this decision, the checkpoint eligibility rule excluded loops
with a live `using` resource. Those loops had no generated suspension edge and
also had no reviewed cleanup route for a non-resumable resource. ADR 0054
later supplies ordered direct-resource cleanup and removes that exclusion.

## Decision

- A task record carries a sticky `cancel_requested` flag. Cancelling a
  `Running` or currently active task sets that flag and preserves the existing
  ABI return `2`; it does not mutate the live task behind its back.
- A fresh task starts with the flag clear. `Complete` and `Cancelled` remain
  terminal: a completion that wins the race is not overwritten by a late
  cancellation.
- `scatto_rt_task_checkpoint` follows the ADR 0033 order for the implemented
  N=1 slice: observe the GC epoch, inspect the current task's cancellation
  flag, then charge one work unit when no cancellation is pending.
- Checkpoint results are explicit: `0` continues, `1` requests `Yield`, and
  `2` reports cancellation. A checkpoint outside a dispatched live task, or
  whose task record is missing, fails closed.
- Generated code handles all three results. On cancellation it writes
  `state = TASK_RESUME_DONE`, writes `resume_reason = 3`, and returns
  `TASK_STATUS_CANCELLED = 5`. The runtime verifies that a cancellation status
  has a matching request, transitions the task to `Cancelled` and removes it
  only after the poll callback has returned.
- A task that returns `Ready`, `Pending`, or budget `Yield` before its next
  checkpoint observes no immediate cancellation. Running cancellation remains
  cooperative, not asynchronous preemption.
- No deadline field or source timeout API is introduced in this slice.
  Deadline delivery remains blocked until a reviewed admission/timeout surface
  exists; ADR 0052 later adds the internal runtime field only.
- This slice adds no cleanup path for a live `using` resource and therefore
  does not itself claim cancellation across affine resource cleanup. ADR 0054
  later closes active direct resources before the terminal state.

## ABI

Runtime ABI `0.18.0` adds:

- `TASK_STATUS_CANCELLED = 5`;
- checkpoint results `CONTINUE = 0`, `YIELD = 1`, `CANCELLED = 2`;
- `TASK_RESUME_REASON_CANCEL = 3`.

Status `4` remains the internal terminal-invariant result used by the
sequential await driver and is not reused as a poll status.

## Alternatives rejected

- Marking a running task `Cancelled` directly from `task_cancel`: this would
  free or expose a live frame and bypass the generated checkpoint.
- Returning `Yield` for cancellation and hiding the decision in a side flag:
  this would record the wrong resume reason and make cancellation easy to lose
  between polling layers.
- Reusing `TASK_STATUS_FAILURE`: cancellation is a terminal scheduler outcome,
  not a callback or protocol failure.
- Adding a timeout API or deadline value without a ratified public contract.

## Consequences

- Running cancellation remains cooperative and bounded by the frequency of
  eligible async-loop checkpoints.
- The ABI advances because the generated poll status set and checkpoint result
  set changed.
- Before ADR 0054, a cancellation observed during a live `using` scope
  remained delayed until a reviewed cleanup protocol existed.
- Completion still wins over a late cancellation request.

## Verification

- `checkpoint_delivers_running_cancellation_and_consumes_the_task` checks
  request, checkpoint result, terminal task removal and `task_await` result
  `2`.
- Existing runtime tests retain pre-start cancellation, waiter preservation,
  budget yield and completion-wins behavior.
- `async_checkpoint_cancellation_returns_the_terminal_status` generates a real
  async-loop object and links a C probe that forces checkpoint result `2`,
  asserting poll status `5`, `state = u32::MAX` and `resume_reason = 3`.
- ABI and CLI version tests assert `0.18.0`.

## Open gates

- Public timeout admission and deadlines outside the internal ADR 0052 slice.
- Direct cleanup is supplied by ADR 0054; composite affine/native resource
  cleanup remains open.
- Native-boundary quiescence beyond the current blocking adapters added by
  ADR 0053.
- Fairness and real multi-worker rendezvous.

## Impacted specifications

- `docs/00-decisions.md`
- `docs/04-runtime-abi.md`
- `docs/12-roadmap.md`
- `docs/19-implementation-plan.md`
- `docs/22-native-adapter-inventory.md`
- `docs/25-p1-resumable-frame-contract.md`
- `README.md`
- `STATUS.md`
- `docs/implementation/multicore/INTEGRATION-PLAN.md`
- `docs/implementation/multicore/STATUS.md`
