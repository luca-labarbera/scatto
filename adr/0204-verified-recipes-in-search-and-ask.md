# ADR 0204 · Verified recipes in search and ask

Status: accepted under D240.

## Context and decision

ADR 0183 bundles three runnable recipes with source, manifest, expected
output and a target verification record. Add those same recipes to the
shared retrieval used by `scatto search`, `scatto ask`, `scatto_search`
and `scatto_ask`.

A recipe participates when the running target is in its verification
record. A nonempty query must match its exact ID or cover every meaningful
term under the existing catalog matcher. Exact IDs score 160. For other
matches, each distinct term scores 14 for the title or ID and 7 for a
curated keyword. Unified results sort by descending score and stable ID
with the existing result types. Empty searches do not list recipes. Use
`scatto recipes search ""` to enumerate the catalog.

A unified Search v1 recipe result has ID `recipe:<id>`, kind `recipe`,
availability `available`, effects, a source reference and a verification
fixture. The existing limit and cursor apply to the combined result set.
Ask's five-result template prints the fixture and a read-only
`scatto recipes show <id>` follow-up. The dedicated CLI and
`scatto_recipe` lookup provide the full project. Retrieval stays local
and read-only, including outside a workspace.

## Alternatives and consequences

Routing recipe queries through a second matcher would let the catalog and
unified search disagree about matches. Reusing the catalog's all-term
matcher keeps broad, unrelated queries from promoting a recipe on a
single incidental keyword. Older clients already have `recipe` in the
Search v1 kind enum. No migration or runtime ABI change is required.

## Verification

The native fixture reconstructs, checks and runs all three bundled
projects. CLI tests cover exact IDs, English and Italian text, unrelated
and empty queries, evidence and read-only follow-ups outside a project.
The MCP test checks CLI parity and the existing 60-query relevance fixture
checks the other search sources.
