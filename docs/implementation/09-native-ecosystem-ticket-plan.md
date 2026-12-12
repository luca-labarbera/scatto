# Native library ecosystem tickets

This ticket plan turns owner direction in ADR 0134 into small, ordered
implementation slices. Existing benchmarks and adapter-specific support are
not treated as proof of a general library API. Acceptance criteria below are
future gates unless STATUS.md records implementation evidence.

## Existing tickets to extend

| Existing ticket | Addition |
|---|---|
| X3.1 — SQLite adapter and release packaging | Generalize target/ABI/hash/license validation and archive packaging so additional reviewed adapters do not need a bespoke release path. Preserve the existing SQLite v6 contract while migrating it. |
| X3.3 — Go SDK for the framed process bridge | [Typed Scatto-to-Go bindings](../../adr/0210-typed-local-bridge-bindings.md) use the X3.12 stdio protocol. The reverse direction and richer IDL types remain open. |
| M6.1 — config/CLI/testkit packages | Add strict TOML config decoding and typed field extraction; no implicit environment merge. |
| M6.2 — SQL/SQLite | Keep prepared queries and database resource rules; expose it as the first-party adapter pattern, not as the only supported native library. |
| M6.4 — crawl/jobs/AI/MCP | Add real application APIs and end-to-end crawler work. X3.7/X3.8 remain benchmark results only. |

## New implementation tickets

