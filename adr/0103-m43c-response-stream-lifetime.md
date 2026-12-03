# ADR 0103: M4.3c task-owned ResponseStream lifetime

Status: ACCEPTED; owner-approved 2026-12-01.

Date: 2026-12-01

Related decisions: ADR 0068/D064 (reject affine values live across await),
ADR 0090/D126 (bounded pull-based ResponseStream API), ADR 0102/D140
(task-owned HttpSession lifetime).

## Context

ADR 0090 defines ResponseStream and await-only pull operations, but the
checker currently rejects affine values live across await except the
HttpSession exception accepted by ADR 0102. A pull operation returns
Task<Result<Option<Bytes>, HttpError>> while borrowing the stream, so a
caller must keep its ResponseStream local alive while the task is pending.
Enabling the signature without an ownership rule would permit a native body
reader to outlive its task or leave a pending pull after cancellation.

The current adapter uses ureq's blocking body reader behind a single bounded
reactor queue. A local TLS probe now proves that shutting down a cloned ureq
Agent interrupts a blocked body read promptly (147 microseconds in the
recorded run), the peer sees closure, and the probe-owned threads exit. That
shutdown is Agent-wide, however: it does not prove that closing one stream
leaves sibling requests in the session alive. The implementation therefore
needs an isolated stream-scoped transport handle sharing the session cookie
jar, plus evidence that one stalled stream does not block unrelated HTTP
operations.

## Decision

Amend ADR 0068 narrowly for task-owned ResponseStream values:

- A direct ResponseStream local created by the active async task may remain
  live across await and generated async `while` checkpoints. Budget Yield
  preserves it; cancellation checkpoints close it exactly once. It remains
  forbidden in user aggregates, async parameters and async results. Other
  affine values retain E4002.
- The runtime registers each stream handle and its per-stream cancellation
  callback with the owning task. Explicit stream_close, session_close, terminal task completion, checkpoint
  cancellation and task removal consume the stream exactly once. EOF leaves the
  handle live until explicit close or scope cleanup, as specified by ADR 0090. Native close/cancel callbacks run after
  task-table and stream-table locks are released.
- A stream is tied to its creating HttpSession. Closing the session cancels
  active pulls and closes all its streams; stale completions are rejected by
  generation checks. At most one pull may be pending per stream.
- Retain ADR 0090's chunk and cumulative body limits. Add a process-wide cap
  of 64 live ResponseStreams in addition to the existing cap of 64 per
  session. Admission overflow fails with HttpError.Protocol.
- A pull worker must be bounded and must not block a managed worker or the
  shared adapter reactor. Cancelling a pending pull must close its underlying
  reader and publish exactly one terminal completion; no detached worker or
  raw caller-stack pointer may remain.
- This does not enable arbitrary resources across await, change the public
  function signatures from ADR 0090, or enable N>1.

Adding the stream adapter entry points advances its ABI from 4 to 5; runtime
stream task/close entries advance the runtime ABI from 0.28.0 to 0.29.0.

## Required evidence

- Checker accepts an owned direct stream across stream_next, task.timeout and
  generated async `while` checkpoints, while rejecting ReadFile and non-owned
  streams across await/checkpoint.
- MIR verifier proves the stream handle is frame-backed and the cleanup kind
  matches ResponseStream.
- Runtime tests cover concurrent-pull rejection, EOF, explicit close, session
  close during a pending pull, task completion, timeout/cancellation,
  loop-checkpoint cancellation, task-removal cleanup, stale completion and
  exactly-once reader release.
- Local TLS conformance covers multiple chunks, exact cumulative byte limits,
  early close before the server sends the remainder, cancellation during a
  blocked read, headers/status, GC stress and cookie/session isolation.
- Stress proves the process-wide 64-stream cap and that one stalled stream
  does not prevent unrelated requests or session shutdown.
- macOS arm64 and Linux x86_64 workspace tests, Clippy and extracted package
  smoke pass with the optional adapter; base runtime stays TLS-free.

## Consequences

- Pull streaming becomes implementable without weakening affine ownership
  for unrelated resources.
- The adapter needs a cancellable bounded reader executor; the current
  ureq reader/drop spike alone is not sufficient evidence.
- ResponseStream is no longer staged by the owner-approved amendment. M4.3c
  remains unverified until cancellation/queue-progress, Linux x86_64 and
  extracted-package gates pass.
- No raw sockets, HTTP/2 or N>1 are added.

## Impacted specifications

- docs/00-decisions.md (D141)
- docs/12-roadmap.md
- docs/17-library-api.md
- docs/24-p1-runnable-queue-contract.md
- docs/25-p1-resumable-frame-contract.md
- docs/22-native-adapter-inventory.md
- docs/implementation/multicore/STATUS.md
- STATUS.md
