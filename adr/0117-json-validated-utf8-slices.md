# ADR 0117: Reuse validated UTF-8 slices in JSON parsing

Status: IMPLEMENTED. JSON behavior and runtime ABI are unchanged.

Date: 2026-12-02

## Context

The JSON runtime entrypoint already validates the complete input as UTF-8
before parsing. The flat parser then checked each raw string chunk and number
token again with `str::from_utf8`.

## Decision

- Keep full-input UTF-8 validation at the existing runtime boundary.
- Pass the validated `&str` into the parser. Slice raw chunks and tokens with
  safe `str::get` using their byte offsets.
- Keep a checked byte-input path for unvalidated parser tests and preserve its
  error kind and JSON pointer path for malformed UTF-8.
- Keep string chunks bounded by ASCII quotes and escape markers; keep numeric
  tokens ASCII-only. If safe string slicing rejects a range, return the
  existing syntax error.
- Add no `unsafe`, syntax, public API or ABI changes.

## Alternatives considered

- Keep validating every chunk: correct, but repeats validation after the
  boundary has already established the complete input's validity.
- Trust byte offsets through `from_utf8_unchecked`: rejected; safe `str::get`
  enforces the UTF-8 boundary invariant.
- Move validation away from the runtime boundary: rejected because malformed
  external input must keep failing before parsing.

## Consequences

The validated runtime path avoids per-chunk UTF-8 validation calls while
preserving checked slicing. The unvalidated test path retains checked
conversion and existing error paths. No current A/B measurement is available,
so no performance improvement is claimed.

## Tests and verification

The runtime tests compare checked and validated parsing for Unicode,
multibyte characters, adjacent escape sequences, numbers and nested values.
They also retain the invalid UTF-8 `/bad` path. On macOS arm64:

- `cargo test -p scatto-runtime json::tests --locked --offline`: 9 passed,
  1 ignored (manual benchmark).
- `cargo fmt --all -- --check`: passed.
- `cargo clippy -p scatto-runtime --all-targets --locked --offline -- -D warnings`:
  passed.
- `git diff --check HEAD^ HEAD`: passed.

## Migration and impacted specifications

No migration or source change is required. The parser contract is unchanged.

- `STATUS.md`
- `docs/00-decisions.md`
