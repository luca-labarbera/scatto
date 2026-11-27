# Initial ecosystem: official packages and launch strategy

Goal: make Scatto useful immediately for real work, not only toy compiler demos. Package names are proposals in a reserved conceptual `scatto-labs` namespace; no registry exists yet. Start with thin safe adapters over mature libraries, then port pure logic to Scatto using Rewrite to exercise migration. Do not fork whole Rust libraries blindly or expose Rust types. Distinguish wrapper/native bridge vs full Scatto implementation in manifest and docs. Each package ships source-level public API, examples, tests, license notices, target-specific prebuilt native archives if necessary and compatibility metadata. No runtime download or Cargo requirement for normal consumers.

## Priority catalog

| Package (alias) | Inspiration / possible backend | Deliverable and why | Gate |
|---|---|---|---|
| `scatto-labs/net` (`net`) | wreq, reqwest, hyper, rustls | Advanced HTTP, controlled protocol settings, cookies, sessions, streaming, HTTP interoperability test profiles | M4/M6 |
| `scatto-labs/web` (`web`) | axum, FastAPI, Hono | Typed HTTP router, middleware, request/response, validation, OpenAPI generation later | M4/M6 |
| `scatto-labs/html` (`html`) | scraper, html5ever | Parse HTML5, CSS selectors, text/attribute extraction, bounded document | M6 |
| `scatto-labs/crawl` (`crawl`) | Colly, Scrapy | Authorized crawling, URL frontier, robots policy, rate limiting, retry, deduplication, checkpoint | M6 |
| `scatto-labs/sqlite` (`sqlite`) | rusqlite | Embedded database, prepared statements, transactions, migrations with review | M5/M6 |
| `scatto-labs/postgres` (`postgres`) | SQLx, tokio-postgres | Pooled async driver, typed row mapping, TLS, prepared statements | M6 |
| `scatto-labs/redis` (`redis`) | redis-rs | Typed commands, timeout, pooling, TTL/cache | M6 |
| `scatto-labs/config` (`config`) | figment, viper, dotenvy | TOML/JSON/env layering, explicit schema, secret redaction, no automatic loading of untrusted dotenv | M3/M6 |
| `scatto-labs/cli` (`cli`) | clap, Cobra | Subcommands, typed args, help, completions, exit handling | M3/M6 |
| `scatto-labs/regex` (`regex`) | Rust regex | Bounded non-backtracking regex engine, typed matches; unsupported features explicit | M6 |
| `scatto-labs/data` (`data`) | CSV, Polars concepts | CSV/JSONL parsing and streaming transforms, later columnar data via Arrow | M6 |
| `scatto-labs/jobs` (`jobs`) | Tokio tasks, cron, Celery concepts | Local bounded jobs, retries, backoff, persisted checkpoints, optional workers | M6 |
| `scatto-labs/ai` (`ai`) | OpenAI-compatible API clients | Typed request/response, streaming, structured output validation, provider config, cost metadata | M6 |
| `scatto-labs/mcp` (`mcp`) | MCP SDK | Typed tool schemas, stdio transport, explicit tool allowlist/approval | M6 |
| `scatto-labs/storage` (`storage`) | object_store, S3 clients | Local/object storage interface, signed auth, bounded streaming, checksums | M6 |
| `scatto-labs/ws` (`ws`) | tungstenite | WebSocket client/server with backpressure, heartbeat, limits, close reasons | M6 |
| `scatto-labs/archive` (`archive`) | zip, tar, flate2 | Safe archive streaming, size/path limits, verified extraction | M6 |
| `scatto-labs/observe` (`observe`) | tracing, OpenTelemetry | Structured logs, counters, traces, redaction, optional exporter | M6 |
| `scatto-labs/validate` (`validate`) | serde validation, Zod concepts | Composable validation with path-aware errors, schema export later | M5/M6 |
| `scatto-labs/testkit` (`testkit`) | proptest, wiremock | Property testing, golden fixtures, local HTTP mock, deterministic clock, snapshots | M3/M6 |
| `scatto-labs/media` (`media`) | ffmpeg/ffprobe | Probe/transcode through explicitly installed tool, typed command options and process permission | M7 |
| `scatto-labs/worker` (`worker`) | isolate actors, message queues | Isolated workers, bounded mailbox, typed serialized messages | M7 |
| `scatto-labs/browser` (`browser`) | WebDriver / Playwright protocol | Authorized browser automation via explicit external browser service; no browser engine bundled | M7 |
| `scatto-labs/queue` (`queue`) | message broker clients | Idempotent jobs, ack/nack, retry, dead-letter, delivery semantics documented | M7 |

