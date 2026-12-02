# ADR 0118: bounded Go `(int64, error)` sentinel conversion

Status: ACCEPTED; owner-approved on 2026-12-02.

Date: 2026-12-02

## Context

GO-002 maps Go `(T, error)` results to Scatto `Result<T, E>` and `?`. Go's
`error` is an interface; arbitrary dynamic types, wrapping and typed nil cannot
be represented as a plain Scatto `String` without losing observable behavior.
This ADR accepts only a closed, statically identifiable sentinel subset.

## Decision

GO-002 v1 accepts only a non-method, non-generic function with one unnamed
built-in `int64` result plus one unnamed built-in `error` result, and one
built-in `int64` parameter. Its body has exactly two statements:

1. one `if` without `init` or `else`, whose condition directly compares the
   parameter with one decimal `int64` literal using `<`, `<=`, `>`, `>=`, `==`
   or `!=`; its single body statement returns the zero `int64` value and one
   package-level sentinel; and
2. a final return of the original parameter and `nil`.

The sentinel must be an unexported package-level variable initialized exactly
once with `errors.New` and a string literal, and the candidate must be its only
source reference. The decoded UTF-8 message is capped at 4 KiB. Any reassignment,
invalid UTF-8 or oversized message, typed nil, wrapper, custom error,
error-valued parameter, other error-producing call, comment, extra statement,
or other control-flow shape remains manual. This proves a closed per-function
error domain and prevents silently projecting arbitrary errors to strings.

The converter emits `Result<Int, FunctionError>`. The generated closed
`FunctionError` enum has one variant named after the sentinel and carries the
static message as `String`; the tag preserves the sentinel identity within the
converted function, and the payload preserves its `Error()` text. The variant
is used only for the corresponding immutable sentinel. No runtime, ABI or
Scatto language syntax changes are introduced. Conversion remains a candidate
with equivalence unverified until the bounded M5.4 verifier covers error
results.

## Required verification

- Importer tests prove the exact candidate and keep typed-nil, wrapped,
  reassigned, exported or multiply-used sentinels, wrong signatures, extra
  statements and unsupported conditions manual.
- CLI conversion checks the generated enum/function and rejects stale source.
- M5.4 must compare both nil-success results and the exact mapped sentinel tag
  and message; its report must distinguish error results from Bool/Int results.
- Existing GO-008 through GO-013 rules and artifact schemas remain unchanged
  except for adding GO-002 to the existing closed rule-id enums.

## Implementation evidence

Implemented by importer 0.11.0 and deterministic conversion. Importer tests
cover the accepted sentinel guard plus exported, reassigned, multiply-used,
wrapped, custom-error, partial-value and wrong-result near-misses. The CLI test
scans the source, validates the IR/plan/report/conversion schemas, converts it
to the generated `Result<Int, ValidateError>` enum/function, type-checks the
output, and confirms that wrapped errors stay manual. The conversion report
keeps `equivalence: unverified`.

`go test -count=1 ./...`, `go vet ./...`,
`./scripts/cargo fmt --all -- --check`,
`./scripts/cargo test --locked --offline -p scatto-cli --all-targets` (33 unit,
126 CLI, 1 LSP and 2 SQLite tests), and CLI Clippy with `-D warnings` pass on
macOS arm64 with caches on SSD. The Go importer suite and `go vet` also pass in
OrbStack Linux x86_64; the exact GO-002 CLI integration test passes there. A
separate Linux full CLI all-targets run stalled in subprocess cleanup and is
not counted as passing. The full-workspace Linux result recorded for D149
predates this GO-002 change.

The M5.4 harness does not yet compare error results. `rewrite verify` rejects a
GO-002 candidate with an explicit diagnostic rather than running a Bool/Int
harness against a Result value. Finite error fixtures and their report schema
are the next GO-002 sub-slice.

## Impacted specifications

`docs/00-decisions.md`, `docs/08-rewrite.md`, `docs/12-roadmap.md`,
`docs/18-rewrite-recipes.md`, the Go importer and conversion/verifier schemas.
