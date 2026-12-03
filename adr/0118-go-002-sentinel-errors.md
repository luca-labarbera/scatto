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
Scatto language syntax changes are introduced. `rewrite verify` records finite
success/error comparison evidence for converted candidates; that evidence does
not establish universal equivalence.

## Required verification

- Importer tests prove the exact candidate and keep typed-nil, wrapped,
  reassigned, exported or multiply-used sentinels, wrong signatures, extra
  statements and unsupported conditions manual.
- CLI conversion checks the generated enum/function and rejects stale source.
- M5.4 compares nil-success results and the exact mapped sentinel tag and
  message; its report distinguishes structured error results from Bool/Int.
- Existing GO-008 through GO-013 rules and artifact schemas remain unchanged
  except for adding GO-002 to the existing closed rule-id enums.

## Implementation evidence

Implemented by importer 0.12.0 and deterministic conversion. Importer tests
cover the accepted sentinel guard plus exported, reassigned, multiply-used,
wrapped, custom-error, partial-value and wrong-result near-misses. The CLI test
scans the source, validates the IR/plan/report/conversion schemas, converts it
to the generated `Result<Int, ValidateError>` enum/function, type-checks the
output, and confirms that wrapped errors stay manual. The conversion report
keeps `equivalence: unverified`.

Before the current M5.4 result-protocol hardening,
`go test -count=1 ./...`, `go vet ./...`, formatter, CLI all-targets (33 unit,
126 CLI, 1 LSP and 2 SQLite tests), and CLI Clippy passed on macOS; the importer
suite and exact CLI test passed in OrbStack Linux x86_64. The importer suite and
`go vet` pass again on both current hosts. After the final message-comparison
protocol update, the exact GO-002 CLI integration test passes on macOS and
OrbStack Linux x86_64. A separate Linux full CLI all-targets run previously
stalled in subprocess cleanup and is not counted as passing. The full-workspace
Linux result recorded for D149 predates GO-002.

M5.4 generates bounded boundary fixtures around the comparison threshold, plus
optional typed custom inputs with an expected `ok` value or exact error
tag/message. The Go harness confirms returned error identity and compares the
message; the Scatto harness matches the closed enum variant and compares its
message. The report schema carries `{kind: ok, value}` and
`{kind: error, tag, message, message_matches}` values. Evidence is finite and
does not assert universal equivalence. Unit coverage verifies that a different
Go sentinel tag or mismatched message produces `fixture_failed` and rejects
custom expected errors with a different tag or message; the CLI rejects a
custom expected tag outside the closed sentinel before running generated
harnesses. End-to-end fixtures cover all six accepted comparison operators;
30 automatic boundary cases and 7 custom cases pass on macOS arm64 and OrbStack
Linux x86_64.

## Impacted specifications

`docs/00-decisions.md`, `docs/08-rewrite.md`, `docs/12-roadmap.md`,
`docs/18-rewrite-recipes.md`, the Go importer and conversion/verifier schemas.