## First flagship: advanced network client

Inspired by wreq's modular HTTP stack and low-level protocol configurability. Package is an optional dependency, not `std.http` replacement. Phase A: verified TLS, explicit HTTP version preference, user-agent/header configuration, session cookies, pool limits, timeouts, streaming response, typed errors, proxy support only for authorized routing, local mock and conformance fixtures. Phase B: HTTP/2 settings exposure and documented compatibility profiles for controlled client/server interoperability testing, versioned test profile fixtures. Do not market as bypassing protections or guarantee browser indistinguishability; no CAPTCHA bypass, stealth automation, proxy rotation or evasion recipes. Respect site rules and authorization. TLS checks remain on by default and cannot be disabled in production safe API. Phase C: HTTP/3 only after dependency audit and measurement. Candidate reuse of wreq via separately audited native adapter, not mandatory: verify license, BoringSSL/other native dependency size, platform portability, build requirements, maintenance and actual API version. If unsuitable start reqwest/hyper/rustls; expose same safe Scatto surface. No port of underlying TLS crypto from scratch. Profile settings validated against protocol limits, unsupported options explicit errors. Tests use local HTTP/TLS endpoints, protocol fixtures and deterministic settings. Separate target packages so compiler and basic apps never inherit advanced transport native size.

## Second flagship: web + data services

`web` thin framework over `std.http` with typed handlers, route conflict checks, explicit middleware order, request limits and JSON decoding; no compile-time macro magic. M4 initially synchronous/explicit handler dispatch, M6 first-class functions needed for router callbacks (grammar ADR). `html` pure safe parser wrapper; selectors compiled with errors; document lifetime handle or immutable snapshot, no DOM scripting. `crawl` builds on net/html, explicit allowlisted domains, robots policy, per-origin concurrency/rate, bounded frontier/depth, retry of idempotent reads only, max bytes, dedupe canonical URLs, safe resume; no automatically following arbitrary links outside scope. `sqlite` useful for local CLI apps and migration ledger. `postgres` prepared queries, transaction ownership and row validation; pool has explicit shutdown. Use no runtime ORM reflection; schema mapping generated only after compiler codec feature. `ai` builds on standard HTTP and JSON, provider-specific typed adapters, structured result validation and streaming; no provider credentials in repository, no automatic network requests in tests. Tool execution requires explicit capability and user authorization; no model decides permissions.

## Implementation order within ecosystem

1. `config`, `cli`, `testkit`: pure Scatto parts as soon as core collections/resources available; tests/CLI showcase.
2. `net`, `html`, `sqlite`: native bridge API and prebuilt archives, release independently, sample authorized HTML retrieval and local storage.
3. `web`, `postgres`, `redis`: HTTP and data services; typed API and end-to-end local fixtures.
4. `crawl`, `jobs`, `ai`, `mcp`: practical automation stack built from first packages, no duplicated transport.
5. remaining optional integrations only after stable package/ABI policy; no kitchen-sink compiler binary.

## Package release gate (all packages)

- Document minimum language/std/ABI version, API signatures, effects, ownership, platform matrix, dependencies/license and build footprint.
- Include one working hello example and at least one error example, independent contract tests, local integration fixture, malformed inputs and limits, cancellation/timeout if async.
- Expose typed error enums (network vs protocol vs input vs cancellation vs permission), never convert all failures to null/empty result.
- Package check and build offline from locked artifacts; no install scripts, hidden services or host toolchain requirement except explicitly documented external tools such as FFmpeg/browser.
- Native adapters audited, reproducible target archive, SBOM, checksums, security update procedure; no raw pointers in public API.
- Measure compressed download, uncompressed disk, linked binary delta, cold/warm build, runtime throughput/memory. Record actual data, not aspirational values. Approve size budget per package after baseline.

Official library API draft in 17. Start one package at a time; don't generate 24 empty libraries to satisfy roadmap.
