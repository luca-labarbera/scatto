# ADR 0219 · Locked dependency API discovery

Status: implemented for X2.1, X2.2 and X2.3 under D255.

## Context

Unified search used the checked public declarations from the current project.
The same compiler analysis already includes the locked dependencies. Those
declarations give agents the signatures, docs and effects available to the
project at its checked revision. The compiler's ordinary package checker can
create a cache directory or evict a damaged tree. Discovery and the semantic
MCP tools require a cache check that only reads the tree.

## Decision

- Search reads public functions and types from the project and its installed,
  locked dependency graph in one checked snapshot. The lock used to load that
  snapshot supplies package identities and versions. The existing declaration
  visibility, signatures, attached docs and ranking rules apply to both sources.
- Dependency matches use the semantic ID accepted by `scatto inspect`. Their
  source reference is `package:<scope>/<name>@<version>/src/<path>:<line>`.
  The local documentation export continues to document the current package.
- The CLI and MCP share this retrieval for search and ask. Search returns an
  incomplete report when the checked snapshot is unavailable. CLI pagination
  and MCP revision checks use the revision of the same workspace and lock.
- Discovery, documentation and read-only semantic tools verify package source
  trees without creating or changing cache entries. The normal CLI
  `scatto check` retains its existing corrupt-tree eviction policy.
- MCP returns a prefix of the ranked search results within 64 KiB with
  `truncated` set when entries are omitted. If the first result cannot fit,
  the tool returns a size error.

## Alternatives and consequences

A standalone dependency index would need to track the same compiler,
lock and cache inputs. Building the search records from the existing checked
HIR ties every match to the revision that produced it. Projects with missing
or invalid dependencies keep the command, diagnostic and verified recipe
sources and report the package error. Private-symbol discovery, standalone
Markdown and broader relevance measurements remain open.

## Verification

The CLI and MCP fixture checks the same locked package function and nested type,
a local module sharing the dependency's namespace, a private function excluded
from search, and the inspect follow-up. Removing the dependency changes the
revision and invalidates subsequent MCP calls using the previous revision.
The cache fixture checks a missing cache and a corrupt installed source tree.
The MCP response tests exercise both a truncated ranked prefix and a first
result exceeding the response limit.

## Migration and impacted specifications

Search v1, Ask v1 and the runtime ABI require no migration. The
[toolchain](../docs/06-toolchain-packages.md), [agent discovery](../docs/extensions/19-agent-discovery.md)
and [roadmap](../docs/12-roadmap.md) describe the available sources and gates.
