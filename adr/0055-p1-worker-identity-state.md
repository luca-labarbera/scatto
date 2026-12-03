# ADR 0055: stable P1 worker identity and lifecycle state

Status: PROVISIONAL. The single managed worker now has a stable local identity
and explicit lifecycle state in its TLS context. This ADR does not add a
multi-worker registry, shared root enumeration, GC rendezvous or N>1 execution.

Date: 2026-11-28

Runtime ABI: `0.18.0` (unchanged).

Implementation commit: `88b0a10` (`feat: register stable managed worker
identity`).

## Context

The P1 context abstraction requires a stable worker ID, lifecycle state,
current task, execution budget, observed GC epoch and root-stack head. The
existing `WorkerContext` already owned the latter four categories but had no
identity or state. `claim_managed_thread` used a process-global owner thread
and let every operation infer readiness from separate booleans.

The multicore roadmap assigns worker registration to P2. That registry must
coordinate multiple registered workers, root publication and a GC rendezvous.
Implementing that registry before the P1 context has a stable identity would
conflate two different requirements and risk treating a TLS object as a
multi-worker registration record.

## Decision

- Each TLS `WorkerContext` receives a nonzero `u64` identity from a
  process-global monotonic allocator on its first successful managed claim.
  Repeated managed calls retain the same identity.
- P1 uses three lifecycle states: `Starting` before the owner claim,
  `Managed` while ordinary managed operations are permitted, and
  `NativeQuiescent` while a blocking native transition is active.
- The native transition changes state only after the owner and native-reentry
  checks pass. Exit restores `Managed` and refreshes the observed GC epoch.
- Unexpected native entry or exit is a fail-closed runtime error with exit
  code 70; the existing non-`Send` guard and TLS native-active check remain.
- Serialized tests reset the local identity when rebinding a managed test
  scope. Production retains one owner thread and therefore one stable identity
  for the process lifetime.
- No public API, source syntax, runtime symbol or ABI value is added.
- No global worker record is created. P2 must replace the process-global owner
  assertion with a registry and add Starting/Managed/ParkedGc/NativeQuiescent/
  IdleQuiescent/Exiting coordination only together with shared heap safety.

## Alternatives rejected

- Use `ThreadId` as the worker ID: rejected because it would expose a
  diagnostic identity tied to an OS thread representation and make stable
  runtime IDs harder to serialize in future control blocks.
- Build the full P2 registry now: rejected because root enumeration, heap
  synchronization and rendezvous are not implemented; a registry without those
  guarantees would advertise unsafe multi-worker readiness.
- Keep only booleans: rejected because identity stability and legal lifecycle
  transitions were not checkable independently of the heap and task state.
- Add a public worker identifier: rejected because no public worker
  configuration or introspection API is specified.

## Consequences

- A worker identity is stable across managed calls and native transitions
  within one process lifetime.
- Native entry/exit has one explicit state machine rather than a separate
  `native_quiescent` flag.
- The P2 registry can reuse the identity allocator and state vocabulary without
  changing generated code or ABI.
- N=1 remains mandatory. A foreign thread still fails before it can acquire a
  managed identity or touch managed state.
- TLS destruction does not yet publish an `Exiting` transition; that belongs to
  the P2 registry and worker shutdown protocol.

## Verification

- `worker_state_tracks_claim_and_native_transition` checks
  `Starting -> Managed -> NativeQuiescent -> Managed`.
- `worker_identity_is_stable_across_a_native_transition` checks that the ID is
  unchanged before, during and after native quiescence.
- Existing `managed_access_during_native_transition_is_rejected`,
  `foreign_thread_budget_is_rejected` and `native_reentry_child` retain the
  fail-closed native and owner checks.

## Migration

No source or binary migration is required. Compiler-emitted calls and runtime
ABI symbols are unchanged. Future multi-worker work must not reuse this local
identity as proof that a worker is registered for GC.

## Impacted specifications

- `docs/00-decisions.md`
- `docs/04-runtime-abi.md`
- `docs/12-roadmap.md`
- `docs/19-implementation-plan.md`
- `docs/23-one-worker-context.md`
- `docs/25-p1-resumable-frame-contract.md`
- `README.md`
- `STATUS.md`
- `docs/implementation/multicore/INTEGRATION-PLAN.md`
- `docs/implementation/multicore/STATUS.md`
