# 20 — Doctor, audit, documentation and repair

## Doctor

`scatto doctor [--json] [--verbose]` extends existing docs/06 contract. Inspect without fixing: compiler/ABI/std versions; supported host/target; linker and SDK compatibility; writable cache/temp/dist; free space and cache category sizes; lock consistency and unavailable packages; runtime artifact hash; installed index health; semantic daemon/LSP health when explicitly queried; sandbox capability probes (no execution of user code); native adapter ABI and approved bridge manifests. Local health check only, no network by default. `--verbose` still redacts secrets and absolute user paths where possible. No env dump, no reading credential stores. Report per check stable ID, status `ok|warning|error|unsupported|not_run`, evidence, impact, suggested command/URL, whether repair is possible. Output overall status and base exit conventions: local errors 1, invalid args 2, unsupported requested target 4; warnings alone 0. `scatto doctor --fix --dry-run` proposes only safe local repairs (rebuild corrupt index, prune stale temp data after locks); applying requires explicit `--apply` and expected revision. Do not silently install SDKs, update dependencies, change permissions or remove active cache. No repair action for missing OS feature other than actionable advice. Audit path and deletion targets first.

## Audit

`scatto audit [--json] [--strict]` combines findings from lock, resolved graph, semantic DB, manifests and trusted native adapter metadata. `scatto audit refresh` is separate explicit network action for signed advisory snapshot, atomic update, records timestamp/version; `audit` never implicitly refreshes. If no snapshot or stale snapshot, report coverage incomplete, never "no vulnerabilities". Local checks: dependency hash mismatches, revoked/unapproved native adapters, unpinned artifact, unsupported ABI, suspicious/overbroad permissions, known advisory matches by exact identity/version, license inventory, unsafe bridge metadata, declared vs used effects, ignored result/cleanup violations from compiler, secrets in opt-in scanned source with redacted matches, stale generated bindings. Not a general malware scanner; static checks do not prove safety. `--strict` makes incomplete coverage or configured findings fail. Normal audit exits 1 on policy-threshold failure, otherwise 0 with explicit warnings; operational failure 3 where dependency/network issue. Severity `info|low|medium|high|critical|unknown`, evidence source and rule version, file span/package ID, confidence category, suggested remediation and coverage limitations. Deduplicate by advisory/rule + package/path. No automatic dependency upgrades or CVE patches. Allow suppression with reason, author, expiry and exact rule ID in reviewable project config after ADR for config extension; expired suppression errors. Generate optional CycloneDX or SPDX SBOM via `scatto audit sbom --format cyclonedx` only once schema validated; include native libraries and external system dependencies where known; unknowns explicit. No fake CVE severity or license inference.

X1.1 implements only the offline local slice under ADR 0047: manifest/lock
validation, exact local-registry archive hashes and structural checks,
read-only cache integrity, and filesystem permission-root policy. Its schema is
`schemas/extensions/audit-report.schema.json` at schema version 1.
[ADR 0190](../../adr/0190-audit-pinned-native-adapter-integrity.md) adds
rule version 2 for pinned adapter integrity in verified package caches.
The report retains incomplete coverage for advisory, license, SBOM,
native-adapter trust, effect, network-policy and secret-scanning checks.

ADR 0075 exposes the existing doctor and audit JSON contracts through the
fixed-root MCP server as `scatto_doctor` and `scatto_audit`. Both are read-only,
accept only a root that canonicalizes to the server root, and reuse the same
JSON functions as the CLI. `scatto_doctor` accepts `verbose` for CLI parity but
schema-v1 JSON always carries complete evidence; `scatto_audit` accepts
`strict`, preserving rule version 1 and explicit incomplete coverage. Producing
an `error` or `fail` report remains a successful MCP call, while CLI exit
semantics are unchanged.

## Documentation

Preserve `scatto doc [--json]` base behavior. Add `scatto doc --format markdown|html|json [--output DIR]` with deterministic public API docs, modules, signatures, generics, effects, error variants, resource ownership and lifecycle, platform and version constraints, source links, tested examples, deprecation info. Include only public API by default. No reflection or separate parser; comments attach via CST/HIR. Escape HTML/scripts and never render package doc content as raw trusted HTML. Generate linkable stable IDs and local search index. `scatto doc --check` detects missing public docs, broken references, stale examples; initially advisory unless policy makes strict. `scatto doc --test` runs only declared doctest fixtures via existing harness and explicit sandbox; examples not automatically executed during doc generation. Golden output deterministic across clean build; source path privacy. `scatto explain` links exact docs. `scatto doc diff --against <local-api-manifest>` compares public signatures/effects/layout constraints and flags likely breaking changes, not proof of semver compliance.

X1.2 implements the deterministic generator core under ADR 0048:
`scatto doc [--json] [--format markdown|html|json] [--output DIR]` derives the
public index from checked HIR and adjacent lexer trivia, emits schema-v1 API
and search indexes, escapes rendered user content and writes atomically. The
generator covers public functions, generics, effects, resource flags, public
fields and enum variants. Doctest execution, `doc diff`, deprecation, platform
constraints and tested-example metadata remain unimplemented and must not be
described as available.

ADR 0050 adds the narrow `scatto doc --check [--json] [--strict]` coverage
slice. It reports public functions, structs, enums, public fields and enum
variants with empty attached docs, with advisory exit 0 and strict exit 1. It
also validates local Markdown link and image targets: relative paths resolve
from the source `.sctt` directory, `/`-prefixed paths from the project root,
query/fragment suffixes are ignored for filesystem resolution, percent escapes
are decoded, duplicates are collapsed per item, and the canonical target must
exist under the project root after symlink resolution. External links and pure
fragments are not fetched. The schema-v1 report marks broken local references
as complete and stale examples as `not_implemented`; no doctest execution or
external-link claim is made.

## Agent-oriented diagnostics and safe repair

Diagnostic registry includes code, short text, explanation, rationale, related rules, minimal positive/negative fixture, fix eligibility, version. `explain` must not confuse compiler errors with runtime errors. Safe fixes use existing `fix --safe --dry-run --json`; machine-applicable only when unambiguous. Preview includes source hashes, edits and reasons. Recheck after application; never add permission, drop safety checks, swallow errors, change public contract, or convert to unsafe automatically. A type-correct repair can still change semantics; classify review-only repairs. `scatto verify` remains an umbrella proposal for check/test/audit evidence, not formal verification; defer until CLI ADR defines status and supported checks. `scatto trace` optional later, structured bounded runtime events and redaction, no current requirement. No Shrink command: measure stripped/unstripped binary and size contribution in benchmarks; investigate regressions rather than introduce complexity.

## Tests

Doctor fixtures for missing linker, stale ABI, corrupt cache, unsupported sandbox, unavailable target, permission error; never mutate with default. Audit fixtures for tampered artifact, advisory match/miss, stale snapshot, suppression expiry, unapproved bridge, incomplete coverage and no-network operation. Docs fixtures for private filtering, stale links, doctest errors, HTML escaping, effect and resource signatures, reproducible index. CLI/MCP equivalence tests on identical revision and scope. No doctor or audit claim beyond tested rules.
