# ADR 0160: Idempotent local writes keyed by stream and operation

Status: X3.19 local writes under D198.

## Context

A consumer may process a stored page twice after interruption or replay.
Writing the result and reserving its idempotency key as separate durable
operations can leave the key and result out of sync.

## Decision

In `scatto_crawler_store`, `put_once(path, stream, key, payload)` writes one
record to an application-owned SQLite database. The row is the effect and
its primary key is `(stream, key)`. Keys use the same bounded, case-sensitive
ASCII token format as crawler jobs. The payload is a `Bytes` value of at
most 1 MiB. Empty payloads are valid.

The first successful insert returns `Applied`. A replay with identical bytes
returns `AlreadyApplied`. A replay with different bytes returns `Conflict`
and preserves the original payload. A SQLite write or lock error returns a
typed storage error. SQLite serializes competing inserts; one key can never
create a second record. `read_write` returns the original payload when present.
Rows remain available while the application retains this SQLite database and
its package-owned tables.

The package's `scatto_crawl_writes_v1` records are separate from the page
checkpoint. Applications can replay their own processing with the same stable
key after interruption. Delivery to an external service is a separate effect
outside this API. This library introduces neither automatic retries of network
mutations nor an exactly-once protocol with another service.

## Alternatives

A hidden key generated at every attempt cannot deduplicate a restarted
caller. Ignoring payload differences could silently mask a caller reusing a
key for a different operation. A generic SQL callback would extend the
scope to arbitrary effects, so the first contract owns one fixed write.

## Migration and verification

No existing rows or API change. Use a stable application key and keep all
attempts on the same database. Verify same-key replay across processes,
changed bytes, stream isolation and simultaneous writers with the local
SQLite adapter. Record macOS and Linux OrbStack evidence in `STATUS.md`.
