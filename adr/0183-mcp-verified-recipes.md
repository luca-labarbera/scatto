# ADR 0183 · Bundled verified recipe catalog

Status: accepted for the first bundled recipe catalog under D219.

## Context and decision

X2.3 agents need runnable examples with an evidence trail from each catalog
entry to the source used by conformance. The compiler executable embeds the
exact source and manifest of three dependency-free examples. The native CLI
integration test enumerates the entire catalog, reconstructs each project in
a temporary directory, runs `scatto check` and `scatto run`, and compares
stdout byte for byte with the recorded result. All three are local programs
with embedded inputs.

Expose `scatto recipes search QUERY [--limit N] [--json]` and
`scatto recipes show ID [--json]`. MCP `scatto_recipe` accepts exactly one
of `query` or `id`, a search-only `limit`, and an optional `root` checked
against the startup project. The installed catalog is immutable for a
given executable, so workspace revision is not part of this lookup.

Queries are capped at 4,096 UTF-8 bytes. An empty query lists all entries.
Other queries match an exact ID or require every normalized non-stopword
term to match the curated title, ID or keywords. Ties use lexical ID order.
Showing a recipe uses exact case-sensitive IDs of at most 128 bytes.
Search returns at most 50 summaries, with a default of 10. Showing an entry
includes the original manifest, source, expected stdout and run arguments.
Unknown IDs and unmatched queries return `no_match`. Output uses
[recipe result schema v1](../schemas/extensions/recipe-result.schema.json)
and a 64 KiB structured JSON cap.

The verification record identifies the native test and macOS arm64 target.
An executable on another target returns the catalog with that target
marked as unverified. Querying the catalog is read-only and requires no
runtime archive, project scan, external registry or tool execution.

## Alternatives and consequences

Embedding the original example files makes the payload independent of the
checkout layout and keeps lookup deterministic. A catalog of arbitrary
workspace Markdown would not have equivalent build/run evidence. The
dedicated surface leaves unified search ranking and CLI ask behavior as
they were. A later change can incorporate recipe hits into those services.

## Verification and migration

The native fixture verifies every catalog entry. The MCP stdio test checks
CLI parity, schema, stable ranking, no-match behavior, input limits and
root scope. The addition requires no migration, runtime ABI change or
dependencies for consumers of the three examples.
