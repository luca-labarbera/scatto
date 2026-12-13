# ADR 0217 · Bundled HTML, gzip and file recipes

Status: accepted under D253.

## Context and decision

Add three projects to the verified recipe catalog under ADR 0183 and ADR 0204.

- `html/css-select` extracts two links in document order from embedded HTML.
  The selector uses a class, child and descendant combinators, and an attribute
  check. The example prints the byte offset for an unsupported selector.
- `compress/gzip-round-trip` recovers UTF-8 bytes from gzip and handles
  `CompressError.Limit`. The catalog lists the existing compression adapter.
- `files/atomic-write` atomically replaces `data/status.txt` and reads it back
  with a byte limit. The directory needs to exist before the first run. The
  manifest and run arguments explicitly request and grant file read and write.

## Alternatives and consequences

Embedding the HTML and gzip inputs makes both examples reproducible in an
offline workspace. The file example uses a dedicated directory so its write
can be reproduced with the same permission roots as the documented run.

## Verification and migration

The CLI integration test restores each project from the catalog, checks it
offline and compares the output of the native executable under GC stress.
The file test begins with a longer value, checks the write-grant diagnostic
and verifies that a granted run replaces the complete contents. Search and
ask tests exercise English and Italian queries.

The projects use the existing Recipe v1 response. From the updated CLI,
`scatto recipes show ID` returns the source, manifest and arguments.

## Impacted documentation

See the [agent discovery guide](../docs/extensions/19-agent-discovery.md)
and the [extension roadmap](../docs/12-roadmap.md).
