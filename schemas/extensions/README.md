# Draft schemas

JSON Schema Draft 2020-12, additive extension contracts. Syntax/metaschema checked at packaging; no actual compiler output has been validated. Semantic invariants (e.g. matching revision, valid citations, no ready isolated plan with unsupported required rights, successful sample correctness and summary arithmetic) require implementation-level tests beyond JSON Schema. Keep schema versions independent of compiler and ABI versions. Never change base diagnostics/rewrite schemas silently. The CLI exit codes from base docs/06 still apply.

`cli-search.schema.json` is validated against real X0.2 `scatto cli search
--json` output. `explain.schema.json` is validated against real X2.2 `scatto
explain CODE --json` output. `audit-report.schema.json` is validated against real X1.1
`scatto audit --json` output, including explicit incomplete coverage and
malicious-archive/hash findings. `public-api.schema.json`,
`doc-search.schema.json` and `doc-check.schema.json` are validated against
real X1.2 `scatto doc` output, including advisory and strict check reports with
broken local Markdown reference findings and an explicit stale-example gap.
`benchmark-report.schema.json` retains its benchmark-harness validation;
`search-result.schema.json` and `sandbox-plan.schema.json` remain draft-only
until their respective tickets emit and test them.
