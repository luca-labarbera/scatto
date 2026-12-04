# Native library ecosystem and agency-bot tickets

This ticket plan turns owner direction in ADR 0134 into small, ordered
implementation slices. Existing benchmarks and adapter-specific support are
not treated as proof of a general library API. Acceptance criteria below are
future gates unless STATUS.md records implementation evidence.

## Existing tickets to extend

| Existing ticket | Addition |
|---|---|
| X3.1 — SQLite adapter and release packaging | Generalize target/ABI/hash/license validation and archive packaging so additional reviewed adapters do not need a bespoke release path. Preserve the existing SQLite v6 contract while migrating it. |
| X3.3 — framed process bridge and Go SDK | Define the framing and lifecycle independently of Go; keep Go as the first SDK and add other language clients without shell interpolation or unbounded output. |
| M6.1 — config/CLI/testkit packages | Add strict TOML config decoding and typed field extraction; no implicit environment merge. |
| M6.2 — SQL/SQLite | Keep prepared queries and database resource rules; expose it as the first-party adapter pattern, not as the only supported native library. |
| M6.4 — crawl/jobs/AI/MCP | Add real application APIs and end-to-end crawler work. X3.7/X3.8 remain benchmark results only. |

## New implementation tickets

| Ticket | Depends on | Status | Deliverable and acceptance gate |
|---|---|---|---|
| X3.9 — adapter manifest v1 | ADR 0134, X3.1 | IN PROGRESS | `scatto-build` validates the closed manifest, target and bridge ABI, dependencies, effects/permissions, bounded symbol/process declarations, package-contained regular artifacts and SHA-256; C-ABI archives are parsed as static non-thin archives with every object target-checked and every declared symbol required as a global definition; process artifacts must be executable binaries of the declared target. `scatto adapter validate` exposes this offline. `scatto adapter pin/unpin` records or removes a verified manifest/artifact pin for an already fetched direct dependency; resolver/catalog metadata, full schema-conformance matrix, ABI/signature-layout probes and cross-platform release gates remain open. Schema: schemas/extensions/native-adapter-manifest.schema.json. |
| X3.10 — generic native adapter linker | X3.9, M4.5 | IN PROGRESS | `scatto.lock` schema 2 can pin multiple adapters to explicit project package dependencies, including package/archive and artifact hashes, relative manifest path, target, bridge, dependency, license, effect and permission metadata. `scatto-build` verifies pins against cached packages and manifests, orders C-ABI archives by dependency and feeds all validated archives to the generic linker; archive hashes participate in build-cache identity. Process artifacts are validated but not launched. Registry/catalog resolution, release archives, extracted cross-platform smokes and consumer toolchain-free packaging remain open. |
| X3.11 — scatto bind workflow | X3.9, X3.10 | PLANNED | inspect/plan/verify/doctor report supported declarations, explicit gaps, ABI layouts, hashes, targets and missing dependencies. Generation creates reviewable wrapper/shim proposals only; it never compiles or executes untrusted build scripts automatically. |
| X3.12 — language-neutral process adapters | X3.3, M4.2, M4.5 | PLANNED | A declared executable uses a versioned framed protocol with bounded stdin/stdout/stderr, deadlines, cancellation/termination, exit status, explicit executable allowlist and no shell. JSON control messages and byte/file streaming have separate limits; process adapters require the explicit process.exec permission. |
| X3.13 — complete practical JSON API | M5.3, M6.4 | IN PROGRESS | X3.13a/ADR 0135 adds bounded array length/index access; X3.13b/ADR 0137 adds strict Bool/Float decoding and an `is_null` predicate. Follow-ups still needed: JSON scalar/container constructors and append/set, typed record decoding and request-building fixtures for OpenRouter. Preserve duplicate-key, path, depth, node and byte limits; errors remain typed. |
| X3.14 — text decoding and charset support | X3.9, M3.5 | PLANNED | Decode UTF-8, Windows-1252 and agreed common web encodings from bounded bytes, honoring BOM and declared charset with explicit unknown/invalid errors. No silent lossy conversion. |
| X3.15 — HTML parser and selectors | X3.9, X3.14 | PLANNED | A typed std.html API parses malformed real-world HTML with bounded nodes/depth/bytes, extracts text/attributes and supports a documented CSS selector subset. DOM ownership is managed and no raw native pointer escapes. Include agency-site fixtures and malformed-input cases. |
| X3.16 — bounded regular expressions | X3.9, M3.5 | PLANNED | Provide safe match/find/replace operations with pattern, input and output limits, typed compile errors and a linear-time engine or an equally explicit execution bound. No catastrophic backtracking. |
| X3.17 — typed TOML configuration | M6.1 | PLANNED | Parse bounded TOML and expose path-aware typed extraction, defaults and unknown-field policy. Config parsing does not read the environment or secrets implicitly. |
| X3.18 — cancellable task timers | M4.2 | PLANNED | Add awaitable sleep/delay using monotonic deadlines, cancellation and Clock permission; no busy-wait and no claim of multiple managed workers. |
| X3.19 — crawler resilience package | X3.12, X3.13, X3.15, X3.18 | PLANNED | Reusable bounded pagination, per-host rate limits, retry/backoff with jitter, idempotency rules, checkpointing and structured error classes. No blind retry of non-idempotent operations. |
| X3.20 — first-party native package catalog | X3.9, X3.10 | PLANNED | Ship a maintained catalog with a Rust-backed HTML parser/regex where appropriate, SQLite and compression; add image/audio/video packages by family with target, license, size and update-owner records. FFmpeg starts through X3.12 process isolation; in-process libav bindings require a separate package gate. |
| X3.21 — polyglot adapter examples | X3.10, X3.11, X3.12 | PLANNED | Offline examples prove C, Rust-through-C-ABI and C++-through-C-facade adapters. Additional languages use the process protocol unless they provide a reviewed C ABI shim. Add FFmpeg process and a Rust async-client adapter sample; WhatsApp remains an integration example, not part of the agency-bot port. |
| X3.22 — agency-bot port in Scatto | M6.4, X3.13–X3.19 | PLANNED | Port the watcher without WhatsApp: Datastampa session/cookie fetch, charset decoding, HTML/JSON extraction, relevance API, deduplication, SQLite checkpoints, scheduling, rate limits and bounded retries. Persist selected batches to a durable delivery outbox; compare saved fixtures and outputs against Rust. Keep external delivery and deployment outside this ticket. |
| X3.23 — broader native library families | X3.10, X3.20 | PLANNED | Add reviewed adapters for cryptography/TLS, image/audio/video codecs, archives and database drivers from explicit sub-tickets. Each package has independent API, license, security-update and target gates; no undifferentiated “supports all libraries” claim. |

## Sequencing

1. Finish X3.9's descriptor contract and implementation before exposing new
   foreign symbols.
2. Implement X3.10 and X3.12 as the two reusable integration paths.
3. Grow Scatto's own JSON, text, HTML, regex, TOML and timer APIs; use those as
   the agency port's substrate and as evidence for package ergonomics.
4. Build X3.20–X3.23 by small reviewed library-family tickets, then do the
   agency-bot parity port.

The in-process adapter path is for narrow, high-performance native APIs. The
process path is the default for complex tools such as FFmpeg or libraries with
threading/callback behavior that cannot meet the first ABI contract. A language
runtime or source package must not bypass Scatto's effects, limits or explicit
permissions.
