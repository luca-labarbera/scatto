# ADR 0102: M4.3c task-owned HTTP session lifetime

Status: ACCEPTED; owner-approved 2026-12-01.

Date: 2026-12-01

Related decisions: ADR 0068/D064 (reject affine values live across await),
ADR 0090/D126 (affine `HttpSession`/`ResponseStream` and cancellable session
operations).

## Context

M4.3c now implements the documented `HttpSession` constructors, a per-kind
close path, adapter-owned clients and the source-level `session_get` task. The
checker still rejects a live `HttpSession` across the `await` required to
consume that task. As a result, `session_get` cannot currently be used in a
well-typed source program while retaining its session, even though its contract
borrows that session and the same session is expected to serve multiple
requests.

ADR 0068 deliberately rejects affine resources at suspension points because
the current generic waiter cleanup cannot discharge arbitrary source-level
resources when a task record is removed while parked. Simply exempting
`HttpSession` in the checker would permit a native client and cookie jar to
survive task cancellation without a cleanup owner.

## Decision

Amend the ADR 0068 checkpoint rule narrowly for task-owned HTTP resources:

- An affine `HttpSession` may remain live across `await` only as a direct local
  owned by the active async task. `session_get` keeps its borrowed parameter
  mode, so multiple requests can use the same local session. Sessions remain
  forbidden in aggregates, async parameters and async results. Every other
  affine resource retains the current E4002 rule.
- `using HttpSession` remains the preferred source lifecycle. Normal lexical
  exit emits its dedicated close. A session held in a `using` scope across an
  eligible loop checkpoint is closed by the existing per-kind checkpoint
  cleanup path on cancellation.
- The runtime associates each created session with the current task handle and
  stores the adapter's close callback alongside its generation-checked session
  slot. Explicit close clears that ownership entry.
- When a task reaches a generated cancellation checkpoint, generated cleanup
  closes its session before returning the terminal status. When a parked or
  waiting task is removed without another poll, task-table removal queues its
  owned session cleanup and invokes the adapter close after releasing the task
  table lock. A stale completion after close is ignored by the existing
  generation check. Both paths consume the runtime session slot exactly once.
- Resource cleanup remains bounded by the current handle table and is
  performed outside task-table locks. The adapter closes the session client,
  which interrupts in-flight requests and clears the opt-in cookie jar.
- At the time of this decision, `ResponseStream` remained staged until its
  own task-owned reader cleanup had the same proof. ADR 0103/D141 later adds
  that separate exception; this ADR alone does not enable a stream across `await`.

Changing the runtime session-create ABI to register the close callback with the
owner task requires runtime ABI `0.28.0`; client-adapter ABI remains `4`. The
process admits at most 4096 live sessions. An enabled cookie jar stores at
most 300 cookies and an estimated 256 KiB; the estimate is the serialized
cookie size plus 128 bytes of per-entry bookkeeping. If a response would exceed
either bound, that request fails with `HttpError.Protocol` and none of its
Set-Cookie values are committed. A generated Cookie request header is capped at
4096 bytes and also fails with `Protocol` when it exceeds that bound.

## Required implementation and verification

- Checker tests accept a direct session local across `await` and reject a
  non-session resource at the same await with E4002.
- MIR verifier tests require the owned session local to be frame-backed and
  require the session cleanup kind to match the verified resource type.
- Runtime tests cover explicit close, normal return, running checkpoint
  cancellation, waiting-task removal, nested await, duplicate/stale cleanup,
  session-slot reuse and stale adapter completion.
- Native local-TLS conformance exercises a session GET, a session closing while
  a request is in flight, request timeout, GC stress and `using` cancellation.
- macOS arm64 and Linux x86_64 workspace tests and Clippy pass. A release smoke
  proves the base runtime remains TLS-free and the optional adapter is selected
  only for a checked HTTP operation.

## Consequences

- The exception is limited to task-owned HTTP session handles; it does not
  weaken affine liveness for filesystem resources or arbitrary resources.
- `session_get` becomes usable while the session remains open; closing the
  session cancels outstanding requests exactly once.
- The waiter removal path gains an explicit deferred native cleanup item, so it
  must not call adapter I/O while holding the task-table mutex.
- No HTTP API expansion, raw sockets, or N>1 enablement is implied.

## Impacted specifications

- `docs/00-decisions.md` (D140)
- `docs/12-roadmap.md`
- `docs/17-library-api.md`
- `docs/24-p1-runnable-queue-contract.md`
- `docs/25-p1-resumable-frame-contract.md`
- `docs/implementation/multicore/STATUS.md`
- `STATUS.md`
