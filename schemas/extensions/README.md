# Extension schemas

[`bridge-idl.schema.json`](bridge-idl.schema.json) defines the typed
Scatto/Go interface. [`bridge-bind-report.schema.json`](bridge-bind-report.schema.json)
covers validation, generation and freshness reports.

JSON Schema Draft 2020-12, additive extension contracts. Semantic invariants
(e.g. matching revision, valid citations, no ready isolated plan with
unsupported required rights, successful sample correctness and summary
arithmetic) require implementation-level tests beyond JSON Schema. Keep schema
versions independent of compiler and ABI versions. Never change base
diagnostics/rewrite schemas silently. The CLI exit codes from base docs/06
still apply.

`cli-search.schema.json` is validated against real X0.2 `scatto cli search
--json` output. `explain.schema.json` is validated against real X2.2 `scatto
explain CODE --json` output. `doctor-report.schema.json` is validated against
real X0.1 `scatto doctor --json` output and the ADR 0075 MCP
`scatto_doctor` object. `audit-report.schema.json` is validated against real
X1.1 `scatto audit --json` output and the ADR 0075 MCP `scatto_audit` object,
including explicit incomplete coverage and malicious-archive/hash findings.
`public-api.schema.json`,
`doc-search.schema.json` and `doc-check.schema.json` are validated against
real X1.2 `scatto doc` output, including advisory and strict check reports with
broken local Markdown reference findings and an explicit stale-example gap.
`benchmark-report.schema.json` retains its benchmark-harness validation.
`search-result.schema.json` is validated against the initial schema-v1
`scatto search --json` results (live CLI commands, checked local public API,
diagnostics and bundled recipes verified on the running target).
`ask-result.schema.json` validates MCP `scatto_ask` responses using the same
evidence as the CLI's read-only answer template.
[`recipe-result.schema.json`](recipe-result.schema.json) validates the shared
v1 response from `scatto recipes search/show --json` and MCP
`scatto_recipe`. An exact lookup includes the example project and its
expected output. Search returns summaries and verification records.
`sandbox-plan.schema.json` remains draft-only until its ticket emits and tests
it.
`go-migration-report.schema.json` validates the read-only, snapshot-bound
`scatto rewrite report` output. GO-002 and GO-008 through GO-013 are listed in the
migration plan and conversion reports as deterministic candidates.
Equivalence remains unverified.
D146/ADR 0108 locks version 2 of `go-conversion-report.schema.json`, with
generated UTF-8 byte spans for each candidate. The verifier checks those spans
against a fresh scan and the complete generated source; version-1 reports must
be regenerated before verification.
`go-verification-report.schema.json` records only the bounded fixture results
for explicitly approved GO-002/008/009/010/011/012/013 candidate execution.
GO-002 uses structured `ok` or exact sentinel tag/message results. Finite
fixture coverage is not a proof of universal equivalence. Compilation and
execution stages are reported separately from each fixture result, and
compile/run failures retain the failed stage and bounded diagnostic under
`--json`.
`go-verification-fixtures.schema.json` describes optional typed cases added
to the automatic fixture matrix; GO-002 expected results are typed success
values or exact sentinel errors. Fixture data cannot provide expressions or
executable source. The output report marks automatic and custom case counts
separately.
`native-adapter-manifest.schema.json` defines the v1 metadata contract for
target-specific C-ABI and process adapters under ADR 0134. The local
`scatto adapter validate` command validates closed metadata, target/bridge ABI,
package-contained artifact paths and SHA-256 offline. It also checks every
static non-thin C-ABI archive member's object format/architecture, verifies
declared symbols are global definitions, and checks process binary format,
architecture and executable permission. Signature/layout probes, dependency
resolution, linking and process launch remain separate implementation gates;
the parser does not prove declared C signatures match machine layouts. A
focused CLI fixture validates one manifest for each bridge and checks that
wrong target/ABI/architecture, missing symbols, bad hashes and unknown fields
are rejected.

[`adapter-validation-report.schema.json`](adapter-validation-report.schema.json)
covers `scatto adapter validate --json`. A successful report identifies the
checked artifact and any bound ABI report. A failure carries a diagnostic code
and message. [`bind-doctor-report.schema.json`](bind-doctor-report.schema.json)
covers `scatto bind doctor --json` with project-level and per-pin diagnostics.

[`c-binding-report.schema.json`](c-binding-report.schema.json) covers
`scatto bind inspect --json` and `scatto bind plan`. Reports contain source
hashes, declaration spans and syntax or policy diagnostics. A successful
plan carries draft C ABI metadata for the chosen symbols.

[`c-binding-bundle-report.schema.json`](c-binding-bundle-report.schema.json)
covers `scatto bind generate --json` and `scatto bind verify --json`.
Success reports the target and SHA-256 digests of the five generated files.
A failure carries a diagnostic code, source and byte span when available.
Successful native verification adds `native_probe` with the v1 ABI report
fields measured for the exact manifest, archive and executed probe.
