# ADR 0171 — Generic SQLite outbox

Status: implemented under D207 as the optional `scatto-labs/scatto-outbox` package.

## Decision

Store application-provided `Bytes` under an exact `(stream, key)` identity.
A new message and its increasing source checkpoint commit in one SQLite
statement. A trigger updates the checkpoint only on an actual insert. Exact
replay preserves the head checkpoint. Reusing the identity with different
content returns a typed conflict. Keep acknowledged identities so callers can
replay safely. An ordered partial index serves pending reads without visiting
acknowledged messages. The package uses existing SQLite and `std.sql` APIs.

Callers own external delivery, retry policies and database retention. These
APIs support a producer and a local acknowledgement after handoff. A process
can stop between an external side effect and local acknowledgement, so a
consumer may see the same message again. The package never starts a delivery
worker or contacts any service.

## Distribution and verification

Include the package in the toolchain's offline registry with the SQLite
adapter. The stand-alone experiment that uses an agency feed remains outside
release artifacts. The registry archive has deterministic input paths and is
hashed in the release manifest. Validate restart, conflict, stale checkpoint,
racing processes and acknowledgement with a local synthetic application. The
extracted toolchain smoke installs, fetches and runs the same generic package
using only the bundled archives. No runtime ABI migration is required.

See the [package API](../packages/scatto-outbox/README.md).
