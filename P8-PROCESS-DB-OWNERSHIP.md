# P8 process and database ownership contract

Status: proposed P8 ownership contract. No Go bridge, database adapter or
multicore integration is implemented or enabled by this document.

This contract refines extensions 22 and 31. The process boundary remains the
default: no Go runtime object, managed GC reference, raw pointer, task handle or
database connection crosses between heaps.

## Process boundary

The v1 candidate is the existing framed local-child protocol described by
extension 22:

- 4-byte unsigned big-endian length followed by UTF-8 JSON;
- maximum frame 8 MiB, configurable lower, rejected before allocation;
- `hello`/`hello_ack` with protocol version, IDL hash and negotiated limits;
- one in-flight request in v1, bounded request size, queue, process count and
  output;
- stdout is protocol only; stderr is bounded and redacted;
- no shell command string, reflection dispatcher or inherited credentials.

These are protocol requirements to implement behind an approved API; they are
not currently available flags or public SDK claims.

## Ownership matrix

| Object or event | Sole owner | Transfer rule | Failure rule |
|---|---|---|---|
| Go host process | Go orchestrator | Never transferred | Scatto reports transport failure; it does not fabricate an application result |
| Scatto managed worker pool | Scatto runtime | Process lifetime only | Startup either completes the validated pool or fails without partial publication |
| Request frame bytes | Sending process until write completes | Receiver validates length/encoding before allocating | Malformed, oversized or invalid UTF-8 frame is rejected and connection/process policy decides cleanup |
| Request ID | Requesting host | Echoed unchanged in exactly one v1 result | Duplicate/stale ID is a protocol error, never silent reuse |
| Managed value in request/response | Owning process heap | Encoded copy only through the IDL codec | No GC reference, task handle or native pointer may appear on the wire |
| Native process handle | Host that spawned it | Not serializable | Owned process gets grace/terminate/reap; unrelated processes are never targeted |
| Timeout outcome | Transport/orchestrator | Explicit unknown-outcome status when acknowledgement is absent | No implicit retry of non-idempotent work |
| Cancellation request | Host policy | Explicit request/deadline; acknowledgement is a later protocol extension | Kill is not reported as graceful cancellation |
| Database connection/transaction | Adapter owner | Dedicated owner queue or leased pool slot | Close/rollback waits for acknowledgement or returns documented failure |

## Request lifecycle

1. Host validates the method schema, payload bounds, deadline and executable
   policy.
2. Host reserves one in-flight slot and one bounded frame budget.
3. Scatto validates the frame and IDL hash before decoding application data.
4. The request executes under the process worker/queue/native limits.
5. Scatto encodes one typed result or typed transport error.
6. Host releases the slot only after the result or process-death outcome is
   observed.
7. Retry is an explicit orchestrator policy keyed by an application
   idempotency key; it is not part of frame replay.

An accepted request that times out with an owned child may be terminated and
reaped. Its external side effects remain unknown unless the application
protocol acknowledges completion. A process crash is a transport failure, not
an application error with invented semantics.

## Database ownership

| Adapter | First supported model | Explicit exclusions |
|---|---|---|
| SQLite | Connection and transaction are affine; a dedicated native owner queue owns the connection and statement handles | No connection object in a task/channel; no assumption that parallel writers remove SQLite lock contention; no WAL/durability claim without tested configuration |
| PostgreSQL | Pooled connection lease; one transaction per lease; explicit rollback/close on every path | No concurrent use of one connection; no implicit retry of an unknown commit outcome |
| Redis | Pooled lease with explicit timeout and retry policy | No blind retry of non-idempotent commands; no claim of exactly-once delivery |

The bridge and database limits are separate from managed task admission:
managed workers, bridge requests, native owner threads, database connections,
in-flight transactions and buffered bytes each have their own finite ceiling.
No layer may silently create extra threads, processes, pools or queues to avoid
a saturation error.

## Failure matrix

| Event | Required behavior |
|---|---|
| Invalid length or oversized frame | Reject before payload allocation; record protocol error |
| Invalid UTF-8/JSON, duplicate key, unknown required field | Reject before dispatch |
| Protocol major or IDL-hash mismatch | Fatal handshake mismatch; no method call |
| Child crash or stderr overflow | Transport failure; reap owned process; no fabricated result |
| Request timeout before acknowledgement | Report unknown external outcome; do not replay automatically |
| Duplicate request ID or stale response | Protocol error; never attach to another request |
| Bridge queue full | Typed admission/backpressure result or bounded wait; no unbounded buffering |
| Adapter close while a native call owns the resource | Wait for acknowledgement or return documented close failure |
| Database commit response lost | Unknown outcome; require application idempotency/deduplication |

## Required evidence

- The executable operations model rejects duplicate request IDs and forbids
  automatic retry of an unknown non-idempotent outcome. This is contract-model
  evidence only, not T-P14.
- T-P14 with a real Go host and Scatto worker: mixed requests, exact typed
  output, malformed frames, version/hash mismatch, process death, timeout,
  cancellation cleanup, stdout pollution, stderr cap, unauthorized executable
  and per-process concurrency rejection.
- Negative tests for descriptor/environment leakage, duplicate/stale response
  IDs, queue saturation and retry of an unknown side effect.
- P-B8 with exact executable hashes, Go/SQLite/PostgreSQL/Redis versions,
  pool sizes, transaction mode, durability settings and hardware.
- A Unicode/numeric golden-vector suite covering 64-bit extremes, nested
  records/enums, malformed lengths and canonical numeric strings.

## Open decisions

- Exact IDL type subset and canonical schema hash implementation.
- Whether cancellation acknowledgement is added after v1 or represented only
  by process termination plus an unknown-outcome result.
- The optional bridge package location and versioning policy.
- Supported SQLite engine/thread mode and the exact tested database versions.

No capability request may raise process, sandbox or database limits. Unknown
adapters remain unsupported under multicore and fail closed.
