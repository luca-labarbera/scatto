# ADR 0224 · Bundled task, map and transaction recipes

Status: accepted under D260.

## Context and decision

Add three projects to the verified catalog under ADR 0183 and ADR 0204.

- `task/deadline` runs a child to completion, times out a sleeping child,
  and reports an invalid deadline. The start marker makes child execution
  observable. [Task semantics](0153-cancellable-monotonic-sleep.md)
- `map/insertion-order` updates a key and rebinds the map during a loop.
  It prints the original iteration snapshot and then the current keys.
  [Map semantics](0197-be03-map-and-integer-iteration.md)
- `sqlite/transactions` commits one row and rolls back a second when the
  `using` scope exits. It sees the second row inside the transaction, then
  reopens the database and confirms that only the committed row persisted.
  [Transaction semantics](0125-m6.2-sqlite-source-transactions.md)

## Alternatives and consequences

The task and map projects use embedded inputs so they can run offline in a
fresh workspace. The SQLite project uses a local database so a second run
can exercise the same transaction behavior against existing data.

## Verification and migration

The catalog replay restores the three projects, checks them offline and
compares native output under GC stress. The SQLite recipe runs twice
against one database. English and Italian queries exercise search and ask.

The updated CLI returns each project through the existing Recipe v1
response. The SQLite project uses `data/` and declares the filesystem
grants in its manifest and its run arguments.

## Impacted documentation

See the [agent discovery guide](../docs/extensions/19-agent-discovery.md)
and the [extension roadmap](../docs/12-roadmap.md).
