# ADR 0053: P1 native transition quiescence

Status: PROVISIONAL. The runtime has an internal native-transition guard and
uses it for the current blocking filesystem and entropy adapters. The worker
registry, a real GC rendezvous, native completion queues and N>1 remain open.

Date: 2026-11-28

Runtime ABI: `0.18.0` (unchanged).

Implementation commit: `26fe18a` (`feat: quiesce managed access across
blocking adapters`).

## Context

The shared-heap contract requires a worker to stop touching managed addresses
before a blocking native call. A managed worker may publish stable roots and
enter `NativeQuiescent`; during that interval it may use native-owned memory,
file descriptors and handles, but may not allocate managed objects, mutate the
root table, call generated Scatto code or dereference managed addresses.

The P1 runtime still has one managed owner thread and synchronous GC, so it
cannot yet implement the P2 worker registry or a rendezvous with multiple
mutators. It can nevertheless establish the fail-closed transition primitive
and apply it to every currently exposed adapter classified as potentially
blocking: `scatto_rt_fs_open`, `scatto_rt_fs_read`,
`scatto_rt_fs_read_chunk`, `scatto_rt_fs_write_atomic` and
`scatto_rt_random_secure_bytes`.

## Decision

- A TLS `NativeBoundary` guard transitions the current managed owner into
  native-quiescent state. The guard is not `Send`; dropping it on another
  thread or without a matching entry fails closed.
- While the guard is active, the common managed-entry check rejects
  allocation, GC, root mutation and task/runtime operations with exit 70
  before touching managed state.
- Entry records the current GC epoch. Exit refreshes the observed epoch before
  managed access is restored. This is an epoch gate, not a claim that another
  worker participated in a collection.
- Nested transitions fail closed. A transition must be entered only after all
  managed data needed by the native operation has been copied to native-owned
  memory or represented by an already rooted opaque handle.
- Filesystem paths and atomic-write payloads are copied to native buffers
  before the transition. File open/read, path resolution and atomic replace run
  while the guard is active; managed result allocation occurs only after the
  guard is dropped.
- `scatto_rt_fs_read_chunk` reads into a native `Vec` while the guard is
  active, then materializes the managed `Bytes` after re-entry.
- Secure random filling runs under the guard; the resulting managed `Bytes` is
  allocated after re-entry.
- No public source API, standard-library signature, C symbol or ABI value is
  added. Adapter ownership and result layouts are unchanged.
- Console output remains a bounded-output P7 adapter. JSON CPU work and other
  managed operations require P2/P7 safepoints rather than a native transition.
- The guard does not migrate an OS-thread-affine resource, does not suspend a
  native stack and does not enable work stealing or N>1.

## Alternatives rejected

- Treat the ordinary wake timer or task deadline as a native transition:
  rejected because both are task scheduling state and do not stop managed
  access.
- Keep dereferencing managed memory while waiting for file or entropy I/O:
  rejected because a future collector could relocate or free that memory.
- Use `thread::sleep` or a periodic poll as a substitute for an epoch gate:
  rejected because it weakens the transition invariant.
- Add a public native-blocking API: rejected because no exact source contract
  exists and the adapter lifecycle is not ready for N>1.
- Implement a fake multi-worker rendezvous in P1: rejected because there is no
  worker registry or second managed worker to rendezvous with.

## Consequences

- Blocking filesystem/entropy calls can no longer accidentally allocate,
  collect or mutate managed state while the guard is active.
- Atomic writes copy the input payload to native memory. The copy is bounded by
  the existing allocation limit and is an intentional correctness cost for the
  transition boundary.
- The guard costs about 6.2 ns for an enter/exit pair on the reference host;
  adapters already pay a blocking syscall, so this is not a hot-loop budget
  claim.
- Object-level read helper discipline remains necessary until the P2 registry
  and a complete managed-entry audit. The current blocking adapters copy all
  managed inputs before transition and do not call those helpers in the guard.
- P2 must connect this state to worker registration, `ParkedGC`, a real epoch
  rendezvous, native completion publication and shutdown. P7 must classify the
  remaining adapters and add owned completion queues.

## Verification

- `native_boundary_refreshes_epoch_and_restores_managed_access` verifies a
  transition blocks and restores managed access and refreshes the observed
  epoch.
- `managed_access_during_native_transition_is_rejected` runs a child process
  that enters the guard and calls `scatto_rt_gc_collect`; it exits 70 with the
  native-quiescent diagnostic before collecting.
- Existing filesystem and secure-random tests assert that their adapter paths
  increment the native-transition counter.
- The release microbenchmark measures the enter/exit pair at 6.205 ns on the
  reference Apple M4 Pro host; raw evidence is in
  `benches/raw/p1-native-transition-microbench.md`.

## Migration

No source or binary migration is required. Later adapters must use the guard
internally, copy or root managed inputs before entry, and allocate or mutate
managed results only after exit. The primitive is not a public annotation and
must not be exposed to source programs.

## Impacted specifications

- `docs/00-decisions.md`
- `docs/04-runtime-abi.md`
- `docs/05-effects-concurrency.md`
- `docs/12-roadmap.md`
- `docs/19-implementation-plan.md`
- `docs/22-native-adapter-inventory.md`
- `docs/23-one-worker-context.md`
- `docs/24-p1-runnable-queue-contract.md`
- `docs/25-p1-resumable-frame-contract.md`
- `README.md`
- `STATUS.md`
- `docs/implementation/multicore/INTEGRATION-PLAN.md`
- `docs/implementation/multicore/STATUS.md`
