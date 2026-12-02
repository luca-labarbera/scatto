# Agent-native semantic engine

The compiler is the sole source of truth. No separate LLM parser, no regex symbol index, no network model necessary. LSP, CLI and MCP adapt the same immutable revision of semantic database. All output versioned, bounded, deterministic; diagnostics never include secret env or full source by default. Revision = hash of source snapshot, lock, edition and compiler; request can specify expected revision and reject stale edits. Stable semantic symbol IDs derive from package/module/declaration/kind, local IDs scoped to function revision. Do not promise stability across renames.

## Commands and structured results

| Command | Output |
|---|---|
| `context --compact --json` | modules, public signatures, effects, dependency versions, unresolved issues, truncated/pagination cursor |
| `inspect MODULE.SYMBOL --json` | symbol ID, definition span, signature, doc, fields/variants, effects, resource contract, direct references |
| `references MODULE.SYMBOL --json` | resolved references with locations and kind (call/read/type/import) |
| `impact MODULE.SYMBOL --json` | direct/transitive reverse dependencies; distinguish definite, conservative, unknown native/reflective edges |
| `check --json` | diagnostic envelope from schema; includes revision and success flag |
| `fix --safe --dry-run --json` | proposed nonoverlapping text edits with exact expected source hash and applicability |
| `inspect-hole ID --json` | expected type, local bindings, effects allowed, resource/task obligations, candidate symbols |
| `test --affected` | tests transitively depending on changed symbols; falls back full suite for unknown dependencies, manifest/runtime changes |
| `doc --json` | public API index suitable for retrieval; not all source bodies |
| `search QUERY --json` | live CLI commands and checked local public APIs, with the exact API snapshot revision |

Default maximum result 200 symbols, 64 KiB JSON, page token opaque revision-bound; report truncation and continuation instead of cutting JSON. Stable ordering module/path/offset. No hidden source files beyond workspace. `--include-source` explicit, honors redaction and allowlist. Agent can request subset. Structured diagnostic spans are zero-based UTF-8 byte half-open intervals relative to normalized logical file, plus optional 1-based line and scalar column; preserve CRLF mapping. LSP converts to negotiated editor encoding. Fix edits sorted by path and offset, atomic apply only if hashes match, dry-run by default; no fix that introduces unsafe, broadens permissions or changes application behavior without explicit confirmation. Validate proposed edit by reparse/recheck, but passing type check does not prove equivalence. Machine-applicable repairs limited to unambiguous syntactic/import fixes; rename and behavior change review only.

The initial X2.1 `search` slice combines the running Clap registry with
local public functions and types from `Project::documentation()`. Attached
`///` comments and signatures are searchable, and the report revision is the
exact `PublicApi.revision`. Diagnostic code, condition and expected-repair
search terms come from the shared `scatto_diagnostics::DIAGNOSTIC_REGISTRY`;
results link to the diagnostic registry section in `docs/02-types-and-checks.md`.
Without a project the revision is null. Only available results are emitted;
warnings identify unverified task recipes. CLI JSON pagination uses a bounded
cursor tied to query, limit, compiler version, checked API revision and the full
ordered result projection; human search, `ask` and MCP retain first-page
behavior. Private symbols, standalone Markdown, installed dependency APIs and
planned entries remain outside this slice. Full X2.1 evaluation is still open.

ADR 0003 fixes the bootstrap interpretation: stored source is LF-normalized,
diagnostic and parser spans use normalized UTF-8 bytes, and original ranges
remain available through the CRLF mapping.

## Typed holes (M5)

`??calculate_discount` is parsed as expression with unique ID within module; allowed in `check` and IDE, emits E5001 and a diagnostic with expected type from context. Introduce poisoned typed placeholder for continued checking of independent code; if unknown expected type report explicitly. `build`, `run`, publish, release always fail with holes. Hole cannot exist in const, type signature, permission or native bridge; no default value or runtime placeholder generated. Inspect returns in-scope bindings (including moved state), candidate functions by compatible exact type/effects, expected result and context; candidate list deterministic, not LLM guess. Do not suppress real errors independent of hole. `rewrite` emits holes for unconverted expressions only when type known; otherwise block file and record migration gap.

