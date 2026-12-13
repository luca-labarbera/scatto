# 25 — Extension roadmap and integration gates

These X/B ticket IDs supplement existing M tickets, not replacement numbering. Live implementation not inspected; reconcile against STATUS and actual test results. No feature or syntax automatically promoted to stable. Original stage gates remain. Dependencies are minimum; if implementation absent, defer. Each ticket requires positive/negative tests, exact command evidence and updated docs. No new top-level workspace architecture unless required and ADR approved.

| Ticket | When | Deliverable / minimum acceptance |
|---|---|---|
| B0 | Now / M2.5 | Inspect existing harness, run W0–W3 as supported, raw baseline and gaps; no fabricated numbers |
| B1 | M2.5 | Cache-isolated cold/warm runs, phase timings, RSS/disk/startup; Go/Rust comparison where equivalent; compare/report fixture tests |
| X0.1 | M2.5–M3 | Basic doctor extension using actual installed tools, no mutation; missing linker/cache fixtures |
| X0.2 | M2.5–M3 | CLI command registry schema and local command search; exact flags from running executable, no model |
| X1.1 | M3.6 | Local audit lock/hash/permission checks, offline coverage report; malicious archive fixtures and no network |
| X1.2 | M3.6+ | Documentation generator from semantic DB, deterministic public API index; doctests only when explicitly invoked |
| X2.1 | M5.2 | IN PROGRESS. ADRs 0070, 0204 and [0219](../../adr/0219-locked-dependency-api-discovery.md) cover live CLI, public API/docs from checked projects and installed locked dependencies, registered diagnostics and verified recipes. The authored gate covers 60 queries, including 45 held out. Standalone docs, private symbols and broader user-query evidence remain open. |
| X2.2 | M5.2 | IN PROGRESS. `scatto schema` and `scatto explain CODE [--json]` use the live CLI and diagnostics registries. The versioned skills guide and Markdown export are under D109. Retrieval-only `scatto ask QUERY` uses shared search evidence under D110 and cites the installed dependency and inspect follow-up under ADR 0219. Model-assisted ask is X2.4. |
| X2.3 | M5.2 | IN PROGRESS. ADRs 0074 and 0075 add read-only search, explain, schema, doctor and audit. ADRs 0179 and 0183 expose ask and recipes. ADR 0219 covers dependency results, stale-revision checks and the response bound for search, and keeps semantic package checks read-only. |
| X2.4 | M5.4 | Optional model-assisted ask and A2 evaluation only after opt-in model policy; no mandatory embeddings/provider |
| X3.1 | M3.4+M4.5 | IN PROGRESS: SQLite adapter ABI v2 has C layouts, safe copied buffers, scalar integer query, generation-safe opaque resources and status/error tests; cross-platform release packaging remains open |
| X3.2 | M5.5+M6.2 | IN PROGRESS: the first source API uses real prepared statements internally and typed copied codecs; schema/query binding, stale schema checks and source transaction/rollback tests remain open |
| X3.3 | M4.2+M4.5+M3.5 | IN PROGRESS: [framed Scatto to Go](../../adr/0210-typed-local-bridge-bindings.md) and [local Go to Scatto](../../adr/0212-generated-go-host-and-scatto-worker.md) from one IDL with [nullable fields and nested enum payloads](../../adr/0218-bridge-options-and-nested-enums.md). [Arrays, Maps and nested records](../../adr/0213-composite-local-bridge-fields.md) are also supported. [Debug timings](../../benches/opt/local_bridge/README.md) cover both profiles; release performance evidence remains open |
| X3.4 | X3.3+M6 | Go orchestrator recipes, actual Temporal Go Activity integration, explicit retries/idempotency and tests |
| X3.5 | M6.3+X3.2 | PostgreSQL/Redis typed interfaces; optional OpenAPI/proto research and native Go ABI separately approved |
| X4.1 | M3.3–M4.5 | Sandbox policy plan, runtime restricted mode and capability reporting, no isolation label until verified |
| X4.2 | M4.5+X4.1 | Linux OS isolated backend, fail closed, real adversarial kernel tests; no requirement for Docker |
| X4.3 | X4.2 | macOS isolation provider research, optional VM ADR; supported only after actual tests |
| X5.1 | M7.1 | Advisory snapshot, SBOM, audit policy and security review; explicit coverage and signed data |
| X5.2 | M7.1 | Full benchmarks B2–B6/A1–A2, dedicated runner gate after baseline stability; public reports from evidence |

X1.2's deterministic public documentation core is implemented under
provisional ADR 0048. It generates Markdown, HTML and schema-v1 JSON from
checked HIR, with a local search index, public filtering, adjacent `///` docs,
effect/resource facts and deterministic ordering. Doc check/test/diff,
deprecation and platform metadata remain deferred until their source contracts
are specified; generation never executes examples. ADR 0050 adds advisory and
strict documentation checking for public functions, types, fields and
variants, including local Markdown link/image target validation with canonical
project-root containment. External links, pure fragments and stale examples
remain outside coverage.

X2.1 has an initial schema-v1 CLI/API/diagnostic slice under provisional ADR
0070. It searches the live command registry, checked local public APIs with
attached documentation, and diagnostic metadata from the shared
`scatto_diagnostics::DIAGNOSTIC_REGISTRY`, preserving the exact public API
revision. Task recipes are omitted because the local notes are not a verified
recipe catalog; reports warn about that omission. This is not the 60-query
relevance evaluation and does not close the X2.1 acceptance gate.

Parallelize only independent work; do not modify same ABI/semantic DB from multiple agents without review. B0/B1 and small X0 additions can be done now, then resume M3. X3.3 depends on actual process adapter, JSON/Bytes and deadlines; X4.2 only after Linux CI and policy. Do not create placeholder commands which claim success; unavailable CLI may be omitted or explicitly report unsupported. Package names remain proposals, not registry claims. Defer remote broker/gRPC, native callbacks, direct Go cgo bridge, public registry and embeddings until necessary and reviewed. No dedicated Shrink feature; binary size budgets remain. No self-hosting/LLVM/VM backend expansion just for extension.

## Merge checklist

- Copy addendum files alongside originals; root AGENTS.md stays intact. Add a link from root README/AGENTS only through reviewed edit. Record extension IDs and status separately, don't overwrite completed M tickets.
- Reconcile command registry, schema versioning, error IDs, target support and manifests in ADR where changed. No syntax changes needed for this extension.
- Run existing full conformance, fmt/clippy/tests; then extension fixtures. Record blockers explicitly. No unsupported capability marked supported, no hidden dependency on model/Go/Cargo/LLVM for consumers.
- Review security and benchmarking evidence before release; owner approves release scope.
