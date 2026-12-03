# ADR 0039: P1 waiter handoff and retained completion

Status: PROVISIONAL. The runtime waiter edge, retained completion, single wake
and cancellation protocol are implemented and tested. Compiler-generated
suspension still uses the synchronous M4.1 driver, so executable Pending
resume remains open. Owner review remains required before this becomes a
release claim.

Date: 2026-11-28

Implementation commit: `042d430` (`feat: add retained async waiter handoff`).

## Context

The task table previously associated a parent and child only through the
driver's active native stack. A child that returned Ready was copied into a
caller-owned output slot and removed in the same poll. That is sufficient for
the synchronous M4.1 driver, but it cannot retain a result until a resumable
parent consumes it, cannot publish exactly one wake, and cannot reject waiter
cycles.

P1 needs a single explicit parent-to-child edge before a parent may park. The
edge must preserve the child result under GC, wake the parent once, and be
removed by either consumption or cancellation.

## Decision

Each task record carries two optional generation-checked handles:

- `waiting_on`: the one child a parent is waiting for;
- `waiter`: the one parent waiting for a child.

The pair is atomic under the task-table lock. Self-await, a second waiter and
any cycle are rejected before mutation. A New child is enqueued only after the
waiter checks and capacity check succeed.

The existing nested synchronous await now uses the same edge:

1. Before polling a child, the active parent is registered as its waiter and
   moves to `Waiting`.
2. A Pending child retains the edge across wake/requeue cycles.
3. A Ready child moves to `Complete`, keeps its payload and clears the edge.
4. The parent is woken exactly once. An active parent returns to `Running`
   without a duplicate queue entry; an inactive parent becomes `Runnable`.
5. The synchronous consumer copies the retained result into its own output,
   removes the child exactly once and clears the edge.

The top-level process wrapper and non-nested awaits keep the direct
copy-and-remove path because no parent waiter exists.

If a child disappears because of failure or forced cleanup, the edge is
cleared and an active parent is restored to `Running`; an inactive parent is
made runnable so it can observe the failure. Pending without a wake still
fails instead of busy-polling.

Cancellation of a non-active waiting parent removes the complete waiting
subtree, including queued entries, exactly once. A `Running` or active task,
or a task that already has an external waiter, is not cancelled through this
path. This is the safe subset available before cooperative cancellation
checkpoints exist.

The retained payload remains in the task table and therefore remains covered
by the existing root snapshot.

## Alternatives

- Store a raw child pointer in the parent frame: rejected because task records
  can move within the table and stale pointers bypass generation checks.
- Keep results only in the synchronous output slot: rejected because the slot
  is a native stack address that dies when a poll returns Pending.
- Allow multiple waiters now: rejected because P1 defines one structured
  parent and a scope/join protocol is not implemented.
- Wake by directly pushing every completed parent: rejected because a parent
  already active on the native stack would be polled twice.
- Require a separate scheduler thread to retain results: rejected because P1
  is explicitly N=1 and must work through the existing sequential driver.

## Consequences

- A completed child is terminal for execution but retained and rooted until
  its single waiter consumes it.
- The task record grows by two handle-sized optional fields.
- No runtime ABI version, public Scatto syntax or Ready/Pending status code
  changes.
- Compiler-generated frame state and suspension still need to call this
  protocol; the current nested driver proves the runtime semantics.
- Multiple waiters and scope joins remain future work outside P1.

## Verification

- `waiter_completion_retains_result_and_wakes_parent_exactly_once`
- `seeded_waiter_frame_state_registration_and_wake_are_deterministic`
- `waiter_registration_rejects_self_multiple_and_cyclic_edges`
- `cancelling_a_waiting_parent_removes_the_waiter_subtree_once`
- `nested_await_runs_without_holding_the_task_lock`
- `pending_without_a_wake_fails_instead_of_busy_repolling`
- Full workspace formatter, Clippy and test suites

## Impacted specifications

- `docs/25-p1-resumable-frame-contract.md`
- `docs/implementation/multicore/INTEGRATION-PLAN.md`
- `docs/00-decisions.md`
- `STATUS.md`
- `docs/implementation/multicore/STATUS.md`