M5.2 implements the syntax, HIR identity, revision-compatible checking, blocking
behavior, diagnostics v2 and bounded hole inspection under ADR 0057 and ADR
0058. Each source hole receives a module-local `HoleId`, one `E5001` with its
contextual type when known, and an error in the checked program. `check --json`
keeps the closed v1 envelope; `check --json --schema-version 2` adds the hole
inventory. `inspect-hole MODULE#ORDINAL --json` returns checked bindings,
consumption state, allowed effects, resource/task obligations, deterministic
exact-type candidates and revision-bound pagination. `build` and `run` still
stop before MIR. ADR 0063 adds read-only `context`, `inspect`, `references` and
`impact` over the same checked project snapshot. ADR 0064 exposes the six
implemented semantic tools through MCP stdio with a fixed root, revision
bounds, paging and 64 KiB responses. ADR 0065 adds bounded safe-fix
proposals and affected-test planning with explicit changed paths.

## LSP and MCP

LSP via stdio, standard initialize/shutdown, open/change/close, publishDiagnostics, hover, definition, references, completion from semantic scope, rename (preview), codeAction, formatting, semantic tokens later. Overlay revision never changes on-disk files without explicit edit. Cancellation, concurrency limit, no server listener by default.

M2.4 implements the first LSP slice under ADR 0013: stdio transport,
initialize/initialized/shutdown/exit, full and incremental `src/` overlays,
`publishDiagnostics`, hover and definition. Requests read one revision-bound
semantic snapshot; `snapshot_at` rejects stale revisions and queued LSP request
cancellation returns `RequestCanceled`. Active-query preemption, references,
completion, rename, code actions, formatting, semantic tokens, pull diagnostics
and multiple workspace roots remain staged.

MCP adapter via stdio only first release, tools `scatto_context`, `scatto_inspect`, `scatto_check`, `scatto_references`, `scatto_impact`, `scatto_inspect_hole`, `scatto_propose_fix`, `scatto_test_plan`, `scatto_search`, `scatto_explain`, `scatto_schema`, `scatto_doctor`, `scatto_audit`. Read-only semantic queries by default. Test plan does not execute programs; actual test/run/apply tools require separately approved capabilities. Input schema root scope, revision, symbol, page; validate path canonicalization and size. No arbitrary shell execution, URL fetching, hidden prompt, secret access or automatic code changes. Protocol version negotiated against supported SDK after pin; don't invent MCP wire details. CLI remains complete without MCP installed. Agent guidance file generated by `scatto new` includes edition, commands and direct links to local API index.

ADR 0064 implements the first six tools with `rmcp` 3.12.0 over stdio. The
server root is canonical and fixed at startup; every request is parsed by the
SDK and uses the shared CLI serializers. ADR 0065 adds `scatto_propose_fix`
and `scatto_test_plan`: both are read-only, revision checked, fixed-root tools
that neither execute tests nor apply edits. Changed paths are explicit, and
unknown dependencies remain conservative as specified in that ADR.

ADR 0074 starts X2.3 with `scatto_search`, `scatto_explain` and
`scatto_schema`. They reuse the X2.1 retrieval function, shared diagnostic
registry and live Clap schema serializer respectively, returning the existing
schema-v1 CLI objects. Search keeps the 4096-byte query bound, default limit
10, maximum 50, fixed-root validation and exact revision check; MCP trims its
ranked results to the 64 KiB response bound and reports `truncated`. No ask,
recipe, doctor or audit tool is exposed in that slice. ADR 0075 adds
`scatto_doctor` and `scatto_audit`, which validate the fixed root and call the
same pure JSON functions as the CLI, returning doctor and audit schema-v1
objects including unsupported checks, findings and incomplete coverage. A
report with `overall = "error"` or `"fail"` remains a successful MCP call;
the CLI exit mapping is unchanged. Neither tool executes SDKs, project code or
package managers, fetches, repairs or writes. Ask and recipe remain outside
this slice, and X2.3/X2.2 remain in progress.

## Agent evaluation

Compare workflows with fixed tasks and agent versions: time from task to passing independent tests, number of edits/checks, tokens (input/output), number of compiler diagnostics, semantic bugs after successful compile, rate of unsupported feature hallucination. Benchmark plain CLI vs semantic engine separately, track model cost and cache. Use fixed seeds when possible, multiple runs, same context/budget across competitors. No model-specific syntax designed to exploit benchmark. A faster successful build is not sufficient if tests reveal incorrect behavior.
