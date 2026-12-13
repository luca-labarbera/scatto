# ADR 0227 · Bundled JSON POST, prepared statement and task join recipes

Status: accepted under D263.

## Context and decision

Add three projects to the verified recipe catalog established by ADR 0183
and ADR 0204.

- `http/post-json` encodes a request record, sends it as JSON and decodes
  the bounded HTTPS reply into a public record. The example takes the
  endpoint as a command-line argument.
- `sqlite/prepared-statements` binds two sets of values on the same
  prepared write, observes a parameter-count error and queries the
  persisted scores through the same prepared read.
- `task/try-join` gathers two successful values and exercises fail-fast
  cancellation when a child returns an application error.

## Alternatives and consequences

The POST example uses the request and response contract from the existing
loopback fixture. Moving the source into the catalog lets the fixture and
the user run the same program. The SQLite example uses a dedicated local
database, and the task example uses deterministic inputs and a timer to
make completion and cancellation observable.

## Verification and migration

The catalog replay restores the examples from Recipe v1 and checks them
offline. The native TLS fixture runs the POST program against valid and
invalid JSON replies, checking the wire body and the wrong-type field path.
The SQLite and task examples run under GC stress. Search and ask cover
both English and Italian queries.

The updated CLI exposes the projects and their run arguments through
`scatto recipes show ID` and MCP `scatto_recipe`. The POST URL in the
catalog is a placeholder for a caller-supplied HTTPS endpoint that follows
the recipe's request and response types.

## Impacted documentation

See the [agent discovery guide](../docs/extensions/19-agent-discovery.md),
[library API](../docs/17-library-api.md) and [extension roadmap](../docs/12-roadmap.md).
