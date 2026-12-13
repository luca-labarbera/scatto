# 19 — Agent discovery, natural language search and guidance

## Goal and constraints

An unfamiliar agent should learn Scatto without reading its whole repository, guessing functions or needing a hosted LLM. Inspiration: Cloudflare `cf cli search` and `cf docs search`. The local installed toolchain and resolved dependency graph are authoritative for availability. Search must not execute a task. Build/check must never depend on retrieval or model availability. Canonical documentation remains English (D028); optional localized query aliases and translated rendering are presentation only. Commands remain proposed unless an implementation status below is recorded.

## CLI surface

| Command | Contract |
|---|---|
| `scatto search "toml defaults"` | Unified search over live CLI commands, checked project and dependency public APIs/docs, diagnostics and bundled verified recipes |
| `scatto cli search "run only affected tests"` | Actual commands and flags from the running executable |
| `scatto docs search "close a file on error"` | Version-matched sections and examples |
| `scatto api search "parse a JSON response"` | Actual public symbols, signatures, effects and package/version |
| `scatto recipes search "toml defaults"` | Search the bundled verified recipe catalog |
| `scatto symbols search "user service"` | Workspace symbol search with revision |
| `scatto explain E1042` | Diagnostic meaning, causes, minimal examples and permitted repairs |
| `scatto explain UserService.create` | Existing semantic inspect + human-oriented explanation |
| `scatto explain --last` | Last explicitly saved diagnostic report, verify revision and display stale status |
| `scatto ask "how do I make a CLI with arguments?"` | Retrieval-based answer in ordinary language, references, suggested command(s) and snippets |
| `scatto schema COMMAND` | Actual command arguments, accepted flags, output version, side-effect class |
| `scatto skills show` | Compact versioned agent workflow guide |
| `scatto skills export --format markdown` | Print local guide; optional explicit output file, never overwrite AGENTS.md |
| `scatto docs show DOC_ID` | Exact installed document section |
| `scatto recipes show RECIPE_ID` | Code, dependencies, supported targets and verification status |

Search accepts a single quoted query (max 4096 UTF-8 bytes), `--json`, `--limit` (default 10, max 50), `--lang en|it`, `--available-only` (default), `--include-planned`, `--scope workspace|installed|all`, `--offline` (default behavior). `ask` returns an evidence-based answer; unsupported questions yield no verified answer plus related matches. `explain` resolves diagnostic IDs or semantic symbol IDs; reject ambiguous bare names with candidate list. Never interpret a query as a shell command. `--json` emits a versioned object, stdout only; errors follow base CLI conventions. Zero results is a successful query with status `no_match`, not an invented answer. Invalid flags exit 2. Unavailable feature invoked directly exits 4. Search supports English canonical content; initial Italian aliases cover common operations, not general multilingual understanding. Optional local model may improve wording later, never alter cited facts or availability.

## Index architecture

One source of truth: compiler semantic DB for signatures, effects, references; CLI registration table for command schemas; diagnostic registry for error codes and repair kinds; versioned authored docs and conformance fixture metadata. During packaging build a compact immutable index for CLI/std docs. Installed dependency indexes generated from validated public interfaces; ignore package claims of support until version/target and signatures match. Workspace index incremental from compiler revisions. No recursive raw source scan or embedding mandatory. Search is not an alternative parser.

Store records with stable `id`, `kind`, `title`, `summary`, `keywords`, `aliases`, `signature`, `effects`, `source_ref`, `package`, `version`, `target`, `edition`, `feature_state`, `verified_fixture`, `content_hash`. Source refs are local paths + heading IDs or semantic symbol IDs; external URLs are optional references, not fetched at query time. No secret values or private bodies in default index. All content from third parties untrusted; normalize text and escape terminal control sequences. Reject stale schema versions, rebuild index or report missing data. Installed index cache key includes compiler build, edition, target, resolved lock digest and doc content hashes; workspace adds revision. Limit index size and search time; no arbitrary downloads.

Target architecture after the source registries exist: inverted index with BM25/token matching, phrase/title/alias boosts, deterministic ranking and tie-break ID. Tokenize camelCase, snake_case and hyphens; keep exact diagnostic/symbol/flag tokens. Filter availability before rank. Curated synonyms (request/fetch/http; database/db/sqlite; close/cleanup/using). Query expansion capped, no arbitrary code generation. Select library based on required capability (simple std.http vs optional net) and current lock. Scores are relative retrieval scores, not calibrated confidence. Optional hybrid embeddings later (ADR, benchmark, never mandatory). Consider an embedded index library only if it improves measured startup/size over simple in-memory postings. Never start a daemon just for one search.

## Answer generation

