# ADR 0115: JSON duplicate-key lookup table reuse

Status: IMPLEMENTED. JSON behavior and runtime ABI are unchanged.

Date: 2026-12-02

## Context

The JSON parser rejects duplicate object members after decoding key escapes.
It previously kept an ordered set for each object, requiring ordered lookup
and temporary table allocation while parsing objects.

## Decision

- Use `HashSet<Cow<str>>` to track the decoded keys of the current object.
- Use Rust's standard randomized hash builder. Do not use a deterministic
  custom hasher for input-controlled JSON keys.
- Recycle a completed object's cleared table for later objects within the same
  parser invocation. The parser drops the pool when parsing ends.
- Keep duplicate detection after escape decoding. Preserve the existing
  `DuplicateKey` error and JSON pointer path, depth/node/allocation limits, and
  public API.
- Do not change runtime ABI or accepted/rejected JSON documents.

## Alternatives considered

- Keep the ordered set: correct, but retains ordered lookup cost and allocates
  per-object tables.
- Use a deterministic custom hash: rejected because document keys are
  controlled by input and could select collision-heavy keys.
- Stop rejecting duplicate keys: rejected because it changes the documented
  parser contract.

## Consequences

Duplicate-key lookup is expected constant time under the randomized standard
hasher, and table buckets can be reused across parsed objects. No A/B result is
recorded for this change, so no performance improvement is claimed. JSON
semantics, error reporting, API and ABI remain unchanged.

## Tests and verification

The runtime tests cover a 1,024-key object, duplicate keys whose spellings
become equal after escape decoding, error paths, parser limits and bounded
arbitrary input. On macOS arm64:

- `cargo test -p scatto-runtime json::tests --locked --offline`: 8 passed,
  1 ignored (manual benchmark).
- `cargo fmt --all -- --check`: passed.
- `cargo clippy -p scatto-runtime --all-targets --locked --offline -- -D warnings`:
  passed.

## Migration and impacted specifications

No migration or source change is required. This ADR records an internal
implementation choice under the existing duplicate-key rejection contract.

- `STATUS.md`
- `docs/00-decisions.md`
