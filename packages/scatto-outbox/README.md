# Scatto Outbox

`scatto_outbox` is a generic local SQLite outbox package. It
stores immutable payloads under a `(stream, key)` idempotency identity and
stores a monotonically increasing source checkpoint atomically with each newly
queued message using SQLite's statement and trigger guarantees. Callers can read
a bounded page of pending messages and acknowledge a message after their own
local handoff.

The package provides durable local state only. It does not send messages and
does not provide exactly-once delivery to an external service. If a process
crashes after an external side effect but before `acknowledge`, the message
will be returned again; receivers should be idempotent.

## API

```text
enqueue_with_checkpoint(
    path: String,
    stream: String,
    key: String,
    sequence: Int,
    cursor: String,
    payload: Bytes,
) -> Result<EnqueueOutcome, OutboxError>

pending(path: String, stream: String, limit: Int)
    -> Result<Array<Message>, OutboxError>  // limit is 1..=100

acknowledge(path: String, stream: String, key: String)
    -> Result<Bool, OutboxError>  // true only when pending changed to acknowledged

checkpoint(path: String, stream: String)
    -> Result<Option<Checkpoint>, OutboxError>
```

`Queued` means the row and checkpoint were committed atomically. An exact replay
with the same key, sequence, cursor and payload returns `AlreadyQueued` and
leaves the checkpoint unchanged. Reusing an identity with different sequence,
cursor or payload returns `Conflict`. A new key with a sequence that does not
advance the stream checkpoint returns `StaleCheckpoint` and inserts nothing.
Acknowledgements are local state and are idempotent.

`Message` contains `stream`, `key`, `sequence`, and `payload`. `Checkpoint`
contains `sequence` and `cursor`. `OutboxError` also reports invalid identity,
sequence, limit and SQLite errors.

The SQLite database and its directory must be protected by the application’s
normal filesystem policy. Keep payloads bounded; this package caps each BLOB
at 1 MiB, identifiers at 256 Unicode scalar values and cursors at 4,096.
SQLite rejects NUL in identifiers and cursors.
If a page exceeds the SQLite adapter's transfer limit, `pending` returns
`OutboxError.Storage(DbError.Limit)`. Request a smaller page to read it.

Acknowledged rows remain stored so their idempotency identities cannot be
reused. Retention and database compaction are currently the application's
responsibility; storage grows with the number and size of messages.