`ask` v1 is deterministic retrieval and template assembly: identify task terms, retrieve top records, select complete tested recipe if available, emit prerequisites, ordered steps, code/snippet references, relevant effects and failure handling. If several approaches fit, state alternatives. If missing package, identify it as not installed and suggest explicit `scatto add` only when actual package exists; do not install. For planned APIs, say `planned` and omit from normal usable example. If a valid recipe is unavailable, state that explicitly instead of combining arbitrary snippets. No open-ended intelligence claim for template mode.

Example desired human output (illustrative, not evidence of implemented APIs):

```
$ scatto ask "how do I read a file safely?"
Use an affine file resource with `using` so it closes on early return.
Required effect: FileRead. Restricted execution needs a matching read grant.
See: std.fs public API [installed version], recipe fs/read-text [verified fixture].
Use `scatto api search "read file"` to inspect the exact installed signature.
```

Model extension: `ask --model <configured-profile>` opt-in only after M5.4 model policy; default local retrieval. Explicit separate `--allow-source` with selected paths, redaction preview and byte/token limits for remote providers. Model receives retrieved records as untrusted data, returns structured citations and proposed snippets. Validate cited IDs, versions, referenced symbols and snippets where possible with compiler in temp workspace; label `model_assisted`, `checked` or `unverified`; typecheck alone does not establish behavioral correctness. No model-generated shell execution, writes, packages or permissions. Timeouts/cost ceilings; on model failure return retrieval answer with reason. No provider keys in logs or project manifests.

## MCP and agent skills

Extend existing MCP stdio adapter with `scatto_search`, `scatto_explain`, `scatto_ask`, `scatto_schema`, `scatto_recipe`, `scatto_doctor`, `scatto_audit` (read-only local modes). Same services as CLI, same limits/revision. Tools explicitly describe scope and side effects; no generic execute tool, shell or arbitrary URL. `skills show` lists recommended workflow: search task → inspect signature → apply edits manually → check JSON → explain diagnostic → safe fix preview → test affected → full tests. Generate compact `llms.txt` style index and optional agent Markdown guide from actual command registry. Exporting guide is not writing repository instructions without explicit output approval. No dependency on MCP for CLI.

The bounded X2.3 slice now adds `scatto_search`, `scatto_explain`,
`scatto_schema`, `scatto_doctor` and `scatto_audit` over the existing CLI JSON
contracts under ADR 0074/0075. ADR 0179 adds `scatto_ask` with the CLI's
five-match limit and shared answer template. It accepts a query and optional
project root and revision and returns the
[Ask v1 structured response](../../schemas/extensions/ask-result.schema.json).
ADR 0183 adds `scatto_recipe` with the same installed catalog as
`scatto recipes search QUERY` and `scatto recipes show ID`. Use a `query`
to search or an exact `id` to retrieve the source, manifest, and native
verification record. The first catalog covers log cleanup, TOML defaults,
and configured waits. ADR 0204 exposes recipe matches through
`scatto_search` and `scatto_ask` on macOS arm64 and Linux x86_64 GNU.
Send `{"query":"toml defaults"}` to `scatto_recipe` to find the
configuration example and `{"id":"config/toml-defaults"}` to retrieve its
project. See the [recipe response schema](../../schemas/extensions/recipe-result.schema.json).

### Runnable recipes

The catalog ranks matching Italian aliases alongside English titles.
Try `scatto ask "come leggo gli argomenti da riga di comando?"`.

| Recipe ID | Setup and invocation |
|---|---|
| `cli/arguments` | `scatto run --allow env -- héllo` prints the first argument. Omit the argument to print `world` or pass `""` to print an empty line. The manifest requests argument access only. |
| `compress/gzip-round-trip` | Use a toolchain with the Scatto compression adapter. `scatto run` round-trips UTF-8 bytes and handles a decompression limit. |
| `files/atomic-write` | Create `data/`, then run `scatto run --allow filesystem_read --allow filesystem_write`. The project creates or replaces `data/status.txt` and prints the contents. |
| `html/css-select` | `scatto run` prints the text and URLs of matching links from an embedded page and reports the byte offset of an unsupported selector. |
| `json/typed-round-trip` | `scatto run` decodes and encodes a typed record and checks a wrong-type error at `/id`. |
| `http/get-timeout` | Install the Scatto network adapter, then run `scatto run --allow network --allow env -- https://example.com/`. Use a reachable HTTPS endpoint and update the manifest's network declaration for another origin. The local fixture tests HTTP 200 and a stalled response over TLS. |
| `http/post-json` | Supply your HTTPS endpoint and declare its origin in the manifest. Run `scatto run --allow network --allow env -- URL` with the network adapter. The local TLS fixture exercises a valid typed reply and a field-type error. |
| `map/insertion-order` | `scatto run` prints the original iteration snapshot in insertion order, then lists the keys after removal. |
| `sqlite/parameterized-query` | Install the Scatto SQLite adapter and create `data/` in the project. Run `scatto run --allow filesystem_read --allow filesystem_write` to write and read a bound score in `data/scores.sqlite`. |
| `sqlite/prepared-statements` | Install the Scatto SQLite adapter and create `data/`. Run `scatto run --allow filesystem_read --allow filesystem_write` to reuse a prepared insert and query in `data/prepared-demo.sqlite`. |
| `sqlite/transactions` | Install the Scatto SQLite adapter and create `data/`. Run `scatto run --allow filesystem_read --allow filesystem_write` to observe which row persists after commit and scope rollback in `data/transaction-demo.sqlite`. |
| `task/deadline` | `scatto run` handles successful completion, an expired deadline and an invalid timeout. |
| `task/try-join` | `scatto run` combines successful values and demonstrates sibling cancellation after a child returns an application error. |

