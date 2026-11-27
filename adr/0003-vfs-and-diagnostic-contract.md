# ADR 0003: Bootstrap VFS and diagnostic contract

Status: PROVISIONAL. Required to unblock M0.3; owner review is required before
the 0.1 release.

## Context

The architecture requires a bounded VFS, preserved byte spans, CRLF mapping,
root containment, symlink validation and deterministic diagnostic JSON. It does
not specify the exact lexical path policy, symlink policy, source size limit,
which byte coordinate the JSON schema uses, or how path failures are exposed.
Implementing those choices implicitly would make later parser and editor
behavior ambiguous.

## Decision

### Source paths

- A VFS root is supplied by the caller and canonicalized once. It must be an
  existing directory.
- Source paths inside the VFS are relative, UTF-8, nonempty and use `/` as the
  logical separator.
- Absolute paths, `..`, backslashes, empty path segments and non-UTF-8 operating
  system paths are rejected.
- `.` components are normalized away.
- Diagnostics always use this normalized relative path string.

### Symlinks

- The initial VFS rejects a symlink in any path component below the configured
  root, including the final source file.
- It canonicalizes the final path and verifies containment as defense in depth.
- This is a deterministic source-loading policy, not a claim of race-free OS
  sandboxing. File descriptor relative traversal and stronger isolation remain
  separate security work.

### Source limits and encoding

- Default maximum source size is 16 MiB per file, configurable through
  `SourceLimits`.
- The file is read through a bounded reader; allocation is not based only on
  untrusted metadata.
- Input must be UTF-8 and must not start with a UTF-8 BOM.
- Invalid UTF-8 reports the valid prefix byte offset.

### Newlines and spans

- Parsing sees LF-normalized text. Every `CRLF` becomes one `LF`.
- A compact ordered list records each collapsed newline, allowing conversion
  from normalized byte offsets back to original byte ranges without an
  eight-byte map per source byte.
- Parser and JSON diagnostic spans use half-open offsets in normalized UTF-8
  bytes.
- Original ranges expand a collapsed newline to cover both original bytes.
- Human line and column are derived from normalized text; columns count Unicode
  scalar values and are 1-based.
- Spans must be within the normalized text and on UTF-8 character boundaries.

### VFS snapshot

- Loading the same path twice from one VFS returns the first immutable snapshot.
- File IDs are allocated in load order, starting at zero.
- VFS iteration by path is sorted.
- The source revision is a BLAKE3 digest over path and raw-source-hash records
  in sorted path order. Lock, compiler and edition inputs join this revision
  only when their implementation exists.

### Diagnostics

- The JSON envelope matches `schemas/diagnostics.schema.json` schema version 1.
- `success` is false exactly when at least one error diagnostic is present.
- Diagnostics sort by primary path, start byte, end byte and stable code.
  Diagnostics without a primary span sort first.
- Invalid diagnostic paths, reversed spans and empty revisions are rejected
  before serialization.
- Path and encoding failures are VFS load errors in M0.3. CLI mapping to stable
  diagnostic codes is deferred until source loading is integrated.
- Human rendering in M0.3 includes stable code, message and byte location. Rich
  source excerpts and scalar-column rendering are added with the parser.

## Alternatives

- Follow symlinks if canonicalization remains inside the root: deferred because
  it creates duplicate logical files and path races.
- Store a full byte-to-byte mapping vector: rejected because its memory cost is
  proportional to eight bytes per source byte.
- Report original byte offsets directly: rejected because the parser operates
  on normalized LF text and mixed coordinate systems would cause span bugs.
- Accept BOM and silently strip it: rejected because source identity and spans
  must describe the actual bytes.
- Validate JSON only by hand-written field assertions: rejected because the
  checked-in JSON Schema is the machine contract and must be exercised.

## Consequences

- Early projects cannot use symlinked source files below the VFS root.
- UTF-8 source and LF/CRLF line endings are accepted; other encodings are not.
- JSON and editor clients have one normalized byte coordinate system.
- Original source ranges remain available for future rewrites.
- A 16 MiB default is a bounded bootstrap choice, not a final tuned limit.
- The VFS is not advertised as a hostile-filesystem sandbox.

## Tests

- Valid UTF-8 including multibyte scalar values.
- Invalid UTF-8 offset, BOM rejection and oversized files.
- Absolute, parent-traversal, backslash and symlink path rejection.
- Sorted snapshot iteration and stable source revision.
- CRLF normalization and normalized-to-original range conversion.
- Unicode scalar line and column calculation.
- Diagnostic span validation and deterministic ordering.
- Serialized report validation against the checked-in v1 JSON Schema.
- Negative schema validation and human rendering snapshots.

## Migration

There are no external consumers at M0.3. Changing source limits, symlink policy,
span coordinates or diagnostic ordering requires an ADR and fixture updates.

## Impacted specification sections

- `03-compiler.md`: VFS and diagnostic pipeline.
- `06-toolchain-packages.md`: workspace path containment.
- `07-agent-engine.md`: normalized spans and revision binding.
- `11-testing-benchmarks.md`: CRLF, Unicode and fixture evidence.
- `13-security-release.md`: path and symlink policy.
