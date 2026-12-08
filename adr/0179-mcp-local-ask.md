# ADR 0179 · Local ask over MCP stdio

Status: accepted for X2.3 under D215.

## Context and decision

The CLI already renders a deterministic answer from checked command, API and
diagnostic records under ADR 0073. Expose that service as MCP `scatto_ask`.
The tool accepts a required `query` and optional `root` and `revision`.
Query validation keeps the CLI's 4,096 UTF-8 byte limit. The root must resolve
to the server's startup project, and a supplied revision must match the one
used for retrieval. The tool uses the same limit of five matches and the
same text renderer as `scatto ask`.

The structured response uses
[Ask result schema v1](../schemas/extensions/ask-result.schema.json). It
includes the answer text, the checked revision, evidence status and a
truncation flag. An unmatched query produces a successful response with no
verified answer. If semantic coverage is incomplete, the response retains
that status and the shared warnings. The serialized structured payload has
a 64 KiB limit. It drops the lowest-ranked matches if necessary and returns
a tool error if the response still cannot fit with one match retained.
Suggested follow-up commands are text in the answer and require a separate
client action.

## Alternatives and consequences

Sharing the renderer keeps text, source references and warnings aligned
between the CLI and MCP. A subprocess or a separate retrieval implementation
would make that parity harder to maintain. There are no changes to CLI output,
source syntax, runtime ABI or MCP authentication. Verified task recipes and
model-assisted answers remain separate work.

## Verification and migration

The native MCP stdio integration fixture compares the answer to CLI stdout,
checks the schema, verifies the match and query limits, and rejects stale
revisions and roots outside the project. A regression test covers truncation
when JSON escaping would take the response over the payload limit.
Existing clients can discover the additive tool through normal tool listing.