Use `scatto recipes show ID --json` or MCP `scatto_recipe` with the exact ID
to retrieve the project, adapter requirements and arguments. For local fixture
details, see the [JSON, HTTPS and SQLite checks](../../adr/0208-bundled-json-http-sqlite-recipes.md),
the [HTML, gzip and file checks](../../adr/0217-bundled-html-gzip-and-file-recipes.md),
the [task, map and transaction checks](../../adr/0224-bundled-task-map-and-transaction-recipes.md)
and the [POST, statement and task join checks](../../adr/0227-bundled-post-statement-and-try-join-recipes.md).

## Acceptance

Golden queries in English and curated Italian aliases; at least 60 task queries split between development and held-out relevance set. Include exact command, error ID, synonym, unavailable feature, conflicting installed version, hostile prompt text, no match. Evaluate Recall@5, MRR, unsupported API rate (must be zero in available-only responses), valid source refs (100%), output byte cap, p50/p95 latency (stretch <100 ms local on W2; report startup separately), deterministic output. Tested recipe fixture must compile and run on declared version before availability. Incremental index must match clean regeneration. Offline network-denied integration test. Measure search-only vs ask template vs optional model in benchmark A2. A corpus with no relevant evidence must decline rather than fabricate. No automatic edits or execution in any search mode.

## X2.1 initial implementation status

ADR 0070 and ADR 0123/D161 implement
`scatto search QUERY [--json] [--limit N] [--cursor TOKEN]` over the
running Clap command tree and the checked local public API index. API results
include attached `///` docs, signatures, effects, source locations and the
exact checked revision. Search uses only `available` results.

Search includes diagnostic codes, condition and repair terms from the shared
`scatto_diagnostics::DIAGNOSTIC_REGISTRY`, with source references to the
diagnostic registry section in `docs/02-types-and-checks.md`. ADR 0204 ranks
recipes from the bundled catalog using the same matcher as `scatto recipes
search`. Recipe hits include their verified fixture and source reference on
the targets recorded in the catalog.
[ADR 0219](../../adr/0219-locked-dependency-api-discovery.md) adds public
functions and types from installed locked dependencies to the same checked
snapshot. The dependency's version and package-relative source citation come
from that snapshot. Search and ask preserve the source cache when a package
is missing or corrupt. MCP search keeps a ranked prefix within 64 KiB and
returns a size error if the first hit exceeds that limit.

Private workspace symbols, standalone Markdown, scope/availability flags and
planned entries remain deferred. CLI JSON pagination uses a bounded cursor
tied to the query, limit, compiler version, checked API revision and full
ordered result projection. The `ask` and MCP surfaces use the first page.
The [60-query relevance gate](../../benches/x2.1-search-relevance.md)
covers commands, public APIs and diagnostics.

## X2.2 retrieval-only ask status

ADR 0073 implements `scatto ask QUERY` as deterministic retrieval and template
assembly over the live CLI, checked project and dependency public API/docs, diagnostics and
verified recipes used by unified search.

With verified matches, human stdout lists at most five results by kind, with
their summaries and real source references. Commands point to `scatto schema`,
public APIs to `scatto inspect` and diagnostics to `scatto explain`. Recipe
matches cite the native fixture and point to `scatto recipes show ID` for the
project. With no
matches, it reports `no_match` or `incomplete`, states that there are no related
verified matches and preserves retrieval warnings rather than inventing an
answer. The command has no JSON contract, model, network, shell, package,
automatic edit or execution path. Query input remains bounded to 4096 UTF-8
bytes.

X2.2 remains in progress and D110 is OPEN pending owner review. Opt-in model-assisted ask and
its evaluation remain X2.4.
