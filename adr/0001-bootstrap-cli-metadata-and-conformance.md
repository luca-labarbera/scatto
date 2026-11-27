# ADR 0001: Bootstrap CLI metadata and conformance boundary

Status: PROVISIONAL. Required to unblock M0.1; owner review is required before
the 0.1 release.

## Context

`06-toolchain-packages.md` requires `scatto --version --json` to identify the
compiler, ABI, std, schema and target. `13-security-release.md` additionally
requires the edition. The documents do not define exact field names, value
types, output channels or error behavior. M0.1 cannot have a contract test
without closing that gap.

`AGENTS.md` requires `cargo test -p scatto-conformance`, while M0.1 describes
only a "test harness" and the crate boundary is otherwise introduced with
later conformance fixtures. The workspace needs a concrete, non-placeholder
boundary now.

## Decision

### Version metadata object

`scatto --version --json` writes exactly one JSON object followed by one LF to
stdout and exits 0. The object has these required keys and no others:

```json
{
  "abi": "0.1.0",
  "compiler": "0.1.0",
  "edition": "2026",
  "schema": 1,
  "std": "0.1.0",
  "target": "aarch64-apple-darwin"
}
```

- `compiler`, `abi` and `std` are semantic version strings.
- `schema` is an integer matching the machine-schema version.
- `edition` is the manifest edition identifier.
- `target` is the Cargo target triple used to build the compiler binary.
- Field order is not a compatibility promise; consumers parse JSON.
- The `std` value identifies the baseline standard-library contract version.
  It is not a claim that std functionality is implemented. Availability is
  tracked separately in `STATUS.md`.
- The target triple is supplied by the build script from Cargo's `TARGET`.

`scatto --version` writes `scatto 0.1.0` followed by LF to stdout and exits 0.

### Command-line behavior

- `--json` requires `--version` in M0.1.
- Invalid command lines and unknown commands exit 2.
- Errors are written to stderr; successful help and version output is written
  to stdout.
- `--help` exits 0.
- No warning or extra text contaminates JSON mode.

### Workspace boundary

`scatto-cli` owns command parsing, metadata rendering and process exit mapping.
It exposes a testable execution function but contains no language semantics.

`scatto-conformance` is a non-published test package. In M0.1 it contains
cross-crate contract tests for the CLI metadata and command behavior. It does
not implement a second parser or duplicate compiler rules. From M0.3 it grows
into the fixture runner described by `11-testing-benchmarks.md`.

## Alternatives

- Defer JSON output until all fields are implemented: rejected because M0.1
  explicitly requires version JSON and release automation needs an identity
  probe.
- Emit a free-form map with ad hoc keys: rejected because consumers need a
  stable contract.
- Put contract tests only in `scatto-cli`: rejected because `AGENTS.md`
  explicitly names `scatto-conformance`, and a separate package detects
  accidental reliance on private CLI internals.
- Create every future compiler crate now: rejected by the roadmap's
  small-workspace rule and by the no-placeholder rule.

## Consequences

- The six-field object becomes provisional public automation surface.
- Adding, removing or changing fields requires an ADR, schema/fixture update
  and compatibility note.
- M0.1 can prove reproducibility and CLI identity without claiming parser,
  stdlib or language availability.
- The conformance package has real current tests and a bounded path to the
  fixture runner.

## Tests

- Exact key set, value types, compiler version and target triple.
- JSON mode emits parseable JSON only, with no stderr and exit 0.
- Plain version output and help output exit 0.
- `--json` without `--version` exits 2.
- Unknown command exits 2.
- Repetition of the full workspace tests from a clean build.

## Migration

Before the 0.1 release, the owner may replace this provisional contract. If so,
the implementation, tests, release tooling and documentation change together.
There are no external consumers to migrate at M0.1.

## Impacted specification sections

- `01-language.md`: none.
- `02-types-and-checks.md`: none.
- `16-grammar.md`: none.
- `06-toolchain-packages.md`: command metadata clarification.
- `13-security-release.md`: release metadata clarification.
- `11-testing-benchmarks.md`: conformance package bootstrapping.