| Ticket | Depends on | Status | Deliverable and acceptance gate |
|---|---|---|---|
| X3.9 — adapter manifest v1 | ADR 0134, X3.1 | IN PROGRESS | `scatto-build` validates manifest fields, target, bridge ABI, dependencies, effects/permissions, artifact paths and hashes. Static archives are target-checked and each declared C symbol must be a global definition. Process artifacts must be executable target binaries. `scatto adapter validate` is offline. `scatto adapter pin/unpin` manages a pin for an installed direct dependency. [Native C ABI probes and reports](#x39-native-c-abi-probes) cover C, Rust and C++ fixtures and bind optional reports to the manifest and archive. Resolver/catalog metadata and broader schema conformance remain open. |
| X3.10 — generic native adapter linker | X3.9, M4.5 | IN PROGRESS | `scatto.lock` schema 2 pins adapter metadata and artifact hashes. Offline builds verify pins, order the C ABI archives by dependency and link private copies checked against those hashes. Registry export and `fetch` verify pins and declared ABI probe reports before publishing the registry index or package tree. The [extracted-toolchain release smoke](../../adr/0189-extracted-toolchain-native-adapter-smoke.md) exercises the offline replay. The [local audit](../../adr/0190-audit-pinned-native-adapter-integrity.md) checks pins and reports in verified cache entries. General catalog integration and application policy enforcement remain open. |
| X3.11 — scatto bind workflow | X3.9, X3.10 | IN PROGRESS | [`scatto bind doctor`](../../adr/0192-native-bind-doctor.md) checks pins and probe reports. [`bind inspect` and `bind plan`](../../adr/0193-inspect-and-plan-scalar-c-bindings.md) inventory scalar prototypes and draft metadata for symbols selected in TOML. [`bind generate`](../../adr/0194-generate-scalar-c-facades.md) produces a reviewable C facade and signature assertions. [`bind verify --probe`](../../adr/0195-run-approved-native-abi-probes.md) checks the bundle, compiles the signature assertions and runs an explicitly approved host probe. Scatto wrappers and richer C types remain open. |
| X3.12 — language-neutral process adapters | ADR 0134, M4.2, M4.5 | IMPLEMENTED (local profile) | [ADR 0205](../../adr/0205-local-framed-process-bridge.md) adds `await process.call` with typed transport errors, manifest executable allowlisting, `--allow process`, checked worker bytes, bounded framed JSON and cancellation cleanup. The CLI fixture runs a compiled C worker. SDK generation, packaged worker resolution and streaming are follow-up work. |
| X3.13 — complete practical JSON API | M5.3, M6.4 | VERIFIED | D173, D175 and D178–D180 add bounded array, scalar and object access. D202/ADR 0166 adds typed construction. D203/ADR 0167 and D206/ADR 0170 add `decode<T>` and `encode<T>` for finite concrete types. The verified HTTPS loopback fixture checks the encoded request, decodes a distinct reply and asserts the exact path of an invalid field. BE-08/D209 adds the ServiceContract wire profile. |
| X3.14 — text decoding and charset support | X3.9, M3.5 | VERIFIED (bounded profile) | ADR 0143/D181 adds bounded UTF-8, Windows-1252 and UTF-16 decoding. ADR 0174/D210 adds HTTP Content-Type discovery and ADR 0177/D213 adds bounded HTML head discovery. Both pass native HTTPS tests under GC stress on macOS arm64 and emulated Linux x86_64. |
| X3.15 — HTML parser and selectors | X3.9, X3.14 | IMPLEMENTED | ADR 0144/D182 provides bounded HTML5 recovery and CSS selection. ADR 0145/D183 exposes the managed `std.html` API. The native fixture and saved ANSA page pass on macOS arm64 and on local emulated Linux x86_64. |
| X3.16 — bounded regular expressions | X3.9, M3.5 | IMPLEMENTED | ADR 0146/D184 provides `std.regex.compile/is_match/find/replace_all`, typed errors, bounded pattern/input/output and a separate replacement search budget. |
| X3.17 — typed TOML configuration | M6.1 | IMPLEMENTED (scalar configuration) | ADRs 0152 and 0155 give bounded parsing, typed lookup, explicit schemas with defaults and an unknown-field policy. |
| X3.18 — cancellable task timers | M4.2 | IMPLEMENTED (N=1) | ADR 0153 adds `await std.time.sleep` with Clock and Task effects, bounded monotonic timers and structured cancellation. |
| X3.19 — crawler resilience package | X3.12, X3.13, X3.15, X3.18 | IMPLEMENTED (local crawler package) | D196/ADR 0158 implements sequential HTTPS GET retry with timer backoff, jitter, `Retry-After` and caller-owned per-host pacing in [`scatto_crawler`](../../packages/scatto-crawler/README.md). D197/ADR 0159 adds same-origin pagination and atomic SQLite checkpoints. D198/ADR 0160 adds keyed local writes with byte-exact replay. |
| X3.20 — first-party native package catalog | X3.9, X3.10 | PLANNED | Ship a maintained catalog with a Rust-backed HTML parser/regex where appropriate, SQLite and compression; add image/audio/video packages by family with target, license, size and update-owner records. FFmpeg starts through X3.12 process isolation; in-process libav bindings require a separate package gate. |
| X3.21 — polyglot adapter examples | X3.10, X3.11, X3.12 | PLANNED | Offline examples prove C, Rust-through-C-ABI and C++-through-C-facade adapters. Additional languages use the process protocol unless they provide a reviewed C ABI shim. Add an FFmpeg process adapter and a Rust async-client adapter example. |
| X3.22 — external parity check | M6.4, X3.13–X3.19 | EXTERNAL VALIDATION | After the Scatto ticket work, the separately maintained Datastampa watcher can be compared with its Rust implementation using saved fixtures and outputs. |
| X3.23 — broader native library families | X3.10, X3.20 | PLANNED | Add reviewed adapters for cryptography/TLS, image/audio/video codecs, archives and database drivers from explicit sub-tickets. Each package has independent API, license, security-update and target gates; no undifferentiated “supports all libraries” claim. |

### X3.9 native C ABI probes

The [probe test](../../crates/scatto-build/tests/native_adapter_abi.rs)
builds separate static archives from a C implementation, a Rust
`repr(C)` shim and a C++ facade. The v1 manifest validator checks each
archive's target, digest and exports. A C consumer compares size,
alignment and field offsets before it passes structures by value.
The calls check signed and unsigned integers, floating-point arguments,
fixed byte arrays and error tags returned by value.

The negative fixtures check signature rejection in all three compilers
and reject reordered Rust fields before calling the adapter. The
reordered structure preserves size and alignment, so the offset check
is what catches the drift. Run with C, C++, Rust and archive tools
available on the host.

```sh
./scripts/cargo test --locked --offline -p scatto-build --test native_adapter_abi -- --nocapture
```

The [optional ABI probe report](../../adr/0187-native-adapter-abi-probe-reports.md)
associates a successful publisher probe with the exact manifest and archive.
The suite writes the report after executing each fixture. The offline
validator checks the report binding alongside the archive metadata and
symbols. The manifest's signature string describes the symbol.

### X3.10 pinned adapter registry replay

The [export check](../../adr/0188-validate-native-adapters-on-registry-export.md)
validates pinned native adapters from the archives staged for the new
registry. The test fetches the exported package into an empty cache,
builds and runs a locked Scatto application offline, and calls the
fetched C archive from a trusted native probe. A stale report fails export
even when the changed package digest matches the lock. The test checks
that the failed destination is removed and the lock remains byte-identical.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test cli adapter_export_registry_checks_probe_reports_and_replays_in_a_clean_cache -- --exact
```

### X3.10 verification on macOS arm64

- `./scripts/cargo test --locked --offline -p scatto-package --lib registry::tests::export_locked_preserves_selected_transitive_registry_entries -- --exact` passed. The fixture verifies transitive packages, rejects an existing destination and checks that a corrupt source archive leaves no export.
- `./scripts/cargo test --locked --offline -p scatto-build --lib staged_adapters_keep_verified_bytes_and_reject_a_changed_archive` passed.
- `./scripts/cargo test --locked --offline -p scatto-cli --test cli package_add_fetch_check_and_native_run_are_offline_and_reproducible -- --exact` passed with a Cargo-built runtime archive in the fixture cache.
- Targeted Clippy over `scatto-package`, `scatto-build` and `scatto-cli` passed with `-D warnings`.

### X3.12 local framed worker

The [source example](../../examples/extensions/process-bridge/README.md)
builds the worker with a local C compiler. Its typed application reply
preserves I64 values above the exact integer range of binary64. The CLI
suite exercises missing requests and grants, an executable outside the
allowlist, malformed and oversized frames, a mismatched IDL digest, stdout
pollution, the stderr cap, typed remote errors, worker exit, deadlines and
structured cancellation. It checks that the direct child has been reaped
and its descendant's lock released while the Scatto host remains running.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test process_bridge
```

### X3.15 verification on macOS arm64

- `./scripts/cargo test --locked --offline -p scatto-html --test extraction` passed all five cases, including the managed snapshot's selector, attribute and text behavior.
- `./scripts/cargo test --locked --offline -p scatto-cli --test cli html_nodes_retain_their_document_during_native_gc_stress -- --exact` passed. The native fixture checks document lifetime across scope exit and an await, malformed markup, the selector error byte offset and empty versus absent attributes.
- The [HTML example](../../examples/extensions/html-extract/README.md) read the [ANSA Politics index](https://www.ansa.it/sito/notizie/politica/politica.shtml) captured on 2026-12-06. The HTTP response was UTF-8 HTML (669,775 bytes, SHA-256 `536da1faecb9e8d675aa4ab0eecb42cdbd274238fdb8924cb7a27e9c76f6b863`). Debug and optimized binaries under the tested policy matched all eight title and relative URL pairs from Beautiful Soup with Python's `html.parser`, in order, normalizing title whitespace for the comparison. The optimized binary also ran with `SCATTO_GC_STRESS=1`.

### X3.15 verification on Linux x86_64

The clean `230a17f` source ran in a local OrbStack `linux/amd64` container
on Mac arm64 (emulated x86_64), with `rust:1.97.1-bookworm` and
`x86_64-unknown-linux-gnu`. Source, Cargo cache and build outputs lived on
the Mac SSD.

- `cargo test --locked -p scatto-html --test extraction` passed 5/5.
- `cargo test --locked -p scatto-cli --test cli html_nodes_retain_their_document_during_native_gc_stress -- --exact` passed 1/1.
- `scatto build --release --locked --offline` produced an x86_64 ELF for the example. With `SCATTO_GC_STRESS=1` and the input directory granted, its output matched all eight title and URL pairs from the same saved ANSA page and reference.

### X3.16 verification and comparisons

- The six `scatto-runtime` regex tests cover the bounded cache, UTF-8 and empty matches, literal replacement, pattern and output caps and excessive search work.
- `./scripts/cargo test --locked --offline -p scatto-cli --test cli regex_builtins_execute_natively_under_gc_stress -- --exact` passed on macOS arm64.
- The [HTML comparison](../../benches/html-extract/README.md) and [regex comparison](../../benches/regex/README.md) verify equivalent outputs across Scatto, Rust and Python and retain raw samples.

### Datastampa HTTPS client

The [Datastampa example](../../examples/extensions/datastampa-http/README.md)
uses the application HTTP methods, form encoding and response metadata from
[ADR 0163](../../adr/0163-http-client-requests.md). It exercises credential and
SAML forms, agency listing and article detail with the same service requests
as the Rust client. This example provides evidence for the HTTPS API.

## Sequencing

1. Finish X3.9's descriptor contract and implementation before exposing new
   foreign symbols.
2. Implement X3.10 and X3.12 as the two reusable integration paths.
3. Grow Scatto's own JSON, text, HTML, regex, TOML and timer APIs and
   verify them through package and integration fixtures.
4. Build the native catalog and polyglot examples through reviewed
   library-family tickets.

The [maturity plan](10-maturity-plan.md) connects these library tickets to
project distribution, registry work and the operational multicore gates.

The in-process adapter path is for narrow, high-performance native APIs. The
process path is the default for complex tools such as FFmpeg or libraries with
threading/callback behavior that cannot meet the first ABI contract. A language
runtime or source package must not bypass Scatto's effects, limits or explicit
permissions.
