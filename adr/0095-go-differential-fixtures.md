# ADR 0095: Bounded Go differential fixtures

Status: ACCEPTED (owner-approved 2026-12-01)

## Context

M5.3 can stage the narrow pure GO-008 through GO-012 subset into a fresh
Scatto library, but type-check success does not establish behavioral
equivalence. M5.4 needs executable evidence while preserving the source tree
and avoiding the source project's entrypoint, test suite, imports, generators
and build scripts.

## Decision

Add `scatto rewrite verify MIGRATION_DIR --module IMPORT_PATH --source GO_ROOT
--converted NEW_DIR [--fixtures CASES.json] --approve-execution --offline
[--json]` for GO-008/009/010/011/012
as initially accepted by D133. The explicit `--approve-execution` flag is
required. Later accepted amendments extend the verifier to GO-013 (D148/ADR
0110) and the bounded GO-002 sentinel-result subset (D156/ADR 0118). The verifier
re-scans the Go root, requires the migration and conversion reports to match
that snapshot, and checks that the converted source is exactly the generated
candidate set. It extracts only those single-return pure function declarations
into generated Go and Scatto harnesses in a temporary directory, builds them
offline and compares typed outputs. GO-002 compares the success value or exact
sentinel tag/message; the Go harness confirms sentinel identity and both
harnesses report whether the expected static message matches.

Fixtures cover the GO-008 literal boundary and signed extrema, the full GO-009
Bool truth table for each candidate (up to 16 inputs at four parameters), one
zero-input GO-011 case, GO-012 signed identity values, and a 5-by-5 signed
`int64` ordering matrix for GO-010. Go and Scatto outputs may be Bool or Int,
depending on the candidate rule. The
versioned report stores each input and both results. `fixture_passed` means
only that these recorded finite cases matched; it is not a proof over all
inputs. Compilation and execution failures return a structured report with the
failed stage and bounded diagnostic. Project tests are marked `not_run`.
GO-012 outputs and optional expectations are signed Int64 numbers; Bool rules
continue to use JSON booleans. The verification report schema encodes both
result types explicitly.
Optional custom fixtures contain only candidate names, bounded case IDs and
typed JSON Bool/Int64 inputs. GO-002 additionally accepts structured `ok` or
closed sentinel `error` expectations. Their schema is separate from the report
schema; the verifier validates exact arity/type and case limits before
rendering any source. They add rows to the automatic matrix and do not replace
it. The report counts automatic and custom cases separately and tags each row
with its origin. An optional expected value provides an independent oracle; a
case passes only when Go and Scatto agree with each other and with that value.
Input is limited to 1 MiB, 512 custom cases overall, 256 per candidate, and
48 ASCII alphanumeric/underscore/hyphen bytes per case ID.

The runner uses filtered environment variables and a temporary working
directory. It does not claim an OS sandbox. Generated harnesses may import the
standard `fmt` and `errors` packages and invoke only the extracted fresh-scan
candidate functions plus fixed result-reporting helpers. The harness contains
no project entrypoint, project imports, loops, file/network effects or generated
build scripts. Source and converted projects remain unchanged, and the
temporary directory is removed on exit.

## Alternatives considered

- Run the original module or its test suite: rejected because that can execute
  arbitrary project code and build scripts.
- Infer equivalence from matching schemas and type-check results: rejected
  because it provides no behavioral evidence.
- Begin with a model-assisted rewrite adapter: deferred until the deterministic
  verifier records useful bounded evidence.

## Consequences

- M5.4 gains repeatable differential evidence for the currently supported
  pure subset without running a user's application.
- Reports are finite fixture evidence and must not be summarized as universal
  equivalence.
- Future rewrite rules need an explicit fixture matrix and safe execution
  boundary before this verifier accepts them.
- Optional model-assisted rewriting and original-project test execution remain
  separate follow-up decisions.

## Tests and migration

Test consent and offline gates, stale snapshots, tampered conversion output,
GO-008/009/010/011/012 fixture matrices, typed custom input/expectation validation,
mismatch evidence and unchanged source and converted directories. The accepted
D148 and D156 extensions add GO-013 constants and GO-002 sentinel results. The
command adds schema-v1 verification report and fixture-input schemas; it does
not change source syntax, runtime ABI or existing migration artifacts.

## Impacted specifications

`docs/00-decisions.md`, `docs/08-rewrite.md`, `docs/12-roadmap.md`,
`docs/18-rewrite-recipes.md`, `schemas/extensions/go-verification-report.schema.json`,
`schemas/extensions/go-verification-fixtures.schema.json`, and `STATUS.md`.
