# Implementation status

## M5.2 and X2.1–X2.3 — Locked dependency API discovery (D255 / ADR 0219)

At `1f09fa9`, CLI and MCP search and ask include public functions and types
from the installed lock graph. They reuse the checked workspace revision and
cite the exact package version and source line. The semantic ID resolves in
`scatto inspect`. When a package leaves the locked graph, the next search
omits its hits and MCP rejects the previous revision. The
[decision](adr/0219-locked-dependency-api-discovery.md) also covers read-only
cache verification and the MCP response bound.

The CLI and MCP fixtures check a nested package type, private visibility,
local and dependency modules sharing a namespace, and corrupt and missing
package cache entries. A separate local macOS smoke fetched
`scatto-crawler-store`, made the registry unavailable and resolved
`scatto_crawler.lib::retry_defaults` from its installed transitive dependency.
Search and check reported the same revision.

On macOS arm64 with Rust 1.97.1 and the debug native adapters, the workspace
all-targets suite passed 1,535 tests, including all 148 CLI tests and the
60-query relevance gate. The suite ignored 45 tests. The serial runtime run
passed 336 tests with 34 ignored. Clippy, formatting and Markdown link checks
passed.

```sh
./scripts/cargo test --offline --locked --workspace --all-targets --no-fail-fast -- --test-threads=4
./scripts/cargo test --offline --locked -p scatto-runtime --lib -- --test-threads=1
./scripts/cargo clippy --offline --locked --workspace --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

On OrbStack Linux x86_64 with Rust 1.97.1, GNU gold and networking disabled,
the dependency fixture, all nine unified-search tests and both MCP search
size tests passed.

```sh
cargo test --offline --locked -p scatto-cli --test cli discovery_cites_the_checked_installed_dependency_in_cli_and_mcp -- --exact
cargo test --offline --locked -p scatto-cli --test cli unified_search -- --test-threads=2
cargo test --offline --locked -p scatto-cli --lib search::tests::bounded_json
```

Private symbols, standalone Markdown and broader relevance evidence remain open.

## X2.3 POST, prepared statement and task join recipes (D263 / ADR 0227)

`7d73629` takes the verified catalog to sixteen projects with
[typed HTTPS POST](examples/extensions/http-post-json/src/main.sctt),
[prepared SQLite statements](examples/extensions/sqlite-prepared/src/main.sctt),
and [fail-fast task joins](examples/extensions/task-try-join/src/main.sctt).
The HTTPS fixture now compiles and runs the same source the catalog returns.
It checks the serialized request bytes and the reply in Debug and Release,
including the wrong field type at `/summary/quantity`.

On emulated Linux amd64 with Rust 1.97.1, the three projects were restored
from `scatto recipes show ID --json` on the SSD. They passed Scatto format
checks, `check --offline`, native execution under GC stress, and English
and Italian search and ask. Native linking used GNU gold. The OrbStack
container ran with networking disabled and the HTTPS fixture used loopback
TLS. The SQLite project ran twice against the same database. A separate
read-only query found exactly `(1, 41)` and `(2, 42)`. The task output
contained the successful sum and the application error for the failed child.

On macOS arm64, the workspace run on base `c1cf9d4` passed the catalog
replay, the Debug and Release TLS fixture, and all test targets except
one CLI relevance assertion. The generic typed JSON query tied with the
new POST recipe and ranked it first. The revised POST title and alias
made the HTTPS use case explicit. A Linux replay of the rankings and the
nine macOS search and MCP tests then passed, with 60/60 on the existing
relevance fixture. Workspace Clippy, Rust formatting, Scatto formatting
of the three projects and Markdown link checks passed.

```sh
./scripts/cargo fmt --all -- --check
./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
./scripts/cargo test --locked --offline --workspace --all-targets --no-fail-fast -- --test-threads=3
./scripts/cargo test --locked --offline -p scatto-cli --test cli -- --test-threads=2 --show-output unified_search mcp_stdio_exposes_only_implemented_read_only_tools
python3 scripts/check_markdown_links.py
```

## X3.3 — Local bridge timing baseline

The [local bridge benchmark](benches/opt/local_bridge/README.md) runs the
same checked compound echo through both profiles. It records startup,
round-trip and codec batches, including raw samples and artifact identity.
The debug runs completed on macOS arm64 and OrbStack Linux x86_64 with Rust
1.97.1 and Go 1.26.1. On macOS, the bidirectional compound conformance test
also passed independently.

```sh
./scripts/cargo build --locked --offline -p scatto-cli -p scatto-runtime
./scripts/cargo test --locked --offline -p scatto-cli --test process_bridge bridge_compounds_round_trip_in_both_directions_offline -- --exact
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

A quiet-host release baseline, native Linux timings and the pinned Temporal
fixture for X3.4 are still pending.

## X2.3 Task, map and transaction recipes (D260 / ADR 0224)

`d3186de` extends the verified catalog to thirteen projects with
[task deadlines](examples/extensions/task-deadline/src/main.sctt),
[Map insertion order](examples/extensions/map-insertion-order/src/main.sctt),
and [SQLite transactions](examples/extensions/sqlite-transaction/src/main.sctt).
The task output distinguishes success, an expired deadline and an invalid
timeout. The Map output shows both the active snapshot and the keys after
removal. The SQLite example reads a row inside an open transaction and then
reopens the database after scope rollback.

On macOS arm64 and emulated Linux amd64 with Rust 1.97.1, fresh projects
restored from `scatto recipes show ID --json` passed Scatto formatting,
`check --offline`, native execution under GC stress, and English and
Italian search and ask. Both replays ran the SQLite recipe twice and
queried the resulting database independently. Its only row was ID 1.
The Linux run used the SSD-backed OrbStack container with networking
disabled and GNU gold as the native linker.

On macOS, workspace Clippy and Rust formatting passed. The full workspace
run on base `8b1a5da` passed the 146 CLI integration tests, including the
catalog replay, search and MCP. The only failed target was compression.
One of its parallel tests reported a file-not-found error while starting
Scatto. Both compression tests now include a per-process counter in their
temporary paths to keep their working directories distinct. Both passed
with parallel execution after rebasing onto `7b45886`. Workspace Clippy,
Rust formatting and Markdown links passed on that base.

The Linux MCP stdio check returned each new project by exact ID and ranked
each first for its Italian query.

```sh
./scripts/cargo fmt --all -- --check
./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
./scripts/cargo test --locked --offline --workspace --all-targets --no-fail-fast -- --test-threads=3
./scripts/cargo test --locked --offline -p scatto-cli --test compress -- --test-threads=3
python3 scripts/check_markdown_links.py
```

## X3.3 — Composite fields in the local bridge (D249 / ADR 0213)

`ece60f6` combines the [composite IDL](adr/0213-composite-local-bridge-fields.md)
with the nullable fields and nested enums already on `main`. Arrays,
String-keyed maps and named inline records compose in the four binding
outputs, including inside enum payloads. Go rejects malformed nested shapes,
duplicate object keys and invalid scalar values before dispatch. Existing
framing and runtime ABI are unchanged.

The bidirectional fixture includes explicit nulls, empty collections, an
optional UTF-8 field, tagged enum payloads and exact I32 and I64 values. It
also checks nested declaration conflicts, reserved names and payload limits.
On macOS arm64 with Rust 1.97.1 and Go 1.26.1, the seven existing
process-bridge checks passed on the combined implementation. The updated
composite fixture passed separately at `200568f`. On Linux x86_64 emulated
by OrbStack with networking disabled, the same committed fixture passed
with the same toolchains. Targeted Clippy, Rust and Go format checks,
Markdown links and Git whitespace checks passed.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test process_bridge bridge_ -- --test-threads=1
./scripts/cargo test --locked --offline -p scatto-cli --test process_bridge bridge_compounds_round_trip_in_both_directions_offline -- --exact
./scripts/cargo clippy --locked --offline -p scatto-contracts --lib -- -D warnings
./scripts/cargo fmt --all -- --check
gofmt -l crates/scatto-cli/tests/fixtures/bridge-compound/*.go
python3 scripts/check_markdown_links.py
cargo test --locked --offline -p scatto-cli --test process_bridge bridge_compounds_round_trip_in_both_directions_offline -- --exact
```

Recursive references and performance evidence remain open.

## X2.3 HTML, gzip and file recipes (D253 / ADR 0217)

`ccd3a86` brings the verified catalog to ten recipes. The new projects
cover [HTML and CSS selectors](examples/extensions/html-css-select/src/main.sctt),
[bounded gzip](examples/extensions/gzip-round-trip/src/main.sctt), and
[atomic file replacement](examples/extensions/atomic-file/src/main.sctt).
The replay checks selector order and the invalid selector offset, the gzip
output limit, and the file write-grant diagnostic and replacement bytes.

On macOS arm64 with Rust 1.97.1, the focused run passed 10 CLI and two
compression tests. The search relevance fixture scored 60/60. MCP stdio
returned all three new projects by exact ID and ranked each first for its
Italian query. The complete macOS workspace suite and Rust and Scatto
format checks passed on base `6484138`. The CLI integration suite passed
all 146 tests, including the offline catalog replay with ten projects.
After rebasing onto `9c54f0a`, the focused CLI and compression tests,
workspace Clippy and the format checks passed again.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test cli -- --test-threads=2 --show-output bundled_recipe_programs_compile_and_run_offline unified_search mcp_stdio_exposes_only_implemented_read_only_tools
./scripts/cargo test --locked --offline -p scatto-cli --test compress
./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
./scripts/cargo test --locked --offline --workspace --all-targets --no-fail-fast -- --test-threads=3
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

On base `9c54f0a`, the SSD-backed OrbStack linux/amd64 container built
the CLI, runtime and compression adapter offline with pinned Rust 1.97.1.
All three projects were restored from `scatto recipes show ID --json`.
Each passed `fmt --engine rust --check`, `check --offline`, native execution
under GC stress and English and Italian search and ask. Native linking used
GNU gold. The file test also checked E3002 at `main` and preserved the seeded
contents until the write grant was supplied.

## X3.3 exact I32 bridge fields (D247 / ADR 0211)

`63765c0` adds [I32 fields](adr/0211-bridge-i32-fields.md) to generated
Scatto clients and Go workers. The Go worker accepts exact integral JSON
numbers within the signed 32-bit range, including decimal and exponent
forms, and rejects invalid values before dispatch. The offline example
returns the minimum signed I32 and an I64 beyond the exact JavaScript
integer range in the same record.

On macOS arm64 with Rust 1.97.1 and Go 1.26.1, the five process bridge
integration tests and targeted Clippy passed. Rust formatting, Go fixture
formatting and Markdown links passed. On emulated Linux x86_64 via
OrbStack with the same toolchains, the two binding tests passed offline
from the committed SSD snapshot.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test process_bridge bridge_ -- --test-threads=1
./scripts/cargo clippy --locked --offline -p scatto-contracts --lib -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
cargo test --locked --offline -p scatto-cli --test process_bridge bridge_idl_regeneration_is_deterministic_and_preserves_edits -- --exact
cargo test --locked --offline -p scatto-cli --test process_bridge bridge_generated_scatto_client_calls_the_go_worker_offline -- --exact
```

## X2.3 CLI arguments and temporary string arrays (D245 / ADR 0209)

`8a75660` adds [cli/arguments](examples/extensions/cli-arguments/src/main.sctt)
and Italian aliases for all seven recipes. The MIR collector now roots
temporary string arrays produced by `env.args()` and both HTTP header
accessors. Before the fix, the CLI example passed `check`, failed native
code generation with exit 70 and failed the new MIR layout test.

On macOS arm64 with Rust 1.97.1, the 13 layout tests, 12 CLI checks and
two loopback HTTPS tests passed. After refining the Italian aliases, the
nine search and MCP checks passed, including 60/60 relevance queries.
The catalog replay covered a UTF-8 argument, an absent argument and an
empty first argument followed by another value. Targeted Clippy, Rust
and Scatto formatting, and Markdown link checks passed.

```sh
./scripts/cargo test --locked --offline -p scatto-mir --test layout
./scripts/cargo test --locked --offline -p scatto-cli --test cli -- --test-threads=2 --show-output bundled_recipe_programs_compile_and_run_offline unified_search mcp_stdio_exposes_only_implemented_read_only_tools native_environment_args environment_names_do_not_authorize_arguments
./scripts/cargo test --locked --offline -p scatto-cli -p scatto-conformance --test cli --test native_http --no-fail-fast -- --show-output --test-threads=2 unified_search_and_ask_cite_only_matching_verified_recipes unified_search_passes_the_60_query_relevance_gate native_http_response_stream_pulls_chunks_and_repeats_eof native_response_header_values_preserve_repeated_fields_under_gc_stress
./scripts/cargo test --locked --offline -p scatto-cli --test cli -- --show-output --test-threads=2 unified_search mcp_stdio_exposes_only_implemented_read_only_tools
./scripts/cargo clippy --locked --offline -p scatto-cli -p scatto-mir -p scatto-conformance --all-targets -- -D warnings
```

The HTTP fixtures used the local test-support adapter. On emulated
Linux amd64 in OrbStack with networking disabled, both the search/ask
recipe test and native argument ordering test passed. A separate replay
reconstructed the project from `scatto recipes show cli/arguments --json`
on the SSD, ran `fmt --check` and `check --offline`, then confirmed all
three outputs with GC stress enabled.

## X2.3 bundled JSON, HTTPS and SQLite recipes (D244 / ADR 0208)

`5cbcdb6` adds [three projects](adr/0208-bundled-json-http-sqlite-recipes.md)
to the shared recipe catalog. The typed JSON example round-trips a record
and checks the `/id` error path. The HTTPS example handles a one-second
timeout. The SQLite example binds parameters and reads a scalar from an
on-disk database. Catalog responses include adapter requirements,
operator grants and per-recipe fixture references.

On macOS arm64 with Rust 1.97.1 and build artifacts on the SSD, the
catalog replay, search/ask integration test and HTTPS conformance test
passed. The replay checked all six projects, ran the local examples and
ran the SQLite recipe twice against the same database. The HTTPS fixture
observed both native requests over loopback TLS and verified HTTP 200
and timeout output using the timeout from the bundled source. Clippy for
the CLI and conformance crates, Rust formatting, Scatto formatting of
all three added projects and Markdown links passed.

The same three focused tests passed on emulated Linux amd64 with Rust
1.97.1 in an SSD-backed OrbStack container with networking disabled.
The successful run invoked the already compiled test binaries with the
pinned Rust compiler for nested builds. The native HTTPS test used GNU
gold after the default linker stalled on the shared mount. The HTTPS
fixture verified both requests through the test-support network adapter.

```sh
./scripts/cargo build --locked --offline -p scatto-net-adapter --features test-support
./scripts/cargo test --locked --offline -p scatto-cli -p scatto-conformance --test cli --test native_http -- --test-threads=2 --show-output bundled_recipe_programs_compile_and_run_offline bundled_http_recipe_handles_success_and_timeout unified_search_and_ask_cite_only_matching_verified_recipes
./scripts/cargo clippy --locked --offline -p scatto-cli -p scatto-conformance --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

## BE-03 direct Map and integer range iteration (D233 / ADR 0197)

`9a4e0d5` extends the existing `for` syntax to Maps and half-open Int
ranges. The Map is evaluated once and retained as an immutable snapshot.
An insertion-order index reads one `(K, V)` tuple at a time through
`scatto_rt_map_entry_at` (ABI 0.62.0), without materializing an Array.
The contextual `range(start, end)` evaluates both bounds once, stores only
the current Int and endpoint and visits `[start, end)`. Empty and reversed
ranges skip their bodies. Both forms use the existing async checkpoints
and loop cleanup.

The [source fixture](crates/scatto-cli/tests/fixtures/be03-iteration/src/main.sctt)
covers Map replacement and rebinding, empty inputs, managed values across
await, continue and break, signed endpoints and range bound evaluation
order. The checker fixture covers diagnostic spans and ordinary resolution
of a user-defined function called `range`.

The CLI Release test with GC stress and the checker test passed on macOS
arm64 and emulated Linux x86_64 via OrbStack, with Rust 1.97.1 and SSD-backed
builds. macOS also passed the existing Array iteration checker test, the
ABI inventory, both P7 inventory checks and targeted Clippy. Rust and
fixture formatting and Markdown links passed.

```sh
./scripts/cargo test --locked --offline -p scatto-types -p scatto-cli --test checking --test cli be03_iteration -- --test-threads=1
./scripts/cargo test --locked --offline -p scatto-types --test checking for_each_checks_array_element_type_and_immutable_binding -- --exact
./scripts/cargo test --locked --offline -p scatto-abi --lib tests::runtime_symbol_inventory_matches_docs_22 -- --exact
./scripts/cargo test --locked --offline -p scatto-runtime --test p_ticket_docs p7_
./scripts/cargo clippy --locked --offline -p scatto-hir -p scatto-types -p scatto-mir -p scatto-cranelift -p scatto-runtime --lib -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

OrbStack ran the first Cargo test command offline from the committed
source with an isolated target and no external network.

## BE-03 Array membership (D232 / ADR 0196)

`c46c77d` adds [`std.array.contains<T>`](adr/0196-be03-array-contains.md).
The checker applies the same equality capability as `==`. Lowering uses
one evaluation of each operand, typed local storage, indexed reads and an
early exit on equality. This synchronous scan reuses existing runtime
operations under ABI 0.61.0, including in async functions.

The [source fixture](crates/scatto-cli/tests/fixtures/array-contains/src/main.sctt)
covers empty arrays, hit and miss, structural equality with managed String
fields, NaN and signed zero, argument evaluation order and nested expression
lowering. The checker fixture asserts error codes and spans for wrong arity,
incompatible types and arrays whose elements do not support equality.

On macOS arm64 with Rust 1.97.1, the native Release fixture with GC stress
and the checker fixture both passed. Targeted Clippy, Rust formatting,
fixture formatting and Markdown links passed.

```sh
./scripts/cargo test --locked --offline -p scatto-types -p scatto-cli --test checking --test cli array_contains -- --test-threads=1
./scripts/cargo clippy --locked --offline -p scatto-hir -p scatto-mir -p scatto-types --lib -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

The same two tests passed with Cargo in the SSD-backed OrbStack
`linux/amd64` container using Rust 1.97.1 and no external network. Direct
Map iteration and integer ranges remain open in BE-03.

## Native project formatting with Scatto

`5fe1568` integrates the [Scatto renderer](tools/scatto-formatter/README.md)
with the existing project formatter. The CLI runs one renderer for the
project and keeps source discovery, parsing, diagnostics and replacement in
Rust. A private FIFO carries bounded token frames. The CLI verifies each
edit and requires the project terminator, EOF and successful process exit
before writing. The release workflow builds the renderer with the host
compiler, packages it beside the CLI and checks the extracted formatter
against the built-in engine.

The default uses the bundled renderer from 512 KiB of normalized project
sources. Smaller projects and installations without the renderer use Rust.
The explicit `--engine scatto` and `--engine rust` options select a layout
engine at any size. If the 64 MiB output bound is exceeded the CLI discards
staged changes and replays the original VFS snapshots through Rust.

Twelve warm rotating `fmt --check` invocations per engine on Apple M4 Pro,
with a fresh CLI process per invocation, produced the following median
elapsed times. [Raw CPU, elapsed and memory samples](benches/raw/formatter-native-cli-2026-12-13.json)

| Project | Forced Rust | Forced Scatto | Default |
|---|---:|---:|---:|
| 1 clean file, 1,020 B | 4.39 ms | 7.41 ms | 4.40 ms |
| 32 clean files, 32,640 B | 6.03 ms | 8.80 ms | 5.90 ms |
| 128 clean files, 130,560 B | 11.21 ms | 13.54 ms | 11.52 ms |
| Dense, 1.96 MB | 59.54 ms | 41.56 ms | 41.65 ms |
| Long dense, 4.43 MB | 64.58 ms | 51.75 ms | 52.37 ms |
| Nested dense, 1.27 MB | 44.45 ms | 34.61 ms | 34.75 ms |
| Canonical, 1.59 MB | 46.95 ms | 28.00 ms | 28.06 ms |
| Nested canonical, 2.33 MB | 46.56 ms | 31.45 ms | 32.11 ms |

All four project tests and 13 standalone tests passed on macOS arm64 and
OrbStack Linux x86_64. The project tests cover one renderer for 32 files,
ordered check output, permissions, symlink rejection, syntax diagnostics,
incomplete streams, missing renderers and an 840,899-byte input expanding
to 68,906,902 bytes. Both engines produced the same hash on that input.
The existing loader rejects files larger than 16 MiB on a subsequent run.
Both engines in the extracted macOS toolchain agreed across 120 tracked
sources and rejected the same two malformed inputs. A separate run
formatted the same 120 files as one project using one renderer with GC
stress, including 52 files with changes. Both `--check` and write output
matched Rust. Extracted toolchain smoke tests passed on macOS and Linux
(the Linux package used a debug host compiler). The macOS workspace run
passed 1,514 tests with 45 ignored. Clippy, release asset staging, installer
tests and Markdown links passed.

```sh
./scripts/cargo fmt --all -- --check
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
./scripts/cargo test --locked --offline -p scatto-release
./scripts/cargo test --workspace --all-targets --locked --offline --no-fail-fast
python3 -B tools/scatto-formatter/test_project.py -v
python3 -B tools/scatto-formatter/test_parity.py -v
python3 scripts/check_markdown_links.py
```

### Start token export during renderer launch

`b89f8b0` opens both ends of the private FIFO before launching the
renderer. The token producer can start immediately. The CLI keeps the
FIFO open until the renderer replies `ready`. The output reader requires
the same completion markers and successful exit before publishing changes.

Twenty-four interleaved warm `fmt --check` invocations per engine on
Apple M4 Pro used the same project files and compared exit status, stdout
and stderr with Rust. Both write engines produced identical source bytes.
The elapsed medians are below. [Raw timing, CPU and peak RSS samples](benches/raw/formatter-fifo-startup-2026-12-13.json)

| Project | Rust | Previous Scatto | Updated Scatto |
|---|---:|---:|---:|
| 1 clean file, 1,020 B | 3.68 ms | 5.88 ms | 5.68 ms |
| 32 clean files, 32,640 B | 5.56 ms | 7.94 ms | 6.95 ms |
| Dense, 1.96 MB | 58.25 ms | 41.22 ms | 37.91 ms |
| Long dense, 4.43 MB | 64.71 ms | 51.70 ms | 48.50 ms |
| Canonical, 1.59 MB | 46.91 ms | 27.68 ms | 24.93 ms |

The 4.43 MB case used 60.17 ms and 60.20 ms of CPU before and after the
change, including the renderer. Its median CLI peak RSS was 63.05 MiB
before and 61.23 MiB after. The renderer peak was 7.34 MiB in both samples.
The automatic choice still uses Rust below 512 KiB. At 520 small clean
files Scatto saves elapsed time and uses approximately 16% more CPU
than Rust.

On macOS arm64, the workspace passed 1,514 tests with 45 ignored.
The 5 project tests and 13 standalone tests passed on macOS and OrbStack
Linux amd64. A macOS project of 120 tracked sources under renderer GC
stress returned the same check output and formatted bytes as Rust.
Both engines rejected the same two malformed inputs separately.
Extracted-toolchain smoke passed on both platforms. The Linux smoke
package used the debug host compiler.

```sh
./scripts/cargo fmt --all -- --check
./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
./scripts/cargo test --locked --offline --workspace --all-targets --no-fail-fast
python3 -B tools/scatto-formatter/test_project.py
python3 -B tools/scatto-formatter/test_parity.py
```

### Reuse snapshots for canonical formatter output

`79b9d0f` marks a final LF in the token stream so the renderer can omit a
redundant trailing edit. When a complete unchanged-document marker is
already buffered and newline normalization left the input untouched, the
CLI uses the source snapshot directly. Both paths still require project
completion and successful renderer exit.

Apple M4 Pro measurements used 24 interleaved warm `fmt --check`
invocations per engine and verified check output and formatted bytes
against Rust. Timings are medians. CPU includes the renderer process.
[Raw timing, CPU and peak RSS samples](benches/raw/formatter-canonical-plans-2026-12-13.json)

| Project | Scatto elapsed before → after | Scatto CPU before → after | Rust CPU |
|---|---:|---:|---:|
| 520 canonical files, 530,400 B | 32.77 → 32.12 ms | 39.89 → 38.42 ms | 34.41 ms |
| 768 canonical files, 783,360 B | 46.04 → 44.84 ms | 56.98 → 54.49 ms | 49.76 ms |
| One canonical file, 1.59 MB | 24.83 → 24.97 ms | 28.10 → 27.94 ms | 44.88 ms |
| One dense file, 4.43 MB | 47.67 → 47.71 ms | 58.56 → 58.92 ms | 63.18 ms |

The renderer's median peak RSS for the 520 small files decreased from
5.27 to 5.03 MiB. On the 4.43 MB file it went from 7.36 to 7.26 MiB,
with the CLI measuring 61.23 and 61.27 MiB, respectively. Scatto still
uses more CPU than Rust on the many-small-files cases. Below 512 KiB the
automatic engine is Rust as before.

On `d7b4323` the macOS workspace suite passed 1,512 tests
and ignored 45. Two process bridge tests reached their harness
deadline on the first pass. Both passed on serial re-runs of the same
test executable. The formatter's 14 standalone and 5 project tests
passed on macOS and Linux amd64. With GC stress active, the engines
agreed on 120 tracked sources, 336 whitespace and line-ending cases,
and diagnostics for two malformed sources. The extracted-toolchain
smoke passed on both platforms. The Linux package used the debug
host compiler.

The integration head `fae9388` also passed workspace Clippy, 47
`scatto-build` library tests, all 7 process bridge tests run serially,
the `scatto-contracts` suite, and all 5 formatter project tests.

```sh
./scripts/cargo fmt --all -- --check
./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
./scripts/cargo test --locked --offline --workspace --all-targets --no-fail-fast
./scripts/cargo test --locked --offline -p scatto-cli --test process_bridge -- --test-threads=1
python3 -B tools/scatto-formatter/test_project.py
python3 -B tools/scatto-formatter/test_parity.py
```

## Fixed-size edit batches in the Scatto formatter prototype

The [Scatto renderer](tools/scatto-formatter/src/main.sctt) now packs 16
edit words into a tuple before appending to an immutable array. It queues
up to 16 batches per JSON line and keeps a wide range and its layout
together. The existing applier accepts the stream. The Rust helper compares
long indentation with its space buffer and checks mixed gaps byte by byte.

Nine interleaved release runs on Apple M4 Pro compared the prototype with
`409ba93` and packaged Scatto 0.3.0's Rust formatter. Both prototype builds
used ABI 0.63.0. CPU includes the launcher and its workers. RSS is the
median of six renderer peaks measured separately. The [raw samples](benches/raw/formatter-tuple-batches-2026-12-12.json)
also include launcher and Rust worker peaks, the [benchmark](tools/scatto-formatter/README.md)
replay and two additional latency checks. Each timed file matched Rust.

| Input | Previous CPU, ms | Updated CPU, ms | Rust CPU, ms | Previous renderer, MiB | Updated renderer, MiB |
|---|---:|---:|---:|---:|---:|
| Dense, 1.96 MB | 54.50 | 48.12 | 58.82 | 7.91 | 7.06 |
| Long dense, 4.43 MB | 63.76 | 57.22 | 63.18 | 8.36 | 7.35 |
| Nested dense, 1.27 MB | 47.61 | 40.11 | 46.27 | 8.23 | 7.34 |
| Canonical, 1.59 MB | 26.48 | 25.96 | 46.43 | 6.59 | 6.63 |
| Nested canonical, 2.33 MB | 29.61 | 29.35 | 47.43 | 6.73 | 6.69 |
| Long comment, 8.71 MB | 24.26 | 22.75 | 53.10 | 6.32 | 4.53 |
| Expanding comments, 3.15 MB | 19.50 | 19.55 | 20.50 | 4.41 | 4.42 |
| Mixed formatter, 1.31 MB | 31.64 | 28.39 | 39.85 | 7.42 | 6.95 |
| Wide spacing, 5.12 MB | 25.97 | 19.00 | 21.31 | 8.21 | 7.16 |

Median elapsed time on the two already formatted files moved from 22.15 to
21.86 ms and from 25.33 to 24.99 ms. In the independent replay the smaller
case moved from 24.11 to 24.93 ms. The 16-pair check writing to `/dev/null`
measured 21.32 to 20.59 ms and 24.39 to 24.06 ms. An additional 32 pairs
with the inputs rewritten before each run measured 21.84 to 21.39 ms and
25.09 to 24.91 ms.

All 13 prototype tests passed on macOS arm64 and OrbStack Linux x86_64.
The release build matched 119 tracked sources and rejected the same two
invalid inputs as Rust. Forty generated cases covered mixed gaps, wide
edits, UTF-8 and CRLF, including a second pass, token stream equivalence
and compatibility with the earlier applier. Three also ran under GC stress.

The initial workspace run found one failure in the M4 task symbol list.
It also reproduced on the unmodified upstream revision. The process
bridge symbol belongs in the complete ABI inventory. Restoring the M4
task subset fixed the existing assertion. All nine ABI tests and all
five process bridge tests passed after integration with `a1fdf0a`.

```sh
./scripts/cargo fmt --all -- --check
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
./scripts/cargo test --workspace --all-targets --locked --offline --no-fail-fast
./scripts/cargo test --locked --offline -p scatto-abi --lib
./scripts/cargo test --locked --offline -p scatto-cli --test process_bridge
python3 -B tools/scatto-formatter/test_parity.py -v
python3 scripts/check_markdown_links.py
```

## Stack-buffer integer formatting in the JSON runtime

The Scatto JSON encoder formats signed and unsigned integers into a stack
buffer. The codec also uses it for index paths. Plain integer arrays build
the element's diagnostic path on failure and use the same output, geometry
and document-size checks for every element.

Six warm interleaved release runs on Apple M4 Pro used the same formatter
and token helper with two builds of runtime ABI 0.62.0. CPU includes the
launcher and both workers. Packaged Scatto 0.3.0 ran the Rust reference.
All outputs matched byte for byte.
[Raw samples](benches/raw/formatter-json-integers-2026-12-09.json)

| Source | Previous CPU | Updated CPU | Rust CPU |
|---|---:|---:|---:|
| Dense, 1,956,890 B | 56.93 ms | 54.28 ms | 57.58 ms |
| Long dense, 4,428,890 B | 66.86 ms | 64.12 ms | 62.59 ms |
| Nested dense, 1,272,890 B | 48.82 ms | 46.94 ms | 42.68 ms |
| Expanding comments, 3,145,107 B | 21.27 ms | 20.24 ms | 20.62 ms |
| Comment-heavy, 8,711,501 B | 24.93 ms | 25.54 ms | 54.32 ms |

The worker and renderer medians on the long dense source were 28.25 and
8.37 MiB, compared with 28.25 and 8.38 MiB on the previous runtime. Sixteen
warm alternating runs on the two canonical sources moved from 21.25 to
21.13 ms and from 24.78 to 24.94 ms.

The macOS workspace suites finished with 1,509 passing tests and 45
ignored. One HTTP timeout assertion passed on an isolated retry using the
same workspace build, and the remaining suites ran afterward. The 32 JSON
runtime tests and both native codec fixtures passed on OrbStack Linux
x86_64. All 11 prototype tests passed, with matching output on 113 tracked
sources and rejection of the same two invalid inputs. The bundled
typed JSON recipe passed with GC stress enabled.

## Compact edit plans for dense formatter input

The [formatter prototype](tools/scatto-formatter/README.md) packs up to five
short edits or a bounded run of identical edits in one word. The applier
checks every repeated range and the output limit. The exporter expands a
compact prefix in place when a token requires wide fields. Removing its
stack scratch leaves room for a larger FIFO write buffer, and the worker
reserves the source storage from the open file's size within the existing
input bound.

Six warm interleaved release runs on Apple M4 Pro used the packaged
Scatto 0.3.0 Rust formatter as the reference. The Scatto renderer used ABI
0.61.0. CPU includes the launcher and both workers. Every timed output
matched byte for byte.
[Raw samples](benches/raw/formatter-compact-edits-2026-12-09.json)

| Source | Previous CPU | Updated CPU | Rust CPU |
|---|---:|---:|---:|
| Dense, 1,956,890 B | 65.67 ms | 56.51 ms | 58.70 ms |
| Long dense, 4,428,890 B | 86.80 ms | 68.55 ms | 64.54 ms |
| Nested dense, 1,272,890 B | 65.58 ms | 50.37 ms | 46.35 ms |
| Expanding comments, 3,145,107 B | 41.48 ms | 21.54 ms | 21.37 ms |
| Comment-heavy, 8,711,501 B | 28.43 ms | 25.48 ms | 52.00 ms |

On the 4,428,890-byte dense source the edit plan shrank from 1,832,874 to
1,351,372 bytes. The worker's median peak RSS fell from 28.83 to 28.23 MiB
and the renderer's from 8.46 to 8.40 MiB. On the input that expands to
6,205,406 bytes, the plan shrank from 685,610 to 1,184 bytes and the
renderer peak fell from 8.11 to 4.49 MiB.

In sixteen warm alternating runs publishing to `/dev/null`, median elapsed
time on the two canonical sources moved from 21.12 to 21.00 ms and from
24.93 to 24.62 ms. When publishing to files in the six-run comparison, the
same medians moved from 22.10 to 22.34 ms and from 25.69 to 25.15 ms.

The 11 prototype tests passed on macOS and OrbStack Linux x86_64.
All 129 Rust tests in the formatter, syntax and build crates passed on
macOS, as did focused Clippy, Rust formatting and Markdown link checks.
With ABI 0.62.0, the renderer matched the Rust formatter on 113 tracked
sources. Both rejected the same two invalid inputs. A multi-frame CRLF
and Unicode fixture also matched with GC stress enabled.

## Shared input for the formatter prototype

One [Rust worker](tools/scatto-formatter/README.md) reads and normalizes the
source once. Token export and edit application share that immutable text. The
Scatto renderer decides layout and checks the framed token ranges and
terminator. Short descriptors are grouped four at a time, and frames hold up
to 1,536 tokens within the 64 KiB limit. For sources between 2 and 4 MiB, the
launcher buffers the result only when it matches the original bytes. Changed
results in that range stage directly on disk. The buffer remains capped at
4 MiB, and output is published after both processes succeed.

Six warm interleaved release runs on Apple M4 Pro used the packaged
Scatto 0.3.0 Rust formatter as the reference. The inputs were prepared before
timing, and the launcher was already loaded. Every output matched byte for
byte. CPU time includes the launcher and both workers.
[Raw samples](benches/raw/formatter-shared-input-2026-12-09.json)

| Source | Rust elapsed | Previous elapsed | Updated elapsed | Rust CPU | Previous CPU | Updated CPU |
|---|---:|---:|---:|---:|---:|---:|
| Dense, 322,890 B | 43.44 ms | 18.17 ms | 12.97 ms | 15.86 ms | 19.88 ms | 16.05 ms |
| Dense, 1,956,890 B | 146.69 ms | 123.19 ms | 47.66 ms | 58.43 ms | 73.31 ms | 64.34 ms |
| Canonical, 1,588,890 B | 50.11 ms | 70.52 ms | 21.44 ms | 46.04 ms | 32.59 ms | 26.79 ms |
| Nested canonical, 2,328,890 B | 51.22 ms | 200.34 ms | 26.05 ms | 46.59 ms | 33.81 ms | 30.83 ms |
| Comment-heavy, 8,711,501 B | 348.46 ms | 483.40 ms | 260.45 ms | 52.48 ms | 35.78 ms | 27.49 ms |
| Expanding comments, 3,145,107 B | 236.82 ms | 267.67 ms | 193.13 ms | 20.96 ms | 45.22 ms | 42.22 ms |

On the 2,328,890-byte canonical source, buffering raised the launcher peak
from 19.13 to 21.57 MiB. On the input that expanded from 3,145,107 to 6,205,406
bytes, buffering only unchanged results kept launcher peak at 19.12 MiB.
In the same comparison, direct file staging peaked at 19.08 MiB and
unconditional buffering at 23.98 MiB.

All ten formatter tests passed on macOS arm64 and OrbStack Linux x86_64.
The release prototype matched 111 tracked sources byte for byte and
rejected the same two invalid sources as the Rust formatter. Rust
formatting, focused Clippy and Markdown link checks passed.

## Bounded memory staging for formatter output

The [experimental pipe driver](tools/scatto-formatter/README.md) stages
output in chunks for sources up to 2 MiB. It spills to disk above 4 MiB of
output and uses file-backed staging for larger sources. It publishes only
after all three workers succeed.

Six warm interleaved release runs on Apple M4 Pro used the same prebuilt
renderer and helper on both paths. The Rust reference was `scatto fmt` from
packaged Scatto 0.3.0. All measured outputs matched byte for byte.
[Raw samples](benches/raw/formatter-buffered-output-2026-12-09.json)

| Source | Rust elapsed | Previous elapsed | Buffered elapsed |
|---|---:|---:|---:|
| 322,890 bytes, dense | 45.73 ms | 35.95 ms | 25.90 ms |
| 1,956,890 bytes, dense | 172.17 ms | 203.59 ms | 145.38 ms |
| 1,588,890 bytes, canonical | 77.00 ms | 134.16 ms | 96.06 ms |

On the larger dense case, median pipeline CPU was 78.74 ms with buffering
and 79.94 ms with file-backed staging, compared with 56.36 ms for Rust.
Median launcher peak RSS rose from 19.11 to 21.58 MiB in four warm runs.
The eight prototype tests cover buffering, spillover, file-backed staging,
and discarding already buffered output when a worker fails.

## Bounded integer decoding for formatter frames

The typed JSON decoder now reads small flat signed 64-bit arrays directly into
native array storage. It uses the existing descriptor and allocation checks.
The fast path accepts complete ASCII arrays. Other inputs use the general
decoder with the same UTF-8 validation, errors and paths. The formatter
processes up to 1,024 tokens per frame within the existing 64 KiB frame
limit. Its tests and driver honor `CARGO_TARGET_DIR`.

Six warm interleaved release runs on Apple M4 Pro, comparing the renderer
built with ABI 0.61.0 against the previous runtime and 512-token frames.
The Rust reference was `scatto fmt` from packaged Scatto 0.3.0. All measured
outputs matched the reference bytes.
[Raw samples](benches/raw/formatter-integer-frames-2026-12-09.json)

| Source | Rust elapsed | Previous elapsed | Updated elapsed | Previous CPU | Updated CPU |
|---|---:|---:|---:|---:|---:|
| 322,890 bytes, dense | 42.44 ms | 38.54 ms | 35.56 ms | 24.34 ms | 20.65 ms |
| 1,956,890 bytes, dense | 175.94 ms | 216.72 ms | 199.40 ms | 93.00 ms | 72.81 ms |
| 1,588,890 bytes, canonical | 78.22 ms | 143.61 ms | 134.37 ms | 44.17 ms | 32.80 ms |

On the larger dense case, median renderer CPU fell from 59.53 to 41.58 ms
and median peak renderer RSS rose from 7.55 to 8.09 MiB. The comment-heavy
8.71 MB file also matched byte for byte. The differential run matched 111
tracked sources, with both paths rejecting the same two invalid sources.
The native JSON codec tests passed in debug and release on macOS, with
GC stress enabled. A multi-frame CRLF and Unicode fixture also matched the
Rust formatter under GC stress. The two integer parser tests passed on
Linux x86_64 in OrbStack.

## Grouped token and edit words in the formatter prototype

The [formatter prototype](tools/scatto-formatter/README.md) groups up to
three short tokens or four short edits in one scalar. The wire format still
supports wide descriptors. Count, range, UTF-8 and completion checks apply
after unpacking, including to each edit within a group.

Six warm interleaved release runs on Apple M4 Pro with Scatto 0.3.0
(ABI 0.53.0) compared against `8039774`. CPU time includes the launcher and
its workers. Every timed result matched the Rust formatter byte for byte.

| Source | Rust CPU | Previous pipeline CPU | Grouped pipeline CPU | Previous elapsed | Grouped elapsed |
|---|---:|---:|---:|---:|---:|
| 322,890 bytes, dense | 15.62 ms | 41.38 ms | 23.77 ms | 53.73 ms | 38.28 ms |
| 1,956,890 bytes, dense | 58.87 ms | 202.91 ms | 98.77 ms | 323.28 ms | 230.23 ms |
| 1,588,890 bytes, already formatted | 47.14 ms | 63.88 ms | 47.18 ms | 167.35 ms | 153.25 ms |

On the larger dense case, renderer CPU fell from 152.62 ms to 59.57 ms. The
token stream fell from 4,138,562 to 3,811,839 bytes and the edit plan from
4,631,743 to 1,690,470 bytes. In four warm renderer runs, median peak RSS
fell from 7.93 to 7.55 MiB. An 8.71 MB comment-heavy file also matched Rust
and used 7.52 MiB median renderer RSS.

The seven prototype tests and 51 parser and formatter tests passed. A
differential run matched 111 tracked sources and rejected the same two
invalid inputs. GC stress preserved byte parity across multiple frames with
CRLF and Unicode comments.

## BE-03 immutable Map entry snapshots (D220 / ADR 0184)

`9dcc8fc` adds [`std.map.entries<K, V>`](adr/0184-be03-map-entries.md) and
runtime ABI 0.61.0. It returns an immutable `Array<(K,V)>` in insertion order,
with the retained key and current value at each position. The runtime
validates Map geometry and writes the two tuple fields into one managed
allocation with the compiler-provided Array descriptor.

The [source fixture](crates/scatto-cli/tests/fixtures/map-entries/src/main.sctt)
covers empty Maps, replacement and the original snapshot, subword keys,
zero-sized values and managed keys and values under GC stress. The checker
fixture asserts error codes and spans. The MIR fixture verifies the
dedicated entry snapshot instruction.

On macOS arm64 with Rust 1.97.1, the native Release fixture and checker,
the MIR lowering test, the ABI inventory and both P7 inventory checks
passed. The focused Clippy check, Rust and fixture formatting, and
Markdown link checks passed.

```sh
./scripts/cargo test --locked --offline -p scatto-types -p scatto-cli --test map_keys --test cli map_entries -- --test-threads=1
./scripts/cargo test --locked --offline -p scatto-mir --test m3_2 container_operations_lower_to_verified_explicit_mir -- --exact
./scripts/cargo test --locked --offline -p scatto-abi --lib tests::runtime_symbol_inventory_matches_docs_22 -- --exact
./scripts/cargo test --locked --offline -p scatto-runtime --test p_ticket_docs p7_
./scripts/cargo clippy --locked --offline -p scatto-runtime -p scatto-mir -p scatto-cranelift -p scatto-types --lib -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

In the SSD-backed OrbStack `linux/amd64` container using Rust 1.97.1
and no external network, the first Cargo command above passed both tests.
The native Release fixture passed again on macOS with
`cargo test -p scatto-cli --test cli map_entries_preserves_pairs_order_and_managed_references -- --exact`
after rebasing onto formatter commit `3f23edb`. The runtime, verifier,
codegen and source fixture match the Linux-tested tree.
BE-03 remains open for its other collection APIs and iteration forms.

## Compact token frames on dense sources

Common tokens now use one scalar per token. Frames with wide fields use two
scalars per token and the same bounds checks. On a 1,956,890-byte generated
source, the stream shrank from 5,914,557 to 4,138,562 bytes and the renderer's
median CPU time dropped from 208.70 ms to 155.65 ms. Nine warm, alternating
runs used release binaries and Scatto 0.3.0 on Apple M4 Pro.

The formatter parity suite includes a wide-frame case with a long token, a
long gap and trailing whitespace. It checks rejection of malformed compact
words, odd wide frames and ranges outside the source.

A differential run on the tracked Scatto sources matched all 109 valid
files byte for byte. The remaining two were rejected by both paths.
The pipe driver also formats a private input snapshot correctly when the
original changes between the two consumers opening their input.

## Formatter pipeline for dense sources

The [Scatto formatter experiment](tools/scatto-formatter/README.md) overlaps
token export, layout and edit application through a private FIFO and a pipe.
The launcher stages the formatted bytes until all three processes succeed.
The syntax crate exposes checked tokens through the same parser with a
no-tree sink. The formatter uses numeric token categories and packed relative
edits while retaining range and completion checks.

On macOS arm64, the parser's checked tokens matched the lossless tree and
reported the same diagnostics for invalid and over-nested sources. The
formatter matched Rust byte for byte and remained idempotent on nine
fixtures. A pipeline test also rejected invalid syntax without publishing
partial output.

Medians from eight warm, interleaved release runs on Apple M4 Pro with
packaged Scatto 0.3.0 (ABI 0.53.0) and prebuilt helpers. Both piped paths use
the same launcher with startup excluded. Every output matched Rust.

| Dense source | Rust CLI | Previous files | Previous pipes | New pipes |
|---|---:|---:|---:|---:|
| 79,890 B | 35.31 ms | 31.57 ms | 25.71 ms | 19.94 ms |
| 322,890 B | 51.36 ms | 106.74 ms | 78.48 ms | 55.56 ms |
| 1,300,890 B | 134.97 ms | 483.56 ms | 308.76 ms | 218.76 ms |
| 1,956,890 B | 196.99 ms | 835.78 ms | 558.50 ms | 354.80 ms |

## Streaming formatter experiment

The [Scatto formatter experiment](tools/scatto-formatter/README.md) processes
at most 512 packed token descriptors per frame and emits edits incrementally.
The Rust helper applies edits one line at a time and requires an explicit
completion marker. The formatter retains layout and byte-offset state across
frames. The previous 4 MiB limit on the complete token snapshot is gone.

On macOS arm64, Scatto 0.3.0 matched the Rust formatter byte for byte and
remained idempotent on nine fixtures, including 10,000 generated functions.
The test suite rejects invalid syntax, positions outside the source, truncated
frames, trailing data and edits that remove source tokens. A separate CRLF
fixture with 1,100 Unicode comments also matched across multiple token frames
under GC stress.

Medians from five warm, interleaved release runs on an Apple M4 Pro with
Scatto 0.3.0 (ABI 0.53.0). Each result matched the reference bytes.
Times include export, rendering, application and intermediate files. RSS is
the largest measured peak among the sequential processes. Render RSS is for
the prebuilt Scatto renderer alone. The 8.71 MB case contains an 8 MiB comment
and 4,000 generated functions.

| Source | Rust time | Streaming time | Rust peak RSS | Streaming peak RSS | Renderer peak RSS |
|---|---:|---:|---:|---:|---:|
| 79,890 B | 40.85 ms | 37.29 ms | 8.34 MiB | 7.52 MiB | 7.52 MiB |
| 322,890 B | 68.32 ms | 117.68 ms | 19.19 MiB | 10.77 MiB | 8.36 MiB |
| 1,300,890 B | 153.30 ms | 547.05 ms | 60.61 MiB | 32.39 MiB | 8.55 MiB |
| 1,956,890 B | 169.09 ms | 702.96 ms | 71.53 MiB | 46.95 MiB | 8.52 MiB |
| 8,711,501 B | 319.45 ms | 340.88 ms | 62.11 MiB | 28.89 MiB | 8.25 MiB |

On 322,890 bytes, the previous batched prototype used 68.55 MiB peak RSS and
took 255.85 ms. On 1,956,890 bytes, packing the streamed token descriptors
reduced the intermediate token file from 14,156,595 to 5,914,557 bytes.
At this size the Rust token exporter sets the new peak RSS.

## Formatter prototype with compact edits

The [Scatto formatter experiment](tools/scatto-formatter/README.md) now
represents tokens as byte ranges with numeric kinds and whitespace metadata.
Scatto emits edits in batches of 128, which bounds copying when appending to
each array. The consumer checks ranges, rejects edits to token text and caps
formatted output at 64 MiB.

On macOS arm64, Scatto 0.3.0 matched the Rust formatter byte for byte on eight
fixtures and on a second pass. Invalid syntax and overlapping token ranges
were rejected. A separate test with 260 comment lines preserved byte parity
under GC stress across three edit batches.

Apple M4 Pro, Scatto 0.3.0 (ABI 0.53.0), release renderers and Rust exporters,
warm caches and eight interleaved samples per path. Prototype times include
export, rendering with the prebuilt binary and application of the edits.
The large workload was generated from 1,000 functions.

| Source | Rust CLI median | Original prototype | Compact, unbatched | Compact, batched |
|---|---:|---:|---:|---:|
| 6,429 bytes | 11.73 ms | 24.15 ms | 10.56 ms | 10.16 ms |
| 79,890 bytes | 50.09 ms | 4,386.70 ms | 270.54 ms | 57.00 ms |

For the large source, the snapshot fell from 2,222,891 to 511,002 bytes.
The largest per-process peak RSS, in median across samples, was 20.29 MiB
for the batched prototype and 8.34 MiB for the Rust CLI.

## Formatter prototype in Scatto

[`tools/scatto-formatter`](tools/scatto-formatter/README.md) runs indentation,
spacing, blank-line and final-newline rules in Scatto over lossless tokens
exported by the existing Rust parser. The production formatter keeps its
in-process Rust path.

On macOS arm64 with packaged Scatto 0.3.0 (ABI 0.53.0), six sources matched
`scatto fmt` byte for byte and remained unchanged on a second pass. The
same checks passed with the compiler built from `6a9bac9` (ABI 0.56.0).
The token exporter rejected invalid syntax with `E0002` and passed Clippy
with warnings denied. All 11 existing Rust formatter tests passed.

A warm-cache smoke measurement on an Apple M4 Pro used the prototype's
6,429-byte source and seven paired runs per path. The token snapshot was
139,710 bytes. In the batch using the prebuilt Scatto renderer, Rust CLI
formatting took 123 ms median (5.16 MiB peak RSS), while Rust token export plus
the native Scatto renderer took 281 ms median. The renderer's median peak RSS
was 22.56 MiB. This prototype measurement includes process and JSON transport
costs, with high wall-time variation between samples.

## Scatto diagnostics diff utility

[`tools/scatto-check-diff`](tools/scatto-check-diff/README.md) compares schema-v1
reports from `scatto check --json`. Its Scatto implementation compares the check
outcome and the multiset of diagnostics by code, severity, message and primary
span. The shell entry point exposes exit codes for CI.

The full-validation workflow builds the checkout's compiler and runtime, then
checks the utility's formatting and runs `python3 tools/scatto-check-diff/test_cli.py`.
The tests cover compiler-generated diagnostics, changed byte spans, reordered
reports, duplicate diagnostics, and invalid inputs.

On macOS arm64, all three integration tests passed with packaged Scatto 0.3.0.
They also passed with the compiler and runtime built from `6a9bac9` (ABI
0.56.0), along with `scatto fmt --check` and `scatto check --json`.
The comparator also reported an empty diff for reports from Scatto 0.2.0 and
0.3.0 on the same invalid program, with both checks failing on `E2001`.
All three tests and formatting also passed on Linux x86_64 in the existing
OrbStack Debian Bookworm image, using Scatto 0.3.0 with ABI 0.57.0 from
`d59dafb`.

## BE-03 immutable Map value snapshots (D218 / ADR 0182)

`aa88e8f` adds [`std.map.values<K, V>`](adr/0182-be03-map-values.md) with
runtime ABI 0.60.0. It produces an immutable Array of the live values in
insertion order. Replacing a key updates its existing position. The runtime
validates Map geometry and copies the concrete value layout into one
managed Array allocation.

The [source fixture](crates/scatto-cli/tests/fixtures/map-values/src/main.sctt)
covers empty Maps, replacement and the original snapshot, zero-sized values,
and management of nested values under GC stress after the Map leaves scope.
The checker verifies exact diagnostic spans for bad operands and arity.

On macOS arm64 with Rust 1.97.1, the native Release fixture and checker
test passed, as did MIR lowering and focused Clippy. The ABI and P7 symbol
inventories and the Map length/key geometry tests passed on the same
runtime. Rust and fixture formatting and Markdown link checks passed.

```sh
./scripts/cargo test --locked --offline -p scatto-types -p scatto-cli --test map_keys --test cli map_values -- --test-threads=1
./scripts/cargo test --locked --offline -p scatto-mir --test m3_2 container_operations_lower_to_verified_explicit_mir -- --exact
./scripts/cargo test --locked --offline -p scatto-abi --lib tests::runtime_symbol_inventory_matches_docs_22 -- --exact
./scripts/cargo test --locked --offline -p scatto-runtime --test p_ticket_docs p7_
./scripts/cargo test --locked --offline -p scatto-runtime --lib rejects_a_logical_length_past_entry_capacity
./scripts/cargo clippy --locked --offline -p scatto-mir -p scatto-cranelift --lib -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

In the SSD-backed OrbStack `linux/amd64` container using Rust 1.97.1
and no external network, the first Cargo command above passed both tests.
After rebasing onto `8d27e08`, the native Release fixture passed again
on macOS with `cargo test -p scatto-cli --test cli map_values_preserves_insertion_order_and_managed_values -- --exact`.
The runtime, verifier, codegen and fixture match the Linux-tested tree.
BE-03 remains open for its other collection APIs and iteration forms.

## X2.1–X2.3 verified recipes in search and ask (D240 / ADR 0204)

[`scatto search` and `scatto ask`](adr/0204-verified-recipes-in-search-and-ask.md)
and their MCP equivalents use the same matcher as the bundled recipe catalog.
Recipe results include source, effects and a native fixture. Ask points to
the exact recipe project via `scatto recipes show ID`. The catalog records
`aarch64-apple-darwin` and `x86_64-unknown-linux-gnu` verification.

On macOS arm64 with Rust 1.97.1, eight focused search tests and workspace
Clippy passed. An additional cursor smoke paged over both TOML recipes one
at a time and reproduced the full ranked list. The query fixture scored
60/60 overall and 45/45 held out.

The macOS workspace run on the `45f1900` base reported 1,503 passed,
45 ignored and one failure. The pre-existing recursive text GC test
observed an unavailable SQLite archive while hashing its cache inputs.
The same test passed when re-run directly in isolation. After rebasing
onto `8d0e3f5`, rebuilding the runtime and SQLite archive, and running
with two test threads, all 22 selected checks passed. They included the
GC test, catalog execution, CLI/MCP parity, the 60-query relevance fixture
and the upstream array membership and iteration fixtures.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test cli unified_search -- --show-output
./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
./scripts/cargo test --locked --offline --workspace --all-targets --no-fail-fast
./scripts/cargo test --locked --offline -p scatto-cli -p scatto-types --test cli --test checking -- --test-threads=2 --show-output unified_search ask_ mcp_stdio_exposes_only_implemented_read_only_tools bundled_recipe_programs_compile_and_run_offline recursive_text_roots_and_early_returns_survive_gc_stress array_contains be03_iteration
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

In the SSD-backed OrbStack linux/amd64 container, Rust 1.97.1 ran 17
selected CLI integration tests with networking disabled. They passed,
including reconstruction and exact native output of all three recipes,
MCP parity and the same 60/60 relevance score. The container used
`scatto/m43c-linux:rust-1.97.1` (image digest
`sha256:d73126268bfbb49ced900a5d1888a464e521eebcabe6fa4ec364227821e1e1ce`).

```sh
cargo test --locked --offline -p scatto-cli --test cli -- --show-output unified_search ask_ mcp_stdio_exposes_only_implemented_read_only_tools bundled_recipe_programs_compile_and_run_offline
```

## X2.3 bundled verified recipes (D219 / ADR 0183)

`5114298` adds [`scatto_recipe`](adr/0183-mcp-verified-recipes.md) and
`scatto recipes search/show` over three bundled, dependency-free projects:
TOML defaults, a configured timer and log cleanup. Exact lookup returns
the original `.sctt` source, manifest, expected output and verification
record. D240 extends the catalog to unified search and ask.

On macOS arm64 with Rust 1.97.1, the native test ran `scatto check` and
`scatto run` on all three catalog projects reproduced from the response
and verified exact stdout. The MCP test verified CLI parity, schema,
input bounds, fixed-root scope and absence of project writes. D219's
verification record initially listed macOS arm64.

The full CLI crate suite passed 205 tests across 21 test binaries,
including the 60-query relevance fixture. That run used the local debug
network, HTTP server, SQLite and compression archives on the SSD.
Focused Clippy, Rust formatting and Markdown links passed.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test cli bundled_recipe_programs_compile_and_run_offline -- --exact
./scripts/cargo test --locked --offline -p scatto-cli --test cli mcp_stdio_exposes_only_implemented_read_only_tools -- --exact
./scripts/cargo test --locked --offline -p scatto-cli --lib catalog_covers_every_visible_leaf_command
./scripts/cargo test --locked --offline -p scatto-cli --all-targets
./scripts/cargo clippy --locked --offline -p scatto-cli --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

## BE-03 checked Array concatenation (D217 / ADR 0181)

`5bf6119` adds [`std.array.concat<T>`](adr/0181-be03-array-concat.md) and
runtime ABI 0.59.0. Two nonempty arrays of the same type produce an immutable
result with the left elements followed by the right elements. Empty operands
can reuse the other array. The runtime validates both source layouts and
checks the destination cap before allocating. An oversized result is
`Err(CollectionError.Limit)`.

The [source fixture](crates/scatto-cli/tests/fixtures/array-concat/src/main.sctt)
checks both empty-operand paths, self-concatenation, input immutability and
nested managed elements after the source values go out of scope. The native
Release test enables GC stress. The checker fixture asserts error codes and
spans for incompatible arrays, a non-array operand, an incompatible explicit
element type and wrong arity. The runtime test checks that exceeding the cap
produces a null result without increasing managed heap usage.

On macOS arm64 with Rust 1.97.1, the three CLI/checker/runtime tests,
the MIR lowering test, the ABI inventory and both P7 inventory checks
passed. The focused Clippy check, Rust and fixture formatting, and
Markdown link checks passed.

```sh
./scripts/cargo test --locked --offline -p scatto-types -p scatto-cli --test checking --test cli array_concat -- --test-threads=1
./scripts/cargo test --locked --offline -p scatto-runtime --lib array_concat_rejects_oversized_results_before_allocation
./scripts/cargo test --locked --offline -p scatto-mir --test m3_2 container_operations_lower_to_verified_explicit_mir -- --exact
./scripts/cargo test --locked --offline -p scatto-abi --lib tests::runtime_symbol_inventory_matches_docs_22 -- --exact
./scripts/cargo test --locked --offline -p scatto-runtime --test p_ticket_docs p7_
./scripts/cargo clippy --locked --offline -p scatto-types -p scatto-mir -p scatto-runtime -p scatto-cranelift --lib -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

In the SSD-backed OrbStack `linux/amd64` container using Rust 1.97.1
and no external network, the first two Cargo commands above passed
all three focused tests. BE-03 remains open for its other collection
operations and iteration forms.

## BE-03 immutable Array reversal (D216 / ADR 0180)

`72ed930` adds [`std.array.reverse<T>`](adr/0180-be03-array-reverse.md) under
runtime ABI 0.58.0. The runtime validates the source and copies nontrivial
arrays once in reverse order. Empty, single-element and zero-sized-element
arrays can reuse the original value.

The [source fixture](crates/scatto-cli/tests/fixtures/array-reverse/src/main.sctt)
checks empty and single-element arrays, preservation of the source order and a
reversed array of records with nested managed values under GC stress.
The checker verifies diagnostic spans for an invalid operand, an incompatible
explicit element type and wrong arity. The M3.2 MIR fixture checks the
dedicated reversal instruction.

On macOS arm64 with Rust 1.97.1, six focused tests passed. This includes
the native Release fixture with GC stress, checker diagnostics, MIR
lowering and the ABI/P7 inventories. Targeted Clippy, Rust formatting,
Scatto fixture formatting and Markdown links passed.

```sh
./scripts/cargo test --locked --offline -p scatto-types -p scatto-cli --test checking --test cli array_reverse -- --test-threads=1
./scripts/cargo test --locked --offline -p scatto-mir --test m3_2 container_operations_lower_to_verified_explicit_mir -- --exact
./scripts/cargo test --locked --offline -p scatto-abi --lib tests::runtime_symbol_inventory_matches_docs_22 -- --exact
./scripts/cargo test --locked --offline -p scatto-runtime --test p_ticket_docs p7_
./scripts/cargo clippy --locked --offline -p scatto-runtime -p scatto-mir -p scatto-cranelift --lib -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

In the SSD-backed OrbStack `linux/amd64` container using Rust 1.97.1 and no
external network, the same two CLI/checker tests passed with Cargo.
After rebasing onto `06c8255`, the native CLI test passed again on macOS
with `--exact`. The runtime, verifier, codegen and fixture were identical
to the Linux-tested tree. The remaining BE-03 collection APIs and
iteration forms remain open.

## X2.3 local ask over MCP stdio (D215 / ADR 0179)

`scatto_ask` reuses the bounded CLI retrieval and answer template. It supplies
structured Ask v1 JSON, scoped to the startup project and guarded by the
optional checked revision. The response preserves the local evidence,
warnings and five-result cap. The structured payload is capped at 64 KiB.

Commit `52e9d5d` passed the following macOS arm64 checks with Rust 1.97.1 and
the SSD target `/Volumes/SSD/Codex/scatto/target-d174-map-remove`:

```sh
./scripts/cargo test --locked --offline -p scatto-cli --lib bounded_ask
./scripts/cargo test --locked --offline -p scatto-cli --test cli mcp_stdio_exposes_only_implemented_read_only_tools -- --exact
./scripts/cargo clippy --locked --offline -p scatto-cli --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
git diff HEAD^ --check
```

All commands exited 0. The stdio test verifies CLI answer parity, schema,
limits, revision and root errors, and reads without project changes. All 133
CLI integration tests also passed on the preceding base `6a9bac9`. The
workspace run on that base was stopped after `std.array.slice` reached main.
The combined tree has the focused checks above. D219 adds the separate
verified recipe catalog.

## BE-03 checked Array slices (D214 / ADR 0178)

`d59dafb` adds [`std.array.slice<T>`](adr/0178-be03-array-slice.md) with
checked half-open bounds and `IndexError.OutOfBounds`. The runtime ABI 0.57.0
entry validates the source layout and range, then copies the selected
elements into one managed allocation using the source descriptor.

The [source fixture](crates/scatto-cli/tests/fixtures/array-slice/src/main.sctt)
exercises empty, full and interior ranges, negative and reversed bounds,
the largest `Int` endpoint, and reads a sliced record with nested managed
values after the source goes out of scope. The CLI runs it with GC stress
in Debug and Release. The checker fixture asserts error codes and spans,
including an explicit element type mismatch. The MIR fixture verifies
lowering and rejects a malformed bound operand.

On macOS arm64 with Rust 1.97.1, the native CLI test, checker diagnostics,
both M3.2 MIR tests, the ABI inventory and targeted Clippy passed. The Scatto fixture passed
`scatto fmt --check` in a scratch project. Rust formatting, Markdown links
and five release metadata tests passed.

```sh
./scripts/cargo test --locked --offline -p scatto-types -p scatto-cli --test checking --test cli array_slice -- --test-threads=1
./scripts/cargo test --locked --offline -p scatto-mir --test m3_2
./scripts/cargo test --locked --offline -p scatto-abi --lib runtime_symbol_inventory_matches_docs_22 -- --exact tests::runtime_symbol_inventory_matches_docs_22
./scripts/cargo clippy --locked --offline -p scatto-mir -p scatto-runtime -p scatto-cranelift -p scatto-cli --lib -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
python3 scripts/test_prepare_release_assets.py
```

In the SSD-backed OrbStack `linux/amd64` container with no external network,
the same CLI and checker filter, the two MIR tests and the nine ABI library
tests passed, as did the three P7 inventory checks. The snapshot used
Rust 1.97.1.

```sh
cargo test --locked --offline -p scatto-types -p scatto-cli --test checking --test cli array_slice -- --test-threads=1
cargo test --locked --offline -p scatto-mir --test m3_2
cargo test --locked --offline -p scatto-abi --lib
cargo test --locked --offline -p scatto-runtime --test p_ticket_docs
```

The broad macOS workspace run was stopped in favor of the focused checks.

BE-03 still includes Map iteration, integer ranges and the remaining
collection APIs.

## X3.14 HTML charset discovery (D213 / ADR 0177)

`9a185d3` adds [`std.text.decode_html`](adr/0177-bounded-html-charset-discovery.md)
under runtime ABI 0.56.0. With valid metadata, a supported BOM takes
precedence over the HTTP charset. Without either, the runtime inspects the
first 1,024 original bytes for a direct HTML head declaration and defaults
to strict UTF-8. The native loopback HTTPS fixture fetches a Windows-1252
response declaring `iso-8859-1` in its head and extracts a UTF-8 paragraph
with `std.html`. It checks Debug and Release with GC stress enabled.

On macOS arm64 with Rust 1.97.1, the affected crates and three CLI gates
passed 959 tests with 40 ignored, including all 22 native HTTP tests.
Workspace Clippy, Rust formatting, `scatto fmt --check` in a scratch project
containing the new fixture, Markdown links and five release-metadata tests
passed.

```sh
./scripts/cargo build --locked --offline -p scatto-net-adapter --features test-support
./scripts/cargo test --locked --offline -p scatto-html -p scatto-runtime -p scatto-abi -p scatto-hir -p scatto-types -p scatto-mir -p scatto-cranelift -p scatto-conformance --all-targets -- --test-threads=1
./scripts/cargo test --locked --offline -p scatto-cli --test cli charset_decoding_builds_and_runs_natively -- --exact
./scripts/cargo test --locked --offline -p scatto-cli --test cli version_json_is_machine_readable_and_clean -- --exact
./scripts/cargo test --locked --offline -p scatto-cli --test cli doctor_json_reports_stable_checks_without_mutating_the_cache -- --exact
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
python3 scripts/test_prepare_release_assets.py
```

Linux x86_64 was emulated with OrbStack on SSD. The read-only commit
snapshot ran with Rust 1.97.1 and `--platform linux/amd64 --network none`.
The rebuilt network archive enabled real loopback TLS. The focused charset
and ABI runs passed 18 tests. A repeat with one build job after Cargo
stalled before running P7 passed all conformance and P7 checks, 64 tests
passed and one manual benchmark remained ignored. Both runs used the same
source and SSD target.

```sh
cargo build --locked --offline -p scatto-net-adapter --features test-support
cargo test --locked --offline -p scatto-runtime -p scatto-types -p scatto-cli charset -- --test-threads=1
cargo test --locked --offline -p scatto-abi --lib
CARGO_BUILD_JOBS=1 cargo test --locked --offline -p scatto-conformance --all-targets -- --test-threads=1
CARGO_BUILD_JOBS=1 cargo test --locked --offline -p scatto-runtime --test p_ticket_docs
```

Verification covered Linux x86_64 emulation and macOS arm64. The HTML
operation uses the bounded Scatto profile in ADR 0177. The release packaging
smoke is outside this slice.

## HTTPS scratch memory and Unicode regex (D212 / ADR 0176)

`f73151e` enables the optional one-pass engine for Unicode word
boundaries. `5a83af9` sizes direct encrypted TCP input independently
of the TLS/HTTP framing buffer. `c9e725c` collects when the sequential
executor is about to wait at least one second and the managed heap
has grown by 512 KiB. `45eeeeb` also drops cold compiled regexes at
that idle point. The TLS verification and framing limits, regex
bounds, precise root scan and runtime and adapter ABIs still apply.

On the Mac M4 Pro, the 60-second paired GC probe reduced Scatto
median RSS by 112 KiB. In the first four-minute run before trimming
cold regexes, peak RSS fell by 544 KiB but the median rose by 64 KiB.
All three processes showed a simultaneous RSS drop around second 87.

The final parallel Datastampa run on 2026-12-07 used the same reader
source and manifests, the previous Release executable from
`ecc5d05` and the same Rust reference executable. All 16 poll IDs
and HTML lengths matched. Each process contributed 240 one-second
RSS samples after login. The new reader used Scatto 0.2.0 with runtime
ABI 0.51.0, built using Rust 1.97.1.

| Metric | Previous Scatto | Scatto candidate | Rust |
|---|---:|---:|---:|
| Median RSS | 18.42 MiB | 18.09 MiB | 17.95 MiB |
| Lifetime peak RSS | 18.66 MiB | 18.28 MiB | 18.16 MiB |

The candidate was 304–384 KiB below the previous build at all
240 sample timestamps. The median fell by 336 KiB and the lifetime
peak fell by 384 KiB. The candidate's median was 144 KiB above Rust
in the same window.

The anchored Unicode fixture interleaved all three runtimes and
verified matching output and scores. Median loop time per 24,000
iterations was 18 ms on main, 21 ms on the previous build and 18 ms
on the final candidate. The timings are in
`diagnosi-rss-unicode/regex_anchored.json`.

The macOS workspace unit and integration suites passed 1,434 tests
with 45 ignored and no failures. Targeted HTTP tests included a
32 KiB TLS response prelude. Idle, timer and regex tests, workspace
Clippy with warnings denied, formatting and Markdown checks passed.

Integration with Scatto 0.3.0 and runtime ABI 0.55.0 passed 484
runtime, HTTP adapter, native HTTP and timer tests on macOS, with
39 ignored and no failures. The Release archives built successfully.
Scoped Clippy, formatting and Markdown checks passed.

```sh
./scripts/cargo test --locked --offline -p scatto-net -p scatto-net-adapter --features scatto-net-adapter/test-support
./scripts/cargo test --locked --offline -p scatto-runtime --lib regex
./scripts/cargo test --locked --offline -p scatto-runtime --lib idle
./scripts/cargo test --locked --offline -p scatto-runtime --lib time_sleep
./scripts/cargo test --locked --offline --workspace --lib --tests --no-fail-fast
./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

Raw profiles and matched samples are in the SSD benchmark
`benchmark-rss-20261206`, directories `diagnosi-rss-unicode`,
`results/20261207-085221`, `results/20261207-085648` and
`results/20261207-090615`.

## Whole-match regex footprint (D211 / ADR 0175)

`ecc5d05` omits the optional one-pass DFA from the runtime. In the
Datastampa reader, all three 48 KiB transition tables observed after
login were still allocated between polls. The existing lazy DFA and
bounded fallback engines keep the pattern, input, output and work limits.
A regression compares anchored and Unicode patterns with named captures
against Rust regex for the whole match and literal replacement.

Both Scatto Release binaries were built with the same compiler, the
same reader source and Rust toolchain 1.97.1, from `bc1b5d0` and
`ecc5d05` respectively. The Rust Datastampa reference binary was reused.
Each parallel run had 16 matched article IDs and HTML lengths and 240
one-second RSS samples after login on the Mac M4 Pro.

| Run | Metric | Scatto main | Scatto candidate | Rust |
|---|---|---:|---:|---:|
| 20:54 | Median RSS | 14.33 MiB | 14.14 MiB | 15.83 MiB |
| 20:54 | Lifetime peak RSS | 18.69 MiB | 18.39 MiB | 18.03 MiB |
| 20:59 | Median RSS | 18.48 MiB | 18.19 MiB | 17.22 MiB |
| 20:59 | Lifetime peak RSS | 18.66 MiB | 18.47 MiB | 17.77 MiB |

The candidate was lower than main in 238 and 240 samples, respectively.
Both captures show abrupt simultaneous RSS drops across the three processes.
Compare the builds within each corresponding time window. The raw profiles
and samples are in `benchmark-rss-20261206`, directories
`diagnosi-mediana`, `results/20261206-205412` and `results/20261206-205918`.

The standard regex benchmark matched every preview and accumulated
score. Both Scatto builds had a median of 127 ms for redaction and 18 ms
for scanning without a match. The anchored Unicode fixture went
from 19 to 22 ms per 24,000 iterations. Raw interleaved timings are
in `diagnosi-mediana/regex-ab.json` and `regex_anchored.json`.

The macOS workspace passed 1,431 tests with 45 ignored and no failures.
The native regex GC stress test, workspace Clippy with warnings denied,
formatting and Markdown checks passed. The native integration suites
used explicit absolute paths to the HTTP, HTTP server and SQLite archives.

```sh
./scripts/cargo test --locked --offline -p scatto-runtime --lib regex
./scripts/cargo test --locked --offline -p scatto-cli --test cli regex_
./scripts/cargo test --locked --offline --workspace --all-targets --no-fail-fast
./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

## X3.14 HTTP Content-Type charset decoding (D210 / ADR 0174)

Commit `45ebc99` adds [`std.text.decode_http`](adr/0174-http-content-type-charset.md)
and runtime ABI 0.55.0. The pure operation consumes bytes and an immutable
snapshot of the Content-Type field values, handles quoted charset parameters
and UTF-8 fallback, and returns typed errors for invalid or ambiguous metadata.
Under GC stress, the native test reads a Windows-1252 body over real loopback
HTTPS in Debug and Release. It checks the decoded text, duplicate rejection
and UTF-8 fallback.

The focused charset gate passed 8 tests on macOS arm64 with Rust 1.97.1.
The serial workspace run on the SSD passed 1,473 tests with 45 ignored,
including all 21 native HTTP tests.

```sh
./scripts/cargo test --locked --offline -p scatto-runtime -p scatto-types -p scatto-cli -p scatto-conformance charset -- --test-threads=1
./scripts/cargo test --workspace --all-targets --locked --offline -- --test-threads=1
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
python3 scripts/test_prepare_release_assets.py
git diff --check
```

Clippy, formatting, Markdown links, all five release-metadata fixture tests
and the diff check passed.

Linux x86_64 was emulated with OrbStack on SSD. The Linux run used Rust 1.97.1,
`--platform linux/amd64 --network none`, a read-only source snapshot and the
local test-support HTTP, server, SQLite and compression archives.

```sh
cargo test --locked --offline -p scatto-runtime -p scatto-types -p scatto-cli charset -- --test-threads=1
cargo test --locked --offline -p scatto-abi --lib
cargo test --locked --offline -p scatto-runtime --test p_ticket_docs
cargo test --locked --offline -p scatto-conformance --all-targets -- --test-threads=1
```

The Linux commands passed 79 tests with 1 ignored, including all 21 native HTTP
tests. HTML meta charset discovery remains open.

## BE-08 ServiceContract v1 typed JSON (D209 / ADR 0173)

`261b286` connects native Scatto's typed JSON codec to the
[ServiceContract v1 wire profile](adr/0173-service-contract-json-codecs.md).
`encode_service<T>` emits the service format, `decode_service_request<T>`
enforces exact request fields and `decode_service_response<T>` accepts new
response fields while checking the known ones. Runtime ABI 0.54.0 adds two
entries and reuses the typed codec graph.

`scripts/check-service-codecs` generates the TypeScript SDK from the checked
`WireInterop` contract, verifies the generated bundle and type-checks it
with TypeScript 5.9.3. The generated Fetch client invokes the compiled
Scatto fixture through an injected transport. It passes the SDK's actual
serialized request to Scatto's strict decoder and feeds Scatto's encoded
reply back into the SDK response decoder. The harness also exercises the
Scatto response decoder with SDK-produced data and additive members. Each
run checks signed extrema and values beyond exact JavaScript `Number` range,
refinement bounds, tagged enum payloads, Base64, nested arrays/maps, nullable
fields, exact I32 spellings and RFC 6901 error paths.

Both platforms ran the generated SDK and native Scatto in Debug and Release
with `SCATTO_GC_STRESS=1`. The macOS arm64 host used Rust 1.97.1 and Node
26.7.0. Linux x86_64 was emulated by OrbStack on SSD using the read-only
`261b286` source archive, Rust 1.97.1 and Node 22.16.0. The Docker run used
`--platform linux/amd64 --network none` and an SSD-backed target and scratch.

```sh
cargo build --locked --offline -p scatto-cli -p scatto-runtime
./scripts/check-service-codecs
cargo test --locked --offline -p scatto-types -p scatto-hir -p scatto-mir -p scatto-db -p scatto-abi -p scatto-contracts --lib --tests
cargo test --locked --offline -p scatto-runtime --lib json
cargo test --locked --offline -p scatto-runtime --test p_ticket_docs
cargo test --locked --offline -p scatto-contracts --test contracts generates_a_strict_typescript_sdk_and_exercises_real_http -- --ignored --exact
cargo build --locked --offline -p scatto-net-adapter --features test-support
cargo build --locked --offline -p scatto-http-server-adapter -p scatto-compress-adapter
cargo test --locked --offline -p scatto-conformance --all-targets --no-fail-fast -- --test-threads=1
```

The focused Rust runs passed 537 tests each, with four ignored entries in the
aggregate summaries. The generated SDK also passed its real HTTP loopback
test. macOS ran the Cargo commands above through `scripts/cargo`. Workspace
Clippy with `-D warnings` passed on macOS, and Linux Clippy passed for CLI,
contracts, types, MIR, runtime and Cranelift. Rust and Scatto fixture
formatting, Markdown links and release asset staging checks passed.
Serial conformance passed 61 tests on macOS and 59 on Linux, with one
manual benchmark ignored on each. All 20 native HTTP tests passed on both.
The macOS checks for CLI version, contract SDK publication and the original
native JSON encoders and decoders passed as well.

An earlier parallel macOS workspace run on `bb2c5ff` passed 1,511 tests, with
46 ignored entries and one failure. The TLS stream-timeout fixture
observed an available chunk instead of the expected timeout. It passed
in the serial conformance run on `261b286`.

Matching the DTO or its hash to an operation is BE-09 work. Native nominal
string length refinements stay staged under ADR 0088. No hosted CI or
release workflow was started for BE-08.

## Scatto 0.3.0 candidate, outbox (D207) and gzip/zlib (X3.20 / D208)

`scatto-labs/scatto-outbox@0.1.0` is an optional offline source package. It
atomically commits messages and source checkpoints in SQLite, handles exact
replay, and keeps acknowledged keys for deduplication. Applications own
delivery, receiver idempotency and retention. The release registry contains
the generic package, and the Datastampa example is excluded from Git archives.

`std.compress` provides bounded synchronous gzip and zlib operations through
an optional static adapter. Runtime ABI 0.53.0 adds its single managed call
entry; the adapter has ABI 1. See [ADR 0171](adr/0171-generic-sqlite-outbox.md)
and [ADR 0172](adr/0172-bounded-compression-adapter.md).

On macOS arm64 with Rust 1.97.1, the following checks passed using rebuilt
runtime, SQLite and test-support network archives from the SSD:

```sh
./scripts/cargo test --locked --offline --no-fail-fast -p scatto-cli --test scatto_outbox --test compress --test json_encode -p scatto-conformance --test native_http
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/test_prepare_release_assets.py
python3 scripts/test_install.py
```

The focused run passed 24 tests, including 20 real loopback TLS checks and
the outbox persistence, replay, acknowledgement and concurrent writers test.
The GitHub release workflow packages the compression adapter and offline outbox
for both supported targets and runs their smoke checks from each extracted toolchain.

## X3.13 typed JSON POST over loopback HTTPS

`6d240d5` closes the X3.13 application gate. The
[source fixture](examples/extensions/http-post-json/src/main.sctt)
builds the request as a typed record, sends `text.to_utf8(json.encode<T>(...))`
as the POST body, consumes the bounded HTTPS response and calls
`json.decode<ReplyPayload>`. The Rust TLS fixture checks the method, path,
Content-Type, framing and exact UTF-8 bytes for both requests. The payload
includes a `U64` maximum value, an escaped Unicode string and an explicit
`null`. The success reply has a different shape and a different quantity.
The negative reply carries a string in `/summary/quantity`. The conformance
check requires `JsonError.WrongType` at that exact path.

`native_typed_json_post_round_trips_under_gc_stress` passed in Debug and
Release with `SCATTO_GC_STRESS=1` on macOS arm64 and on Linux x86_64 emulated
via OrbStack on the Mac SSD. Rust 1.97.1 built and linked the fixture. The
test-support network adapter accepted the fixture CA on `127.0.0.1`. Both
hosts supplied its archive explicitly through `SCATTO_NET_ADAPTER_ARCHIVE`
and set `SCATTO_NET_ADAPTER_TEST_SUPPORT=1`. The OrbStack source was a
read-only Git archive of `6d240d5` run with `--platform linux/amd64 --network none`
and writable `CARGO_TARGET_TMPDIR=/out/target/tmp` on the SSD.

```sh
cargo build --locked --offline -p scatto-net-adapter --features test-support
cargo clippy --locked --offline -p scatto-conformance --all-targets -- -D warnings
cargo test --locked --offline -p scatto-conformance --all-targets --no-fail-fast
```

The full conformance run passed 61 tests on macOS and 59 on Linux, with one
manual benchmark ignored on each host. `native_http` passed all 20 tests on
both. The exact JSON POST test also passed separately on Linux with
`cargo test --locked --offline -p scatto-conformance --test native_http native_typed_json_post_round_trips_under_gc_stress -- --exact --nocapture`.
Clippy passed on both hosts. `./scripts/cargo fmt --all -- --check`,
`scatto fmt --check` on the source fixture and the Markdown link check passed
on macOS, where the Cargo commands above used `scripts/cargo`.

The network adapter archives used for the test had these SHA-256 digests:

- macOS arm64 `60699fb8aa2d0daf906035ea22a5efab860882a5f15675400763efef016bd106`
- Linux x86_64 `77c39792d5a1b93f81f610642ab6c2a6ff3da1f71f7a0c30f91ed7313c64cae3`

No hosted CI or release workflow was started.

## X3.13 typed JSON encoding (D206 / ADR 0170)

`494676f` implements pure `std.json.encode<T>(T) -> Result<String, JsonError>`
under runtime ABI 0.52.0. It accepts explicit or inferred concrete types and
shares the `decode<T>` type checker and compiler-generated graph. It produces
compact UTF-8 with declaration-order record fields, insertion-order Map keys,
canonical tagged sums and exact finite numbers. Unsupported types are rejected
at check time. Runtime errors carry RFC 6901 wire paths. The encoder projects
the bounds of the parsed document and the decoded managed allocations before
returning the String.

The native `.sctt` fixture checks exact output and values after decode in
Debug and Release under GC stress. It includes a generic record and enum,
a generic wrapper, an async suspension between encoding and decoding, numeric
boundaries and signed zero, Unicode and control bytes, Base64, empty layouts,
and path-aware errors. Runtime tests cover the output, document and decoded
allocation budgets and diagnostic path boundaries. Codegen also fixes the
native stack address used when spilling Bool and other narrow scalar inputs.
An additional GC-stress probe encodes and decodes directly inside the
resumable poll body across `await` on both targets. A macOS probe assembles
and runs the two published API examples and prints `Ada`.

Both targets use Rust 1.97.1 and SSD-backed source, Cargo cache and target
output. macOS arm64 uses `scripts/cargo`. Linux uses a Git archive of
`494676f` in the local OrbStack image `scatto/m43c-linux:rust-1.97.1` with
`--platform linux/amd64 --network none`. Linux x86_64 is emulated on the Mac.

```sh
./scripts/cargo fmt --all -- --check
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
./scripts/cargo test --locked --offline -p scatto-cli --test json_encode --test json_decode
./scripts/cargo test --locked --offline -p scatto-runtime --lib json
./scripts/cargo build --locked --offline -p scatto-net-adapter --features test-support
./scripts/cargo test --workspace --all-targets --locked --offline --no-fail-fast
python3 scripts/check_markdown_links.py
python3 scripts/test_prepare_release_assets.py
```

macOS workspace tests passed 1,444 with 45 ignored. Workspace Clippy, Rust
and Scatto fixture formatting, Markdown links and all four release asset
staging tests passed. The focused runtime run passed 24 JSON tests and
ignored one manual benchmark.

On Linux the same first-party adapters are selected with the SSD-backed
archive paths, including a network adapter rebuilt with `test-support` for
conformance. `CARGO_TARGET_TMPDIR=/out/target/tmp` supplies writable test
scratch on the read-only source snapshot.

```sh
cargo test --locked --offline -p scatto-cli --test json_encode --test json_decode --test json_builder --test json_has_field --test json_object_len
cargo test --locked --offline -p scatto-types --test json_encode --test json_decode
cargo test --locked --offline -p scatto-hir --test resolution json_
cargo test --locked --offline -p scatto-mir --test mir json_
cargo test --locked --offline -p scatto-db --lib hover_shows_the_generic_json_codec_signatures
cargo test --locked --offline -p scatto-runtime --lib json
cargo test --locked --offline -p scatto-runtime --test p_ticket_docs
cargo test --locked --offline -p scatto-abi
cargo clippy --locked --offline -p scatto-cli -p scatto-types -p scatto-mir -p scatto-runtime -p scatto-cranelift --all-targets -- -D warnings
cargo build --locked --offline -p scatto-net-adapter --features test-support
cargo test --locked --offline -p scatto-conformance --all-targets --no-fail-fast
```

The Linux focused suite passed 70 tests and ignored one manual benchmark.
Clippy passed on the affected crates. Conformance passed 58 tests and ignored
one manual benchmark. The CLI encode and decode fixtures both passed their
Debug and Release GC-stress runs.

The [API guide](docs/17-library-api.md#typed-json-encoding) and
[ADR 0170](adr/0170-json-typed-encoding.md) describe the wire format. The
X3.13 HTTPS application fixture is recorded above. BE-08/D209 adds the
ServiceContract wire profile. No hosted CI or release workflow was started.

## HTTPS write buffers (D205 / ADR 0169)

`6c3db38` reduces the ureq TCP and Rustls write buffers from 128 KiB to
16 KiB each. The read buffers, request and response limits, TLS
verification, cookie scope, redirects and pool policy are unchanged.

A separate live diagnostic run found 1,152–2,000 KiB more resident
malloc pages in Scatto than in Rust across four snapshots. A second
probe reported 714–796 KiB of Scatto managed
allocations from login through four polls and no GC cycles. A local
TLS regression test checks an 8 KiB URL, 8 KiB combined Cookie value,
4 KiB custom header value and a 1 MiB request body.

The simultaneous Datastampa benchmark at 19:34 on 2026-12-06 ran both
Scatto Release builds and the same Rust reference for 240 seconds on
the Mac M4 Pro. All 16 polls returned the same article ID and HTML
length across all three clients. There were 240 common RSS samples.

| Metric | Scatto before | Scatto after | Rust |
|---|---:|---:|---:|
| Median RSS | 19.16 MiB | 18.27 MiB | 17.98 MiB |
| Lifetime peak RSS | 19.44 MiB | 18.53 MiB | 18.78 MiB |

The write-buffer change lowered median RSS by 912 KiB and peak RSS by
928 KiB. RSS was lower in all 240 paired samples. The raw profiles and
measurements are in the SSD benchmark `benchmark-rss-20261206`,
directories `diagnosi-picco-runtime` and `results/20261206-193440`.

The HTTP client and adapter tests passed. The workspace run reported
1,405 passes, 45 ignored tests and six failures in test setup. Two
CLI tests passed when launched from the canonical absolute target
path. Four native HTTP server tests passed with the server adapter
archive supplied explicitly. The native HTTP client and crawler
tests also passed with their adapter archive paths supplied.
Clippy with warnings denied, formatting and Markdown checks passed.

```sh
./scripts/cargo test --locked --offline -p scatto-net -p scatto-net-adapter --features scatto-net-adapter/test-support
./scripts/cargo test --locked --offline --workspace --all-targets --no-fail-fast --features scatto-net-adapter/test-support
./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

## Direct managed HTML snapshots (D204 / ADR 0168)

`c4dbfb7` measures the bounded HTML snapshot and writes it into one managed
allocation. It removes the temporary record and string buffers and the
copy from a completed native snapshot. The HTML5 parser, SHTML001 format,
limits, validation and runtime ABI remain unchanged. Four fixtures
produced identical bytes with the original and new encoders.

On the synthetic 109,270-byte page, peak live allocation fell from
1,598,419 to 1,254,323 bytes. In the diagnostic live login the same
155,984-character agency page raised RSS by 624 KiB during decode-to-parse,
versus 1,136 KiB before. Feeding input in chunks did not improve the
isolated allocation peak and is outside this change.

The Release benchmark on Mac M4 Pro used the same Scatto source and Rust
binary, a 240-second window and a 15-second cadence. All 16 paired polls in
each run matched. Scatto's lifetime peak was 19.27 before and 19.50 MiB
after. Median RSS was 19.05 and 19.30 MiB. Rust's peak was 17.84 and
18.39 MiB and its median was 17.81 and 18.16 MiB. The paired peak gap
narrowed from 1.42 to 1.11 MiB and the median gap from 1.23 to 1.14 MiB.
The isolated comparison demonstrates lower temporary parser allocation.
Raw RSS, timings and profiles are in the SSD benchmark
`benchmark-rss-20261206`, runs `20261206-183855` and `20261206-190516`.

The HTML tests and native HTML GC stress case passed on macOS arm64 and
locally emulated Linux x86_64.

The macOS workspace passed 1,385 tests, with 45 ignored and no failures.
Workspace Clippy passed with warnings denied. The seven HTML tests and
native GC stress case passed in the Linux x86_64 profile. Formatting and
repository Markdown checks passed.

```sh
./scripts/cargo test --locked --offline -p scatto-html --all-targets
./scripts/cargo test --locked --offline -p scatto-cli --test cli html_nodes_retain_their_document_during_native_gc_stress -- --exact
./scripts/cargo test --locked --offline --workspace --all-targets --no-fail-fast
./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

## X3.13 typed JSON decoding (D203 / ADR 0167)

`e8054f5` implements pure `std.json.decode<T>(String) -> Result<T, JsonError>`
under runtime ABI 0.51.0. The compiler specializes each concrete target,
including calls inside generic functions, and emits the layouts used by the
runtime and GC. Numeric widths and refinements are checked. Public structs
require all fields and reject unknown keys. Existing parser errors and typed
decoding errors carry RFC 6901 paths. The decoder uses the existing JSON
document bounds and a separate 64 MiB materialization cap.

The `.sctt` integration test runs Scatto Debug and Release with GC stress.
It covers public record and enum specializations, a result kept across
`await`, exact integer bounds, binary32 and binary64 numbers, Base64 bytes,
dynamic `Value` views, containers, refined values and escaped error paths.
A separate local probe uses an array whose element layout is 16,392 bytes.
One nullary element succeeds, 5,000 elements return `JsonError.Limit` at the
root, and the next decode returns `42`. This probe passed with GC stress on
both targets.

Both targets use Rust 1.97.1 and SSD-backed source, Cargo cache and target
output. macOS arm64 uses `scripts/cargo`. Linux uses the source archive of
`e8054f5` in the local OrbStack image `scatto/m43c-linux:rust-1.97.1`, with
`--platform linux/amd64 --network none`. Linux x86_64 is emulated on the Mac.
The first Linux attempt stopped because the HTTP server archive path did not
exist. The second built it before running any CLI fixture.

```sh
cargo build --locked --offline -p scatto-http-server-adapter
cargo test --locked --offline -p scatto-cli --test json_decode --test json_builder --test json_has_field --test json_object_len
cargo test --locked --offline -p scatto-types --test json_decode
cargo test --locked --offline -p scatto-hir --test resolution json_decode
cargo test --locked --offline -p scatto-syntax --test parser
cargo test --locked --offline -p scatto-mir --test mir json_decode
cargo test --locked --offline -p scatto-runtime --lib json
cargo test --locked --offline -p scatto-runtime --test p_ticket_docs
cargo test --locked --offline -p scatto-abi
cargo clippy --locked --offline -p scatto-cli -p scatto-types -p scatto-mir -p scatto-runtime -p scatto-cranelift --all-targets -- -D warnings
CARGO_TARGET_TMPDIR=/out/target/tmp cargo test --locked --offline -p scatto-conformance --all-targets --no-fail-fast
```

The focused Linux run passed five native JSON CLI tests, seven checker tests,
one HIR test, 30 parser tests, three MIR tests, 22 JSON runtime tests, three
inventory checks and nine ABI tests. One manual JSON benchmark was ignored.
Linux Clippy passed. Conformance on the read-only source snapshot uses the
explicit writable target temp directory and passed 58 tests with one manual
test ignored.

macOS workspace tests finished with 1,426 passed and 45 ignored. The sole
failure compared the E2006 table label byte for byte with the diagnostic
registry. Restoring the established label made all seven diagnostics tests
pass on rerun. Workspace Clippy, Rust formatting, Scatto fixture formatting,
Markdown links and the four release asset staging tests passed.

```sh
./scripts/cargo fmt --all -- --check
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
./scripts/cargo test --workspace --all-targets --locked --offline --no-fail-fast
./scripts/cargo test --locked --offline -p scatto-diagnostics --lib
python3 scripts/check_markdown_links.py
python3 scripts/test_prepare_release_assets.py
```

D206/ADR 0170 covers generic encoding. The X3.13 HTTPS application fixture
is recorded above. BE-08/D209 adds the ServiceContract wire profile.
See the [API guide](docs/17-library-api.md#typed-json-decoding) and
[ADR 0167](adr/0167-json-typed-decoding.md). No hosted CI or release workflow
was started for this slice.

## X3.13 typed JSON value construction (D202 / ADR 0166)

`8933d63` adds pure scalar and empty-container constructors plus immutable
`std.json.array_append` and `std.json.object_set`. The runtime builds an
independent flat document, checks projected bounds and keeps the original
number tokens. Set compares exact decoded key bytes, keeps the position of a
replaced member and appends a new key at the end. Modified subviews become
new roots while the original views remain usable. Non-finite Float values
return `Range`; wrong-target errors use the original RFC 6901 path. ABI
0.50.0 adds one base-runtime entry. `da5564a` simplifies the dispatch returns
for the workspace Clippy gate.

The native CLI fixture runs in Scatto Debug and Release with GC stress. It
checks scalar and nested values, escaping and decoded key replacement,
unchanged original documents, rebased paths and wrong-type diagnostics. HIR,
checker and MIR tests verify pure signatures, exact diagnostic spans and native
argument types. Runtime tests cover aliases, depth/size bounds and non-finite
Float values. The checks use Rust 1.97.1 and SSD-backed source, Cargo caches
and target outputs. The pre-rebase snapshot `96dfc5c` passed 1,399 workspace
tests on macOS with 45 ignored. Final tests ran on `da5564a` after the HTTP
client integration moved the JSON addition to ABI 0.50.0. The local OrbStack Linux x86_64 emulation used
`scatto/m43c-linux:rust-1.97.1` with `--network none`. Linux runtime JSON tests
passed 19 with one manual benchmark ignored. All four native JSON CLI tests
and 24 HTTP/crawler integration tests also passed. ABI, checker, MIR and
inventory gates passed.

The locked dependency cache was populated on the Mac before the offline runs.

```sh
./scripts/cargo fetch --locked --target aarch64-apple-darwin --target x86_64-unknown-linux-gnu
cargo test --locked --offline -p scatto-abi
cargo test --locked --offline -p scatto-types --test json_build
cargo test --locked --offline -p scatto-mir --test mir json
cargo test --locked --offline -p scatto-runtime --lib json
cargo test --locked --offline -p scatto-runtime --test p_ticket_docs
cargo test --locked --offline -p scatto-cli --test json_builder --test json_has_field --test json_object_len
cargo build --locked --offline -p scatto-net-adapter --features test-support
cargo test --locked --offline -p scatto-conformance --test native_http --test native_crawler
cargo clippy --locked --offline -p scatto-cli -p scatto-cranelift -p scatto-runtime --all-targets -- -D warnings
```

macOS arm64 used `scripts/cargo` with the repository toolchain. The focused
runtime JSON gate passed 19 tests. The native CLI builder passed both
profiles, and all 24 HTTP and crawler integration tests passed with the
rebuilt HTTP adapter ABI 6. Workspace Clippy passed on the rebased commit.
The earlier full workspace suite used the SSD-backed first-party archives
for the HTTP client, HTTP server and SQLite.

```sh
./scripts/cargo test --locked --offline -p scatto-runtime --lib json::build -- --nocapture
./scripts/cargo test --locked --offline -p scatto-cli --test json_builder -- --nocapture
./scripts/cargo build --locked --offline -p scatto-net-adapter --features test-support
./scripts/cargo test --locked --offline -p scatto-conformance --test native_http --test native_crawler
./scripts/cargo test --workspace --all-targets --locked --offline --no-fail-fast
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
python3 scripts/test_prepare_release_assets.py
```

This verifies the value-construction slice. D203/ADR 0167 covers generic
typed decoding. No hosted CI or release workflow was started.

## Datastampa login peak and packed suffix rules (D201 / ADR 0165)

`5a2a19c` packs the same vendored public suffix list and IDNA aliases at
build time. Runtime lookup follows the same exact, wildcard and exception
rules without building an owned index. Cookie insertion and snapshot
restore retain the scope checks. No request, response or cookie limit is
changed.

The two phase traces at the first response that initializes the old suffix
list show 15,270 versus 2,175 live allocations, and 3,515 versus 1,433 KiB
allocated. Resident malloc pages at that point fell from 6,064 to 3,344
KiB. The RSS sampled at the end of the traced login fell from 22,544 to
19,888 KiB. The final login context still includes an HTML parsing phase
that increased RSS by approximately 1.1 MiB.

Two Release runs on a Mac M4 Pro with macOS 27.3 used the same Scatto source,
Rust executable, 240-second window and 15-second cadence. All 16 paired
polls in each run returned the same articles for the two clients. The
lifetime peak fell from 22.14 to 19.27 MiB, a reduction of 2.875 MiB. Rust
peaked at 17.84 MiB in the later run. Median Scatto RSS was 16.12 and
19.05 MiB in the separate live runs. The feed and resident page behavior
varied between runs. The reproducible SSD benchmark
`benchmark-rss-20261206` retains raw samples, executable hashes and phase
traces. The benchmark run directories are `20261206-181617` and
`20261206-183855`.

The integration retains the buffered status accessor from D196 and uses
runtime ABI 0.49.0 with client adapter ABI 6. The native HTTP and crawler
suites passed 24 cases on macOS arm64, including cookie snapshot restore
and streamed POST under GC stress. The transport and adapter tests passed
69 cases on both macOS arm64 and local Linux x86_64 emulation in OrbStack.
The pinned-list differential test ran on both hosts.

The final integration, including the current main-line installer, passed
1,383 workspace tests on macOS with 45 ignored and no failures. Workspace
Clippy passed with warnings denied. The 10 installer checks and four
release asset staging checks passed.

```sh
./scripts/cargo test --locked --offline --workspace --all-targets --no-fail-fast
./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
python3 scripts/test_install.py
python3 scripts/test_prepare_release_assets.py
```

## Shared public suffix list (D200 / ADR 0164)

`d4170ee` keeps one immutable copy of the vendored suffix list. The session
cookie store stages a copy of the active cookies and publishes the update
after its count and size checks. The upstream scope comparison covers
ICANN and private suffixes, wildcards, exceptions, exact host-only scoping,
and mismatched domains. HTTP ABI and snapshot format are unchanged.

A separate macOS `vmmap -summary` profile saw live allocations fall from
29,112 to 16,069 in Scatto, and allocated bytes from 6,093 to 4,054 KiB.
The isolated pinned `publicsuffix` clone added 13,095 allocations and
about 2 MiB of live memory. Dropping a copy left its pages resident in that
probe. The after profile also recorded nonresident allocator pages.

On 2026-12-06, the same Release Datastampa readers ran for 240 seconds on a
Mac M4 Pro with macOS 27.3. They read one listing and one article detail every
15 seconds. There were 240 RSS samples and 16 successful, matching article
pairs per run. Between the `a59df8a` and `d4170ee` runs, median Scatto RSS
fell from 28.30 to 16.12 MiB. Its lifetime peak fell from 28.61 to 22.14 MiB.
The unchanged Rust binary measured 17.88 and 17.08 MiB median RSS.
Raw samples, binary hashes and profiling output are in the SSD benchmark
directory `benchmark-rss-20261206`, with full runs `20261206-180019` and
`20261206-181617`.

Mac arm64 tests passed 1,368 checks with 45 ignored and no failures,
including all 19 native client tests. The transport and adapter tests passed
68/68 on the Mac and on local Linux x86_64 emulation in OrbStack.
The workspace used Rust 1.97.1 and the Mac SSD target. The workspace run
used the test-support network archive and debug server archive.

```sh
./scripts/cargo test --locked --offline -p scatto-net -p scatto-net-adapter \
  --features scatto-net-adapter/test-support --all-targets
SCATTO_NET_ADAPTER_TEST_SUPPORT=1 \
  SCATTO_NET_ADAPTER_ARCHIVE="$CARGO_TARGET_DIR/debug/libscatto_net_adapter.a" \
  SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE="$CARGO_TARGET_DIR/debug/libscatto_http_server_adapter.a" \
  ./scripts/cargo test --workspace --locked --offline --no-fail-fast
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

Workspace Clippy, formatting and Markdown checks passed.

## M4.3d application HTTP client (D199 / ADR 0163)

`std.http` now sends GET, HEAD, POST, PUT, PATCH, DELETE and OPTIONS through
one lazy native request path. It supports binary uploads, session cookies
and snapshots, response status and final URLs, form and query encoding,
gzip decoding and pull streaming. The integrated runtime ABI is `0.49.0` and client-adapter
ABI is `6`. See [ADR 0163](adr/0163-http-client-requests.md) for limits and
redirect rules.

On 2026-12-06, a probe using the existing Rust Datastampa client observed a
4,267-byte Cookie header at the post-login callback and read one agency row
and its article. The old 4 KiB Cookie cap blocked the same callback in
Scatto. The current 8 KiB Cookie cap fits it within the existing 16 KiB
request header budget. The [Scatto HTTPS example](examples/extensions/datastampa-http/README.md)
completed the Camera SAML login and read one agency row and its first
article using the live service. The probe printed only the outcome and row
count. It kept the Scatto session in memory.

On local OrbStack Linux x86_64 emulation, using Rust 1.97.1 and build
outputs on the Mac SSD, these checks passed:

```sh
cargo build --locked --offline -p scatto-net-adapter --features test-support
cargo test --locked --offline -p scatto-net -p scatto-net-adapter \
  --features scatto-net-adapter/test-support --all-targets
CARGO_TARGET_TMPDIR=/target/tmp SCATTO_NET_ADAPTER_TEST_SUPPORT=1 \
  SCATTO_NET_ADAPTER_ARCHIVE=/target/debug/libscatto_net_adapter.a \
  cargo test --locked --offline -p scatto-conformance --test native_http
```

The transport and adapter tests passed 68/68. The native HTTP tests passed
19/19, including the synthetic agency flow with a restored cookie jar,
streamed POST and GC stress. The first conformance invocation could not
create fixtures under the read-only source mount. The rerun used the
writable SSD target directory for its fixtures.

On macOS arm64, a project using the URL and form helpers ran with only the
compiler and base runtime archive present. It checked query encoding,
relative URL resolution, and rejection of plaintext and embedded
credentials. The workspace passed 1,368 tests across 102 targets, with
45 ignored and no failures. The 19 native client tests, four native server
tests and both ABI inventory checks passed. The toolchain was Rust 1.97.1
with build outputs on the Mac SSD.

```sh
./scripts/cargo build --locked --offline -p scatto-net-adapter --features test-support
./scripts/cargo build --locked --offline -p scatto-runtime -p scatto-http-server-adapter -p scatto-cli
SCATTO_NET_ADAPTER_TEST_SUPPORT=1 \
  SCATTO_NET_ADAPTER_ARCHIVE="$CARGO_TARGET_DIR/debug/libscatto_net_adapter.a" \
  SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE="$CARGO_TARGET_DIR/debug/libscatto_http_server_adapter.a" \
  ./scripts/cargo test --locked --offline --workspace --all-targets --no-fail-fast
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
python3 scripts/test_prepare_release_assets.py
```

Clippy, formatting and Markdown checks passed. Release asset staging
passed four tests.

## X3.19 durable pagination and keyed local writes (D197/D198)

`eaf38c9` adds the opt-in [`scatto_crawler_store` package](packages/scatto-crawler-store/README.md).
The first-party test linker unifies HTTP and SQLite archive selection with
`scatto build` in `46166c0`. `c3c485b` compares equivalent HTTPS request
targets in the loop guard. The GET-only package still links only the HTTP
adapter. None of these changes updates the runtime ABI (0.48.0) or
the SQLite adapter ABI.

Each accepted same-origin HTTPS page commits its raw JSON body, zero-based
index and next cursor in one SQLite transaction. The update compares the
previous page count and cursor. The defaults are 16 pages per invocation and
100 per job, with a hard cap of 256 per job and 1 MiB per body. A completed
job performs no further requests. `put_once` stores immutable local records
with an application-supplied `(stream, key)`. Identical bytes can replay and
conflicting bytes leave the original record intact. External delivery does
not participate in this transaction.

The native loopback test launches independent processes against the same
SQLite file. It checks pause/resume, the total page limit, preservation of
both cursor and stored body after a 503, a missing `next` and a repeated
link. It then completes and reruns the finished job. The Release profile
cross-origin case confirms that a link to a different port is never fetched.
The request-target regression verifies that a link from an omitted path to
`/` reports a loop without another GET.
The CLI write fixture checks replay across processes, conflicting bytes,
separate streams, invalid identifiers and two concurrent writers. Both
fixtures run under GC stress. A local registry smoke also installed the
store's two-package lock, checked the documented example and built it offline
in Release on macOS.

The macOS arm64 (`scripts/cargo`) and OrbStack Linux x86_64 (`cargo`) focused
commands used Rust 1.97.1 and SSD-backed source, Cargo cache and artifacts.
The Linux image `scatto/m43c-linux:rust-1.97.1` ran with `--network none`.
The native TLS and CLI tests were supplied both matching optional archives.

```sh
cargo build --locked --offline -p scatto-net-adapter --features test-support
cargo build --locked --offline --manifest-path crates/scatto-sqlite-adapter/Cargo.toml
export SCATTO_NET_ADAPTER_ARCHIVE="$CARGO_TARGET_DIR/debug/libscatto_net_adapter.a"
export SCATTO_NET_ADAPTER_TEST_SUPPORT=1
export SCATTO_SQLITE_ADAPTER_ARCHIVE="$CARGO_TARGET_DIR/debug/libscatto_sqlite_adapter.a"
cargo test --locked --offline -p scatto-conformance --test native_crawler -- --nocapture
cargo test --locked --offline -p scatto-cli --test crawler_persistence -- --nocapture
cargo test --locked --offline -p scatto-cli --test cli crawler_package_installs_offline_and_runs_its_policy_fixtures -- --exact
```

The full macOS workspace run on `eaf38c9` passed 1,386 tests, with 45
ignored. The implementation and runner also passed all 58 `scatto-build`
tests and targeted Clippy on Linux. On the final source commit `c3c485b`,
five native crawler tests and the persistence CLI test passed on both hosts.
The final source also passed targeted conformance Clippy on both platforms.
No hosted CI or release workflow was started.

```sh
./scripts/cargo test --workspace --all-targets --locked --offline --no-fail-fast
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
./scripts/cargo fmt --all -- --check
cargo test --locked --offline -p scatto-build --all-targets
cargo clippy --locked --offline -p scatto-build -p scatto-cli -p scatto-conformance --all-targets -- -D warnings
cargo clippy --locked --offline -p scatto-conformance --test native_crawler -- -D warnings
python3 scripts/check_markdown_links.py
```

## X3.19 timed HTTPS retries and per-host rate limiting (D196 / ADR 0158)

`422380a` adds the [`scatto_crawler` source package](packages/scatto-crawler/README.md).
Each GET attempt records a monotonic start under its canonical host across
ports. Retry backoff and the remaining same-host interval share one
`std.time.sleep` before dispatch. The caller threads the returned rate state
and receives a typed final outcome. The package keeps at most 128 host keys
and allows at most six attempts. ABI `0.48.0` adds the borrowed buffered
`std.http.response_status` symbol. `a497fb6` also aligns `scatto test` with
`scatto build` on optional HTTP-client archive selection so pure tests can
link a library that contains unused HTTP functions under ELF.

macOS arm64 and OrbStack Linux x86_64 emulation used Rust 1.97.1 and SSD-backed
source, build targets and Cargo cache. The TLS fixtures passed in Scatto
Debug and Release with GC stress on both hosts. They cover numeric,
date and duplicate `Retry-After`, local backoff, per-host pacing across
ports, terminal 404, exhausted retries, and a redirect that is never followed.
The CLI test installs the source from a local registry, checks the network
grant, runs nine pure policy tests with GC stress and runs the installed
package in Release with an invalid URL that fails before dispatch.

The local test-adapter and focused commands were:

```sh
cargo build --locked --offline -p scatto-net-adapter --features test-support
export SCATTO_NET_ADAPTER_ARCHIVE="$CARGO_TARGET_DIR/debug/libscatto_net_adapter.a"
export SCATTO_NET_ADAPTER_TEST_SUPPORT=1
cargo test --locked --offline -p scatto-cli --test cli crawler_package_installs_offline_and_runs_its_policy_fixtures -- --exact
cargo test --locked --offline -p scatto-conformance --test native_crawler -- --nocapture
cargo test --locked --offline -p scatto-types --test x3_19
cargo test --locked --offline -p scatto-mir --test m4_3c
cargo test --locked --offline -p scatto-runtime --lib response_status
cargo test --locked --offline -p scatto-runtime --test p_ticket_docs
cargo test --locked --offline -p scatto-abi
```

The OrbStack `linux/amd64` container used the local image
`scatto/m43c-linux:rust-1.97.1` with `--network none`. The final focused run
passed 35 Rust tests and the nine Scatto policy tests invoked by the CLI.
Clippy passed on the build, CLI and conformance crates:

```sh
cargo clippy --locked --offline -p scatto-build -p scatto-cli -p scatto-conformance --all-targets -- -D warnings
```

The macOS workspace run on `422380a` passed 1,383 tests with 45 ignored.
After the link-runner fix, the crawler CLI test and all 58 `scatto-build`
tests also passed on `a497fb6`. The macOS commands used the pinned toolchain
through `scripts/cargo`:

```sh
./scripts/cargo build --locked --offline -p scatto-http-server-adapter
export SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE="$CARGO_TARGET_DIR/debug/libscatto_http_server_adapter.a"
./scripts/cargo test --workspace --all-targets --locked --offline --no-fail-fast
./scripts/cargo test --locked --offline -p scatto-build --all-targets
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
python3 scripts/test_prepare_release_assets.py
git diff --check
```

At this checkpoint the store work was still pending. D197 and D198 are
recorded above. No hosted CI or release workflow was started.

## TOML scalar schemas and defaults (D193 / ADR 0155)

`std.toml.apply_schema(TomlDocument, String)` returns a new document with
typed String, Int and Bool fields. Schema rules declare exact paths and an
optional default. Present values take precedence. Unknown fields are
rejected by default and retained when the schema sets `unknown = "allow"`.
The original document remains independently usable. ABI `0.47.0` adds
one entry, bringing the inventory to 120 runtime symbols.

The `c8a64a5` archive passed 60 tests inside local OrbStack
`linux/amd64` emulation using `scatto/m43c-linux:rust-1.97.1`. Source,
target and Cargo cache were mounted from SSD. The guest ran Linux x86_64
with the network disabled:

```sh
cargo fetch --locked --target x86_64-unknown-linux-gnu --offline
cargo test --locked --offline -p scatto-cli --test toml_schema --test toml_config --test time_sleep
cargo test --locked --offline -p scatto-types --test toml_stdlib --test time_sleep
cargo test --locked --offline -p scatto-runtime --lib toml
cargo test --locked --offline -p scatto-runtime --lib time_sleep
cargo test --locked --offline -p scatto-runtime --test p_ticket_docs
```

The total comprises six native CLI tests, 15 checker tests, 36 runtime
tests and three inventory documentation tests. The
[TOML defaults example](examples/extensions/toml-defaults/README.md)
produced the documented output on macOS arm64 and emulated Linux x86_64
with `SCATTO_GC_STRESS=1` under `scatto run` and
`scatto run --profile release`. No hosted CI or release workflow was started.

On macOS arm64 with Rust 1.97.1, the workspace run passed 1,354 tests,
ignored 45 and exposed two MIR fixtures that used invalid pattern syntax.
Both entire MIR targets passed after correcting the fixtures, on macOS and
on the local Linux container: 12 layout tests and 46 MIR tests per platform.
The implementation tested on `c8a64a5` is unchanged on `c52672c`, which
includes the two test corrections and the upstream README update.

```sh
./scripts/cargo build --locked --offline -p scatto-http-server-adapter
SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE="$CARGO_TARGET_DIR/debug/libscatto_http_server_adapter.a" \
  ./scripts/cargo test --workspace --all-targets --locked --offline --no-fail-fast
./scripts/cargo test --locked --offline -p scatto-mir --test layout --test mir
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
python3 scripts/test_prepare_release_assets.py
git diff --check
```

## Typed TOML, monotonic sleep and local recipes

- X3.17 (D190 / ADR 0152, `be973f8`) adds bounded `std.toml` parsing and typed
  String, Int and Bool lookup over immutable documents. Syntax errors carry
  byte offsets. Missing paths, wrong types, malformed paths and limits stay
  distinct. Declarative schemas, defaults and unknown-field validation remain open.
- X3.18 (D191 / ADR 0153, `4625ff2`) adds await-only `std.time.sleep` with
  the Clock and Task effects. The task arms its timer on first poll,
  preserves its deadline through an early wake and clears its timer on
  cancellation. Production runs at N=1.
- `8602506` checks the HTML node descriptor at access and during GC.
  `e4f1c81` streams the doctor archive hash with its existing read cap.
  The local regex and configuration/timer recipes are linked from
  [examples](examples/README.md).

Verified with Rust 1.97.1 on macOS arm64 with the SSD target
`/Volumes/SSD/Codex/scatto/target-d174-map-remove`. Runtime ABI is `0.46.0`.
On `da6de2d` over `fd76b39` (compiler version `0.2.0`), the complete
workspace had 1,321 passed, 0 failed and 45 ignored, across 101 targets:

```sh
./scripts/cargo build --locked --offline -p scatto-http-server-adapter
SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE="$CARGO_TARGET_DIR/debug/libscatto_http_server_adapter.a" \
  ./scripts/cargo test --workspace --all-targets --locked --offline --no-fail-fast
```

After rebase onto `9180d91` (fixed-width regex substitution), `b85db17`
passed 536 tests across 21 ABI, runtime and CLI targets with 39 ignored.
The inventory and P7 checks match 119 symbols, and the native test suite
covers TOML, timer cancellation, regex and malformed HTML node descriptors.

```sh
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
./scripts/cargo test --locked --offline -p scatto-abi -p scatto-runtime -p scatto-cli --all-targets --no-fail-fast
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
python3 scripts/test_prepare_release_assets.py
git diff --check
```

Both runnable recipes produced their documented output with
`SCATTO_GC_STRESS=1`, using `scatto run` and `scatto run --profile release`
on the local compiler and runtime.

The archive of `65f4eec` passed 29 focused tests in the OrbStack
`linux/amd64` container `scatto/m43c-linux:rust-1.97.1` on macOS ARM.
The guest reported Linux x86_64 and Rust 1.97.1. The source, Cargo cache
and target were bind-mounted from the Scatto SSD. This is local emulated
Linux verification.

```sh
cargo fetch --locked --target x86_64-unknown-linux-gnu --offline
cargo test --locked --offline -p scatto-cli --test toml_config --test time_sleep
cargo test --locked --offline -p scatto-types --test toml_stdlib --test time_sleep
cargo test --locked --offline -p scatto-runtime --lib toml
cargo test --locked --offline -p scatto-runtime --lib time_sleep
```

The totals were 5 native CLI tests, 11 checker tests and 13 runtime tests.
The native timer fixture covers timer expiry and cancellation under GC stress.
No hosted CI or release workflow was started.

## Whole-word regex substitution with Unicode boundaries (D195 / ADR 0157)

The runtime scans eligible ASCII word classes on valid UTF-8 input. It
checks adjacent Unicode scalars through the engine's word-character table
at the corresponding boundaries. Two macOS Release comparisons measured
1495 to 165 ms and 1486 to 170 ms per 24,000
loops for mixed UTF-8 redaction. The runtime suite and native CLI fixture
under GC stress passed on macOS, as did formatting and runtime Clippy.
The 19 regex tests also passed on local emulated Linux x86_64. See the
[benchmark record](benches/regex/README.md).

## ASCII whole-word regex substitution (D194 / ADR 0156)

The runtime scans whole words for eligible ASCII substitutions after
validating operands and bounding replacement work and output. On macOS
Release the original unprefixed redaction measured 430 to 173 ms
and 357 to 142 ms per 24,000 iterations. The full runtime
suite, native CLI fixture under GC stress, formatting and runtime Clippy
passed on macOS. The 19 focused regex tests passed on macOS and local
emulated Linux x86_64 with ABI 0.47.0. That ABI's Release confirmation
measured 350 to 136 ms. See the [benchmark record](benches/regex/README.md).

## Variable-width regex substitution (D192 / ADR 0154)

When a variable-width regex has a proven literal prefix, the runtime can
confirm later matches in a forward anchored search. The substitution
passes the existing limits and a conservative work bound for prefix
scans, confirmation attempts and fallback. Two Release comparisons on
macOS measured 184 to 124 ms and 183 to 124 ms
per 24,000 iterations for variable-width ID redaction. The macOS runtime
suite and native CLI fixture with GC stress passed. The 17 focused regex
tests also passed on local emulated Linux x86_64. Formatting and runtime
Clippy with `-D warnings` passed. See the [benchmark record](benches/regex/README.md).

## Fixed-width regex substitution (D189 / ADR 0151)

When the regex has a proven positive byte width and the replacement fits
all limits, the runtime computes each match start from its end. On macOS
Release the redaction median went from 182–183 ms to 125 ms per 24,000
iterations, versus 165–166 ms for Rust. The 15 focused runtime tests pass
on macOS arm64 and local emulated Linux x86_64. The macOS native CLI fixture
passes with GC stress enabled, as does runtime Clippy with `-D warnings`.
See the [benchmark record](benches/regex/README.md) for phase comparisons
and raw data.

## Bounded regex replacement (D188 / ADR 0150)

Literal substitutions use the engine's iterator when the pattern and input
sizes prove that all runtime limits fit. The checked loop handles the other
cases. In two macOS Release comparisons, the redaction median went from
191 to 183 ms and from 189 to 182 ms per 24,000 iterations. The 14 focused
runtime tests pass on macOS arm64 and local emulated Linux x86_64. The
macOS native CLI fixture passes with GC stress enabled, as does runtime
Clippy with `-D warnings`. See the [benchmark record](benches/regex/README.md) for profiling and raw results.

## Regex reuse of confirmed misses (D187 / ADR 0149)

The runtime can reuse one confirmed miss for an exactly matched pattern and
subject. On the repeated no-match workload, two macOS Release campaigns
measured 28 and 31 ms in Scatto versus 32.7 and 32.2 ms in Rust. On distinct
alternating subjects, Scatto stayed at 20 ms. Twelve focused runtime tests,
the native CLI fixture under GC stress and runtime Clippy with
`-D warnings` pass on macOS arm64. The twelve runtime tests also pass on
local emulated Linux x86_64. See the
[benchmark record](benches/regex/README.md) for reproduction and raw results.

## Regex operand lookups and ASCII counting (D186 / ADR 0148)

The runtime checks ASCII in vector blocks on AArch64 with NEON and checks
all regex operands under a single heap lock. The interleaved macOS Release
comparison against `3d27109` reduced the no-match median from 33 to 25 ms
per 24,000 iterations. The redaction median went from 196 to 190 ms.
The ASCII, character-count and regex runtime tests pass on macOS arm64
and local emulated Linux x86_64. The macOS native CLI fixture passes
under GC stress, and runtime Clippy with `-D warnings` passes.
See the [regex benchmark record](benches/regex/README.md) for phase sampling
and the full comparisons.

## Checked regex UTF-8 views (D185 / ADR 0147)

The current regex ABI retains the original object and input checks. The
runtime validates text with checked SIMD, uses exact equality with owned
cache keys, and avoids the duplicate UTF-8 check in character counting.
In an interleaved macOS Release comparison, the no-match loop fell from 52
to 35 ms and redaction from 220 to 201 ms per 24,000 iterations. Corrupt
haystacks and mutated cached patterns still fail with the runtime diagnostic.
The seven regex runtime tests and the ASCII/Unicode count test also pass
on local OrbStack Linux x86_64 emulation (`rust:1.97.1-bookworm`). The
[regex benchmark record](benches/regex/README.md) contains the profile
summary and links to the raw comparison.

## X3.16 bounded `std.regex` (D184 / ADR 0146)

ABI 0.44.0 exposes compile, match, find and literal replacement with typed
limits and a per-worker compiled pattern cache. The runtime limit tests
and native CLI fixture under GC stress pass on macOS arm64. See the
[native ecosystem plan](docs/implementation/09-native-ecosystem-ticket-plan.md#x316-verification-and-comparisons)
and [benchmark record](benches/regex/README.md) for reproduction.

## X3.15 managed `std.html` (D183 / ADR 0145)

The compiler and runtime expose `parse`, `select`, `text` and `attribute`
under ABI 0.43.0. The collector traces an element's immutable document.
The native fixture exercises handle retention across scope exit and await,
including forced collection, and verifies the typed selector error.

The saved ANSA Politics index yielded eight title and URL pairs in document
order. Debug and optimized Scatto programs agreed with an independent HTML
parser. For the input digest, exact test commands and a replay example, see
the [X3.15 verification record](docs/implementation/09-native-ecosystem-ticket-plan.md#x315-verification-on-macos-arm64).
On 2026-12-06 the two targeted extraction suites and the optimized ANSA
example also passed on local emulated Linux x86_64 with GC stress.

## X3.15 bounded HTML parser and selector core (D182 / ADR 0144)

`scatto-html` owns an inert HTML document, repairs malformed markup using
html5ever and extracts text and attributes through a documented CSS subset.
The selector engine returns matches in document order without combinator
backtracking. The synthetic agency listing exercises omitted end tags, entity
decoding, table repair, scripts and templates. Other regressions cover
selector byte offsets, child and descendant semantics and the input, DOM,
selector, match and text limits.

Local verification on macOS arm64 with Rust 1.97.1 and the SSD target
`/Volumes/SSD/Codex/scatto/target-d174-map-remove`:

- Parser and selector core `dc077a3`: `./scripts/cargo test --locked --offline -p scatto-html` passed all four regressions. Offline workspace tests (`--all-targets`) passed with the local HTTP server archive supplied via `SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE`. Workspace Clippy with `-D warnings`, formatter and Markdown link checks passed.
- Integrated tree `e3eb002` (includes attribute-name normalization): the same HTML suite passed all four regressions. `./scripts/cargo clippy --locked --offline -p scatto-html --all-targets -- -D warnings`, formatter and Markdown link checks passed on that tree.

The managed runtime and real agency page verification are recorded under D183
above. Linux was not verified for this slice.

## X3.14 bounded charset decoding (D181 / ADR 0143)

`std.text.decode(Bytes, String)` decodes UTF-8, Windows-1252 and UTF-16 to a
managed String. A supported BOM takes precedence over the declared charset.
Input and output each have a 16 MiB limit. `CharsetError` distinguishes an
unknown label, malformed bytes and a size limit. HTTP and HTML charset
discovery are outside this first implementation.

Local macOS arm64 checks with Rust 1.97.1 and the existing SSD target
`/Volumes/SSD/Codex/scatto/target-d174-map-remove`:

- `./scripts/cargo test --locked --offline -p scatto-runtime -p scatto-types -p scatto-cli charset`: four tests passed, including the native fixture under GC stress and checker diagnostic spans.
- `./scripts/cargo test --locked --offline -p scatto-abi --lib runtime_symbol_inventory_matches_docs_22`: 1 passed.
- `./scripts/cargo test --locked --offline -p scatto-runtime --test p_ticket_docs`: 3 passed.
- `./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings`: exit 0.
- `./scripts/cargo fmt --all -- --check`, `python3 scripts/check_markdown_links.py` and `git diff --check`: exit 0.

Implementation commit `33af512` follows D180 and adds runtime ABI 0.42.0.
On this combined source, the offline workspace suite
(`./scripts/cargo test --workspace --all-targets --locked --offline`) passed
with `SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE` set to the SSD target's debug
archive, built with `./scripts/cargo build --locked --offline -p scatto-http-server-adapter`.
Clippy workspace, formatter and link checks also passed. The suite included
129 CLI integration tests and checks of the 108 runtime ABI/P7 entries.
`python3 scripts/test_prepare_release_assets.py` passed three unit tests.
Linux verification remains open.


## BE-03 Map key membership proposal

`std.map.contains_key<K: Hash,V>(Map<K,V>, K) -> Bool` is implemented on main
under accepted ADR 0096/D134. Checker and MIR validate key type and Hash
support; Cranelift reuses `scatto_rt_map_get` and tests the returned address,
with no Option materialization, value allocation or ABI change. Native MIR
and CLI tests cover present/absent managed String keys under GC stress. A
negative fixture asserts E2001 at the mismatched key span. The targeted CLI
test passed on 2026-12-01. BE-03 remains open for other collection APIs.

## BE-03 Map length (D171 / ADR 0133)

The approved contract adds pure `std.map.len<K: Hash,V>(Map<K,V>) -> Int`.
It returns the logical number of distinct keys, returns zero for an empty Map,
and does not change when an existing key is replaced. It exposes neither table
capacity nor allocated bytes and does not allocate. Runtime ABI 0.34.0 adds
`scatto_rt_map_len`; the adapter ABI and Map layout stay unchanged.

Implementation now spans HIR, type checking, MIR, the runtime and Cranelift.
The focused CLI fixture covers empty maps, insertion, replacement, Int and
String keys under GC stress, and the runtime map path validates table geometry.
Build and test execution were intentionally skipped in this implementation
pass; integration evidence is still pending. BE-03 remains open.

## BE-03 Map removal (D174 / ADR 0136)

Owner-approved `std.map.remove<K: Hash,V>(Map<K,V>, K) -> Map<K,V>` is wired
through the type checker, MIR, Cranelift and base runtime ABI 0.37.0. A missing
key returns the original map without allocation. A present key returns a new
map with remaining entries in insertion order; the source remains unchanged.
Runtime GC-stress coverage includes managed String keys and String values.

Focused local checks on macOS arm64:

```text
./scripts/cargo test --locked --offline -p scatto-types --test m3_2 map_remove
2 passed.

./scripts/cargo test --locked --offline -p scatto-mir --test mir map_remove
1 passed.

./scripts/cargo test --locked --offline -p scatto-runtime map_remove
3 passed, including Int/String keys, removal to an empty map, and managed values under GC stress.

./scripts/cargo test --locked --offline -p scatto-cli --test map_len map_remove_preserves_source_and_missing_key_is_noop_under_gc_stress
1 passed under GC stress.

./scripts/cargo test --locked --offline -p scatto-abi runtime_symbol_inventory_matches_docs_22
1 passed.

./scripts/cargo clippy --locked --offline --all-targets -p scatto-abi -p scatto-hir -p scatto-types -p scatto-mir -p scatto-runtime -p scatto-cranelift -p scatto-cli -- -D warnings
passed.
```

BE-03 remains open for Map iteration, ranges and other collection APIs.

## BE-03 Map emptiness (D176 / ADR 0138)

`std.map.is_empty<K: Hash,V>(Map<K,V>) -> Bool` is a pure source predicate
derived from the existing logical Map length. Lowering emits one `MapLen` and
compares it with zero; no runtime symbol, ABI change, Map allocation or
language effect is added. The argument is evaluated once.

Focused gates on macOS arm64 with Rust 1.97.1 and SSD-local Cargo caches
(`SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache`,
`CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/d176-map-is-empty/target`):

```text
SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/d176-map-is-empty/target ./scripts/cargo test --locked --offline -p scatto-hir map_is_empty
1 passed.

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/d176-map-is-empty/target ./scripts/cargo test --locked --offline -p scatto-types --test map_is_empty
2 passed; inferred/explicit generics and E2001/E2006/E2021 spans verified.

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/d176-map-is-empty/target ./scripts/cargo test --locked --offline -p scatto-mir --test mir map_is_empty
1 passed; the MIR contains one MapLen and compares against integer zero.

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/d176-map-is-empty/target ./scripts/cargo test --locked --offline -p scatto-cli --test map_len map_is_empty_matches_empty_and_populated_maps_under_gc_stress
1 passed under GC stress for empty, populated and post-removal Maps.

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/d176-map-is-empty/target ./scripts/cargo build --locked --offline -p scatto-http-server-adapter
exit 0.

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/d176-map-is-empty/target SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE=/Volumes/SSD/Codex/scatto/d176-map-is-empty/target/debug/libscatto_http_server_adapter.a ./scripts/cargo test --workspace --all-targets --locked --offline
exit 0; optional HTTP server archive supplied explicitly for native server tests.

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/d176-map-is-empty/target ./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
exit 0.

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/d176-map-is-empty/target ./scripts/cargo fmt --all -- --check
exit 0.

git diff --check
exit 0.

python3 scripts/check_markdown_links.py
Checked repository-local Markdown links in 269 files.
```

D176 adds no Map iteration or other staged BE-03 operations.

## BE-03 Map key snapshots (D177 / ADR 0139)

`std.map.keys<K: Hash,V>(Map<K,V>) -> Array<K>` returns a new immutable Array
of distinct keys in Map insertion order. It retains the source Map and all
aliases unchanged; replacing a value retains the original key and entry
position. Runtime ABI `0.38.0` adds `scatto_rt_map_keys`. Cranelift passes the
exact Map and Array descriptors. The runtime validates Map geometry and
managed String/Bytes keys, allocates a zero-initialized output Array, copies
each key representation into its typed slot, and keeps the source Map rooted
across the allocation so GC preserves managed keys. No adapter ABI or language
effect changes.

Focused gates on macOS arm64 with Rust 1.97.1 and SSD-local Cargo caches
(`SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache`,
`CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/d177-map-keys/target`):

```text
./scripts/cargo test --locked --offline -p scatto-hir map_keys
1 passed.

./scripts/cargo test --locked --offline -p scatto-types --test map_keys
2 passed; inferred/explicit types, return Array<K>, and exact E2001/E2006/E2021 spans.

./scripts/cargo test --locked --offline -p scatto-mir --test mir map_keys
1 passed; instruction verifies Map operand and Array<K> result.

./scripts/cargo test --locked --offline -p scatto-runtime --lib map_keys
7 passed, 2 child-only fixtures ignored by the parent suite; covers empty and
scalar keys, Bool subword slots, managed String/Bytes order and replacement,
rooted keys after source collection, descriptor mismatch and malformed
geometry.

./scripts/cargo test --locked --offline -p scatto-abi --lib runtime_symbol_inventory_matches_docs_22
1 passed.

./scripts/cargo test --locked --offline -p scatto-runtime --test p_ticket_docs
3 passed; P7 classification contains all 104 runtime symbols exactly once and
the inventory and classification both match runtime ABI 0.38.0.

./scripts/cargo test --locked --offline -p scatto-cli --test map_len map_keys_returns_insertion_order_snapshots_under_gc_stress
1 passed under GC stress for String and Int keys.
```

Full integration gates on macOS arm64 with Rust 1.97.1 and SSD-local Cargo
caches (`SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache`,
`CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/d177-map-keys/target`):

```text
SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/d177-map-keys/target ./scripts/cargo build --locked --offline -p scatto-http-server-adapter
exit 0.

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/d177-map-keys/target SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE=/Volumes/SSD/Codex/scatto/d177-map-keys/target/debug/libscatto_http_server_adapter.a ./scripts/cargo test --workspace --all-targets --locked --offline
exit 0; optional HTTP server archive supplied for native server conformance.

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/d177-map-keys/target ./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
exit 0.

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/d177-map-keys/target ./scripts/cargo fmt --all -- --check
exit 0.

python3 scripts/check_markdown_links.py
exit 0; 269 repository files checked.

## JSON object field presence (D178 / ADR 0140; verified and integrated)

Owner-authorized `std.json.has_field(Value, String)` returns `Result<Bool,
JsonError>`: exact decoded-key membership on objects, false for absence, and
path-aware `WrongType` for non-object Values. The runtime, HIR/checker, MIR,
Cranelift, ABI inventory, docs, checker span cases and CLI GC-stress fixture
are implemented in commit `368e9fd` (rebased from `1c7a4ef`) on SSD branch
`feat/d178-json-has-field`, based on `main` `49e598e`. Runtime ABI is 0.39.0
after D177's ABI 0.38.0 Map-key extraction. The D172 discovery-catalog fix is
in separate commit `92971c6`; commit `bca6958` makes the parallel Map CLI tests
use unique temporary project paths.

Focused local gates on the rebased branch, macOS arm64 with Rust 1.97.1 and SSD-local Cargo
cache/target (`CARGO_HOME=/Volumes/SSD/Codex/scatto/.cache/cargo`,
`CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target-d178-json-has-field`):

```text
cargo test --locked --offline -p scatto-hir --lib json_has_field_builtin_tests
1 passed.

cargo test --locked --offline -p scatto-types --test json_has_field
3 passed; E2001/E2006 codes and exact spans verified.

cargo test --locked --offline -p scatto-cli --test json_has_field
1 passed under GC stress, including exact decoded-key behavior and nested WrongType path.

cargo test --locked --offline -p scatto-abi --lib runtime_symbol_inventory_matches_docs_22
1 passed.

cargo test --locked --offline -p scatto-cli --test cli json
10 passed, including version/doctor ABI and JSON CLI checks.

cargo build --locked --offline -p scatto-http-server-adapter
exit 0.

SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE=/Volumes/SSD/Codex/scatto/target-d178-json-has-field/debug/libscatto_http_server_adapter.a cargo test --locked --offline -p scatto-conformance
exit 0; optional HTTP server adapter supplied for server conformance.

SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE=/Volumes/SSD/Codex/scatto/target-d178-json-has-field/debug/libscatto_http_server_adapter.a cargo test --workspace --all-targets --locked --offline
exit 0.

python3 scripts/test_prepare_release_assets.py
3 passed.

cargo clippy --locked --offline -p scatto-cli -p scatto-runtime -p scatto-types -p scatto-hir -p scatto-mir -p scatto-cranelift -p scatto-abi --all-targets -- -D warnings
exit 0.

cargo fmt --all -- --check
exit 0.

python3 scripts/check_markdown_links.py
Checked repository-local Markdown links in 270 files.

git diff --check
exit 0.
```

At the D178 gate, P7 inventory and classification listed 105 unique runtime
symbols for ABI `0.39.0`. D178 (`368e9fd`), D172 discovery (`92971c6`) and the
temporary-project race fix (`bca6958`) are integrated on `main`. The workspace
all-targets suite passes on macOS arm64 with the optional HTTP server archive
supplied; workspace Clippy, focused Map Clippy, formatter, link check and diff
check pass. Linux target validation and hosted CI were not run. No release or
CI job was modified.

## JSON object length (D179 / ADR 0141; verified and integrated)

Owner-authorized `std.json.object_len(Value) -> Result<Int, JsonError>` counts
members directly from the immutable document, returns zero for empty objects,
and reports path-aware `WrongType` for non-objects. Commit `cc5c110` adds the
HIR/checker, MIR, runtime, Cranelift and ABI `0.40.0` implementation plus
checker, runtime path/liveness, MIR and CLI GC-stress coverage. Object keys and
iteration remain outside this slice.

Verified on macOS arm64 with Rust 1.97.1 and the SSD-local Cargo target:

```text
CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target-d178-json-has-field \
SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE=/Volumes/SSD/Codex/scatto/target-d178-json-has-field/debug/libscatto_http_server_adapter.a \
./scripts/cargo test --workspace --all-targets --locked --offline
exit 0; includes ABI inventory, CLI JSON object length and P7 native HTTP server tests.

CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target-d178-json-has-field \
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
exit 0.

CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target-d178-json-has-field \
./scripts/cargo fmt --all -- --check
exit 0.

python3 scripts/test_prepare_release_assets.py
3 passed.

python3 scripts/check_markdown_links.py
271 repository files checked.

git diff --check
exit 0.
```

The implementation is integrated on `main` as `cc5c110`. Linux hardware and
hosted CI were not run; no release or CI workflow was started.

## JSON object key snapshots (D180 / ADR 0142)

Commit `a7be7bc` adds `std.json.object_keys(Value) -> Result<Array<String>,
JsonError>` in runtime ABI `0.41.0`. It copies decoded keys in document order.
The native fixture verifies the snapshot after the source goes out of scope,
including empty objects, an empty key, escaped and Unicode names, and a
non-object error at `/a~1b`. JSON construction and direct object iteration
remain open under X3.13.

Verification on macOS arm64 with Rust 1.97.1 and the SSD target:

```sh
export CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target-d178-json-has-field
./scripts/cargo build --locked --offline -p scatto-http-server-adapter
SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE="$CARGO_TARGET_DIR/debug/libscatto_http_server_adapter.a" \
  ./scripts/cargo test --workspace --all-targets --locked --offline --no-fail-fast
./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/test_prepare_release_assets.py
python3 scripts/check_markdown_links.py
git diff --check
```

All commands passed. The workspace run includes the CLI GC stress case, both
diagnostic span regressions, MIR lowering and the 107-symbol ABI/P7 inventory
checks. The release asset script passed 3 tests and the Markdown checker
checked 272 files. Linux verification remains open for this slice.

## BE-03 Array iteration and emptiness

Status: implemented and locally verified as the first owner-authorized
BE-03 tranche under ADR 0093/D131. BE-03 remains open because Map iteration,
integer ranges and further collection APIs are staged.

- Syntax: `for name in expression { ... }` over `Array<T>` only.
- Semantics: iterable expression evaluated once, immutable snapshot retained,
  increasing index order, immutable body-scoped element binding.
- Safety: resource- and Task-bearing element types are rejected; lowering
  uses existing `array.len/get` operations and roots `Option<T>` through a
  local; no runtime ABI change.
- Control flow: `break`, `continue`, `return`, async checkpoint and existing
  affine cleanup paths use the loop CFG. Increment block is omitted when no
  fallthrough or loop-local continue can reach it.
- Native coverage: empty/nonempty Arrays, order, continue/break, rebinding the
  source local without changing the snapshot, managed String values under GC
  stress, async `await` plus `continue`.
- Integration verification on macOS arm64 with Rust 1.97.1: workspace format
  check and offline locked Clippy (`--all-targets -- -D warnings`) passed.
  The offline locked workspace suite (`--all-targets`) passed 977 tests with
  30 ignored. A fresh CLI project passed `scatto fmt --check` and
  `scatto check`, then printed the expected sum via `scatto run`.

ADR 0094/D132 adds `std.array.is_empty<T>(Array<T>) -> Bool` using the
existing checked length instruction and no new ABI symbol. Native and CLI
tests cover empty and populated managed Arrays. The type checker tests assert
the exact diagnostic spans for wrong and missing arguments. On macOS arm64,
`cargo fmt --all -- --check` and offline locked workspace Clippy
(`--all-targets -- -D warnings`) passed. The offline locked workspace tests
(`--all-targets`) passed 978 tests with 30 ignored. On the integrated 2026-12-01
main, `CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target cargo test --offline
--locked -p scatto-cli --test cli
immutable_containers_build_run_and_survive_gc_stress -- --exact` passed after
adding explicit empty/populated predicate checks to both normal and GC-stress
runs. D132 was LOCKED at the owner's direction on 2026-12-01 after reviewing
this evidence; this closes only the array emptiness predicate, not BE-03.

Last updated: 2026-12-03.

Current phase: M4.1 and the approved M4.2 two-task surface are verified for
N=1; P0 is accepted for staged implementation and P1 is in progress; M3.5 is
verified with `std.path` under the current ABI `0.25.0`. M0-M2.5, M3.5, M3.6,
B0/B1 and X0.1/X0.2 are
verified. M5.2 has typed-hole syntax, checking, diagnostics v2, bounded
`inspect-hole` inspection under ADR 0057/0058, the read-only
`context`/`inspect`/`references`/`impact` family under ADR 0063 and eight MCP
stdio semantic/agent-action tools under ADR 0064/0065. The provisional X2.3
slice adds five more read-only MCP tools (`scatto_search`, `scatto_explain`,
`scatto_schema`, `scatto_doctor`, `scatto_audit`) under ADR 0074/0075, for 13
total; X2.2 and X2.3 are still in progress. M4.5 packaging is verified by the
first green hosted release-workflow run; SPDX SBOM and generated notice
inventory are locally verified under ADR 0089/D125. Owner amendment D169/ADR
0131 permits an unsigned tag release with the inventory still `complete=false`;
no tag release has been published. M5.1 distinct types, transparent aliases and
integer refinements are implemented on `main` through `c8305b3`, under ADR
0071/0084/0085/0087/0088. D108/D121/D122 remain OPEN
pending owner review; D123, D124 and D018 are locked, so the documented M5.1
subset is implemented while casts, generic forms and float/String-length
predicates stay staged. Safe-fix proposals and test
 planning remain open. ADR 0082/D119 is owner-accepted and M4.4 slice 1 is
complete with the separate `network_listen` permission, the server adapter ABI
v1 contract and a real optional bind/stop loopback adapter; source API, static
`run` serving, bounded 400/408/413/431 handling, queue saturation, handler
deadline, disconnect-during-handler cleanup, idle poll/wake evidence and
optional adapter packaging are implemented. M4.4 is VERIFIED on macOS arm64
and Linux x86_64.
The managed
text/container runtime, closed effects, restricted permission preflight, affine
file resources, canonical read/write roots, bounded whole-file reads and atomic
writes, clock intrinsics, restricted environment lookup and bounded
secure-random bytes, plus the bounded five-function JSON adapter and bounded
process arguments, are implemented. M3.6 adds local package resolution,
canonical locking, verified archives, dependency module loading and cache
limits. M4.1 adds lazy `Task<T>`, async/await checking, a generation-safe task
runtime, precise pending roots, nested/aggregate native execution and an async
process root. The first compiler-generated Pending/resume path is implemented
under ADR 0042; ADR 0060 adds `await`-only `std.task.join2`,
`try_join2` and `timeout`; arbitrary scope syntax and reactor I/O remain open.
The P2 worker registry/STW reference and test-only multi-worker GC rendezvous
are integrated; production remains N=1. N=1 checkpoint safepoint observation
is added under ADR 0049. ADR 0051 and ABI `0.18.0` add cooperative
running cancellation at eligible loop checkpoints; ADR 0052 adds internal
monotonic cancellation deadlines without an ABI change; ADR 0053 adds fail-closed
native transition quiescence for the current blocking filesystem and entropy
adapters. ADR 0054 adds ordered direct-resource cleanup at cancellation and
deadline checkpoints. ADR 0055 adds a stable local managed-worker identity and
explicit lifecycle state without registering additional workers. The W4 managed
data/text/JSON baseline and the first full 22-case B0/B1 baseline are also
recorded. X1.1 adds offline local audit and X1.2 adds deterministic public API
documentation with versioned API/search indexes plus the advisory/strict check
for missing docs and broken local Markdown references. ADR 0014-ADR 0057 remain
provisional pending owner review; ADR 0058-ADR 0060 are owner-approved.
ADR 0040 is accepted and records the completed `.sctt` source-extension
migration.
M4.2 has an internal monotonic timer reactor under provisional ADR 0043, a
resumable await/queue driver under provisional ADR 0042 and a per-worker
execution budget under provisional ADR 0044. ADR 0045 adds generated async-loop
checkpoints at ABI `0.17.0`. ADR 0051 and ABI `0.18.0` add cooperative running
cancellation at eligible loop checkpoints; ADR 0052 adds internal monotonic
cancellation deadlines for parked and running tasks; ADR 0053 adds a native
transition for blocking filesystem and entropy adapters; ADR 0054 adds ordered
direct-resource cleanup at cancellation/deadline checkpoints. ADR 0060 and ABI
`0.20.0` complete the two-child join/try_join2/timeout surface, including
first-cause priority and sibling cancellation with terminal cleanup. Arbitrary
scope admission, reactor I/O and composite resource cleanup remain open. The
P2 worker registry/STW reference and coalesced-GC progress guard are integrated,
but K=2 is test-only and production remains N=1. Real source-level
T-P05/T-P06/T-P13 cases, a three-worker coalesced-abort case and production
N>1 remain open. ADR 0049 adds N=1 GC-epoch observation at checkpoints without
an ABI change.

## M0.1 Bootstrap

Status: verified.

- Implementation commit: `089b2e6` (`chore: bootstrap Scatto M0.1`).
- Toolchain: Rust 1.97.1 (`8bab26f4f`, 2026-07-14).
- Host target: `aarch64-apple-darwin`.
- Reference host: macOS 27.3, Apple M4 Pro.
- Storage: workspace, `target/`, Cargo registry and pinned Rust toolchain are
  under `/Volumes/SSD/Codex/scatto/`. The checked-in `scripts/cargo` wrapper
  keeps routine build caches out of the home directory.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Pinned toolchain and lock | `rust-toolchain.toml`, `Cargo.lock`, wrapper version check | pass |
| CLI help | `--help` emits usage and exits 0 | pass |
| Plain version | `scatto 0.1.0` on stdout, empty stderr | pass |
| Version JSON | Six-key ADR 0001 object, empty stderr, exit 0 | pass |
| Invalid CLI | unknown command and missing required flags exit 2 | pass |
| Workspace tests | 9 tests passed, 0 failed | pass |
| Conformance tests | 3 tests passed, 0 failed | pass |
| Release binary | 914,544 bytes, `aarch64-apple-darwin` | pass |

Earlier P1 queue and thread-affinity evidence:

```text
./scripts/cargo test --workspace --locked
9 passed, 0 failed

./scripts/cargo test -p scatto-conformance --locked
3 passed, 0 failed

./scripts/cargo build --release --locked
exit 0; first build after cargo clean: 2.43 s (not a benchmark)

target/release/scatto --version --json
{"abi":"0.1.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}

target/release/scatto unknown
exit 2
```

The 2.43 s value is build evidence, not a performance claim: it includes a
clean local target and an already populated SSD-local registry cache.

## M0.2 Native backend spike

Status: verified for the supported `aarch64-apple-darwin` host.

- Implementation commit: `2904cb1` (`feat: prove native Cranelift runtime spike`).
- Backend: Cranelift 0.138.0.
- Linker: Apple clang 21.0.0 through system `cc`.
- Runtime: Rust 1.97.1 staticlib with the C ABI symbol
  `scatto_rt_console_print_i64`.
- All Cranelift crates are pinned at `0.138.0`; the lockfile is checked in.
- Dependency license metadata is present for every package. Cranelift is
  Apache-2.0 WITH LLVM-exception; the remaining dependencies use declared
  permissive licenses.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Real deterministic object | 440-byte Mach-O, identical bytes across two emissions | pass |
| Runtime call | Generated `main` calls the Rust staticlib helper with `i64` `42` | pass |
| Real executable | Native executable exits 42 and writes exactly `42\n` | pass |
| Dead-code reduction | Linked executable is 409,104 bytes | pass |
| Missing linker | Actionable error names the path and Command Line Tools | pass |
| Failed link safety | Existing output remains unchanged | pass |
| Native library export | `nm` finds `_scatto_rt_console_print_i64` in the archive | pass |
| Workspace checks | fmt and Clippy with `-D warnings` pass | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
16 passed, 0 failed

./scripts/cargo test -p scatto-conformance --locked
4 passed, 0 failed

./scripts/cargo build --release --workspace --locked
exit 0; cold local build: 49.45 s (not a benchmark)
```

Ten sequential spike samples are recorded in
`benches/raw/m0.2-native-spike.csv`. Medians were 0.758 ms for object
generation, 35.718 ms for link and 163.507 ms for process execution. These are
test-harness measurements, not release compiler claims. The methodology,
hardware, flags and cold/warm CLI startup samples are in `benches/README.md`.

## M0.3 Source and diagnostics

Status: verified.

- Implementation commit: `b706fe2` (`feat: add bounded source and diagnostic
  foundations`).
- VFS policy: ADR 0003, UTF-8 without BOM, 16 MiB default limit, relative
  normalized paths, rejected symlink components and canonical root containment.
- CRLF source is LF-normalized for parsing and retains an original-range map.
- Source snapshots are cached, sorted by path and identified by BLAKE3 revision.
- Diagnostics match schema version 1 and are validated with the `jsonschema`
  development dependency against the checked-in schema.
- Conformance now provides isolated test workspaces, cleared inherited
  environment, output capture and process-group timeout termination.
- Added dependencies declare permissive license alternatives; no package has
  missing license metadata.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| UTF-8 and CRLF spans | Invalid UTF-8 offset, BOM rejection, CRLF range expansion | pass |
| Path containment | Absolute, `..`, backslash, empty segment and symlink tests | pass |
| Bounded resources | Oversized file and bounded-read path | pass |
| Deterministic VFS | Sorted path iteration, cached snapshots and stable revision | pass |
| Diagnostic ordering | Global-first then path/start/end/code order | pass |
| JSON contract | Positive schema validation and negative extra-property check | pass |
| Subprocess isolation | SCATTO_HOME, TMPDIR, cleared env, stdout/stderr capture | pass |
| Timeout | Process group terminated and partial output retained | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
31 passed, 0 failed

./scripts/cargo test -p scatto-conformance --locked
9 passed, 0 failed

./scripts/cargo build --release --workspace --locked
exit 0; warm local rebuild: 3.45 s (not a benchmark)
```

The M0.3 release CLI remains 914,576 bytes. It still does not link the parser
or Cranelift backend.

## M0.4 Source extension migration

Status: verified.

- Implementation commit: `cf95ca6` (`refactor: migrate source extension to
  .sctt`).
- Decision: ADR 0040. `.sctt` is the only supported source extension;
  `.scatto` has no compatibility path.
- Project, package, HIR, LSP, formatter, test-runner, benchmark, template,
  fixture and documentation paths now use `.sctt`.
- A binary project requires `src/main.sctt`. Additional `.scatto` files are not
  discovered as modules or tests.
- Package archives require at least one `.sctt` source below `src/`.
- `.scatto/`, `$HOME/.scatto`, `scatto.toml`, `scatto.lock`, the `scatto`
  command and the brand identity are unchanged.
- Historical benchmark JSON and audit evidence retain their original paths.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Entry and module discovery | Only `src/main.sctt` is accepted; old files are not collected | pass |
| Compiler/tooling consistency | HIR, build, package, formatter, benchmark, template, CLI and LSP use `.sctt` | pass |
| Source and fixtures | 37 `.sctt` sources; parser/HIR/type fixture collectors select `.sctt` | pass |
| Old-extension rejection | Project, CLI, package and LSP negative tests pass | pass |
| Metadata identity | `.scatto/` and `$HOME/.scatto` remain metadata/data paths | pass |
| Documentation and governance | AGENTS, README, specs, roadmap, decision register and ADR 0040 updated | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
exit 0; all workspace suites passed

./scripts/cargo test -p scatto-conformance --tests --locked
19 passed, 0 failed
```

## M1.1 Lexer, CST and parser

Status: verified against the provisional ADR 0004 surface.

- Implementation commit: `71e87ea` (`feat: implement M1.1 lexer CST and
  parser`).
- CST: Rowan 0.16.1 with a Scatto-specific `SyntaxKind` and lossless source
  coverage, including whitespace, comments and newlines.
- Lexer: complete core token vocabulary, nested comments, string escapes,
  numeric classification, bounded diagnostic/token/comment counts.
- Parser: imports, M1 function declarations, parameter/return types, Console
  effect sets, statements, direct path calls, Pratt precedence and recovery.
- Stage gates: E0003 fixtures cover every staged syntax class tabulated in
  `docs/20-m1-feature-gates.md`.
- Conformance fixtures: golden CST at `fixtures/parse/pass/m1_core.tree` and
  exact E0003 code/spans at `fixtures/parse/fail/staged_e0003.diagnostics`.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Lossless CST | Every parser fixture and deterministic smoke source round-trips byte-for-byte | pass |
| Token vocabulary | Every keyword, punctuation token and longest-match operator has an exact lexer assertion | pass |
| Pratt precedence | Arithmetic, comparison, equality and logical tree relations are asserted | pass |
| Newline rules | Newline after an operator continues; newline before an operator terminates | pass |
| Stage matrix | E0003 code and exact span asserted for each documented staged class | pass |
| Recovery | Malformed source retains all bytes and emits E0002/E0004 without panic | pass |
| Limits | Parser depth, token count, comment depth and diagnostic count are bounded | pass |
| Conformance | Pass snapshot, fail snapshot and design-example parse gate pass | pass |
| Workspace | fmt and Clippy with `-D warnings` pass; 61 tests pass | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
61 passed, 0 failed

./scripts/cargo test -p scatto-conformance --locked
12 passed, 0 failed

./scripts/cargo build --release --workspace --locked
exit 0; warm build 1.22 s (not a benchmark)

target/release/scatto --version --json
{"abi":"0.1.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}
```

The parser is a library boundary. The public CLI still exposes only the M0.1
identity/help contract and does not parse source files.

## M1.2 HIR and name resolution

Status: verified against provisional ADR 0005.

- Implementation commit: `dfcc0a5` (`feat: implement M1.2 HIR and name
  resolution`).
- Module graph: canonical logical `src/**/*.sctt` paths, stable analysis-local
  module/function/local IDs, the `std.io` built-in and deterministic ordering.
- Name resolution: declaration-first module lookup, lexical scopes, forward
  calls, local-first shadowing of module functions, deliberate outer-shadowing
  rejection and sibling-scope reuse.
- Imports: exact source/builtin targets, deterministic E1004 cycle reporting for
  every member and private cross-module access as E1003 with a related
  declaration span.
- HIR: typed signatures (`Int`, `Bool`, `Unit`), Console effects, statements,
  expressions, resolved value/call targets and exact source spans.
- Conformance fixtures: semantic HIR snapshots and exact code/spans for private
  access, cycles and scope violations.
- Parser regression: `PATH`, `NAME` and binary-expression nodes exclude leading
  trivia at the CST boundary.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Forward declarations | Calls resolve independently of source order in module and cross-module fixtures | pass |
| Scopes | Visibility after initializer, parameters, branch/loop scopes, sibling reuse and shadowing rejection | pass |
| Imports and visibility | Public imports resolve; private access, missing modules and alias collisions are diagnosed | pass |
| Import DAG | Self, two-module, three-module and conformance cycle fixtures report every member once | pass |
| Signatures and built-ins | Primitive types, Console effects and `std.io.print_int` resolve to explicit HIR targets | pass |
| Diagnostics | Exact E1001/E1002/E1003/E1004 spans and deterministic reporting | pass |
| Conformance | Two pass fixtures and three fail fixtures match checked-in snapshots | pass |
| Workspace | fmt and Clippy with `-D warnings` pass; 87 tests pass | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
87 passed, 0 failed

./scripts/cargo test -p scatto-conformance --locked
14 passed, 0 failed
```

Name resolution is a library boundary. The public CLI still exposes only the
M0.1 identity/help contract and does not analyze source files.

## M1.3 Primitive types and CFG

Status: verified against provisional ADR 0006.

- Implementation commit: `1e7fc87` (`feat: implement M1.3 primitive type and
  CFG checking`).
- Checked AST: the new `scatto-types` crate consumes clean HIR and exposes typed
  expressions/statements only when frontend and semantic checks both pass.
- Exact scalar rules: `Int`, `Bool`, `Unit`, checked decimal literals including
  min-int, arithmetic/comparison/equality/logical/unary operators and exact
  call arity/argument/return/assignment types.
- Flow checks: return coverage, unreachable statements, constant-condition
  branches, `while true`/`while false`, nested `break`/`continue`, and explicit
  E2016 outside loops.
- Usage checks: unused parameters/locals/imports with `_name` exemptions,
  read-versus-write tracking and independent alias usage.
- Effects: actual Console effects are collected from executable calls;
  short-circuit branches and constant-false regions are excluded, declared
  upper bounds are enforced and recursion uses declared effects.
- Conformance fixtures: typed expression/local/signature snapshots plus exact
  E2003/E3001 spans.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Primitive typing | Exact Int/Bool/Unit expression, call, assignment and return checks | pass |
| Numeric literals | Decimal underscores, signed-64 range and min-int handling | pass |
| CFG | Return coverage, terminator reachability, constant branches and loop edges | pass |
| Initialization | HIR lexical visibility; no read before declaration reaches checking | pass |
| Mutation | Immutable/parameter assignment and exact assigned type | pass |
| Usage | Unused locals, parameters and imports; `_` exemptions; write-only detection | pass |
| Effects | Missing Console, propagation through declared signatures and short-circuit reachability | pass |
| Limits | Checker diagnostics bounded at 1,000 plus E0004 | pass |
| Conformance | Two type pass fixtures and two fail fixtures match checked-in snapshots | pass |
| Workspace | fmt, Clippy, 137 tests and release build pass | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
137 passed, 0 failed

./scripts/cargo test -p scatto-conformance --locked
16 passed, 0 failed

./scripts/cargo build --release --workspace --locked
exit 0; warm build 1.18 s (not a benchmark)
```

The checked AST is a library boundary. The public CLI still exposes only the
M0.1 identity/help contract and cannot run `check`, `build` or `run`.

## M1.4 Verified MIR and native lowering

Status: verified against provisional ADR 0007.

- Implementation commit: `0f61f05` (`feat: implement M1.4 verified MIR and
  native lowering`).
- MIR: `scatto-mir` lowers checked scalar programs to deterministic functions,
  basic blocks, typed stack locals and block-local instruction values.
- Control flow: `if`, `while`, `break`, `continue`, short-circuit `&&`/`||`,
  calls and expression evaluation order are explicit CFG operations.
- Cross-block safety: when a later operand or argument introduces another CFG
  region, the earlier value is stored in a typed temporary and reloaded in the
  join block. A regression test covers multiple short-circuit call arguments.
- Verifier: malformed IDs, targets, types, arity, duplicate values,
  cross-block uses, uninitialized loads, bad returns, unreachable blocks and
  malformed terminator forms are rejected before code generation.
- Native backend: Cranelift 0.138.0 emits deterministic Mach-O objects for
  `aarch64-apple-darwin`; Int is I64, Bool normalized I8, Unit void.
- Runtime: checked add/subtract/multiply/divide/remainder/negation helpers use
  deterministic stderr and exit 70 on failure.
- Exports: all generated Scatto functions have local `scatto_fn_<id>` symbols.
  One optional parameterless wrapper uses a validated C symbol and I64/I8/void
  return ABI.
- Linking: `scatto-link` accepts multiple ordered object inputs and still
  replaces output only after a successful link.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Typed MIR lowering | Deterministic constants, locals, mutation, calls, branches, loops, break/continue and short-circuit fixtures | pass |
| Malformed MIR verifier | 13 MIR integration tests reject invalid IDs, types, targets, values, initialization and calls | pass |
| Native C ABI | External C harness calls I64, I8 and void exports; 17 executable cases pass | pass |
| Evaluation order | Multiple CFG-producing operands/arguments pass MIR verification and native execution | pass |
| Checked arithmetic | Add/sub/mul/neg overflow, division by zero and min/-1 divide/remainder traps verified | pass |
| Trap contract | Exact stderr and process exit 70 asserted in the native matrix | pass |
| Determinism | Object bytes identical across repeated emissions | pass |
| Verification boundary | Invalid MIR returns `InvalidMir` before object generation | pass |
| Workspace | fmt, Clippy `-D warnings`, 160 tests, conformance and release build pass | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
160 passed, 0 failed

./scripts/cargo test -p scatto-conformance --locked
17 passed, 0 failed

./scripts/cargo test -p scatto-conformance --test native_mir --release --locked
1 test passed; its 17 native cases execute in the optimized test profile

./scripts/cargo build --release --workspace --locked
exit 0
```

The 17-case native matrix is one integration test so that the runtime archive
is built once. It covers Bool/Unit boundaries, cross-function calls, loops,
branching, short-circuit skipping, equality, negation, remainder and all M1
arithmetic trap classes.

## M1.5 Console, process entry and public build pipeline

Status: verified against provisional ADR 0008.

- Implementation commit: `aa1a861` (`feat: implement M1.5 console entry and
  build pipeline`).
- Console: resolved `std.io.print_int` lowers to explicit
  `Inst::ConsolePrintInt`; MIR verifies an Int argument and Unit result, and
  Cranelift calls `scatto_rt_console_print_i64(i64) -> void`.
- Process entry: `src/main.sctt` must define a local parameterless
  `main() -> Unit`. Signature failures are E6003; the generated C `main`
  returns 0 and retains the stable exit-70 runtime trap contract.
- Projects: the current directory is the bootstrap root. `src/**/*.sctt` is
  discovered in deterministic order, with symlink rejection and no manifest,
  ancestor search, cache, network, script or argument forwarding.
- Commands: `check [--json]`, `build [--release]` and `run` are public.
  `build` does not execute user code. `run` keeps `.scatto/build.lock` through
  child termination and cannot execute an artifact after a failed rebuild.
- Distribution: the runtime archive comes from `SCATTO_RUNTIME_ARCHIVE` or as
  `libscatto_runtime.a` beside the compiler executable. `CC`, when set, is a
  literal linker executable path; otherwise `cc` is used.
- Build isolation: links use a temporary output before replacement;
  intermediate objects are removed from `.scatto/tmp/` after the attempt.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Console MIR | `ConsolePrintInt` lowering and verifier tests | pass |
| End-to-end hello | Public `check --json`, `build` and `run` produce exact `42\n`, exit 0 | pass |
| Effect denial | Missing Console effect is E3001, exit 1, and creates no artifact | pass |
| Entry contract | Missing, parameterized and non-Unit `main` are E6003 before codegen | pass |
| Runtime discovery | Sidecar and explicit override tests; missing archive is exit 2 | pass |
| Release path | `build --release` creates a runnable executable | pass |
| Stale safety | Failed `run` rebuild emits no old-program output | pass |
| Concurrency | Two concurrent builds are serialized and leave no temporary object | pass |
| Distribution smoke | Copied `scatto` plus sidecar runtime under a cleared environment builds and runs hello | pass |
| Workspace | fmt, Clippy `-D warnings`, 176 tests, conformance and release build pass | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
176 passed, 0 failed

./scripts/cargo test -p scatto-conformance --locked
17 passed, 0 failed

./scripts/cargo test -p scatto-conformance --test native_mir --release --locked
1 test passed; its native case matrix executes in the optimized test profile

./scripts/cargo build --release --workspace --locked
exit 0; warm local build 2.84 s (not a benchmark)
```

The sidecar smoke used a copied release compiler and
`libscatto_runtime.a` under `env -i`. `check --json` returned a successful
schema-v1 report and `run` wrote exactly `42\n`, exit 0. The release compiler
is 4,637,792 bytes and the sidecar runtime archive is 7,163,640 bytes on this
host.

## M1.6 Formatter, tests and project workflow

Status: verified against provisional ADR 0009.

- Implementation commit: `bc7896d` (`feat: implement M1.6 formatter tests and
  project workflow`).
- Manifest: `scatto.toml` is required at the current project root and is
  bounded to 64 KiB. The accepted schema is `[package]` with lowercase local
  name, SemVer, edition `2026`, kind `bin`, plus optional
  `[test] timeout_ms = 100..=600_000` defaulting to 10,000.
- Formatter: `scatto-fmt` canonicalizes LF output, four-space indentation,
  horizontal spacing and one final newline while preserving explicit line
  breaks and comment text. Any syntax diagnostic aborts all writes.
- Formatting transaction: every `src/` and `tests/` input is validated before
  replacement. Changed files use a same-directory temporary and rename while
  preserving permissions.
- Test mapping: `tests/**/*.sctt` maps to the reserved `tests.*` namespace;
  production sources under `src/tests/` are rejected. Test modules can import
  public production modules, but production commands never load `tests/`.
- Test runner: tests are discovered by sorted source path and declaration
  order, compiled into separate native executables, and run sequentially under
  the project lock. Each process has the manifest timeout; failures continue
  the remaining tests and captured stdout/stderr are bounded and escaped.
- Assertions: `std.test.assert_eq_int` and `std.test.assert_bool` lower to
  explicit MIR/runtime operations, fail only the current test process with
  exit 1 and emit deterministic stderr.
- Project generator: `scatto new NAME` creates `scatto.toml`, `src/main.sctt`,
  `tests/smoke.sctt` and a README containing only implemented commands. It
  refuses invalid names, symlinks and nonempty targets without changing them.
- Exit contract: diagnostics and test failures exit 1; project, manifest and
  CLI errors exit 2; unsupported targets exit 4; linker, codegen, spawn,
  capture and other infrastructure failures exit 70.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Manifest | Positive schema and negative name, SemVer, edition, kind, timeout, unknown, duplicate, symlink, size and UTF-8 cases | pass |
| Formatter | M1 golden, comments, CRLF, blank lines, indentation, unary/binary spacing, idempotence and zero-diagnostic reparse | pass |
| Format safety | `fmt --check` writes nothing; parse failure aborts every write; permissions retained | pass |
| Test discovery | Sorted source and declaration order, public source imports, private tests, E6004 parameter and return-signature cases | pass |
| Test execution | Separate processes, exact assertion failure, continuation, no-tests success, timeout and process-group termination | pass |
| Test resources | Bounded output capture, escaped failure report and `.scatto/test/` cleanup | pass |
| Generator | Exact manifest/template bytes; generated project passes `check`, `fmt --check`, `test` and `run` | pass |
| CLI exits | Formatter, manifest, test, runtime and linker failures assert their documented codes | pass |
| Workspace | fmt, Clippy `-D warnings`, 211 tests, conformance and release build pass | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
211 passed, 0 failed

./scripts/cargo test -p scatto-conformance --locked
17 passed, 0 failed

./scripts/cargo build --release --workspace --locked
exit 0; warm local build 1.93 s (not a benchmark)
```

The release smoke created a fresh project under `target/tmp/`, then ran
`check`, `fmt --check`, `test` and `run` with the release compiler. Test output
was exactly `test tests.smoke::test_smoke ... ok\n1 tests passed\n`; program
stdout was exactly `42\n` with exit 0. The release compiler is 5,011,280 bytes
and the sidecar runtime archive is 7,165,632 bytes on this host.

## M2.1 Fixed-width values and aggregates

Status: verified. ADR 0010 remains provisional pending owner review.

- Implementation commit: `d37c1f7` (`feat: implement M2.1 fixed-width
  aggregates and match`).
- ABI: `0.2.0`; internal aggregate calls use borrowed parameter pointers and a
  hidden caller-provided result pointer. Native aggregate exports remain
  rejected.
- Surface: `Unit`, `Bool`, `I8`-`I64`, `U8`-`U64`, `F32`, `F64`, canonical
  `Int`/`Float` aliases, tuples, nominal structs/enums, `Option<T>`,
  `Result<T,E>`, record and tuple field reads, exhaustive `match`, and exact
  postfix `?`.
- Layout: declaration-order fields with ABI alignment, a `u32` enum tag,
  maximum variant alignment and largest variant payload. Multi-field enum
  payloads are laid out as complete field sequences, not as independent maximum
  fields.
- Bounds: 256 tuple elements/struct fields/variants/variant payloads, 1 MiB
  aggregate size, 128 aggregate/pattern depth and a bounded 4,096-step
  exhaustiveness matrix. Limit failures report `E0004`; recursive nominal
  layout reports `E2007`.
- Literals and arithmetic: expected-type integer specialization, signed
  minimum literals, finite `F32`/`F64` literals, no implicit numeric
  conversion, checked fixed-width arithmetic and scalar ABI arguments/returns.
- MIR: explicit aggregate construction, field extraction, tag switch,
  structural equality and `?` tag branching. A final irrefutable match arm no
  longer leaves an unreachable trap block.
- Runtime: `scatto_rt_copy_bytes` copies complete aggregate layouts and has a
  documented non-overlap safety contract plus a byte-preservation test.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Fixed-width values | Type, MIR, CLI and native cases cover every integer width, both floats, aliases and range failures | pass |
| Nominal identity | Identical layouts with different declarations report `E2001` | pass |
| Aggregates | Tuple/struct/enum construction, field reads, cross-function passing and complete value copies execute natively | pass |
| Layout | Unit/primitive sizes, padding, enum tags, multi-field variant payloads, Option/Result and tuple offsets match ADR 0010 | pass |
| Match | Missing/duplicate finite constructors report `E2010`/`E2011`; budget overflow reports `E0004`; nested wildcard matches verify | pass |
| `?` | Success and error edges execute natively with the exact nominal error type; mismatches report `E2017` | pass |
| Arithmetic | Signed/unsigned overflow, underflow, division by zero, minimum divided by `-1` and IEEE float behavior are exercised | pass |
| Conformance | Pass aggregate snapshot and fail `?` snapshot are checked in under `fixtures/type/` | pass |
| CLI | A struct program checks, builds, runs and prints `42` through the public CLI | pass |
| Workspace | fmt, Clippy `-D warnings`, 238 tests, native tests and release checks pass | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
238 passed, 0 failed

./scripts/cargo test --release -p scatto-conformance --test native_mir --locked
1 passed, 0 failed

./scripts/cargo test --release -p scatto-cli --test cli aggregate_program_builds_runs_and_prints_through_the_cli --locked
1 passed, 0 failed
```

The release compiler reports ABI `0.2.0` and is 5,556,960 bytes on this host.
This is functional evidence, not a compiler-speed benchmark.

## M2.2 Bounded generics and monomorphization

Status: verified. ADR 0011 remains provisional pending owner review.

- Implementation commit: `970fc28` (`feat: implement M2.2 bounded generics`).
- Surface: first-order type parameters on functions, structs and enums;
  complete explicit type-argument lists in type and call positions; local
  inference from expected types, argument types and constructor fields.
- Reachability: concrete roots request dense, deterministic function
  instances. Generic templates emit no native code, duplicate instance keys are
  reused and generic bodies propagate specialization requests transitively.
- Layout and MIR: nominal type arguments participate in type identity and are
  substituted before struct/enum layout, construction, field extraction,
  patterns and calls. Unresolved parameters cannot enter checked locals,
  signatures or MIR.
- Limits: 64 type parameters per declaration and 64 explicit type arguments,
  256 instances per generic definition, 32 specialization levels and 20,000
  instances per package. Failures report `E2020`, including related spans for
  the active specialization chain; recursive nominal layout still reports
  `E2007`.
- Bounds: `where` and capability bounds remain unavailable and report `E0003`.
  Generic bodies may copy, bind, pass, return, aggregate and call compatible
  generic code; numeric, equality and ordering operations require a concrete
  instantiation.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Syntax | Parser tests cover generic declarations, explicit calls/types, staged bounds and the 64-argument limit | pass |
| Inference | Explicit and inferred function calls, generic struct literals, field reads and enum constructor patterns specialize correctly | pass |
| Identity | `Box<U8>` and `Box<I8>` retain distinct nominal identities and mismatch reports `E2001` | pass |
| Monomorphization | Dense instances, duplicate-key reuse, generic-to-generic propagation, MIR calls and specialised aggregate layout are tested | pass |
| Budgets | Polymorphic recursion, per-definition, depth and package-total limits report `E2020`; the chain is present in related diagnostics | pass |
| Native path | Public `check`, `build` and `run` execute a generic struct/enum/function program that prints `42` | pass |
| Regression | Excessive layout depth reports only `E0004`; the previous `E2007` cascade is covered by the M2.1 suite | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
259 passed, 0 failed

./scripts/cargo test --release -p scatto-conformance --test native_mir --locked
1 passed, 0 failed

./scripts/cargo test --release -p scatto-cli --test cli generic_program_builds_runs_and_prints_through_the_cli --locked
1 passed, 0 failed
```

## M2.3 Interface hashes and executable cache

Status: verified. ADR 0012 remains provisional pending owner review.

- Implementation commit: `ebe8713` (`feat: implement M2.3 interface hashes and
  cache`).
- Interface identity: `scatto-interface` emits deterministic BLAKE3 hashes for
  public surfaces, all type-layout inputs, private function bodies and generic
  bodies. A body-only edit preserves the public hash; signature, layout and
  generic-body edits remain observable.
- Cache identity: the final executable key covers cache schema, compiler
  version and executable hash, ABI, edition, target, profile, VFS revision,
  all module identities, runtime archive hash, linker identity and deterministic
  SDK/toolchain environment.
- Storage: `scatto-cache` writes bounded manifests and artifacts under
  `SCATTO_HOME/cache`, or `$HOME/.scatto/cache`. Publication holds a per-key
  lock, preserves executable permissions and uses temp files, `fsync` and
  atomic rename.
- Integrity: every hit validates schema, namespace, key, length and BLAKE3.
  Missing, malformed, truncated, symlinked or tampered entries are removed and
  rebuilt. A build test corrupts a cached executable, rebuilds it and installs
  a runnable artifact.
- Reuse: a second project with identical source and toolchain identity uses the
  first project's cached executable; debug/release and runtime changes produce
  distinct keys.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Body vs signature | Public hash unchanged for body edits; signature edits change it | pass |
| Generic/layout changes | Layout and generic-body digests change independently | pass |
| Cross-project reuse | Two temporary projects share one cache and the second build reports a hit | pass |
| Corruption handling | Tampered bytes and partial entries become verified misses and are deleted | pass |
| Key separation | Compiler, ABI, target, profile, runtime, linker and source identity are committed | pass |
| Atomicity/safety | Per-key lock, validated namespace/key, temp+sync+rename publication and runnable permissions | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
267 passed, 0 failed
```

This ticket does not deserialize interfaces to skip parsing/checking unchanged
modules, and it does not cache MIR or per-module objects. M2.4 adds the session
query graph and per-file parse memos, but the M2 release go/no-go on avoiding
downstream whole-package checks remains open after M2.4.

## M2.4 Semantic database and initial LSP

Status: verified. ADR 0013 remains provisional pending owner review.

- Implementation commit: `cbed29d` (`feat: implement M2.4 semantic database and LSP`).
- Semantic database: Salsa `0.28.6` stores sorted source inputs, a BLAKE3
  workspace revision, per-file parse summaries, whole-package HIR, checked AST
  and M2.3 interface hashes. Rowan `SyntaxNode` is not stored in Salsa because
  its cursor is not `Send + Sync`.
- Incremental evidence: editing one source reuses the unchanged file's parse
  memo; the warm semantic result matches a fresh database after edits.
- Revision safety: `snapshot_at` returns a typed stale-revision error after the
  source changes; semantic snapshots join revision, HIR and checked results.
- Cancellation: the Salsa token reports `Cancelled` before a new query executes;
  queued LSP requests return `RequestCanceled`.
- Navigation: function/local hover uses checked, inferred canonical types and
  definition targets preserve cross-module source spans.
- LSP: `scatto lsp` uses `lsp-server` `0.10.0` and `lsp-types` `0.97.0` over
  stdio. It supports initialize/initialized/shutdown/exit, full and incremental
  `src/` overlays, diagnostics, hover, definition and close-time disk reload.
  Overlay positions are UTF-16; compiler spans remain normalized UTF-8 bytes.
- Process integration: a real `scatto lsp` subprocess test exercises
  Content-Length framing and clean exit without an inherited stdout lock.
- Scope: HIR resolution and type checking remain whole-package. The M2 go/no-go
  on avoiding downstream checks is still open.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Warm/clean equivalence | Salsa edit test compares diagnostics and checked-program presence with a clean database | pass |
| Partial parse invalidation | Unrelated source parse memo remains pointer-identical after an edit; edited source gets a new memo | pass |
| Revision tests | Current snapshot succeeds; stale snapshot is rejected with expected/actual revisions | pass |
| Cancellation | Pre-cancelled Salsa query and queued LSP request are rejected | pass |
| Hover/definition | Checked inferred local type is displayed; local and cross-module definition spans match source | pass |
| LSP lifecycle | In-memory initialize, initialized, didOpen, didChange, didClose, shutdown and exit succeed | pass |
| Diagnostics | Incremental edit introduces a type error and publishes one source-`scatto` diagnostic | pass |
| Overlay safety | UTF-16 edits, CRLF normalization, file-URI round trip, bounded source and no disk writes | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
282 passed, 0 failed

./scripts/cargo test --release -p scatto-conformance --test native_mir --locked
1 passed, 0 failed

./scripts/cargo test --release -p scatto-cli --test cli generic_program_builds_runs_and_prints_through_the_cli --locked
1 passed, 0 failed
```

## M2.5 checked numeric helpers and benchmark harness

Status: verified. ADR 0014 and ADR 0015 remain provisional pending owner
review.

- Implementation commits: `8259e2d` (`feat: add M2.5 benchmark harness and
  baseline`) and `9cf2cf3` (`feat: implement M2.5 checked numeric helpers`).
- Harness: `benches/scatto-bench`, a non-installed workspace crate that
  generates deterministic W0–W3 projects, isolates `SCATTO_HOME`, invokes the
  release `scatto` executable and records phase timings from the production
  build path.
- Workloads: scalar hello; 1k/10k/100k generated source checks; 1k/10k cold
  builds; 100-module DAG warm no-op, leaf edit and public-layout edit; 50
  generic declarations; adversarial `E2020`; Rust and Go hello compile/run.
- Evidence: full profile with 20 samples where applicable, three samples for
  W1-100k. Raw report, generated Markdown and reviewed baseline are under
  `benches/raw/` and `benches/baselines/aarch64-apple-darwin/full/`.
- Host and toolchains: macOS 27.3 arm64, Apple M4 Pro, 24 GiB, AC power;
  Rust 1.97.1, Go 1.26.1, Apple clang 21.0.0.
- Headline median/p95: startup 7.741/7.788 ms; W0 cold build
  108.591/118.899 ms; W0 warm-cache build 34.625/37.618 ms; 10k cold build
  151.835/166.585 ms; 100k check 169.829/170.036 ms; W2 leaf edit
  125.027/133.564 ms; W2 interface edit 73.245/83.774 ms.
- Artifacts: hello 409,120 bytes; DAG 433,136 bytes; generic 431,440 bytes;
  compiler plus runtime sidecar 15,159,152 bytes. Target budgets are not
  claimed as universal results.
- Numeric helpers: `std.num.checked_add`, `checked_sub`, `checked_mul`,
  `checked_div` and `to_i32` are compiler builtins with the exact documented
  signatures. `NumericError` and both documented result identities are fixed
  prelude types; source `Result` annotations intern to the same identities.
- Lowering: builtin calls become explicit `CheckedNumeric` MIR instructions.
  The verifier enforces argument count, `Int` operands and the exact result
  type. Cranelift writes the existing tagged aggregate layout without a new
  runtime function or ABI. Overflow, division by zero, `Int::MIN / -1` and
  `to_i32` range failures return `Err`; they do not trap.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| B0 support audit | Every declared W0–W3 case generated, checked/built/run and marked `ok`; unsupported values would remain explicit | pass |
| B1 cold/warm | Cache-cleared and cache-hit cases are labeled and measured separately | pass |
| Phases | Check, cache lookup, MIR, codegen, object write, link, publish and total are emitted from the real build | pass |
| RSS/disk/startup | `/usr/bin/time` peak RSS, executable/cache/dist/toolchain bytes and process startup are recorded | pass |
| Comparisons | Equivalent Rust/Go hello compile/run cases pass; compiler workloads are not claimed equivalent | pass |
| Reproducibility | Raw JSON, generated Markdown, schema test, deterministic generator tests and compare/report tests pass | pass |
| Numeric signatures | HIR tests cover all five builtins and exact fixed result identities; checker tests cover propagation and non-`Int` rejection | pass |
| Numeric semantics | Native cases cover success, three overflow operations, division by zero, `Int::MIN / -1`, `I32` bounds and exhaustive `NumericError` matching | pass |
| Public product path | A real CLI project invokes `checked_add`, `checked_div` and `to_i32`, then builds, runs and prints 42 | pass |

Commands and actual outcomes:

```text
./scripts/cargo build --release -p scatto-cli --bin scatto --locked
exit 0

./scripts/cargo run -p scatto-bench --offline -- run --profile full \
  --scatto target/release/scatto \
  --output benches/raw/m2.5-baseline-full.json
20 cases, all status ok

./scripts/cargo run -p scatto-bench --offline -- report \
  --input benches/raw/m2.5-baseline-full.json --format markdown \
  --output benches/raw/m2.5-baseline-full.md
exit 0

./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --offline
all workspace, integration and doc tests passed

./scripts/cargo test --release -p scatto-conformance --test native_mir --offline
1 passed, 0 failed

./scripts/cargo test --release -p scatto-cli --test cli \
  checked_numeric_program_builds_runs_and_prints_through_the_cli --offline
1 passed, 0 failed

./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --offline -- -D warnings
exit 0
```

The 100k check has only three samples, so its p95 is explicitly limited. HIR
and checking remain whole-package; edit cases are not partial-invalidation
claims. RSS excludes linker child peaks. Cache cap/eviction and a 100k native
build remain unmeasured.

## M3.1 managed heap and initial text

Status: verified. ADR 0016 remains provisional pending owner review.

- Implementation commit: `ded3f04` (`feat: implement M3.1 managed text and GC
  roots`).
- Runtime ABI: `0.3.0`. The compiler bundle emits ABI `0.3.0`, runtime
  `0.3.0` and the same `aarch64-apple-darwin` target.
- Heap: one non-moving, stop-the-world mark/sweep heap with a payload-to-header
  map, allocation list, iterative mark worklist and deterministic fatal errors.
  Object layout includes descriptor-controlled header/payload alignment; sweep
  deallocates with the recorded descriptor alignment.
- Roots: compiler-generated fixed shadow frames of `(address, descriptor)`
  entries. Relative descriptor blobs cover pointer, struct/tuple and tagged
  enum/Option/Result layouts, bounded to 128 levels. Managed parameters,
  locals, temporaries and nested aggregate fields remain rooted until function
  exit.
- Text: immutable managed `String` and `Bytes` values with length and bytes,
  UTF-8 validation at creation, content equality and no implied NUL. The public
  subset is `std.io.print`, `std.text.char_count`, `std.text.slice_bytes`,
  `std.text.from_utf8` and `std.text.to_utf8`.
- Errors: `TextError.InvalidUtf8`, `InvalidBoundary` and `OutOfRange` in stable
  order. Negative, reversed and past-end slices return `OutOfRange`; an
  interior index that is not a UTF-8 boundary returns `InvalidBoundary`.
- GC policy: initial threshold 4 MiB, collection at the threshold, next
  threshold `max(4 MiB, live_bytes * 2)` and collection before every allocation
  under `SCATTO_GC_STRESS=1`.
- Conformance: HIR and checked-AST fixtures cover String construction, all four
  `std.text` builtins, `std.io.print`, fixed result identities and an E2001
  String/Bytes mismatch. Runtime/CLI tests cover stress allocations, locals,
  nested aggregates, recursion, early returns, cycles and malformed inputs.
- Known scope limit: M3.1 has no source constructor for arbitrary invalid
  Bytes. Runtime and ABI tests exercise malformed UTF-8 and `InvalidUtf8`; a
  Scatto source program can currently observe `InvalidUtf8` only after a later
  Bytes API supplies invalid input.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Precise roots | Runtime pointer/struct/enum descriptor tests; root push/pop balance, underflow exit 70 and stress allocation tests | pass |
| Nested/aggregate roots | CLI programs keep String fields through struct/enum construction, matching and recursion under per-allocation GC | pass |
| Cycles and reclamation | Descriptor-guided cycles are marked, then reclaimed after roots are popped; zero live bytes asserted | pass |
| Threshold/stress | Live set grows the next threshold; reset returns to 4 MiB; stress mode collects before each allocation | pass |
| Object validation | Malformed root/object descriptors, non-object pointers, null roots, invalid UTF-8 and over-limit allocations fail deterministically with exit 70 | pass |
| Text semantics | Valid/invalid UTF-8, scalar counts, boundary/range slices, equality, empty values and round trip are covered by runtime and native tests | pass |
| Public product path | Release CLI builds and runs text programs under normal and GC-stress execution; release CLI suite passes 23 tests | pass |
| Regression discipline | Parser gate fixture and HIR syntax-stop test updated for M3.1 String support; stale assumptions removed rather than bypassed | pass |
| Workspace health | fmt, Clippy `-D warnings`, 315 executed tests plus 6 ignored helper children, release CLI and release native MIR all pass | pass |
| Performance smoke | Clean-revision B0/B1 quick profile: 20/20 cases `ok`; raw and generated reports retained | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked --offline
321 tests listed; 315 passed, 6 ignored helper children, 0 failed

./scripts/cargo test --release -p scatto-cli --test cli --locked --offline
23 passed, 0 failed

./scripts/cargo test --release -p scatto-conformance --test native_mir --locked --offline
1 passed, 0 failed

./scripts/cargo run -q -p scatto-bench --offline -- run --profile quick \
  --scatto target/release/scatto --output benches/raw/m3.1-quick.json
20 cases, all status ok

./scripts/cargo run -q -p scatto-bench --offline -- report \
  --input benches/raw/m3.1-quick.json --format markdown \
  --output benches/raw/m3.1-quick.md
exit 0

target/release/scatto --version --json
{"abi":"0.3.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}
```

The clean-revision quick profile is a regression smoke, not a replacement for
the full M2.5 baseline. Five samples were used except W1-100k (one sample).
Medians: startup 6.731 ms; W0 cold build 72.163 ms; W0 warm-cache build
24.975 ms; 10k check 30.215 ms; 10k cold build 114.924 ms; 100k check
207.213 ms; W2 leaf edit 80.271 ms; W2 interface edit 79.571 ms; generic run
94.299 ms. Raw JSON and generated Markdown are versioned under
`benches/raw/m3.1-quick.*`. Release artifacts are 8,149,296 bytes for the
compiler and 7,165,632 bytes for the runtime archive; these are measurements,
not target claims.

## M3.2 immutable Array/Map

Status: verified. ADR 0017 remains provisional pending owner review.

- Implementation commit: `dcf489e` (`feat: implement M3.2 immutable
  containers`).
- Type surface: built-in `Array<T>` and `Map<K,V>`, fixed prelude enum
  `IndexError` with sole variant `OutOfBounds` at tag 0, and all eight
  documented `std.array`/`std.map` builtins.
- Runtime ABI: `0.4.0`. The compiler metadata and runtime bundle share the new
  ABI identity because M3.2 adds stable container symbols and descriptor kinds.
- Persistence: `array.push` and `array.set` copy into a new object; `map.insert`
  copies entries into a new object, replacing an existing value at the original
  insertion position. Source values are unchanged.
- Bounds: negative and `>= len` array indices return `None` from `get` and
  `Err(IndexError.OutOfBounds)` from `set`.
- Map keys: closed built-in Hash capability over Bool, fixed-width integers,
  String and Bytes; Float and non-primitive keys report `E2021`. Ambiguous empty
  constructors report `E2002`; complete explicit type arguments or expected
  result/value arguments infer the concrete element/value types.
- Map representation: insertion-ordered entries plus a validated `u32`
  open-addressed index, randomized per-object seed and linear probing.
  Duplicate insertion preserves order; corrupted table/entry geometry fails
  deterministically.
- GC: object kinds Array/Map and relative descriptor kinds Array/Map. Arrays
  scan every element by concrete child layout; Maps mark String/Bytes keys and
  scan every value. Cycles, managed text elements and map keys/values are
  covered under per-allocation stress.
- Compiler path: checked types flow through HIR, explicit MIR instructions and
  verifier cases, Cranelift runtime imports, concrete managed descriptors and
  native execution. The parser now accepts Array/Map in type positions while
  `Task` and `ReadFile` remain staged.
- Known scope limit: no container equality, public Map iteration, mutable
  aliases, index/map literal syntax or structural aggregate hashing. Map updates
  rebuild the index and are O(n); array updates copy their elements.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Type and inference surface | HIR/checked fixture `m3_2_containers`; E2002 ambiguous-empty, E2021 Float-key and E2001 wrong-`IndexError` fixtures | pass |
| Persistent Array semantics | Runtime bounds/persistence tests and native CLI program asserting the original array after push/set | pass |
| Deterministic Map semantics | Runtime duplicate/replacement/insertion-order test and deterministic forced-collision probing test | pass |
| Managed container GC | Stress tests scan Array<String>, Map<Int,Int>, Map<String,String>; native CLI runs the full container program with `SCATTO_GC_STRESS=1` | pass |
| MIR and verifier | Dedicated `m3_2` tests require every new instruction and reject wrong array index/value and non-Hash Map key/value cases | pass |
| Native ABI path | Release CLI test builds, runs and matches exact output under normal and stress GC; release native MIR suite passes | pass |
| Runtime defects fixed during verification | Restored generic descriptor scanning for cycle objects, corrected test descriptor alignment, fixed Map table base-address bug and complete Map geometry validation | pass |
| Conformance discipline | Positive HIR/checked snapshots and three negative diagnostic fixtures; parser staged-gate tests updated rather than bypassed | pass |
| Workspace health | fmt, Clippy `-D warnings`, 323 executed tests plus 6 ignored helper children, 0 failed | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
exit 0

./scripts/cargo test --workspace --locked --offline
329 tests listed; 323 passed, 6 ignored helper children, 0 failed

./scripts/cargo test --release -p scatto-cli --test cli --locked --offline
24 passed, 0 failed

./scripts/cargo test --release -p scatto-conformance --test native_mir --locked --offline
1 passed, 0 failed

./scripts/cargo test -p scatto-conformance --locked
16 passed, 0 failed

./scripts/cargo run -q -p scatto-bench --offline -- run --profile quick \
  --scatto target/release/scatto --output benches/raw/m3.2-quick.json
20 cases, all status ok

./scripts/cargo run -q -p scatto-bench --offline -- report \
  --input benches/raw/m3.2-quick.json --format markdown \
  --output benches/raw/m3.2-quick.md
exit 0

target/release/scatto --version --json
{"abi":"0.4.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}
```

The quick smoke used code revision `dcf489e` with documentation edits still
uncommitted (`dcf489e-dirty`) and five samples except W1-100k (one). Medians:
startup 7.802 ms; W0 check 8.001 ms; W0 cold build 72.104 ms;
W0 warm-cache build 22.769 ms; 10k check 28.332 ms; 10k cold build 110.821 ms;
100k check 196.840 ms; W2 leaf edit 82.703 ms; W2 interface edit 88.573 ms;
generic run 94.329 ms. Raw JSON and generated Markdown are under
`benches/raw/m3.2-quick.*`. Release artifacts measure 8,196,672 bytes for the
compiler and 7,165,632 bytes for the runtime archive; these are local
measurements, not target claims. The quick profile is a regression smoke, not a
new full B0/B1 baseline.

## M3.3 closed effects and restricted permission preflight

Status: verified. ADR 0018 remains provisional pending owner review.

- Implementation commit: `75afc8f` (`feat: implement M3.3 closed effects and
  restricted permissions`).
- Effect vocabulary: the complete closed set is centralised in
  `scatto-effects`: `Console`, `Network`, `FileRead`, `FileWrite`, `Database`,
  `Process`, `Clock`, `Random`, `Env`, `Trap`, `Native`, `Task`.
- Parsing and HIR: all twelve names are accepted case-sensitively, unknown
  user-defined effects report `E0003`, duplicate entries report `E1002`, and
  declarations are canonicalized in the order above.
- Checking: calls use the callee's declared upper bound. Reachable unions feed
  `actual_effects`; recursive SCCs are finite; missing caller effects report
  `E3001`; declared but unreachable effects produce a non-blocking `E3001`
  warning. Generic instances do not duplicate the template warning.
- Manifest: optional `[permissions]` accepts exactly `network`,
  `filesystem_read`, `filesystem_write`, `env` and `process`, each as an array
  of bounded strings. Values are validated, sorted and deduplicated. Empty
  arrays request nothing. Unknown keys and malformed values are configuration
  errors.
- Restricted execution: `scatto run` is deny-by-default. `--restricted` makes
  that mode explicit; repeated `--allow network`,
  `--allow filesystem_read`, `--allow filesystem_write`, `--allow env` and
  `--allow process` add operator grants. A non-empty manifest request and an
  operator grant are both required for each reachable mapped external effect.
- Fail-closed adapters: `Database` and `Native` reachable effects report E3002
  until an audited adapter declares concrete underlying capabilities. No
  external I/O adapter is claimed in this milestone.
- Process boundary: production and test children start in the project root with
  a cleared environment. Only the non-secret `SCATTO_GC_STRESS` test hook is
  forwarded. `scatto run -- ...` forwards native arguments, but no Scatto
  source API exists to inspect them yet.
- Diagnostics: denied execution is an E3002 report before code generation,
  cache installation or process launch. A failed run never falls back to an
  older artifact.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Closed effect grammar | Parser test accepts all twelve names and rejects `Telepathy`; parse fail fixture snapshots E0003 | pass |
| Canonical declarations | HIR test resolves shuffled all-effect lists to canonical order and rejects duplicates | pass |
| Transitive/recursive contracts | Type tests and `m3_3_recursive_effect` fixture exercise declared-bound propagation and recursive violation | pass |
| Warning semantics | Unused-effect warning is non-blocking; generic instances emit no duplicate warning | pass |
| Manifest requests | Unit tests cover canonical values, empty requests, unknown keys and malformed endpoint/path/env values | pass |
| Operator consent | CLI test requires both a manifest request and `--allow` before running a reachable Network effect | pass |
| No unauthorized adapter | Database/Native have no generic class grant; external classes cannot be inferred from declarations alone | pass |
| Test isolation | `scatto test` reports E3002 for a reachable external effect without a test grant mechanism | pass |
| Argument and environment boundary | `run -- ...` forwards native arguments; child environment is cleared except documented GC stress | pass |
| Regression suite | Workspace fmt/Clippy/tests, release CLI, native MIR and quick benchmark smoke remain green | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
exit 0

./scripts/cargo test --workspace --locked --offline
349 tests listed; 343 passed, 6 ignored helper children, 0 failed

./scripts/cargo test --release -p scatto-cli --test cli --locked --offline
28 passed, 0 failed

./scripts/cargo test --release -p scatto-conformance --test native_mir --locked --offline
1 passed, 0 failed

./scripts/cargo run -q -p scatto-bench --offline -- run --profile quick \
  --scatto target/release/scatto --output benches/raw/m3.3-quick.json
20 cases, all status ok

./scripts/cargo run -q -p scatto-bench --offline -- report \
  --input benches/raw/m3.3-quick.json --format markdown \
  --output benches/raw/m3.3-quick.md
exit 0

target/release/scatto --version --json
{"abi":"0.4.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}
```

The quick smoke used revision `cb4d203-dirty` with five samples except
W1-100k (one). Medians: startup 7.788 ms; W0 check 7.947 ms; W0 cold build
82.390 ms; W0 warm-cache build 26.005 ms; 10k check 28.856 ms; 10k cold build
111.939 ms; 100k check 194.799 ms; W2 leaf edit 86.527 ms; W2 interface edit
86.210 ms; generic run 96.894 ms. Raw JSON and Markdown are versioned under
`benches/raw/m3.3-quick.*`. Release artifacts measure 8,324,368 bytes for the
compiler and 7,165,632 bytes for the runtime archive. These are local
measurements and a regression smoke, not a new B0/B1 baseline or a target
claim.

## Known gaps

- ADR 0001 is provisional and requires owner review before the 0.1 release.
- ADR 0002 is provisional and requires owner review before the 0.1 release.
- ADR 0003 is provisional and requires owner review before the 0.1 release.
- ADR 0004 is provisional and requires owner review before the 0.1 release.
- ADR 0005 is provisional and requires owner review before the 0.1 release.
- ADR 0006 is provisional and requires owner review before the 0.1 release.
- ADR 0007 is provisional and requires owner review before the 0.1 release.
- ADR 0008 is provisional and requires owner review before the 0.1 release.
- ADR 0009 is provisional and requires owner review before the 0.1 release.
- ADR 0010 is provisional and requires owner review before the M2 release is
  called stable.
- ADR 0011 is provisional and requires owner review before the M2 release is
  called stable.
- ADR 0012 is provisional and requires owner review before the M2 release is
  called stable.
- ADR 0013 is provisional and requires owner review before the M2 release is
  called stable.
- ADR 0014 is provisional and requires owner review before benchmark
  regression gates or extension commands are called stable.
- ADR 0015 is provisional and requires owner review before the numeric helpers
  or fixed `NumericError` representation are called stable.
- ADR 0016 is provisional and requires owner review before the managed heap,
  root descriptor ABI, String/Bytes representation or text ABI are called
  stable.
- ADR 0017 is provisional and requires owner review before the container ABI,
  fixed `IndexError`, Hash-key policy or Map representation are called stable.
- The `std` value in version metadata remains a contract identifier. Implemented
  source APIs are `std.io.print`/`print_int`, the testing-only `std.test`
  assertions, the five `std.num` helpers, the four initial `std.text` helpers
  and the eight documented `std.array`/`std.map` functions.
- The public project subset is current-directory-only and has no package
  resolution, lockfile, network, build script or application arguments.
- Test executables are rebuilt individually without caching, as selected by
  ADR 0009 for the first isolated runner.
- The formatter intentionally does not reflow or choose new structural line
  breaks.
- Native build support is currently `aarch64-apple-darwin` with a system
  linker/Command Line Tools. Other hosts fail with an explicit unsupported
  target or linker error rather than producing an artifact.
- M0.2 timings use an unoptimized test harness and do not measure a release
  compiler.
- VFS symlink rejection prevents traversal in a stable tree but is not claimed
  as race-free OS sandboxing.
- Human diagnostics currently show byte ranges, not source excerpts or
  line/column labels.
- A production `run` child terminated by a signal has no numeric exit code and
  is currently reported as internal failure 70; signal propagation is not
  specified. A test child with no numeric exit code is a test failure.
- M2.2 generic bounds, generic methods, defaults, variance, specialization,
  higher-kinded types and runtime generic descriptors remain unavailable.
- The M2.2 instance key is session-local. M2.3 hashes and caches final
  executables but does not yet deserialize interfaces or reuse checked modules.
- The executable cache has no LRU eviction, soft-limit accounting or
  `cache stats/prune/limit` commands yet.
- Salsa memoizes per-file parsing and the whole-package semantic queries, but
  any source edit still invalidates HIR and type checking for every module.
  Function-level invalidation, interface deserialization, MIR/object query
  reuse and separate compilation remain future work.
- The initial LSP is single-root and supports only `src/`. It has no
  completion, references, rename, code actions, formatting, semantic tokens,
  pull diagnostics or preemption of an already-running check.
- The semantic database and LSP overlays are session-local; there is no
  persistent query cache.
- M3.2 manages String, Bytes, Array and Map objects. Native retained handles,
  tasks, managed task frames and concurrent collection remain gated.
- M3.1 keeps roots live until function exit; liveness-based early clearing is a
  later optimization and is not claimed.
- M3.1 has no source-level invalid-Bytes constructor. `TextError.InvalidUtf8`
  is implemented and tested at the runtime ABI boundary but cannot yet be
  produced by a Scatto source program.
- The heap is single-threaded by contract. The runtime mutex prevents concurrent
  Rust calls from corrupting state, but shared managed objects and thread-safe
  collection are not provided.
- Array/Map equality, a public Map iteration API, array index syntax, array/map
  literals, mutable aliases and structural hashing of aggregate keys remain
  unavailable.
- Map insertion order is preserved internally but has no public iterator yet.
  `map.insert` copies every entry and rebuilds the index, so updates are O(n).
- Container allocation obeys the 64 MiB managed-object limit; oversized lengths
  and capacities fail deterministically rather than wrapping or truncating.
- M3.3 permission enforcement is class-level preflight. The retained manifest
  resource strings are not matched against canonical filesystem paths, network
  endpoints, redirects, process arguments or environment variables until the
  trusted M3.5 adapters exist.
- `scatto test` has no operator-grant flag; tests with reachable external
  effects are denied under the default policy.
- `Database` and `Native` fail closed because no audited restricted adapter
  mapping exists. `Clock`, `Random`, `Trap` and `Task` are effects but have no
  source API or host permission key in this milestone.
- Environment requests are parsed but not applied. Child processes inherit no
  ambient environment except `SCATTO_GC_STRESS`, and `std.env` remains staged.
- M3.3 is not an OS sandbox. It does not isolate native code, syscalls, file
  descriptors, credentials or network traffic; X4.1 and a verified backend are
  required before any isolation claim.

### M3.4 Affine resources and scoped cleanup

Implementation commit: `1bc7db5` (`feat: implement M3.4 affine file
resources`). Implementation is governed by provisional ADR 0019 and is
verified as of 2026-11-27. Runtime ABI advances to `0.5.0`.

The implemented language surface is `using name = expression` for direct
`ReadFile`, affine `Result<ReadFile, FsError>` at local/function boundaries,
and exactly three `std.fs` builtins:

```text
std.fs.open(path: String) -> Result<ReadFile, FsError> effects [FileRead]
std.fs.read_chunk(file: ReadFile, max_bytes: Int) -> Result<Bytes, FsError> effects [FileRead]
std.fs.close_read(file: ReadFile) -> Unit effects [FileRead]
```

The checker tracks `Uninitialized`, `Available` and `Consumed` ownership per
local. It enforces affine moves, per-branch joins, exhaustive resource-payload
matches, loop invariance for outer resources and discharge at return,
`break`, `continue`, lexical exit and the `?` error edge. `using` resources may
be borrowed only by `read_chunk`; moving, returning or explicitly consuming one
is E4003.

The runtime stores `std::fs::File` values behind a mutex in a 4,096-slot table.
Handles carry a nonzero generation, so stale reads fail with `FsError.IO` and
stale closes are no-ops. `open` returns generated result storage at the ABI
offsets; `read_chunk` rejects negative/oversized limits before allocation and
returns empty `Bytes` at EOF. `FsError` tags are NotFound, Denied, Limit,
InvalidPath and IO in declaration order. Close is best-effort; traps cannot
guarantee cleanup.

MIR has an explicit `ResourceClose`. The lowerer emits reverse-order cleanup
before normal block exit, return, `break`, `continue` and `?` error
propagation. Cranelift imports the three ABI symbols and uses the checked
aggregate result layout.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Parser/HIR surface | `using` syntax, `ReadFile`/`FsError` types, resource placement limits | pass |
| Affine diagnostics | Type tests cover E4001, E4002, E4003, branch joins, loops, wildcard payload and `?` cleanup | pass |
| Move/close on all paths | MIR tests inspect return, break, continue, reverse order and error-edge closes | pass |
| Native ABI | Runtime tests cover read, EOF, stale generations, close, path errors, limits and handle accounting | pass |
| Permission gate | Native CLI test covers missing grant, missing manifest request and granted execution | pass |
| Resource stress | Native CLI opens/closes 4,100 handles under `SCATTO_GC_STRESS=1`; stale artifact protection remains green | pass |

Commands and actual outcomes:

```text
./scripts/cargo test -p scatto-types --test m3_4 --locked
11 passed, 0 failed

./scripts/cargo test -p scatto-mir --test mir --locked
18 passed, 0 failed

./scripts/cargo test -p scatto-runtime --lib --locked
26 passed, 0 failed, 6 ignored (spawned fatal-child regressions)

./scripts/cargo test -p scatto-cli --test cli --locked
29 passed, 0 failed

./scripts/cargo test --workspace --all-targets --locked
exit 0; every suite green

./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

target/debug/scatto --version --json
{"abi":"0.5.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}
```

Limitations:

- M3.4 alone had no path allowlist enforcement. M3.5 now applies canonical
  manifest roots, but descriptor-relative TOCTOU resistance remains X4.1 work.
- M3.4 exposed only the `ReadFile` streaming API. M3.5 adds bounded
  `std.fs.read`; atomic write, `std.path`, environment, clock, random and JSON
  are still staged.
- The resource table is process-wide and mutex-protected. Resources cannot be
  shared with workers, stored in aggregates, used as generic arguments or
  captured by closures.
- There is no user-written borrow syntax. Only trusted builtin metadata can
  borrow a resource, currently `std.fs.read_chunk`.
- Ordinary resource locals require an explicit consuming operation; they are
  never closed implicitly. Only `using` bindings receive cleanup.
- Close is infallible at the language boundary and best-effort. A trap or
  process termination can leave external state unrecovered.
- M3.4 is not an OS sandbox and makes no filesystem-isolation claim.

## M3.5 Canonical filesystem, clock, environment, random and JSON adapters

Status: in progress. Implementation commits: `197e4ff`
(`feat: add canonical roots and bounded file reads`) and `e8cfd73`
(`feat: add restricted atomic writes`), plus `1e2aace`
(`feat: add monotonic and wall clock intrinsics`) and `387f567`
(`feat: add restricted environment lookup`), plus `230c5ef`
(`feat: add secure random bytes`) and `4783958`
(`feat: add bounded JSON standard library adapter`), plus `544bd95`
(`feat: add W4 managed data JSON benchmark`) and `180f918`
(`feat: add bounded process arguments`).

ADR 0020 implements the runner-to-runtime read-root handoff. `scatto run`
canonicalizes `filesystem_read` manifest values and passes them through bounded
indexed internal variables only when the manifest requests and the operator
grants the capability. The runtime resolves `.`, `..` and symlinks before
comparison. File roots permit one exact file, directory roots permit canonical
descendants, missing policy and outside targets fail with `FsError.Denied`, and
missing paths inside an allowed root return `FsError.NotFound`.

ADR 0021 adds `std.fs.read(path, max_bytes)` and runtime ABI `0.6.0`. The
adapter rejects negative and over-64-MiB limits before opening or allocating,
shares the ADR 0020 path policy, reads at most the requested prefix and returns
managed `Bytes` through the existing 16-byte `Result` layout. It creates no
resource handle. `std.fs.open` and `std.fs.read` cannot diverge on roots.

ADR 0022 adds `std.fs.write_atomic(path, data)` and runtime ABI `0.7.0`.
`scatto run` supplies separate canonical directory roots for
`filesystem_write`. The runtime canonicalizes the destination parent, requires
it below a root, rejects a final symlink or non-file, writes a uniquely named
temporary file in the same directory, preserves the existing file's permission
bits and renames over the destination. Failure removes the temporary file.
Atomic replacement does not claim crash durability or serialize concurrent
writers. The adapter uses the normal 8-byte `Result<Unit, FsError>` layout.

The same change fixes a checker defect exposed by `Result<Unit, FsError>`:
`Unit` was not treated as single-valued during match coverage, so `Ok(_)` was
incorrectly reported as non-exhaustive. A dedicated regression test now covers
the case.

ADR 0023 adds `std.time.monotonic_ms` and `std.time.unix_ms` and runtime ABI
`0.8.0`. Monotonic time is measured from an opaque process-local `Instant`
origin initialized on first call. Unix time is signed milliseconds from the
epoch, including pre-epoch values. Both require `Clock`; the closed manifest
capability set has no clock token. Deterministic clock injection remains
testkit work.

ADR 0024 adds `std.env.get(name)` and runtime ABI `0.9.0`. `scatto run`
validates `[permissions] env` names, then copies only present values into the
bounded internal `SCATTO_ENV_ACCESS_*` channel after the operator grant. The
runtime performs exact name matching and returns `Ok(Some(value))`,
`Ok(None)` or `Err(EnvError.Denied)` without exposing the cleared child
environment. Non-UTF-8 authorized values fail before launch. Malformed or
absent policy denies all lookups. `EnvError` is a fixed prelude type with the
sole variant `Denied`.

ADR 0027 adds `std.random.secure_bytes(n)` and runtime ABI `0.10.0`.
`RandomError` is a fixed prelude type with `Limit` and `Unavailable`. A
negative length or one above the existing 64 MiB managed-allocation limit
returns `Limit` before allocation. Successful bytes come from the operating
system CSPRNG through pinned `getrandom` 0.4.3; source failure returns
`Unavailable` and never exposes a fallback, partial or truncated value. Zero
length returns managed empty `Bytes` without calling the host source. The
native CLI fixture exercises success and the closed limit path under GC stress;
forced source failure is covered at the runtime boundary.

ADR 0028 adds `std.json.parse`, `stringify`, `field`, `as_string` and `as_int`
and runtime ABI `0.11.0`. `Value` is an opaque 16-byte managed value backed by
one immutable flat document. `JsonError` is a 16-byte enum with six variants,
each carrying a managed RFC 6901 path. The parser preserves number tokens,
rejects duplicate decoded keys and enforces 64 MiB input/document, 128
container, 1,000,000-node and 1 MiB path bounds. `stringify` preserves object
insertion order and escapes control characters. The five calls are pure.

ADR 0029 adds `std.env.args()` and runtime ABI `0.12.0`. The manifest boolean
`[permissions] args = true` requests process arguments independently from
environment names, while the operator still grants `env`. The runtime returns
the UTF-8 arguments after the executable path as a managed `Array<String>`,
preserving order and empty values. Counts above 4,096, combined payloads above
64 MiB and non-UTF-8 arguments fail closed with exit code `70`. The internal
`SCATTO_ENV_ARGS_ALLOWED` marker is set only after request and grant, is never
visible through `std.env.get`, and direct execution denies arguments.

W4 adds the `w4-data-run` and `w4-gc-stress-run` benchmark cases. The generated
program builds 256 managed-string records, checks persistent array access,
managed-map insertion/lookup, Unicode-aware text length and 16,384 JSON
parse/field/stringify rounds. The independent expected stdout is `33856`, `5`
and `1146880`. A full-profile baseline from clean revision `544bd95` used 20
samples per case: normal execution measured 28.429/30.390 ms median/p95 and
GC stress measured 455.597/464.165 ms, with all 40 samples correct. The
executable is 491,984 bytes. Raw and reviewed evidence is under
`benches/raw/m3.5-w4-baseline-full.*` and
`benches/baselines/aarch64-apple-darwin/full/m3.5-w4-baseline.*`.

The full B0/B1 baseline at clean revision `e399b55` reports 22/22 cases `ok`
on the M4 Pro reference host. The Rust/Go comparison keys now hash the logical
source path rather than the temporary run directory. A second clean full run
matched all 22 cases; its median delta was +0.10%, with a -4.27% to +24.06%
range and `w0-build-warm` as the observed outlier. Against the historical M2.5
baseline, all 16 common Scatto cases compare; the four Rust/Go pairs remain
intentionally `incomparable` because the stored M2.5 fingerprint predates the
fix and is not rewritten. Reviewed evidence is under
`benches/baselines/aarch64-apple-darwin/full/m3.5-full-baseline.*`; comparison
outputs are `benches/raw/m3.5-self-compare.json` and
`benches/raw/m3.5-vs-m2.5-compare.json`.

`std.path` is not implemented because the normative documents name the module
but provide no signatures, separator/normalization policy or error variants.
This is recorded as G019 rather than filled with invented API.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Canonical path policy | Runner/runtime/CLI tests cover file and directory roots, traversal, symlink escape, missing policy and outside targets | pass |
| Read surface | HIR/type tests cover signature, `FileRead`, wrong type, wrong arity and missing effect | pass |
| Write surface | HIR/type/runtime tests cover `FileWrite`, directory roots, wrong data/arity, unit result and final symlink denial | pass |
| Verified lowering | Explicit `FsRead`/`FsWriteAtomic` MIR instructions validate operand/result types and are imported by Cranelift | pass |
| Bounds and allocation | Runtime tests cover content, zero limit, negative/oversized limit and managed `Bytes` allocation | pass |
| Match coverage | `Result<Unit, FsError>` with wildcard payload patterns is exhaustive | pass |
| Clock surface | HIR/type tests cover zero-argument signatures, `Clock` and missing-effect rejection; native CLI prints monotonic ordering and wall validity | pass |
| Environment surface | HIR/type/MIR tests cover the exact signature, `Env`, result variants, wrong name type, wrong arity and missing effect | pass |
| Environment policy | Runner/runtime tests cover request+grant gating, exact names, absent value, empty value, denied lookup, malformed policy, non-UTF-8 launch rejection and the reserved `SCATTO_` namespace | pass |
| Environment rooting | Runtime layout/GC tests and a GC-stressed native CLI program preserve the returned managed `String` | pass |
| Arguments surface | HIR/type/MIR tests cover the zero-argument signature, `Env`, `Array<String>` result and missing-effect rejection | pass |
| Arguments policy | Manifest and CLI tests require `args = true`, reject name-only authority and require the `env` operator grant; the internal marker is not readable by `env.get` | pass |
| Arguments rooting | Runtime tests construct ordered Unicode/empty arguments under GC stress; non-UTF-8, missing authorization and count-limit children exit `70` | pass |
| Random surface | HIR/type/MIR tests cover the exact signature, `Random`, closed error variants, wrong length type, wrong arity and missing effect | pass |
| Secure randomness | Runtime tests cover zero and positive length, negative/oversized limits, source failure and managed `Bytes` under GC stress | pass |
| Native random | CLI fixture exercises `Ok` and `Limit` through the public executable; forced `Unavailable` is covered by the runtime test | pass |
| JSON surface | HIR/type tests cover all five signatures, pure effects, wrong argument types and arity, and exhaustive `JsonError` matching | pass |
| JSON parser | Runtime tests cover every tag, Unicode escapes and surrogate pairs, malformed syntax, duplicate keys, number-token preservation, depth, node, document, path and control-character bounds; a 4,096-case deterministic byte-fuzz smoke checks panic safety and an oversized error path returns bounded `Limit` | pass |
| JSON access and serializer | Runtime tests cover field lookup, missing/wrong-type paths, string copies, exact integer conversion, range errors, insertion order and compact escaping | pass |
| JSON layout and roots | MIR layout tests assert 16-byte `Value`/`JsonError` ABI; GC-stress runtime and nested root tests preserve the flat document | pass |
| JSON verification | MIR verifier rejection tests cover every JSON instruction operand/result contract; Cranelift imports all five runtime symbols | pass |
| Native JSON | CLI fixture parses, reads, reports a syntax path and serializes through the public executable in normal and GC-stress modes | pass |
| W4 generation | Deterministic workload hash and independent stdout oracle are unit-tested; the generated program uses real Array/Map/text/JSON operations | pass |
| W4 execution | Full-profile normal and GC-stress cases returned exit 0, identical expected stdout and matching output hashes for all 40 samples | pass |
| W4 baseline | Reviewed JSON and generated Markdown preserve the actual host, revision, toolchains, samples, RSS, binary bytes and warnings; self-comparison reports both pairs `ok` at 0.0% delta | pass |
| Comparison keys | Unit regression proves Rust/Go workload hashes are stable across different temporary run directories; two clean full runs match all 22 cases | pass |
| Full baseline | Clean revision `e399b55` records 22 `ok` cases, raw samples, host/toolchains, RSS, binary sizes and a generated Markdown copy; M2.5 comparison reports all 16 common Scatto cases `ok` and the four pre-fix comparison keys `incomparable` | pass |
| Harness bootstrap | Runtime staticlib rebuild tracks every runtime Rust source and links pinned `getrandom` in the isolated benchmark workspace | pass |
| Native execution | CLI reads/writes allowed files, applies a short read limit and denies paths outside roots | pass |
| ABI consistency | Version JSON reports `0.12.0`; conformance and workspace suites remain green | pass |

Commands and actual outcomes:

```text
./scripts/cargo test -p scatto-runtime --lib --offline
45 passed, 0 failed, 9 ignored (spawned fatal-child regressions)

./scripts/cargo test -p scatto-types --test m3_5 --offline
21 passed, 0 failed

./scripts/cargo test -p scatto-mir --test mir --offline
23 passed, 0 failed

./scripts/cargo test -p scatto-mir --test layout --offline
4 passed, 0 failed

./scripts/cargo test -p scatto-hir --test resolution --offline
34 passed, 0 failed

./scripts/cargo test -p scatto-cli --test cli native_whole_file_reads_are_bounded_and_enforce_manifest_roots --locked -- --nocapture
1 passed, 0 failed

./scripts/cargo test -p scatto-cli --test cli native_atomic_write_replaces_a_file_under_write_roots --locked -- --nocapture
1 passed, 0 failed

./scripts/cargo test -p scatto-build --lib write_roots --locked
1 passed, 0 failed

./scripts/cargo test -p scatto-cli --test cli native_environment_lookup_is_exactly_allowlisted --locked -- --nocapture
1 passed, 0 failed

./scripts/cargo test -p scatto-cli --test cli non_utf8_authorized_environment_value_fails_before_launch --locked -- --nocapture
1 passed, 0 failed

./scripts/cargo test -p scatto-cli --test cli native_secure_random_returns_managed_bytes_and_closed_limits --locked --offline -- --nocapture
1 passed, 0 failed

./scripts/cargo test -p scatto-cli --test cli --offline
48 passed, 0 failed

./scripts/cargo test -p scatto-cli --test cli native_environment_args_are_ordered_and_do_not_expose_the_internal_marker --locked --offline -- --nocapture
1 passed, 0 failed

./scripts/cargo test -p scatto-cli --test cli environment_names_do_not_authorize_arguments --locked --offline -- --nocapture
1 passed, 0 failed

./scripts/cargo run -q -p scatto-bench --offline -- run --profile full \
  --scatto target/release/scatto --case w4-data-run --case w4-gc-stress-run \
  --output benches/raw/m3.5-w4-baseline-full.json
2 cases, 40 samples, all status ok and correct

./scripts/cargo run -q -p scatto-bench --offline -- report \
  --input benches/raw/m3.5-w4-baseline-full.json --format markdown \
  --output benches/raw/m3.5-w4-baseline-full.md
exit 0; generated Markdown matches the reviewed baseline copy

./scripts/cargo run -q -p scatto-bench --offline -- compare \
  --baseline benches/baselines/aarch64-apple-darwin/full/m3.5-w4-baseline.json \
  --candidate benches/raw/m3.5-w4-baseline-full.json
status ok; both median deltas 0.0%

./scripts/cargo test -q -p scatto-bench --offline
7 passed, 0 failed; includes cross-directory comparison fingerprint regression

./scripts/cargo run -q -p scatto-bench --offline -- run --profile full \
  --scatto target/release/scatto \
  --output benches/raw/m3.5-full-baseline.json
22 cases, all status ok; report revision `e399b55`

./scripts/cargo run -q -p scatto-bench --offline -- compare \
  --baseline /tmp/scatto-m3.5-full-baseline.json \
  --candidate /tmp/scatto-m3.5-full-confirm.json
status ok; 22 of 22 pairs matched

./scripts/cargo run -q -p scatto-bench --offline -- compare \
  --baseline benches/baselines/aarch64-apple-darwin/full/m2.5-baseline.json \
  --candidate /tmp/scatto-m3.5-full-baseline.json
status incomplete; 16 Scatto pairs ok, four historical Rust/Go keys incomparable

./scripts/cargo test --workspace --all-targets --locked --offline
exit 0; all workspace suites green

./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
exit 0

target/debug/scatto --version --json
{"abi":"0.12.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}
```

Limitations:

- The canonical check/open sequence still has a residual TOCTOU window. This is
  not descriptor-relative enforcement and not an OS sandbox.
- Atomic write has a residual canonical-parent/rename TOCTOU window, provides
  atomic directory-entry replacement rather than durability, and uses
  last-rename-wins semantics for concurrent writers.
- `std.fs.read` returns the requested prefix; it does not report whether more
  bytes remain. Streaming callers continue to use `open`/`read_chunk`.
- `scatto test` has no operator-grant surface, so filesystem access in tests
  remains denied.
- Write roots are directories only; an exact pre-existing output file is not a
  root.
- `std.path` is blocked on missing normative signatures (G019).
- `std.env.args` excludes the executable path, rejects non-UTF-8 arguments and
  uses fixed 4,096-argument/64-MiB bounds; it has no lossy conversion or partial
  result.
- Deterministic clock injection and the broader testkit remain open.
- `std.random.secure_bytes` copies the native fill buffer into managed `Bytes`;
  peak transient memory can approach twice the requested size, bounded by the
  64 MiB allocation limit.
- At this milestone JSON `Value` was opaque at the source boundary. Later
  X3.13 slices add object access, construction and generic typed decoding.
- W4 currently measures nested managed roots and allocation stress, not
  reference-cycle construction, because the source language cannot create a
  cycle. GC-stress timing is not a normal throughput comparison.
- The `std.cli`/testkit subset is blocked by G025 because neither concrete
  public signatures nor a deterministic adapter configuration contract exist.

## M3.6 Package resolution and cache limits

Status: verified against provisional ADR 0030.

- Implementation commit: `f0c9d19` (`feat: add local package resolution and
  cache limits`).
- New `scatto-package` crate: strict package IDs/default aliases, exact/caret
  requirements, schema-v1 local registry, one-version bounded backtracking,
  canonical schema-v1 lock and verified gzip-tar source archives.
- Manifest/build integration: optional `[dependencies]` and library kind;
  check/build consume only a matching lock plus installed package trees and
  never fetch or write the lock. Dependency `src/x.sctt` is presented as
  `src/<alias>/x.sctt`.
- CLI: `add`, `remove`, `update`, `fetch`, `cache stats [--json]`, `cache
  limit` and `cache prune [--dry-run]`; check/build accept `--offline` and
  `--locked`.
- Archive safety: SHA-256 before extraction; regular files/directories only;
  executable bits, traversal, backslash, links/devices, duplicate and
  case-colliding paths and size/count overruns rejected.
- Cache safety: schema-v1 archive/tree manifests, BLAKE3 tree verification,
  explicit access sidecars, 512 MiB default soft limit, LRU pruning and active
  key-lock skipping.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Deterministic resolution | Highest exact/caret match and backtracking to an older compatible candidate | pass |
| One version per package | Conflicting selected versions fail with a dependency conflict | pass |
| Canonical lock | Sorted TOML round trip is byte-stable; stale and unreachable entries are rejected | pass |
| Offline build/check | A locked but unfetched project exits 3 before codegen; fetch is explicit | pass |
| Real dependency execution | Local package import builds and prints `42\n` through the native CLI | pass |
| Archive integrity | SHA-256 mismatch fails before publication; extracted tree tampering is removed and reported | pass |
| Archive safety | Traversal, symlink, executable mode and case collision fixtures fail closed | pass |
| Cache limits | LRU prune uses recorded access, dry-run preserves files, active entries are skipped | pass |
| CLI surface | 50 integration tests include package and cache workflows | pass |
| Workspace | fmt, Clippy `-D warnings`, all-target workspace tests and conformance pass | pass |

Commands and actual outcomes:

```text
./scripts/cargo test -p scatto-package --lib
14 passed, 0 failed

./scripts/cargo test -p scatto-cache --lib
5 passed, 0 failed

./scripts/cargo test -q -p scatto-cli --test cli
50 passed, 0 failed

./scripts/cargo test --workspace --all-targets --locked --offline
exit 0; all workspace suites green

./scripts/cargo test -q -p scatto-conformance --locked --offline
exit 0; 17 tests across conformance suites

./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
exit 0

./scripts/cargo build --release -p scatto-cli --bin scatto --locked --offline
exit 0; 6.55 s warm local release build

target/release/scatto cache stats --json
{"categories":{},"entry_count":0,"limit_bytes":536870912,"over_limit":false,"schema":1,"total_bytes":0}
```

Limitations:

- The registry is local and unsigned; remote registry protocol, signatures,
  yanks and advisories remain OPEN.
- One package version and one default module alias are allowed per graph.
  Aliased module roots, workspace/path dependencies and optional features are
  not implemented.
- Dependency code participates in the existing package-wide HIR/checking
  model. Separate package interfaces and partial checking remain future work.
- `scatto lsp` currently exposes project-local source overlays only; package
  module navigation and diagnostics are not yet wired into the editor server.
- Package tree manifests and the executable cache are not authenticated
  against a principal able to rewrite the whole local cache/registry.
- M3.5 `std.path` and the CLI/testkit contracts remain blocked; M3.6 does not
  claim those APIs.

## X0.1 Read-only doctor

Status: verified against provisional ADR 0025.

- Implementation slice: read-only `scatto doctor [--json] [--verbose]`.
- Schema: version 1 with stable check order `compiler.identity`,
  `toolchain.runtime`, `toolchain.linker`, `toolchain.sdk`, `state.cache` and
  `project.manifest`.
- Local evidence: compiler identity, bounded runtime-archive BLAKE3 identity,
  linker resolution without executing `CC`, bounded cache-category inspection
  without following symlinks and optional current-directory project validation.
- Safety: no network access, project execution, package-manager invocation,
  cache creation or automatic repair.
- Limits: SDK probing is explicitly `unsupported`; cache writability cannot be
  proven without mutation; ADR 0025 awaits owner review.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Stable machine output | Two consecutive JSON runs are byte-identical and preserve schema/check order | pass |
| Healthy project | Manifest and entry source validate without mutating the empty cache | pass |
| Missing linker | Configured absent `CC` produces check `toolchain.linker=error`, overall `error`, exit 1 | pass |
| Missing cache root | `state.cache=warning`, overall `warning`, exit 0 and no directory created | pass |
| Invalid cache root | Non-directory cache root produces `state.cache=error`, exit 1 | pass |
| SDK honesty | `toolchain.sdk=unsupported` and does not change overall status | pass |
| Outside project | Missing `scatto.toml` reports `project.manifest=not_run`, exit 0 | pass |
| Human output | `--verbose` includes evidence without writing stderr | pass |
| CLI validation | Unknown doctor flag exits 2 through the existing CLI contract | pass |
| Workspace | fmt, Clippy with `-D warnings` and all-target tests pass | pass |

Commands and actual outcomes:

```text
./scripts/cargo test -p scatto-cli --test cli doctor --locked
6 passed, 0 failed

./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked
exit 0
```

## X0.2 CLI command discovery

Status: verified against provisional ADR 0026.

- Implementation slice: `scatto cli search QUERY [--json] [--limit N]`.
- Registry: the same built Clap tree used to parse the executable; visible
  command summaries, usage and all non-hidden arguments are inspected directly.
- Static catalog: task keywords, English/Italian aliases and worst-case
  side-effect classes only; it does not duplicate names, flags or value names.
- Completeness: a unit test enumerates every visible leaf command and fails when
  the catalog omits one.
- Output: schema version 1 at
  `schemas/extensions/cli-search.schema.json`, validated against real JSON.
- Bounds: 4096 UTF-8 query bytes, limit 1-50 with default 10, stable
  deterministic order and `no_match` with exit 0.
- Safety: no model, network, project execution, shell interpretation or index
  write; human output does not echo the query.
- Limits: X0.2 covers CLI commands only; docs/API/recipe/symbol scopes and the
  broader search flags remain gated by X2.1.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Live registry | JSON lists `cli.run` with actual `--restricted`, `--allow CAPABILITY` and `--help` metadata | pass |
| Registry completeness | Every visible leaf in the built Clap tree has catalog metadata | pass |
| Schema | Real search JSON validates against the checked-in schema v1 | pass |
| Deterministic output | Two equal queries produce byte-identical JSON | pass |
| English ranking | `run only affected tests` ranks `cli.test` first | pass |
| Italian aliases | `diagnostica la toolchain` ranks `cli.doctor` first | pass |
| No match | Unknown terms return `no_match`, an empty result list and exit 0 | pass |
| Limits | `--limit` accepts 1-50; zero, 51 and non-numeric values exit 2 | pass |
| Query bounds | 4096 bytes accepted; 4097 bytes exit 2 without stdout | pass |
| Usage errors | Missing query and unknown flags exit 2 | pass |
| Read-only behavior | Search performs no command execution, network or index write | pass |
| Workspace | fmt, Clippy with `-D warnings` and all-target tests pass | pass |

Commands and actual outcomes:

```text
./scripts/cargo test -p scatto-cli --lib discovery --locked
3 passed, 0 failed

./scripts/cargo test -p scatto-cli --test cli cli_search --locked
3 passed, 0 failed

./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked
exit 0; CLI library 9, CLI integration 44, runtime 33 plus 6 ignored
```

## X2.2 Diagnostic code explanations

Status: implemented and verified against provisional ADR 0069.

- Implementation slice: read-only `scatto explain CODE [--json]`.
- Registry: one macro declaration in `scatto-diagnostics` generates the
  exhaustive code enum, exact code lookup and the 47-entry condition/repair
  registry. A test parses `docs/02-types-and-checks.md` and requires exact order
  and text equality.
- Contract: `CODE` is exactly five ASCII bytes, uppercase `E` plus four digits.
  Schema-v1 JSON contains only `schema_version`, `code`, `condition` and
  `expected_repair`; human output is written to stdout.
- Errors: malformed or unknown codes, missing codes and invalid flags exit 2 on
  stderr with no JSON. A missing registry entry after lookup is an internal
  error.
- Safety: no project open/check, source execution, network access, report read,
  index build or filesystem write. Output is deterministic.
- Limits: symbol explanations and `--last` saved-report lookup remain deferred
  because their source and staleness contracts are outside this slice.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Authoritative registry | All 47 runtime entries exactly match the normative table | pass |
| Positive CLI | Human `E0001` and JSON `E6003` contain the documented metadata | pass |
| Schema | Real JSON validates against `schemas/extensions/explain.schema.json`; an extra property is rejected | pass |
| Determinism | Two equal JSON invocations are byte-identical | pass |
| Bounded input | Five-byte canonical code accepted; lowercase, short, long, non-ASCII and wrong-prefix forms exit 2 | pass |
| Unknown code | `E9999` exits 2 with stderr and empty stdout | pass |
| Read-only | An empty working directory remains empty and no project is required | pass |
| Discovery | The live command catalog includes `explain` with `read_only` effects | pass |
| Workspace | fmt, Clippy with `-D warnings` and all-target tests pass | pass |

Commands and actual outcomes:

```text
cargo test -p scatto-diagnostics --locked
7 passed, 0 failed

cargo test -p scatto-cli --test cli explain --locked
3 passed, 0 failed

cargo test -p scatto-cli --lib discovery --locked
3 passed, 0 failed

cargo test -p scatto-cli --test cli command_schema --locked
2 passed, 0 failed

cargo fmt --all -- --check
exit 0

cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

cargo test --workspace --all-targets --locked
exit 0; CLI library 13, CLI integration 87, all workspace targets passed
```

## X2.2 Agent workflow guide

Status: implemented and integrated on `main`; provisional ADR 0072 and OPEN
D109, with owner review pending. Retrieval-only `ask` is implemented separately
under provisional ADR 0073 and OPEN D110; X2.2 is not complete because owner
review and the model-assisted X2.4 scope remain open.

- Commands: `scatto skills show` and
  `scatto skills export --format markdown [--output FILE]`.
- Output: one checked-in version-1 Markdown guide, ASCII and bounded to 4096
  bytes; stdout is byte-identical between `show` and `export` without
  `--output`.
- Workflow: actual `cli search`, `schema`/`inspect`, manual edit,
  `check --json`, `explain`, `fix --safe --dry-run --json`, affected test plan
  and execution, then full `test`.
- Safety: no project open, model, network, shell, package operation or automatic
  source edit. Explicit output is synced to a temporary regular file and renamed
  atomically.
- Path rejection: `AGENTS.md` case-insensitively at any destination, symlink
  destinations or immediate symlink parents, directories, missing parents and
  `..` traversal exit 2 without modifying the destination.
- Contract: no JSON surface was added because the documentation does not require
  one.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Live command surface | Unit test parses every emitted invocation against the running Clap command tree | pass |
| Determinism | `show` and stdout `export` are byte-identical; guide is ASCII and within 4096 bytes | pass |
| Explicit output | Existing regular destination is replaced with the guide and no temporary file remains | pass |
| AGENTS.md | Root, nested and case-varied `AGENTS.md` destinations exit 2 and preserve the existing file | pass |
| Symlink | Symlink destination exits 2 and its target is unchanged | pass |
| Unsafe path | `..` traversal exits 2 and creates no escaped file | pass |
| No implicit writes | `show` and stdout `export` leave an empty working directory empty | pass |

Targeted commands and actual outcomes:

```text
SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test -p scatto-cli skills --locked
6 passed, 0 failed (1 library, 5 CLI integration)

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test -p scatto-cli --lib discovery --locked
3 passed, 0 failed

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo fmt --all -- --check
exit 0

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test --workspace --all-targets --locked
exit 0; CLI library 15, CLI integration 92, all workspace targets passed
```

## X2.2 Retrieval-only ask

Status: implemented and integrated on `main` under provisional ADR 0073 and
OPEN D110; owner review is pending. X2.2 is not complete, and model-assisted
ask remains X2.4.

- Command: `scatto ask QUERY`, with human stdout only.
- Retrieval: the handler calls the same internal unified-search routine used by
  `scatto search`; it does not spawn a subprocess, scan source text or build a
  second index.
- Evidence: at most five verified command, checked local public API or
  diagnostic matches are printed with summaries and real source references.
  Follow-ups are `scatto schema` for commands, `scatto inspect` for APIs and
  `scatto explain` for diagnostics.
- No match: stdout reports `ask: no verified answer`, the shared `no_match` or
  `incomplete` status, `related matches: none`, the explanation and retrieval
  warnings. No command, API or example is synthesized.
- Bounds and escaping: query input remains capped at 4096 UTF-8 bytes; dynamic
  fields pass through the existing terminal escaping, and the query is not
  echoed.
- Safety: no model, network, shell, package operation, automatic edit or source
  execution. Empty-directory tests require no project, index or cache writes.
- Limits: recipe evidence remains unavailable with the existing warning, and
  the broader X2.1 source/relevance gates are unchanged.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Command match | `ask` prints `scatto run`, `cli:cli.run` and `scatto schema run` | pass |
| API match | A checked local API prints its summary, `src/main.sctt` line and canonical-ID `inspect` follow-up | pass |
| Diagnostic match | `E2017` prints the registry anchor and `scatto explain E2017` | pass |
| No match | Unknown terms print the explicit no-answer message, `no_match`, related matches none and warnings | pass |
| Determinism | Two equal no-match invocations are byte-identical | pass |
| Bounds | 4096 UTF-8 bytes are accepted; 4097 bytes exit 2 without stdout | pass |
| No project | Command evidence remains available with the no-project warning | pass |
| Read-only | An empty working directory remains empty after accepted, rejected and no-match queries | pass |
| Unsupported JSON | `ask QUERY --json` exits 2 without stdout | pass |
| Terminal safety | A hostile escape sequence is not reflected into stdout | pass |

Commands and actual outcomes:

```text
SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test -p scatto-cli --test cli ask_ --locked
7 passed, 0 failed

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test -p scatto-cli --test cli unified_search --locked
5 passed, 0 failed

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test -p scatto-cli --lib discovery --locked
3 passed, 0 failed

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo fmt --all -- --check
exit 0

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test --workspace --all-targets --locked
exit 0; CLI integration 103 passed, all workspace targets passed
```

## X2.3 Initial MCP parity

Status: implemented and integrated on `main` under provisional ADR 0074 and
OPEN D111; owner review is pending. This is a bounded slice, not completion of
X2.3. X2.2 remains open.

- Tools: `scatto_search`, `scatto_explain` and `scatto_schema` are added to the
  existing eight read-only MCP tools, for a complete 11-tool router.
- Search: reuses the internal unified retrieval over live CLI commands,
  checked local public API/docs and the shared diagnostic registry. Query input
  is bounded to 4096 UTF-8 bytes, the default result limit is 10, and the
  accepted range is 1 through 50.
- Search output: exactly search-result schema v1. The optional fixed root uses
  the existing canonical-root check; a supplied revision must match the
  report revision or the call fails with the shared stale-revision error.
  Over-limit responses drop ranked results from the end and set `truncated`.
- Explain: reuses the shared diagnostic registry and returns explain schema v1
  for exactly one canonical uppercase `E` plus four ASCII digits.
- Schema: reuses the live Clap registry and static side-effect catalog and
  returns CLI-schema schema v1. Array path segments and the equivalent
  space-delimited string produce the same object.
- Safety: no model, network, shell, project execution, source write, arbitrary
  path or automatic edit. `scatto_ask`, recipe, doctor and audit are not
  exposed in this slice.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Complete router | MCP client lists exactly the eight prior tools plus the three new tools | pass |
| Search contract | A real `scatto_search` call validates against search-result schema v1 and reports 10 results by default | pass |
| Search revision | The current revision is accepted; a stale revision returns a tool error | pass |
| Search limits | Limits 0 and 51 are rejected; a 4097-byte query is rejected | pass |
| Search bound | A synthetic oversized ranked report is trimmed below 64 KiB and sets `truncated` | pass |
| Explain contract | `E6003` validates against explain schema v1 | pass |
| Explain input | Lowercase `e6003` is rejected | pass |
| Schema contract | `["cli", "search"]` validates against CLI-schema v1 | pass |
| Schema equivalence | `"cli search"` returns the same object as the array form | pass |
| Unknown command | `["not-a-command"]` returns a tool error | pass |
| Root scope | Search with `root: "/"` returns an out-of-scope tool error | pass |

Targeted commands and actual outcomes:

```text
SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test -p scatto-cli --lib --locked
19 passed, 0 failed

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test -p scatto-cli --test cli mcp_stdio_exposes_only_implemented_read_only_tools --locked
1 passed, 0 failed

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test -p scatto-cli --test cli --locked
103 passed, 0 failed

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo fmt --all -- --check
exit 0

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test --workspace --all-targets --locked
exit 0; all workspace targets passed, with 19 CLI library and 103 CLI integration tests
```

## X2.3 MCP doctor and audit

Status: implemented and integrated on `main` under provisional ADR 0075 and
OPEN D112; owner review is pending. This is a bounded slice, not completion of
X2.3. X2.2 and X2.3 remain open, and `scatto_ask`/recipe remain outside this
slice.

- Tools: `scatto_doctor` and `scatto_audit` are added to the existing 11
  read-only MCP tools, for a complete 13-tool router.
- Doctor: accepts optional `root` and `verbose`, validates the fixed root and
  returns the ADR 0025 schema-v1 report from the shared
  `doctor::inspect_json` function. Unsupported checks remain explicit.
  `verbose` is accepted for CLI parity; JSON always contains complete evidence.
- Audit: accepts optional `root` and `strict`, validates the fixed root and
  returns the ADR 0047 schema-v1 report from the shared
  `audit::inspect_json` function, preserving rule version 1, findings and
  `coverage.status = "incomplete"`.
- Status semantics: producing a report whose `overall` is `error` or `fail`
  remains a successful MCP call. The CLI exit mapping is unchanged; no
  non-schema exit-code property is added.
- Safety: no SDK/project/package-manager execution, network, fetch, repair,
  source write, cache/project mutation or arbitrary root. The optional root
  must canonicalize to the server root.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Complete router | MCP client lists exactly the 11 prior tools plus the two new tools | pass |
| Doctor contract | A real `scatto_doctor` call validates against doctor schema v1 and equals CLI `doctor --json` | pass |
| Doctor unsupported | `toolchain.sdk` remains `unsupported` in the MCP report | pass |
| Doctor flags | `root` plus `verbose: true` equals CLI `doctor --json --verbose` | pass |
| Audit contract | A real `scatto_audit` call validates against audit schema v1 and equals CLI `audit --json` | pass |
| Audit rule/coverage | `rule_version` is 1 and coverage remains `incomplete` | pass |
| Audit strict | `root` plus `strict: true` equals CLI `audit --strict --json`, overall `fail` | pass |
| Root scope | Both tools reject `root: "/"` with an out-of-scope tool error | pass |
| Determinism | Repeated doctor and audit calls return the same schema-v1 objects | pass |
| No mutation | Full project/cache tree fingerprint is unchanged and the cache stays empty | pass |
| Limits | `scatto_ask` and recipe have no MCP JSON contract and are not exposed | pass |

Targeted commands and actual outcomes:

```text
SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo fmt --all -- --check
exit 0

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test -p scatto-cli --test cli mcp_stdio_exposes_only_implemented_read_only_tools --locked
1 passed, 0 failed

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test --workspace --all-targets --locked
exit 0; CLI library 19 passed, CLI integration 103 passed, all workspace targets passed

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test -p scatto-conformance --locked
exit 0; 30 passed, 1 ignored
```

## X1.1 Offline local audit

Status: VERIFIED against provisional ADR 0047 in commit `0e2304e`.

- Implementation slice: read-only `scatto audit [--json] [--strict]`.
- Manifest/project boundary: requires a valid current project and manifest;
  does not compile or execute project source.
- Lock: detects a missing required lock, non-regular lock, parse failure and a
  lock that is stale against direct/transitive manifest dependencies.
- Registry: resolves each locked package exactly in the local registry,
  compares the lock/index SHA-256 and validates archive structure without
  extraction.
- Cache: verifies cache-entry metadata, tree digest and cached archive SHA-256
  without creating, deleting or repairing an entry.
- Permissions: canonical filesystem roots must remain below the project;
  project-root grants, non-directory write roots and write roots overlapping
  `src/` or `.scatto/` are rejected.
- Output: schema/rule version 1 at
  `schemas/extensions/audit-report.schema.json`, with stable findings,
  `offline: true` and explicit incomplete coverage.
- Safety: no network, registry refresh, project/toolchain execution, package
  fetch or automatic repair.
- Limits: advisories, licenses, SBOM, native adapters, declared-versus-used
  effects, network endpoint policy and opt-in source secret scanning are not
  implemented and remain machine-visible as incomplete coverage.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Deterministic schema | Two clean JSON runs are byte-identical and validate against schema v1 | pass |
| Read-only state | A clean empty build cache remains empty; a tampered package archive remains byte-identical after audit | pass |
| Strict coverage | `--strict` fails while the six documented coverage gaps remain | pass |
| Lock integrity | Declared dependencies without `scatto.lock` produce `lock.missing`, overall `fail`, exit 1 | pass |
| Registry integrity | A malicious symlink archive with a matching index hash produces `registry.archive_unsafe`, exit 1 | pass |
| Cache integrity | A modified cached archive produces `cache.corrupt`, exit 1 and is not repaired | pass |
| Permission policy | A read root resolving outside the project through a symlink produces `permissions.root_escape`, exit 1 | pass |
| CLI discovery | `audit` is present in help, invalid flags exit 2 and the live Clap catalog completeness test passes | pass |
| Workspace | fmt, Clippy with `-D warnings`, all-target tests and conformance pass | pass |

Commands and actual outcomes:

```text
./scripts/cargo test -p scatto-cli --test cli audit --locked
6 passed, 0 failed

./scripts/cargo test -p scatto-cli --locked
CLI library 9 passed; CLI integration 60 passed; LSP 1 passed

./scripts/cargo test -p scatto-package --locked
15 passed, 0 failed

./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked
exit 0

./scripts/cargo test -p scatto-conformance --locked
exit 0; native MIR 6 passed/1 ignored and native spike 1 passed
```

GitHub Actions Linux x86_64 run `46167041722` completed in 3m39s with success:
pinned Rust 1.97.1, format, Clippy, serial runtime tests, all-target workspace
tests, native conformance and release workspace build.

## X1.2 Deterministic public documentation core

Status: VERIFIED for the implemented generator slice against provisional ADR
0048 in commit `a070d26`.

- CLI: `scatto doc [--json] [--format markdown|html|json] [--output DIR]`.
  Markdown is the stdout default; `--json` is the structured stdout alias and
  conflicts with `--format`. `--output` writes the selected index plus
  `search.json`.
- Scope: project-local modules only. Public functions, generic parameter
  names, checked parameter/return types, effects, resource-bearing status,
  public fields and enum variants are included. Private functions and fields
  are omitted; the omitted private-field count is reported.
- Documentation: adjacent `///` blocks are attached through lossless lexer
  trivia and checked HIR spans. Blank lines, ordinary comments and inner
  comments do not attach. There is no second parser or reflection.
- Schemas: the public API index is version 1 at
  `schemas/extensions/public-api.schema.json`; the local search index is
  version 1 at `schemas/extensions/doc-search.schema.json`.
- Determinism: modules, functions and types are sorted; repeated generation is
  byte-identical. Stable IDs are `package::module::kind::name`.
- Safety and privacy: HTML and Markdown user content is escaped, source links
  are relative, checkout absolute paths are not emitted, output symlinks are
  rejected and files are written atomically.
- Errors: invalid source/type checks return the standard diagnostic report and
  no documentation files; invalid CLI input exits 2.
- Deferred: `doc --test`/doctest execution, `doc diff`, deprecation/platform
  metadata, tested-example extraction and documentation-to-diagnostic
  explanation integration have no source contract and are not advertised.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Public filtering | Private functions and fields are absent; public fields/variants are present | pass |
| Semantic signatures | Generic names, effects and resource flags are emitted from checked HIR | pass |
| Docs attachment | Adjacent comments attach; blank/ordinary/inner comments do not | pass |
| HTML safety | Script-bearing docs are escaped in Markdown and HTML | pass |
| Determinism | Repeated JSON, Markdown and search output is byte-identical | pass |
| Schemas | API and search output validate against both versioned schemas | pass |
| Output safety | Symlink output is rejected with exit 2 and no target write | pass |
| Diagnostics | A checked source error produces diagnostics and no output files | pass |
| CLI discovery | `doc` is present in live Clap help and catalog completeness passes | pass |
| Workspace | fmt, Clippy `-D warnings` and all-target workspace tests pass | pass |

Commands and actual outcomes:

```text
cargo test -p scatto-build --lib documentation --locked
2 passed, 0 failed

cargo test -p scatto-cli --test cli doc_ --locked
6 passed, 0 failed

cargo test -p scatto-cli --test cli --locked
66 passed, 0 failed

cargo fmt --all -- --check
exit 0

cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

cargo test --workspace --all-targets --locked
exit 0; all workspace test binaries passed
```

GitHub Actions Linux x86_64 run `46169775848` completed with success for
commit `d65888e`: pinned Rust 1.97.1, format, Clippy, serial runtime tests,
all-target workspace tests, native conformance and release workspace build.

### X1.2 Public documentation check

Status: IMPLEMENTED for missing documentation and local Markdown reference
validation under provisional ADR 0050. No documentation file is written,
external links are not fetched and no source contract is invented for examples.
Implementation commits: `3943faf` (missing docs) and `f7e7117` (local
references).

- CLI: `scatto doc --check [--json] [--strict]`.
- Counted public items: functions, structs, enums, public fields and enum
  variants. Docs containing only whitespace count as missing; private
  declarations are excluded.
- CommonMark links and images are parsed with pinned `pulldown-cmark`.
  Fragment-only, network-path and URI-scheme destinations are outside local
  coverage.
- Relative targets resolve from the declaring `.sctt` directory and
  `/`-prefixed targets from the project root. Query/fragment suffixes are
  removed for filesystem lookup, percent escapes are decoded and duplicate
  decoded targets are reported once per item.
- The target must exist and its canonical path, including the nearest existing
  ancestor for a missing leaf, must remain under the canonical project root.
  Direct traversal and symlink escapes are reported separately from an
  ordinary missing target.
- Advisory is the default: findings produce deterministic warnings and exit 0.
  `--strict` requires `--check` and exits 1 while any item is undocumented or
  has a broken local reference.
- `--check` conflicts with `--format` and `--output`. Source/type errors keep
  the standard diagnostic report and exit 1.
- Schema version 1 is `schemas/extensions/doc-check.schema.json`. Status maps
  to `pass`, `warning` or `fail`; coverage marks local broken references as
  `complete` and stale examples as `not_implemented`.

Targeted evidence:

```text
cargo test -p scatto-cli --test cli doc_ --locked
10 passed, 0 failed

cargo test -p scatto-cli --lib doc::tests --locked
3 passed, 0 failed

cargo clippy -p scatto-cli --all-targets --locked -- -D warnings
exit 0

cargo test --workspace --all-targets --locked
exit 0; CLI integration 70 passed

cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

cargo fmt --all -- --check
exit 0

cargo test --workspace --all-targets --locked
all suites passed

target/release/scatto --version --json
{"abi":"0.23.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}
```

GitHub Actions Linux x86_64 run `46176568062` completed with success for
commit `a1cd02a`: pinned Rust toolchain, format, Clippy, serial runtime tests,
all-target workspace tests, native conformance and release workspace build.

## X2.1 Unified search initial slice

Status: IN PROGRESS under provisional ADR 0070. The bounded 60-query relevance
gate now passes; deferred authoritative sources and broader user-query
evidence remain open.

- CLI: `scatto search QUERY [--json] [--limit N] [--cursor TOKEN]`; query is
  capped at 4096 UTF-8 bytes, limit defaults to 10 and is bounded to 1-50.
  JSON cursors resume after the last returned result and are bound to the query,
  limit, compiler version, checked API revision and full ordered result set;
  stale or mismatched tokens fail with usage status 2. Human search, `ask` and
  MCP keep first-page behavior.
- Sources: live Clap command records, diagnostic code/condition/repair terms
  from `scatto_diagnostics::DIAGNOSTIC_REGISTRY`, and local public
  functions/types plus attached `///` docs from `Project::documentation()`.
  Diagnostic source references point to the registry section in
  `docs/02-types-and-checks.md`. The API revision is copied exactly from the
  checked `PublicApi`. Without a current project, revision is null; a present
  but uncheckable project yields status `incomplete` and no API results.
- Availability: emitted records are only `available`, from the running CLI
  or the checked current package. No planned, not-installed or unsupported
  records are synthesized.
- Ranking: deterministic lexical scorer shared with X0.2; result order is
  descending score and then stable ID. Scores are relative ranking values.
- Output: schema v1 in `schemas/extensions/search-result.schema.json`.
  Truncation is explicit. The JSON CLI returns a continuation cursor when
  more ranked results remain; `ask` and MCP do not expose continuation.
- Omitted sources: local recipe notes are illustrative or migration guidance,
  not verified task recipes; that omission is warned in every report. Private
  symbols, standalone Markdown and dependency API indexes are also outside
  the current source set.

Targeted evidence:

```text
SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test -p scatto-cli --test cli unified_search --locked --offline
5 passed, 0 failed, including the diagnostic CLI/schema contract

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test -p scatto-cli --test cli cli_search --locked --offline
3 passed, 0 failed

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test -p scatto-cli --test cli explain --locked --offline
3 passed, 0 failed

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test -p scatto-cli --lib diagnostic_results_cover_the_shared_registry --locked --offline
1 passed, 0 failed; all 47 registry entries are covered

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo test -p scatto-diagnostics --locked --offline
7 passed, 0 failed; doc tests 0 failed

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo fmt --all -- --check
exit 0

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache ./scripts/cargo clippy -p scatto-cli --all-targets --locked --offline -- -D warnings
exit 0

git diff --check
exit 0
```

The isolated worktree reused the installed 1.97.1 toolchain from the main
checkout's cache; no toolchain was installed into this worktree.

The 60-query relevance gate passes 60/60 overall and 45/45 held-out after
adding the `find usages of a public symbol` catalog alias and raising the
detail-only repair overlap weight from 4 to 6. Each held-out source kind passes
15/15. The prior 58/60 baseline and two corrected ranking errors are recorded
in `benches/x2.1-search-relevance.md`. The corpus remains a small authored
sample, not an independent user-query study. Installed dependency indexes,
verified task recipes and broader search-source coverage remain open, so X2.1
is still in progress.

## M3.5 Pure POSIX path subset

Status: VERIFIED. ADR 0059 and D093 implement the approved `std.path` slice at
runtime ABI `0.19.0`.

Implemented:

- `normalize`, `join`, `parent`, `file_name`, `extension`, `stem` and
  `is_absolute` over managed `String`.
- Pure POSIX lexical semantics: `/` only, ordinary backslash, duplicate and
  dot-segment normalization, root-clamped absolute `..`, preserved leading
  relative `..`, trailing-separator removal and absolute-child replacement in
  `join`.
- Closed `PathError` with `Invalid` and `TooLong`, 1 MiB checked input/result
  limits, UTF-8 validation through the managed String boundary and fail-closed
  NUL handling.
- No filesystem/cwd/symlink/environment lookup and no effect/capability. The
  existing canonical `std.fs` authorization is unchanged.
- HIR/checker/MIR/Cranelift/runtime support and seven new native symbols.
- Diagnostics v2 and the M5.2 inspection contract remain available; path code
  does not alter typed-hole semantics.

Targeted evidence:

```text
./scripts/cargo test -p scatto-runtime path::tests --locked
4 passed, 0 failed

./scripts/cargo test -p scatto-hir --test resolution \
  std_path_calls_resolve_to_the_documented_pure_builtins --locked
1 passed, 0 failed

./scripts/cargo test -p scatto-types --test m3_5_path --locked
3 passed, 0 failed

./scripts/cargo test -p scatto-mir --test mir \
  path_builtins_lower_to_verified_managed_result_operations --locked
1 passed, 0 failed

./scripts/cargo test -p scatto-cli --test cli \
  path_program_builds_and_runs_all_posix_operations --locked
1 passed, 0 failed

./scripts/cargo test -p scatto-abi --locked
2 passed, 0 failed
```

The CLI test builds and runs a native program covering every path entry point,
successful string/Option/bool results, `None`, `PathError.Invalid`, managed
result layouts and GC-root descriptors. The CLI/testkit subset is moved to
M6.1 and is not claimed as part of M3.5.

## M4.1 Lazy tasks and sequential runtime

Status: VERIFIED for sequential ready completion under provisional ADR 0031
and ADR 0035. M4.1 shipped at runtime ABI `0.13.0`; the current P1 frame
payload layout is ABI `0.14.0` under ADR 0037.

- Parser/HIR/checker: `async fn`, `await` and `Task<T>` are enabled; async
  context survives signatures. Operand trivia is excluded from semantic spans.
  Task locals are affine, must be awaited exactly once on every continuing
  path, and `E5002`/`E5003` carry declaration spans or async-context errors.
- Placement rules: Task parameters/returns, async generics and resource-bearing
  async payloads are rejected. A live `using` resource cannot cross `await`.
- MIR/Cranelift: `TaskCreate` copies a typed scalar/aggregate payload and
  `TaskAwait` copies a rooted result. The verifier rejects direct async calls,
  non-async TaskCreate targets, malformed operands and payload mismatches.
  Every async body gets a Ready poll wrapper. Async `main` is created as a
  process-root task and awaited by the exported wrapper.
- Runtime: a bounded generation-safe table owns `New`, `Running`, `Waiting`,
  `Complete` and `Cancelled` records. Callbacks execute without the table lock,
  so nested await and GC are deadlock-free. Cancellation before start, running
  cancellation rejection, double await, output bounds, callback failure and
  slot-generation reuse are tested.
- GC: Pending payloads are precise roots. Root metadata is validated for exact
  payload size and alignment before the payload copy, and managed String
  captures survive explicit and per-allocation collection stress.
- Native/CLI evidence: lazy effect order, nested tasks, aggregate results,
  managed captures and `async fn main` execute through both the native MIR
  harness and the public CLI.

Sequential boundary:

- Compiler-generated poll wrappers run the source body to Ready. This is the
  documented M4.1 boundary, not a source-level suspension claim: the language
  has no public `yield`, `sleep` or reactor until M4.2.
- M4.2 must add the nonblocking poll, exact saved locals, resume state, roots,
  waker and scoped/reactor path. The runtime Pending tests are retained as
  internal evidence for that next step.

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked --offline
exit 0; all test binaries passed, including runtime 53 passed/9 ignored,
types 9 M4.1 tests, async native process cases and the 52-case CLI suite

./scripts/cargo test -p scatto-conformance --locked --offline
exit 0; 18 tests passed across the conformance binaries

./scripts/cargo build --release --workspace --locked --offline
exit 0; warm build 5.42 s (not a benchmark)

target/release/scatto --version --json
{"abi":"0.14.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}
```

## M4.2 Internal timer reactor

Status: IN PROGRESS. This slice does not enable resumable source frames or a
public deadline API.

- Implementation commit: `9d1f081` (`feat: add an internal monotonic timer
  reactor`).
- Verification commit: `6209cb7` (`fix: satisfy timer reactor lints`).
- Decision: provisional ADR 0043.
- A `Running` or `Waiting` task may carry one monotonic one-shot deadline.
- Deadline order is deterministic; re-arming replaces the old timer, any
  successful wake clears it and task removal discards it.
- A due timer uses the existing `publish_wake` transition, so generation and
  terminal-state checks remain authoritative.
- Queue saturation restores the due timer; the wake is retried rather than
  lost.
- `task_await` drains due timers and sleeps until a future deadline without
  holding the task-table lock.
- No runtime ABI, C symbol, Scatto syntax or public standard-library API
  changed. N greater than one remains disabled.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Monotonic wake | A Pending callback arms 20 ms and completes after the deadline | pass |
| Deterministic ordering | BTreeMap deadline/sequence order and replacement test | pass |
| Stale wake prevention | External wake removes the timer before its deadline | pass |
| Saturation safety | Full runnable queue preserves the due timer | pass |
| Terminal cleanup | Task removal drops its timer entry | pass |
| Standalone runtime | Conformance C ABI and rustc harnesses still pass | pass |

Commands and actual outcomes:

```text
cargo test -p scatto-runtime --locked
78 passed, 0 failed, 10 ignored

cargo test -p scatto-conformance --tests --locked
20 passed, 0 failed

cargo fmt --all -- --check
exit 0

cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

cargo test --workspace --locked
exit 0
```

Still open for M4.2: compiler-generated source suspension and exact resume,
public scope/deadline signatures, sibling cancellation, reactor I/O events,
a real GC rendezvous and N>1 scheduling (N=1 checkpoint observation is added
under ADR 0049).

## M4.2 Resumable await and queue driver

Status: IN PROGRESS. The first compiler-generated Pending/resume slice is
implemented under provisional ADR 0042. This does not close M4.2 or P1.

- Implementation commit: `d170d5e` (`feat: resume async frames through the
  queue driver`).
- Runtime ABI: `0.16.0`.
- New internal entry point: `scatto_rt_task_await_into(child,
  parent_result_offset, result_size) -> i32`.
- Async MIR functions are compiled directly as `(frame) -> status` polls. The
  hidden state dispatches to the start block or the exact resume block; locals
  are frame-relative and the awaited result is stored in a frame local.
- `TaskAwait` records its destination `LocalId`; the verifier checks that the
  destination is a frame local with the awaited result type.
- The runtime validates the destination against the parent frame descriptor,
  attaches the single waiter edge, preserves a retained `Complete` payload and
  copies it into the parent frame exactly once.
- The single-worker driver dispatches any ready child handle while the root is
  parked. Non-root polls use an internal request with no caller-stack
  destination; the legacy root `task_await` signature is unchanged.
- The generated poll stores `u32::MAX` at the hidden state on success and
  returns failure for terminal or unknown resume states.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| One await parks and resumes | `nested-lazy` native conformance case | pass |
| Two awaits use distinct resume states | `two-awaits` native conformance case | pass |
| Aggregate result across await | `aggregate-result` and `nested-aggregate` | pass |
| Managed local live across await | `managed-local-across-await` with `SCATTO_GC_STRESS=1` | pass |
| Nested await through the queue | `nested-lazy` and CLI async task case | pass |
| Terminal resume state fails closed | async-frame interposer second poll returns `3` | pass |
| Frame destination rejection | `await_into_rejects_a_destination_outside_the_frame_descriptor` | pass |
| Retained completion and one wake | runtime waiter tests and `await_into` park/resume test | pass |
| C ABI handoff | `await_into_probe.c` | pass |

Commands and actual outcomes:

```text
cargo fmt --all -- --check
exit 0

cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

cargo test --workspace --locked
exit 0

cargo test -p scatto-runtime --locked
81 passed, 0 failed, 10 ignored

cargo test -p scatto-conformance --tests --locked
21 passed, 1 ignored
```

The two-child public join/try_join2/timeout surface and sibling cancellation
are now specified by ADR 0060; arbitrary scope/deadline signatures, reactor I/O
events and N>1 scheduling remain open; N=1 checkpoint GC-epoch observation is
added under ADR 0049.

## M4.2 Per-worker execution budget

Status: IMPLEMENTED for the runtime state under provisional ADR 0044. This
does not claim compiler-generated preemption, fairness or cancellation.

- Implementation commit: `db176f1` (`feat: add per-worker execution budget`).
- No runtime ABI or source API change.
- `WorkerContext` now carries `remaining_units`, a monotonic quantum anchor and
  `reschedule_requested`.
- A new dispatch installs 128 units and anchors the 1 ms soft quantum. A
  self-wake, an already-ready await and a `Yield` completion do not reset it.
- The private charge operation samples `Instant` only every 16 charged units.
  Exhausting either the unit budget or the soft quantum requests one
  reschedule.
- `Yield` requeue is transactional: a full queue fails the runtime before any
  task-state mutation. Waiter edges and retained terminal results survive
  yielding and are consumed exactly once.
- The synthetic runtime `Yield` test exercises one requeue and a fresh budget
  on the next dispatch.

Verification:

```text
cargo test -p scatto-runtime --locked
89 passed, 0 failed, 12 ignored

cargo test --release -p scatto-runtime \
  p1_worker_budget_charge_microbenchmark -- --ignored --nocapture
exit 0

cargo test --release -p scatto-conformance --test native_mir \
  p1_yield_dispatch_microbenchmark -- --ignored --nocapture
exit 0
```

The budget benchmark reports the real charge-loop cost and the existing C
`Yield` benchmark reports the dispatch overhead separately. Raw observations
are under `benches/raw/`.

Three release runs at `db176f1` produced a median-of-run-medians of 3.865
ns/unit on the runtime charge path (258,738,488 units/s) against a 0.356
ns/unit arithmetic baseline. The C `Yield` harness measured
96.50/146.80/188.30/278.40 ns for 0/1/2/4 yields, 10-30% above the earlier
single-run observation and with noisy p95. These are dispatch-cost
observations, not fairness or preemption claims.

## M4.2 Generated async-loop checkpoints

Status: IMPLEMENTED under provisional ADR 0045 and runtime ABI `0.17.0`. This
slice claims cooperative budget yielding at eligible async loop boundaries,
not cancellation, fairness, preemption or a concurrent GC rendezvous. ADR 0049
adds N=1 GC-epoch observation to the same checkpoint.

- Runtime ABI: `0.17.0`.
- Implementation commit: `567a29e` (`feat: emit async loop budget
  checkpoints`).
- New internal entry point: `scatto_rt_task_checkpoint() -> i32`.
- An async `while` loop entered with no active `using` resource gets an empty
  checkpoint block before the condition. Initial entry, the backedge and
  `continue` target it.
- MIR `Checkpoint { next, cleanup }` is accepted only in async functions, must
  be empty and receives a deterministic frame resume state. ADR 0054 later
  adds verified direct-resource cleanup to the terminator.
- Codegen charges one work unit. On reschedule it stores the checkpoint state,
  writes `resume_reason = 2` and returns `Yield`; otherwise it continues to the
  condition. Await suspension now writes `resume_reason = 1`.
- The checkpoint block is empty, so resuming re-enters it and then evaluates
  the condition without replaying effects, resources or partial expressions.
- This slice skipped a loop entered with a live `using` resource. ADR 0054
  makes it checkpoint-eligible and adds ordered cleanup.
- `Yield` keeps the task runnable and preserves waiter and terminal state. The
  next dispatch installs a fresh 128-unit budget.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Checkpoint is before the condition and frame-resumable | MIR placement and verifier tests | pass |
| Live `using` loop is non-yielding | MIR `using` exclusion test | pass |
| Malformed checkpoints fail closed | Sync-function and non-empty-block negative tests | pass |
| Runtime checkpoint consumes the budget | `task_checkpoint_charges_one_unit_and_requests_yield_at_the_budget` | pass |
| Checkpoint outside dispatch fails closed | child-process exit `70` test | pass |
| Generated code yields with exact state | `async_checkpoint_probe.c` interposer | pass |
| Public CLI builds and runs a budgeted loop | `async_loop_budget_checkpoint_builds_and_runs_through_the_cli` | pass |
| Real runtime loop completes correctly | `budget-loop` native conformance case | pass |

Commands and actual outcomes at the checkpoint implementation commit:

```text
cargo fmt --all -- --check
exit 0

cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

cargo test --workspace --locked
exit 0

cargo test -p scatto-runtime --locked
91 passed, 0 failed, 13 ignored

cargo test -p scatto-cli --locked
54 passed, 0 failed

cargo test -p scatto-conformance --locked
22 passed, 0 failed, 1 ignored

cargo build --release --workspace --locked
exit 0; warm build 6.44 s (not a benchmark)

target/release/scatto --version --json
{"abi":"0.17.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}
```

Still open: public timeout admission, composite resource cleanup, native
completion quiescence, broader liveness splitting, fairness guarantees and
N>1. ADR 0049 supplies N=1 GC-epoch observation, the rooted task frame supplies
root publication at the current checkpoint, and ADR 0054 supplies direct
`using` cleanup on cancellation.

## P1 T-P02 race audit

Status: IMPLEMENTED for the P1 scheduler race matrix. No ABI or source API
change.

- Implementation commit: `c67a207` (`fix: report running cancellation before
  waiter ownership`).
- Fixed a real status bug: `task_cancel` returned invalid for a `Running` task
  that had a waiter. It now checks `Running` first and returns the documented
  status `2` without mutating the waiter edge.
- Ready remains authoritative: after the running child returns Ready, the
  retained completion makes the parent runnable and a subsequent cancellation
  is invalid.
- Added regression coverage for a running awaited child, wake during `Yield`,
  coalescing of repeated wakes, terminal `Complete`/`Cancelled` rejection and a
  stale wake after queued cancellation.
- Existing coverage for wake/Ready, Pending wake, queue-full rollback,
  generation-safe cancellation and active-stack cancellation remains green.

Current verification:

```text
cargo fmt --all -- --check
exit 0

cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

cargo test --workspace --locked
exit 0

cargo test -p scatto-runtime --locked
93 passed, 0 failed, 13 ignored

cargo test -p scatto-cli --locked
54 passed, 0 failed

cargo test -p scatto-conformance --locked
22 passed, 0 failed, 1 ignored
```

This closes the P1 portion of T-P02. Cooperative cancellation of Running or
Waiting tasks, deadline delivery, native-boundary quiescence and a real
multi-worker rendezvous remain separate P1/P3 gates.

## P1 checkpoint GC-epoch observation

Status: IMPLEMENTED under provisional ADR 0049. Runtime ABI remains `0.17.0`;
this is not a concurrent collector rendezvous, preemption or cancellation
claim. Implementation commit: `559a8e0`.

- Every managed collection advances a process-global monotonic `GC_EPOCH` with
  acquire-release ordering.
- `WorkerContext` records the current epoch on a new dispatch.
  `scatto_rt_task_checkpoint` verifies a dispatched task, observes the latest
  epoch and then charges its existing one-unit budget.
- A new dispatch resets the budget and records the new epoch. A checkpoint
  does not reset either state.
- The generated frame remains rooted by the task table and the checkpoint
  block remains empty, so observation does not unroot or relocate a value.
- ADR 0052 later adds deadline delivery, ADR 0053 adds native-boundary
  quiescence and ADR 0054 adds direct `using` cleanup at cancellation.

Current targeted evidence:

```text
cargo test -p scatto-runtime --lib checkpoint --locked -- --test-threads=1
3 passed, 0 failed, 1 ignored

cargo test -p scatto-conformance --locked
all conformance binaries passed

cargo test --workspace --all-targets --locked
exit 0; all workspace test binaries passed

cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0
```

The pass covers a real collection followed by epoch observation, one-unit
budget charging, dispatch reset and foreign/undispatched checkpoint rejection.
GitHub Actions Linux x86_64 run `46170585861` completed with success for commit
`919e322`; the release build and native conformance also passed.

## P1 checkpoint cancellation

Status: IMPLEMENTED for cooperative running cancellation at eligible async-loop
checkpoints under provisional ADR 0051 and runtime ABI `0.18.0`. This is not
asynchronous preemption, deadline delivery, cleanup across a live `using`
resource, fairness or N>1. Implementation commit: `c8e7862`; ADR 0052 and ADR
0054 add deadline delivery and direct-resource cleanup later.

- A running/active task cancellation now records a sticky `cancel_requested`
  flag and keeps the existing `task_cancel` return `2`.
- `scatto_rt_task_checkpoint` observes the GC epoch, checks the flag, then
  charges one work unit only when no cancellation is pending. Results are `0`
  continue, `1` yield and `2` cancel.
- Generated code writes `state = u32::MAX`, `resume_reason = 3` and returns
  `TASK_STATUS_CANCELLED = 5`. The runtime verifies the request, marks the task
  `Cancelled` and removes it after the poll returns.
- Completion wins over a late cancellation request. Pre-start cancellation,
  waiter preservation and budget-yield behavior are unchanged.
- This slice kept loops with a live `using` resource checkpoint-ineligible.
  ADR 0054 later makes them eligible and closes the listed resources.

Evidence:

```text
cargo test -p scatto-runtime --lib --locked
97 passed, 0 failed, 14 ignored

cargo test -p scatto-conformance --test native_mir async_checkpoint --locked
2 passed, 0 failed

cargo clippy --workspace --all-targets -- -D warnings
exit 0
```

The native probe forces real generated code through checkpoint result `2` and
checks `TASK_STATUS_CANCELLED = 5`, `state = u32::MAX` and
`resume_reason = 3`.

## P1 internal checkpoint deadline

Status: IMPLEMENTED for internal monotonic deadline delivery at eligible
checkpoints under provisional ADR 0052 and unchanged runtime ABI `0.18.0`.
Implementation commit: `44a9718`. This is not a public timeout API, hard
preemption, cleanup across a live `using` resource, fairness or N>1; ADR 0054
adds direct-resource cleanup later.

- `TaskRecord` carries one optional absolute cancellation deadline separate
  from its wake timer. Re-arming replaces the deadline; task removal discards
  both timer state and the cancellation deadline.
- The bounded reactor map distinguishes wake timers and cancellation
  deadlines. A due deadline sets the same sticky cancellation request used by
  `task_cancel`; a `Waiting` task is enqueued, a `Runnable` task remains
  queued, and a `Running` task observes the request at its next checkpoint.
- Queue saturation restores the deadline entry. `task_await` finds the
  earliest timer or deadline on the `waiting_on` chain and sleeps without
  holding the task-table lock.
- Deadline delivery reuses checkpoint result `2`, `TASK_STATUS_CANCELLED = 5`
  and `resume_reason = 3`. Completion wins if it returns `Ready` before the
  next checkpoint.
- Tests cover parked deadline wake/resume, running checkpoint cancellation,
  completion-wins, replacement/removal and queue-saturation rollback.

Evidence:

```text
cargo test -p scatto-runtime --locked
runtime lib: 101 passed, 0 failed, 15 ignored
thread affinity: 3 passed, 0 failed, 3 ignored

cargo test -p scatto-conformance --test native_mir async_checkpoint --locked
2 passed, 0 failed

cargo test -p scatto-runtime --release --lib \
  p1_checkpoint_deadline_microbenchmark -- --ignored --nocapture
samples=20 checkpoints_per_sample=128000 without_deadline_ns=16.016 \
with_deadline_ns=25.497 overhead_ns=9.481 ratio=1.592

cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
exit 0
```

The benchmark is a single reference-host checkpoint microbenchmark, not a
multicore speedup or real-time guarantee. Raw evidence is in
`benches/raw/p1-checkpoint-deadline-microbench.md`.

## P1 native transition quiescence

Status: IMPLEMENTED for the current blocking filesystem and entropy adapters
under provisional ADR 0053 and unchanged runtime ABI `0.18.0`. Implementation
commit: `26fe18a`. This is not a worker registry, a real multi-worker GC
rendezvous, a native completion queue, or N>1 enablement.

- A non-`Send` TLS guard marks the current managed owner native-quiescent.
  Allocation, GC, root mutation and task/runtime entry fail closed with exit
  70 while it is active; exit refreshes the observed GC epoch.
- `fs_open`, `fs_read`, `fs_read_chunk`, `fs_write_atomic` and
  `random_secure_bytes` use the guard. Managed paths and write payloads are
  copied before entry; managed result allocation occurs only after exit.
- `fs_read_chunk` still holds the native read-file table lock during I/O. It is
  not a managed root structure, but P7 must replace the lock with an owned
  blocking/completion path before N>1.
- `scatto_rt_console_print_string` remains a bounded-output P7 concern; JSON
  and other managed CPU paths require P2/P7 safepoints.
- Tests cover child-process re-entry rejection, epoch refresh, managed-access
  restoration, and transition accounting through filesystem/entropy adapters.

Evidence:

```text
cargo test -p scatto-runtime --locked
runtime lib: 103 passed, 0 failed, 17 ignored
thread affinity: 3 passed, 0 failed, 3 ignored

cargo test -p scatto-conformance --test native_mir async_checkpoint --locked
2 passed, 0 failed

cargo test -p scatto-runtime --release --lib \
  p1_native_transition_microbenchmark -- --ignored --nocapture
samples=20 transitions_per_sample=100000 ns_per_transition=6.205 \
transitions_per_second=161149447

cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
exit 0
```

The benchmark measures one guard enter/exit pair on the reference Apple M4 Pro
host. It is not a scheduler-park or multi-worker rendezvous measurement. Raw
evidence is in `benches/raw/p1-native-transition-microbench.md`.

## P1 cancellation cleanup

Status: IMPLEMENTED for direct `using` resources under provisional ADR 0054 and
unchanged runtime ABI `0.18.0`. Implementation commit: `635dac4`.

- A checkpoint terminator carries the active direct-resource locals in reverse
  lexical creation order, including inner scopes before outer scopes.
- The verifier rejects missing, duplicate, uninitialized and non-resource
  cleanup entries while keeping the checkpoint block empty.
- Generated cancellation and deadline paths close each listed resource before
  writing `state = u32::MAX`, `resume_reason = 3` and returning
  `TASK_STATUS_CANCELLED = 5`.
- Budget `Yield` does not close resources: the task remains resumable in the
  same lexical scope.
- The native probe forces a child poll through checkpoint cancellation and
  checks one close, close-before-terminal-state, one checkpoint and one open.

Verification on `635dac4`:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked
exit 0; all workspace test binaries passed

./scripts/cargo test -p scatto-runtime --lib --locked -- --test-threads=1
103 passed, 0 failed, 17 ignored

./scripts/cargo test -p scatto-conformance --locked
native MIR 8 passed, 1 ignored; all other conformance binaries passed
```

## P1 worker identity and state

Status: IMPLEMENTED for the single TLS managed worker under provisional ADR
0055 and unchanged runtime ABI `0.18.0`. Implementation commit: `88b0a10`.

- The first successful managed owner claim assigns a nonzero stable `u64`
  identity; repeated calls and native transitions retain it.
- The context lifecycle is `Starting`, `Managed` or `NativeQuiescent`.
  Native entry/exit validates the expected state after the owner, native
  reentry and Rust non-`Send` guard checks.
- Test scope rebinding clears the local identity; no identity is transferred
  to a helper thread.
- No global worker record, shared root enumeration, GC rendezvous or N>1 mode
  is introduced. The P2 registry remains required before another managed
  worker can exist.

Verification on `88b0a10`:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked
exit 0; all workspace test binaries passed

./scripts/cargo test -p scatto-runtime --lib --locked -- --test-threads=1
105 passed, 0 failed, 17 ignored

./scripts/cargo test -p scatto-conformance --locked
native MIR 8 passed, 1 ignored; all other conformance binaries passed
```

## P1 managed-runtime fast-path benchmark

Status: MEASURED on the reference Apple M4 Pro host. Implementation commit:
`d005158`.

- The release microbenchmark measures the already-claimed owner check, one
  balanced non-empty root push/pop, managed String length and five-byte managed
  String allocation.
- Three consecutive runs of the same release test executable produced stable
  medians: 2.252 ns for claim, 7.161 ns for root push/pop, 32.440 ns for
  object access and 28.825 ns for allocation.
- Allocation samples force collection before and after the timed interval and
  stay below the collection threshold while timing. The figures are not GC
  pause or steady-state allocator claims.
- Raw commands, executable hash, environment and all samples are recorded in
  `benches/raw/p1-runtime-fastpath-microbench.md`.

## P1 branch integration

Status: MERGED into `main` at `b6cc23d`. This integrates the six P1 commits
`c8e7862`, `d676412`, `44a9718`, `7d1d393`, `26fe18a` and `bc00776` without
enabling N>1. The merge does not change the provisional status or open gates
recorded by ADR 0051, ADR 0052 and ADR 0053. ADR 0054 adds ordered
direct-resource cleanup at cancellation/deadline checkpoints after the merge.

Verification on the merged tree:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked
exit 0; all workspace test binaries passed

./scripts/cargo test -p scatto-runtime --lib --locked -- --test-threads=1
103 passed, 0 failed, 17 ignored

./scripts/cargo test -p scatto-conformance --locked
all conformance binaries passed; native MIR 8 passed, 1 ignored
```

The public two-child timeout admission is now implemented by ADR 0060.
Composite resource cleanup, the P2 multi-worker registry, real multi-worker GC
rendezvous, scheduler park/I/O completion, fairness and N>1 remain open.

## P0 Multicore Decision Package

Status: ACCEPTED for staged implementation by owner direction on 2026-11-28.
This is a decision/audit package, not an N>1 runtime implementation.

- ADR 0032 amends D010 with one shared precise nonmoving heap, worker-owned
  roots, collection epochs and native-boundary quiescence. N=1 remains the only
  enabled mode.
- ADR 0033 amends D013 with a managed M:N scheduler, bounded admission,
  resumable stackless frames, structured cancellation and no silent sequential
  fallback.
- ADR 0034 reserves `E8001`-`E8005` for Transfer/Share, suspension, callback
  and unsupported function/closure diagnostics without changing `E5003`.
- `docs/22-native-adapter-inventory.md` audits all 52 runtime
  `#[unsafe(no_mangle)] extern "C"` entry points for ABI `0.14.0`, including
  the global root/task/file tables and the recursive await path.
- The real single-worker B0/B1 evidence remains under
  `benches/raw/m3.5-full-baseline.{json,md}`; the focused P0 smoke is
  `benches/raw/multicore-p0-baseline.{json,md}`. Neither is a parallel-speedup
  result.

Commands and actual outcomes:

```text
./scripts/cargo test -q -p scatto-diagnostics --locked --offline
5 passed, 0 failed

./scripts/cargo test -q -p scatto-abi --locked --offline
2 passed, 0 failed; runtime symbol inventory matches docs/22

./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked --offline
exit 0; all workspace test binaries passed
```

The owner directed continuation after the P0 approval gate; ADR 0032/0033 are
accepted for staged implementation while their release wording remains
provisional. M4.1 sequential completion is verified; P1 starts the
resumable-frame substrate for M4.2 and is not claiming source suspension.

## P1 One-Worker Context

Status: IN PROGRESS. N=1 only; no managed worker is exposed to user code.

ADR 0038 implementation commit: `fd795c0` (`feat: normalize await resume
blocks`).

ADR 0039 implementation commit: `042d430` (`feat: add retained async waiter
handoff`).

- `crates/scatto-runtime/src/worker.rs` now owns a TLS `WorkerContext` with a
  stable local identity, lifecycle state, LIFO root-frame stack and nested
  task-context stack.
- Root frames were removed from `HeapState`; collection snapshots the worker's
  root stack.
- Poll callbacks enter and leave the worker task context; mismatched LIFO exit
  is a fatal runtime failure.
- The first managed heap, root or task operation claims an immutable
  process-global owner thread. Helper-thread GC, root pop and task await exit
  with code 70 before touching managed state.
- The task table now has a bounded FIFO runnable queue, `Runnable` state,
  coalesced wake metadata, queue-full rollback, queued cancellation and
  one-poll-at-a-time dispatch.
- Every MIR async function now carries ADR 0036 frame metadata: canonical
  payload, source offsets, hidden 16-byte header, conservative local slots and
  deterministic resume points. The verifier recomputes and rejects tampered or
  missing frames.
- ADR 0038 splits every `await` at a CFG edge, stores its task handle in a
  frame-backed temporary and records the resume point at block entry. The
  verifier requires exactly one handle reload immediately followed by the
  `TaskAwait` consuming that value, and rejects replayable prefixes or multiple
  awaits in one resume block.
- ADR 0039 adds one generation-checked waiter edge per task. A Ready child is
  retained as `Complete` until its single parent consumes it, the parent is
  woken exactly once, nested await consumes/removes the child once, and
  self/multiple/cyclic waiters plus non-active waiting subtrees fail closed.
- ADR 0037 activates that layout in codegen under ABI `0.14.0`: `TaskCreate`
  and the async process-entry wrapper copy a zero-initialised full frame,
  preserve source offsets and pass the target-specific root descriptor. The
  poll wrapper still executes the synchronous body once and returns Ready.
- Root frame underflow, nested task-context exit, Pending/resume, request-token
  identity, changed/out-of-bounds resume ranges, queue transitions and
  foreign-thread rejection are covered by tests.

Commands and actual outcomes:

```text
./scripts/cargo test -q -p scatto-runtime --locked --offline
70 library tests passed, 0 failed, 10 ignored
3 production affinity integration tests passed, 0 failed, 3 ignored

./scripts/cargo clippy -p scatto-runtime --all-targets --locked --offline -- -D warnings
exit 0

./scripts/cargo test -p scatto-mir --locked --offline
43 tests passed across the MIR test binaries, including 3 async-frame cases

./scripts/cargo test -q -p scatto-conformance --locked --offline
18 tests passed across the conformance binaries

./scripts/cargo test -q -p scatto-cli --test cli --locked --offline
52 passed, 0 failed

./scripts/cargo test --release -p scatto-conformance --test native_mir --locked --offline
2 passed, 0 failed

./scripts/cargo test --release -q -p scatto-cli --test cli builds_runs --locked --offline
6 passed, 0 failed

./scripts/cargo run -p scatto-bench --offline -- run --profile quick \
  --case w0-check --case w0-run --case w1-10k-check --case w1-10k-build \
  --scatto target/release/scatto \
  --output benches/raw/p1-thread-affinity-quick.json
4 cases ok; within the provisional 10% single-worker regression gate

SCATTO_QUEUE_BENCH_OUTPUT="$PWD/benches/raw/p1-queue-bench.csv" \
  ./scripts/cargo test --release -p scatto-runtime --locked --offline \
  p1_queue_benchmarks -- --ignored --nocapture
20 samples after 3 warmup batches; raw and repeat CSVs recorded
```

Current frame-activation verification:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked --offline
exit 0; all workspace test binaries passed, including runtime 70 passed/10
ignored, thread-affinity 3 passed/3 ignored, CLI 52, native MIR 3,
native spike 1 and all MIR/type/conformance suites

./scripts/cargo test -p scatto-mir --locked --offline
45 tests passed across 5 MIR test binaries, 0 failed

./scripts/cargo test --release -p scatto-conformance --test native_mir --locked --offline
3 passed, 0 failed

./scripts/cargo test --release -p scatto-cli --test cli \
  async_main_builds_runs_and_preserves_lazy_task_evaluation --locked --offline
1 passed, 0 failed; 51 filtered out

./scripts/cargo run -q -p scatto-bench --release --locked --offline -- run \
  --profile quick --case w0-check --case w0-run \
  --case w1-10k-check --case w1-10k-build \
  --scatto target/release/scatto \
  --output benches/raw/p1-await-boundary-quick.json
4 cases ok at revision 287e012-dirty; versus p1-thread-affinity-quick.json
deltas -0.96%, -13.87%, -2.84% and +5.49%, all within the 10% gate

./scripts/cargo run -q -p scatto-bench --release --locked --offline -- run \
  --profile full --case w0-check --case w0-run \
  --case w1-10k-check --case w1-10k-build \
  --scatto /Volumes/SSD/Codex/scatto/scatto-baseline-waiter/target/release/scatto \
  --output benches/raw/p1-waiter-baseline-full.json

./scripts/cargo run -q -p scatto-bench --release --locked --offline -- run \
  --profile full --case w0-check --case w0-run \
  --case w1-10k-check --case w1-10k-build \
  --scatto target/release/scatto \
  --output benches/raw/p1-waiter-handoff-full.json
20 samples per case; against baseline c01900b the median deltas were
-1.46%, -0.14%, +0.04% and -3.25%, all within the 10% gate

./scripts/cargo build --release --workspace --locked --offline
exit 0; warm build 5.49 s (not a benchmark)

target/release/scatto --version --json
{"abi":"0.14.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}

./scripts/cargo run -p scatto-bench --release --locked --offline -- run \
  --profile full --case w0-check --case w0-run \
  --case w1-10k-check --case w1-10k-build \
  --scatto target/release/scatto \
  --output benches/raw/p1-frame-activation-full.json
4 cases ok; two reversed-order A/B runs against fe4ee75, pooled medians
-0.70% to +3.43% versus the prior compiler, all within the 10% gate
```

P1 is not complete: public timeout admission, composite resource cleanup,
the P2 multi-worker registry, a real multi-worker rendezvous and N>1 remain open.
Cancellation, internal deadline delivery, current blocking-adapter native
transitions and direct `using` cleanup at checkpoints are implemented under
ADR 0051/0052/0053/0054. Hidden-header
state dispatch, exact saved-local resume and single-worker multi-task dispatch
are implemented under ADR 0042; the per-worker budget and private charge
operation are implemented under ADR 0044; generated async-loop checkpoints are
implemented under ADR 0045. The queue implementation covers Q-01 through Q-06,
Q-09, Q-10, Q-12 and the Ready-wins portion of Q-08 from
`docs/24-p1-runnable-queue-contract.md`; Q-07 and the remaining cancellation
states still need explicit acceptance. Q-B1 and Q-B3 have reference-host timing
evidence in `benches/baselines/aarch64-apple-darwin/p1/`. Native evidence now
covers F-01, F-02, F-03, F-04, F-05, F-07 and F-11, including a managed local
across await under GC stress and the C ABI handoff; the remaining F cases still
need an explicit acceptance mapping.

## M4.2 Structured task combinators

Status: VERIFIED for the approved N=1 two-task surface under ADR 0060.
Runtime ABI is `0.20.0`.

Implemented:

- `await std.task.join2(a, b)`, `await std.task.try_join2(a, b)` and
  `await std.task.timeout(task, timeout_ms)` are checker-recognised
  intrinsics. General task parameters/returns, container placement and
  arbitrary scope grammar remain rejected.
- The closed built-in `TaskError` enum contains `Cancelled`, `Timeout`,
  `InvalidTimeout` and `Limit`. The checker enforces exact task payloads,
  matching `try_join2` error types, unawaited-call rejection, arity and the
  `Task` effect.
- Both join children are admitted before either starts and consumed once.
  `try_join2` keeps application errors distinct from `TaskError`, requests
  sibling cancellation after the first observed application error and waits
  for terminal cleanup. The first observed terminal cause is preserved.
- `timeout` uses a monotonic millisecond deadline. Zero does not start the
  child; negative values and deadline overflow return `InvalidTimeout`; a
  positive timeout returns `Timeout` after cooperative cancellation.
- The MIR verifier checks the complete join shape, result/error frame locals
  and task operand types. Cranelift builds the versioned `TaskJoinSpec`
  descriptor and imports `scatto_rt_task_join`.
- Runtime ABI `0.20.0`, the ABI inventory, P7 classification and current
  version metadata agree.
- Composite resource aggregates, arbitrary scope syntax, the future
  256-child/64-MiB scope limits, reactor I/O, a real multi-worker rendezvous
  and N>1 remain explicitly deferred.

Verification:

```text
./scripts/cargo test -p scatto-types --test m4_2 --locked
2 passed, 0 failed

./scripts/cargo test -p scatto-mir --tests --locked
all MIR suites passed; MIR test binary 34 passed, 0 failed

./scripts/cargo test -p scatto-runtime --lib --locked
113 passed, 0 failed, 19 ignored

./scripts/cargo test -p scatto-cli --test cli --locked
77 passed, 0 failed

./scripts/cargo test -p scatto-conformance --test native_mir --locked
async_process_entry_runs_lazy_nested_and_aggregate_tasks passed, including
join2 success, application error, first-error-wins, already-ready sibling,
zero timeout, positive timeout completion and positive timeout expiry

./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked
exit 0; all workspace test binaries passed, including 77 CLI tests,
34 MIR tests, 7 type-hole tests and native conformance
```

Known limits:

- N=1 only; no parallel execution claim.
- No arbitrary `scope` block, 256-child group or 64 MiB process-wide retained
  payload admission; those remain separate future contracts.
- No composite resource-bearing aggregate cleanup.
- Timeout cancellation is cooperative at checkpoints, not hard preemption.

## M4.5 Linux x86_64 host preflight

Status: ACCEPTED under ADR 0046. Host compilation, linking and the complete
automated test suite are verified on Linux x86_64. Target-kit and release
packaging are implemented under ADR 0061.

ADR 0046 fixes the supported host triples as `aarch64-apple-darwin` and
`x86_64-unknown-linux-gnu` and keeps compilation host-only. Cranelift now
enables only the host architecture (`arm64` or `x86`) rather than carrying both
backends. Linux uses ELF/System V, the existing ABI `0.17.0`, `CC`/`cc`,
`-Wl,--gc-sections` and the native libraries required by the Rust staticlib.

The Linux preflight exposed one real runtime defect and one test-ordering
defect:

- `alloc_raw` returns uninitialized storage. Array and Map data slots now are
  zeroed before publication, so a GC-stress collection cannot interpret
  allocator residue as managed pointers. The regression
  `container_allocations_zero_unwritten_managed_slots_before_gc` verifies
  zeroed slots and successful marking.
- The synthetic cycle test rooted an uninitialized payload before the next
  stress allocation. It now initializes that payload first; the production
  aggregate path was already initialized before rooting.

CI workflow `.github/workflows/ci.yml` runs on Ubuntu 24.04 with the pinned
Rust toolchain, GCC, formatting, Clippy with warnings denied, a serial runtime
ordering check and all workspace targets for `main` pushes, pull requests and
manual dispatches. Feature branches are checked through their pull request
instead of a second push run, superseded runs are cancelled, and documentation
or brand-only commits skip Rust CI. Native conformance is already included in
the all-targets workspace suite and is not rerun as a duplicate step. The
release workspace build runs only for version tags and manual dispatches,
avoiding an optimized build on every merge. Cargo/Rustup and target caches stay
under `.cache/`.

Successful Actions run `46163259536` at commit `aef25dc`:

```text
rustc 1.97.1 (8bab26f4f 2026-07-14)
cc (Ubuntu 13.3.0-6ubuntu2~24.04.1) 13.3.0

cargo fmt --all -- --check
exit 0

cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

cargo test -p scatto-runtime --lib --locked -- --test-threads=1 --nocapture
94 passed, 0 failed, 13 ignored

cargo test --workspace --all-targets --locked
exit 0; all workspace test binaries passed, including 54 CLI tests

cargo test -p scatto-conformance --locked
exit 0; native MIR 6 passed/1 ignored and native spike 1 passed

cargo build --release --workspace --locked
exit 0
```

The complete job took 10m12s including a cold optimized build. This does not
claim a Linux performance baseline, macOS ARM64 CI, cross-compilation, musl,
Linux arm64 or Windows support. The macOS suite remains locally green under the
same changes.

### M4.5 internal release packaging

ADR 0061 resolves G029. `scatto-release` packages the current host compiler,
runtime sidecar, schemas, useful documentation, project licenses, notices and
version/target manifests into deterministic toolchain and target-kit archives.
The archives carry a full source commit, component hashes, SHA-256 sidecars and
`signed: false`. The original 2026-11-29 artifacts were internal and not
published as GitHub Releases. D169/ADR 0131 now allows unsigned version-tag
releases with incomplete notices disclosed; no tag release has been created.

Implementation commit: `46515b5` (`feat(m4.5): add deterministic host release
packaging`).

Local macOS arm64 verification on 2026-11-29:

```text
rustc 1.97.1
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked
exit 0; all workspace test binaries passed, including 77 CLI tests,
9 MIR/native tests with 1 benchmark ignored and native spike passed

./scripts/cargo build --release -p scatto-cli -p scatto-runtime \
  -p scatto-release --locked
exit 0

scatto-release package ...
source_commit=46515b58eb1fb0170f4c5f0c5868885346970105
toolchain=scatto-0.1.0-aarch64-apple-darwin.tar.gz
toolchain_sha256=e54202c0e897d26682efe086a436064f8940c8c1a6f04ff38ead4c4d744a4a65
target_kit=scatto-target-aarch64-apple-darwin-abi-0.20.0-0.1.0.tar.gz
target_kit_sha256=9675a2586dbcd976731e005d844105f9bb0085328763a3c3788b059fc2843888

repeat package:
toolchain_sha256=e54202c0e897d26682efe086a436064f8940c8c1a6f04ff38ead4c4d744a4a65
target_kit_sha256=9675a2586dbcd976731e005d844105f9bb0085328763a3c3788b059fc2843888

scatto-release smoke --archive <toolchain archive> --work-dir <clean directory>
status=ok; extracted check --json, build, run, doctor --json and --version --json
passed; run stdout exactly "42\n"; ABI/target metadata matched
```

The original `.github/workflows/release.yml` run for `v*` tags and manual
dispatch built and smoke-tested Linux x86_64 and macOS arm64 artifacts, then
uploaded unsigned private workflow artifacts without a GitHub Release. D169/ADR
0131 later adds tag-only GitHub Release publication after both package jobs;
manual dispatch continues to upload workflow artifacts only.

The first hosted release run, `46258877158` at commit `a4c4a78`, completed
successfully in 5m25s. Both `Package aarch64-apple-darwin` and
`Package x86_64-unknown-linux-gnu` passed every step: release tests, optimized
toolchain build, deterministic packaging, extracted smoke without Cargo/Rust,
and unsigned artifact upload.

ADR 0089/D125 adds SPDX JSON and third-party notice generation in commit
`95e9c75` plus final notice hardening commit `fb9c694` (local, not push-verified).
Both artifacts are included in both archives and the output directory;
`release-manifest.json` is schema 3. The SBOM validates against the pinned SPDX
2.3.1 schema and uses `NOASSERTION` for missing/non-SPDX Cargo license values,
listing their raw strings without a license conclusion. The notice generator
preserves the owner-authored preamble, bundles root license and
NOTICE/COPYRIGHT files into short content-addressed paths that fit both tar
root lengths (`L/<32-hex>` for license texts, `N/<32-hex>` for notice/copyright
texts; full digest and original basename remain in the document), and
enumerates unresolved packages. The initial local snapshot at `fb9c694`
recorded 246 third-party packages, 3 resolved and 243 unresolved; 155 license
texts, 3 notice/copyright files and 532,049 bundled bytes. At that snapshot
`complete=false` and publication was blocked; D169/ADR 0131 later authorizes an
unsigned release that preserves this incomplete status. This slice has not yet
run in hosted release CI. Local
verification:

```text
./scripts/cargo fmt -p scatto-release -- --check
exit 0

./scripts/cargo test -p scatto-release --locked --offline
16 passed, 0 failed, 2 ignored

./scripts/cargo test -p scatto-release --locked --offline -- --ignored
2 passed; SPDX inventory 273 packages, 11 NOASSERTION; notices inventory 246 packages, 3 resolved, 243 unresolved

./scripts/cargo clippy -p scatto-release --all-targets --locked --offline -- -D warnings
exit 0

./scripts/cargo build --release -p scatto-cli -p scatto-runtime -p scatto-release --locked --offline
exit 0; scatto --version --json reported ABI 0.24.0, target aarch64-apple-darwin

CARGO_NET_OFFLINE=true target/release/scatto-release package --compiler target/release/scatto --runtime target/release/libscatto_runtime.a --source-root . --output .cache/m45-notices-a --source-commit fb9c694dd25319991f8f836cba21f4a6a14fcc7a
CARGO_NET_OFFLINE=true target/release/scatto-release package --compiler target/release/scatto --runtime target/release/libscatto_runtime.a --source-root . --output .cache/m45-notices-b --source-commit fb9c694dd25319991f8f836cba21f4a6a14fcc7a
identical output hashes across the two directories; source commit fb9c694dd25319991f8f836cba21f4a6a14fcc7a
SPDX SHA-256 both runs: 42b9afa5ddb3a1018029eba5f110193f4beade4314e0270e6da5add645c3e8ba
THIRD_PARTY_NOTICES.md SHA-256 both runs: 9d76932e8edd5a850d9ce0cfb119372ef79f3e63071fa2268a6a3a6e4fa6d3a8
toolchain SHA-256 both runs: f8372f655d94d7c6850cdbc561d1f34b8754076b9bf34c941b52890976053bcc
target-kit SHA-256 both runs: f60cb312df28e7475ccd5e1087186df909197c8912c552bfba4680bf8d7dcda6

target/release/scatto-release smoke --archive .cache/m45-notices-a/scatto-0.1.0-aarch64-apple-darwin.tar.gz --work-dir .cache/m45-notices-smoke
status=ok; extracted check/build/run/doctor/version smoke passed
```

#### SPDX validation and optional SQLite adapter follow-up (`e731ef7`)

The strict SPDX parser now uses the pinned `spdx` crate and emits its exact
embedded license-list version (`3.29.0`) in `creationInfo.licenseListVersion`.
Unknown license/exception identifiers and unresolved `LicenseRef` expressions
become `NOASSERTION` with their raw Cargo declaration retained. SPDX document
namespace is derived from the serialized document identity, including target,
version, source commit, creation time, lock inventory and optional adapter
dependencies. Unit regressions cover unknown identifiers, unresolved refs,
namespace changes for adapter selection/lock changes and byte-stable output.

The local real-workspace inventory was refreshed:

```text
./scripts/cargo test --locked --offline -p scatto-release
26 passed, 0 failed, 2 ignored.

./scripts/cargo test --locked --offline -p scatto-release --lib -- --ignored --nocapture
2 passed; expanded-workspace SBOM audit (selected roots
`scatto-net-adapter` and `scatto-http-server-adapter`): 309 package records,
13 `NOASSERTION` licenses. This is a broader root selection than either
packaged variant below. Base notices: 281 package entries, 5 resolved, 276
unresolved, 169 license texts, 5 notice/copyright files, 585,307 bundled
bytes.
```

With Rust 1.97.1, the release compiler (`0.1.0`, ABI `0.32.0`, target
`aarch64-apple-darwin`), runtime and SQLite adapter ABI v6 were packaged twice
per variant using `CARGO_NET_OFFLINE=true`, fixed `--sbom-created
2026-12-03T00:00:00Z`, and source commit `e731ef7f52e31a93c7d07a802c701f1728c433ea`.
Repeated output hashes matched for both variants.

| Variant | SBOM packages / NOASSERTION | Notice packages resolved / unresolved | SBOM SHA-256 | Notices SHA-256 | Toolchain SHA-256 | Target-kit SHA-256 |
|---|---:|---:|---|---|---|---|
| Base (no optional adapter) | 308 / 13 | 281 / 5 / 276 | `f3d28dfd87c15931abf92ada9ee138fcf2b7cfb815669197a03749c6a353f7ed` | `237f70cb736a201c0b938d181f8d3a289da294b23b9234c8483ac29cda608b58` | `9aedf82fbeb7cd29dad890a11c068c78f6f07f9b22f58b643c28a650c61a30d9` | `c52632937ead296060becd49478c24cae34dc882a51981c3c3fe9c479ce32a52` |
| SQLite ABI v6 | 315 / 16 | 287 / 5 / 282 | `6e9ab2ab080393e505781b1f59f11e2ee12a6832d45223cfec9ba80e21c4aa1b` | `cdfc5245ab7d482fec2398157821d18941f5e3dc23a40d58e4fcad088c509c72` | `6519fad78d6df47a3c3aee20e95ce45bcde6e00178effe0ea8ec22f34bf0d3af` | `1f4809a0b0012e926f4994b90c684c5921b214805087248160c9446263ae26da` |

The two namespace values differed as required for their different component
sets. `scatto-release smoke` passed on both extracted toolchain archives. The
SQLite bundle was then used without either archive environment variable to
build and run `crates/scatto-cli/tests/fixtures/sqlite-basic`; output was
`42\n42\n0\n`. Artifacts are unsigned; 276 base / 282 SQLite notice entries
remain unresolved and are disclosed with `complete=false`. D169/ADR 0131
permits publishing them without a signature or claiming completeness. No tag
release or hosted CI was run. No home server was used.

#### Linux x86_64 package replay (`c71c8a8`, OrbStack emulation)

The clean committed snapshot `c71c8a8` was built in Docker image
`rust:1.97.1-bookworm` with `--platform linux/amd64`; OrbStack itself reports
`linux/aarch64`, so this is x86_64 emulation rather than native Linux hardware.
Source, Cargo home and target output were mounted from `/Volumes/SSD`.

The container used the clean snapshot mounted at `/work/scatto` and the SSD
cache directory `/Volumes/SSD/Codex/scatto/.cache/m45-docker-linux-c71c8a8`
(also mounted at `/cache` for the release unit test). Commands executed:

```text
cargo test --locked -p scatto-release
26 passed, 0 failed, 2 ignored.

cargo test --locked --release -p scatto-conformance --test native_mir
10 passed, 0 failed, 1 ignored.

cargo build --release --locked -p scatto-cli -p scatto-runtime -p scatto-release
cargo fetch --locked --target x86_64-unknown-linux-gnu --manifest-path crates/scatto-sqlite-adapter/Cargo.toml
cargo build --release --locked --offline --target x86_64-unknown-linux-gnu --manifest-path crates/scatto-sqlite-adapter/Cargo.toml
python3 scripts/write_sqlite_adapter_metadata.py --archive /Volumes/SSD/Codex/scatto/.cache/m45-docker-linux-c71c8a8/target/x86_64-unknown-linux-gnu/release/libscatto_sqlite_adapter.a --target x86_64-unknown-linux-gnu
/Volumes/SSD/Codex/scatto/.cache/m45-docker-linux-c71c8a8/target/release/scatto-release package --compiler /Volumes/SSD/Codex/scatto/.cache/m45-docker-linux-c71c8a8/target/release/scatto --runtime /Volumes/SSD/Codex/scatto/.cache/m45-docker-linux-c71c8a8/target/release/libscatto_runtime.a --sqlite-adapter /Volumes/SSD/Codex/scatto/.cache/m45-docker-linux-c71c8a8/target/x86_64-unknown-linux-gnu/release/libscatto_sqlite_adapter.a --source-root . --output /Volumes/SSD/Codex/scatto/.cache/m45-docker-linux-c71c8a8/package --source-commit c71c8a8220450c8b8995d23a1135b084f1d2722f --sbom-created 2026-12-03T00:00:00Z
/Volumes/SSD/Codex/scatto/.cache/m45-docker-linux-c71c8a8/target/release/scatto-release smoke --archive /Volumes/SSD/Codex/scatto/.cache/m45-docker-linux-c71c8a8/package/scatto-0.1.0-x86_64-unknown-linux-gnu.tar.gz --work-dir /Volumes/SSD/Codex/scatto/.cache/m45-docker-linux-c71c8a8/release-smoke
```

Packaging completed and wrote the release manifest; extracted smoke returned
`status=ok`. A second package run with identical inputs produced byte-identical
toolchain archive, target kit, SBOM and notices. Linux package inventory: 314 SBOM records, 16
`NOASSERTION`; 286 notice entries, 5 resolved and 281 unresolved; `complete=false`.
The toolchain archive SHA-256 is
`2cdf537310951fa87e973743b5f63b6651dbc1a01f87609869ba03c3dc608bfb`; target-kit
SHA-256 is `d374b0616270d7b3e7287a29f268264fe845d04ffbb14b587af0b628bc92612b`;
SBOM SHA-256 is `3f607a6f066992f1a0e73a11ee5e4149a5de27a4faddfe2ba232a6745f19aef`;
notices SHA-256 is `db5c3a10db1dc66946e10b054ca729bb48ac069d0739a0b1ffd4c382cde8c76d`.
Native x86_64 hardware and hosted release CI remain unverified; no GitHub CI
was triggered.

#### Tag-based unsigned publishing (D169 / ADR 0131)

The release workflow now creates a GitHub Release only for a pushed
`vMAJOR.MINOR.PATCH` tag, after both target package jobs succeed and the
package manifests match the tag. Manual workflow dispatch still only uploads
workflow artifacts. The asset-preparation script verifies target coverage,
shared source commit, archive hashes/sizes and sidecars; it attaches target-
qualified SBOMs, notices and manifests and writes release notes that disclose
unsigned status, `NOASSERTION` and the incomplete notice inventory. The release
uses the repository's existing visibility. No tag has been created or release
workflow run.

Local validation:

```text
python3 scripts/test_prepare_release_assets.py
3 tests passed.

python3 -m py_compile scripts/prepare_release_assets.py scripts/test_prepare_release_assets.py
exit 0.

ruby -e 'require "yaml"; YAML.load_file(ARGV.fetch(0), aliases: true); puts "release.yml YAML syntax: ok"' .github/workflows/release.yml
release.yml YAML syntax: ok.

git diff --check
exit 0.
```

## M4.3c Session option builders (slice 1)

Runtime ABI `0.25.0` adds `std.http.session_options` and
`std.http.with_redirect_origin` as pure compiler-recognised builders returning
`Result<SessionOptions, HttpError>`. `SessionOptions` is a pointer-free managed
bytes payload with a 32-byte versioned header; origins are canonical HTTPS
authority records with the default port removed. Pool counts are bounded to
64/16, idle age to 1000..=300000 ms, origins to 32 records of at most 2048 bytes
each, and reserved bytes and forged origin records fail closed as
`HttpError.Protocol`. Invalid pool settings return `Protocol`; malformed,
non-HTTPS, userinfo, wildcard, path/query/fragment or malformed-port origins
return `InvalidUrl`. `with_redirect_origin` roots the managed options and origin
operands across allocation and treats duplicate canonical origins as
idempotent. Adapter ABI remains `3`: this slice adds no adapter symbol and no
session I/O. Evidence: runtime unit tests for bounds, canonicalization,
idempotence, overflow, forged payload and reserved words; type and MIR tests for
signatures, spans and verifier rejection; a native runtime-only conformance
program printing `0/1/2` for valid, invalid-origin and invalid-pool paths.

Verification on macOS arm64 with Homebrew Rust/Cargo `1.97.1` (the repository
wrapper's isolated `1.97.1` toolchain was absent), using
`CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target-m43c-options-integration`:

```text
cargo fmt --all -- --check
exit 0

cargo test -p scatto-types --test m4_3c --locked --offline
3 passed, 0 failed

cargo test -p scatto-mir --test m4_3c --locked --offline
2 passed, 0 failed

cargo test -p scatto-runtime --lib http::tests --locked --offline
8 passed, 0 failed

cargo test -p scatto-conformance --test native_http \
  native_session_options_builder_reports_canonical_and_error_paths \
  --locked --offline
1 passed, 0 failed

cargo clippy --workspace --all-targets --locked --offline -- -D warnings
exit 0

cargo test --workspace --all-targets --locked --offline
exit 0; all enabled tests passed, including native HTTP 7/7,
native HTTP server 4/4 and runtime 183 passed, 22 ignored by design
```

## M4.3c sessions and ResponseStream — VERIFIED

The implementation rebased from the SSD M4.3c worktree adds per-session
clients/cookie jars/pooling and task-owned `HttpSession` cleanup (runtime ABI
`0.26.0` / `0.28.0`, client adapter ABI `4`), repeated response headers
(runtime ABI `0.27.0`), and bounded pull-based `ResponseStream` (runtime ABI
`0.29.0`, adapter ABI `5`). ADR 0102/D140 and ADR 0103/D141 record the owner-
approved task ownership exceptions. Compiler lowering, verifier, Cranelift,
runtime and adapter code cover session create/get/close, stream open/pull/status/
headers/close, per-stream cancellation and async while-checkpoint cleanup.

Limits: 4096 sessions per process, 300 cookies and 256 KiB estimated storage
per jar, a 4096-byte generated Cookie header, 64 streams per session/process,
one pending pull per stream, 1 MiB maximum chunk, and cumulative body limits.
Session operations use adapter ABI `4`; stream entry points advance the shared
adapter ABI to `5`. The base runtime remains free of HTTP/TLS client
dependencies and N>1 remains disabled.

Verification is complete on macOS arm64 and Linux x86_64. The Linux run used
an OrbStack `linux/amd64` container (x86_64 emulation on the M4 host), Rust
1.97.1 and Go 1.26.11, with the source archive at `de5f5f0988191791e022865e2877cadd89ca2613`.
That commit is an ancestor of current `main` (`908ed9c`); no M4.3c runtime,
compiler, adapter or conformance files changed between them.

Linux gates run against the clean source archive:

- `cargo test --workspace --all-targets --locked --offline`: 75 test-suite
  summaries, 1080 passed, 0 failed, 34 ignored; native HTTP/TLS 18/18 and
  native HTTP server 4/4.
- `cargo clippy --workspace --all-targets --locked --offline -- -D warnings`:
  exit 0. The optional network adapter test-support lint also passed.
- macOS arm64: `cargo fmt --all -- --check` passed; targeted CLI, network,
  runtime, MIR, types and conformance suites passed, including native HTTP/TLS
  18/18 and server 4/4.
- Linux release archive and target kit use runtime ABI `0.29.0`, target
  `x86_64-unknown-linux-gnu`; extracted package smoke reported
  `PACKAGE_SMOKE=PASS`. Archive SHA-256:
  `9c501f0c3ad8be69423f5d27539a4f2a3429bd701e0fb51754afdb45f2c8e093`.
  Target-kit SHA-256:
  `69196272c913b346559e3b0b2895c06e7592fd18a455f2cf8ce6e0255c39575d`.

The verified package artifacts and machine-readable reports are retained on
the SSD under
`/Volumes/SSD/Codex/scatto/release-artifacts/scatto-0.1.0-m43c-linux-x86_64-de5f5f0/`.
This closes M4.3c only; the broader M4.3 raw-socket profile stays staged, and
M4.5 tag publication is now permitted unsigned under D169/ADR 0131 with the
incomplete third-party notice inventory disclosed; no tag release has been
created. Sigstore attestation remains optional and deferred.

#### M4.3c drained stream transport reuse

The optional adapter keeps active `session_stream` agents isolated. After a
successful EOF completion and worker join, it may retain one fully drained
stream client per live session; a later sequential stream may reuse that
transport. Partial reads, protocol/timeout errors, and cancellation shut down
the stream agent instead. Session close drains any cached agent. The existing
buffered `session_get` pool remains separate, and closing one active stream
does not shut down sibling transports.

Focused local TLS verification:

```text
./scripts/cargo test --locked --offline -p scatto-net-adapter --features test-support completed_session_stream_reuses_connection_and_session_close_drains_idle_pool
1 passed; two sequential streams used the same TCP connection, then session close removed the cached stream client.

./scripts/cargo clippy --locked --offline -p scatto-net-adapter --features test-support --all-targets -- -D warnings
exit 0.

./scripts/cargo build --locked --offline --release -p scatto-net-adapter --features test-support
exit 0.
```

## M4.3b Request options and custom headers

Status: VERIFIED on macOS arm64 and Linux x86_64 for the approved ADR 0083/D120
slice. Runtime ABI is `0.24.0` and the opt-in client adapter is ABI `3`.

The compiler recognises three pure helpers:
`std.http.options(timeout_ms, max_redirects, max_body_bytes)`,
`std.http.header(name, value)` and
`std.http.with_header(options, header)`. `RequestOptions` version 2 is a
bounded immutable managed byte payload with a 32-byte header followed by
length-prefixed header records. Names and values are ASCII-validated; framing
and hop-by-hop fields are rejected. `with_header` preserves insertion order,
allows duplicate ordinary headers, and fail-closes with
`HttpError.Protocol` on overflow. `scatto_net_adapter_submit` copies the
borrowed header records before returning and retains no managed pointer.

Evidence: HIR/type/MIR/runtime tests cover exact signatures, root publication,
record order, duplicates, invalid fields, the 64-header bound and the public
`Protocol` error path. Native local-TLS conformance performs a real request
with `http.options` + `http.header` + `http.with_header` and observes the
custom header on the server. `cargo fmt --all -- --check`, workspace Clippy
with `-D warnings` and `cargo test --workspace --all-targets --locked` pass.
Linux x86_64 verification used archive SHA-256
`749436ceb2c9366b5c9f8ccd41b541e79be2df44be30473ffb0a5b536e06d74b` on commit
`f75eb86`: formatter and Clippy were clean; the complete workspace suite was
green with the test-support network adapter and server adapter; `native_http`
passed 6/6 and `native_http_server` passed 4/4.

## M4.3 advanced-net adapter spike (historical feasibility evidence)

Owner approved the high-level policy on 2026-12-01: safe defaults must not
remove capabilities; users may explicitly configure HTTPS redirect origins,
cookie/session behavior, bounded cancellable pull streaming, and bounded
connection pooling with explicit shutdown. Exact source signatures, resource
bounds and the redirect credential policy are now locked under ADR 0090/D126.
At spike time, client-adapter ABI `4`, session I/O, cookies and source-level
streaming remained staged. The current implementation is recorded in the M4.3c
section above.

The test-only adapter spike landed locally in `5dc6275` and `1897801`; the
bounded persistent-Agent slice is `fa1fb22`, and pull-stream feasibility test
is `0cd1d76` (all local, not pushed). The pinned `ureq` transport rejects HTTPS-to-HTTP downgrade,
enforces `max_redirects`, strips Authorization and Cookie across a cross-origin
redirect while retaining ordinary headers, and keeps no cookie jar across
independent requests. A keep-alive local TLS server observes two accepted
connections for two sequential calls before pooling was introduced. A retained
`scatto-net::Client` now pools through explicit bounded `PoolOptions` (default
10 idle connections, 3 per host, 15-second idle age; caps 64 total, 16 per
host, age 1..=300 seconds); zero connection counts disable idle reuse.
`Client::shutdown` closes idle and in-flight connections and makes later
requests fail closed. The module-level `get()` remains one-shot. Commit
`afc6423` adds a Rust-side `RedirectPolicy`: exact HTTPS origins (32 entries,
2 KiB each), same-origin default, origin check before the next socket opens,
and a per-request redirect cap of 20. Cross-origin hops forward no caller
headers; duplicate Location values and nonstandard 3xx statuses fail closed or
remain final responses. This policy is not yet carried in the Scatto
`SessionOptions` payload. `RedirectAuthHeaders::Never` remains set in both
production and test builders.

`Body::into_reader` tests prove pull reads, incremental byte limits and prompt
connection release on drop; those tests were transport feasibility evidence
before source-level support landed. The current session/stream API and its gates
are recorded above. Raw TCP/UDP socket APIs remain undefined pending a separate
owner contract; the existing “Socket affine” extension describes adapter-owned
native connections.

Verification on macOS arm64: `./scripts/cargo fmt -p scatto-net -- --check`,
`./scripts/cargo test -p scatto-net --locked --offline` (23 unit + 2 stream + 4 validation
tests), `./scripts/cargo test -p scatto-net --features test-support --locked
--offline`, `./scripts/cargo clippy -p scatto-net --all-targets --all-features
--locked --offline -- -D warnings` and adapter `cargo check` passed. The two
streaming tests passed on an isolated SSD target with:

```text
CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target-m43-stream ./scripts/cargo test -p scatto-net --test stream_body --locked --offline
2 passed; the subagent repeated this target 50 times with identical results
```

No Scatto source API, runtime ABI or compiler change was made by these
transport slices; the source-level M4.3c contract is recorded separately in
ADR 0090/D126.

## M4.4 Local HTTP server: bounded serving and packaging

Status: M4.4 is VERIFIED on macOS arm64 and Linux x86_64. Slice 1 is complete;
commits `30645af` and the M4.4 hardening commit contain the source API, static
server dispatch and bounded native hardening. ADR 0082/D119 is owner-accepted.
M4.4 landed on runtime ABI `0.23.0`; M4.3b used runtime ABI `0.24.0`, and the
M4.3c SessionOptions builder slice advances the current runtime ABI to
`0.25.0`. The optional server adapter remains ABI `1`.

Implemented across `30645af` and the M4.4 hardening commit:

1. Compiler-recognised `std.http_server` nominal values, constructors,
   accessors, affine `Server`, static named async dispatch and the structured
   `run` driver.
2. Source-level `start`/`stop` and real `next`/`reply` operations over the
   optional adapter. A local source program serves GET/POST, body echo,
   404/405, duplicate headers, explicit 501 for unknown methods and a final
   `ServerAction.Stop` response on `127.0.0.1`.
3. Runtime `network_listen` exact-tuple enforcement before bind. Missing,
   malformed, mismatched and direct-process policies fail without binding.
4. Cooperative cancellation of an idle `next` accept, terminal reply/stop
   result propagation, bounded reactor wake failure, server-operation cleanup
   when a task is removed, and temporary managed-value rooting under
   `SCATTO_GC_STRESS=1`.
5. Server adapter reject/stop generation checks and copied completion buffers;
   the base runtime still has no link-time reference to the server archive.
6. Request-level bounded failures are answered on the offending connection
   without terminating the listener: malformed input `400`, request deadline
   `408`, body cap `413` and header cap `431`. A later valid request is still
   served; a disconnected partial request is dropped and the accept loop
   continues.
7. The adapter operation queue is bounded. Saturation returns `SUBMIT_LIMIT`
   without creating a completion for the rejected operation; accepted
   operations remain cancellable and drain exactly once.
8. The run driver arms the configured handler deadline when the handler task is
   created. A checkpoint cancellation caused by that deadline is reported as
   `ServerError.Timeout`, not as a successful run.
9. Optional network/server adapter archives can be packaged beside the compiler
   and in the target kit. The extracted smoke runs a real Scatto
   `std.http_server` program with `network_listen` and an external client.
10. A client disconnect between request delivery and reply is reported as an
    I/O/timeout failure, and the same listener accepts a subsequent request.
11. Reactor idle waiting is measured with a poll counter: one initial poll,
    no repoll during the idle interval, and exactly one resume after the
    external reactor wake.

Verification on macOS arm64 27.3 with Rust 1.97.1 and Linux x86_64:

```text
macOS: cargo test -p scatto-http-server -p scatto-http-server-adapter --locked
11 + 8 passed, 0 failed

cargo test -p scatto-runtime --lib --locked -- --test-threads=1
171 passed, 0 failed, 22 ignored

SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE=target/release/libscatto_http_server_adapter.a \
  cargo test -p scatto-conformance --test native_http_server --locked
4 passed, 0 failed

Linux x86_64: same HTTP server/adapter suites -> 11 + 8 passed;
native_http_server -> 4 passed.

scatto-release package ... --net-adapter ... --http-server-adapter ...
scatto-release smoke --archive <toolchain> --work-dir <clean directory>
macOS toolchain smoke: ok, sha256 ce5a05c8...f249a
Linux toolchain smoke: ok, sha256 4537f500...5d238

cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0
```

The native conformance test links the real optional adapter and validates
GET/POST, body echo, duplicate `X-Multi` headers, 404, 405, 501, `Stop`,
bounded 400/408/413/431 handling with continued service, a disconnected partial
request, a native handler-deadline timeout, and denial without the exact
`network_listen` tuple. All native cases run the server child with
`SCATTO_GC_STRESS=1`. Archive selection now has tests for client-only,
server-only and both optional adapters; packaging embeds each adapter with a
component hash. The final documentation/status commit records this verification;
the disconnect-during-handler and idle poll/wake gates have deterministic tests
on both supported hosts.

## M5.1 Distinct types, transparent aliases and refinements

Status: the documented M5.1 subset is implemented under provisional ADR
0071/0084/0085 and accepted ADR 0087/0088; D108/D121/D122 remain OPEN pending
owner review, while D123/D124 and D018 are locked. Casts, generic aliases,
generic distinct declarations, float/aggregate underlyings and String-length
predicates stay explicitly staged with E0003.

The parser, HIR, checker, layout, MIR verifier and Cranelift support nominal
distinct types over Bool, fixed-width integers, String and Bytes. `pub` is
optional on the declaration; construction uses the exact underlying type,
`.value` explicitly unwraps to it, and no implicit conversion exists between
the underlying type and a distinct type or between distinct types. Every
distinct value retains its nominal identity while using the underlying layout
and Map-key hash/equality representation. Managed distinct values delegate
root/container descriptors to the underlying String or Bytes object. MIR
wrap/unwrap operations are verifier-checked; code generation forwards the
underlying machine value without a runtime wrapper. The initial slice did not
change the runtime ABI (`0.22.0` at the time); M4.4 subsequently bumped it to
`0.23.0`, and M4.3b then bumped it to `0.24.0`.

Negative coverage checks generic aliases, generic/refinement forms and
float/aggregate underlyings with E0003 spans; constructor mismatches use E2001,
constructor arity uses E2006, invalid `.value` access uses E2005, and duplicate
or conflicting declarations use E1002. Forged MIR with a wrong nominal or
underlying type is rejected. Checked casts, methods, generic distinct
declarations, generic aliases, float/aggregate/opaque underlyings and unchecked
conversions are not implemented. The distinct-type decisions remain open until
D108/D121/D122 and ADR 0071/0084/0085 receive owner review; D123 and ADR 0087
record the accepted alias contract.

ADR 0088/D124 adds refined types declared as `type Name = Type where
predicate`, using the predicate grammar fixed by docs/16 (`self` comparisons
and `self in a..=b`). `Name.try_from(value)` is the only constructor and
returns `Result<Name, RefinementError>`; the MIR lowering evaluates the same
comparisons at runtime before wrapping the value. Direct `Name(value)`
construction and empty predicate domains report `E2031`. Refined values keep
the underlying layout, nominal identity and Map-key representation; `.value`
exposes the underlying value. `self.len` is rejected on integer underlyings
(`E2005`) and String-length predicates remain staged with `E0003`.

Refinement evidence: `scatto-types` m5_1 (14 tests, including nominal identity,
Map keys, direct-constructor and empty-domain rejection), the parser suite,
two new `fixtures/type/fail` cases pinning E2031 spans, a native CLI case that
accepts `Port.try_from(1024)` and rejects `Port.try_from(70000)`, and the
shipped `examples/refinement.sctt`, which prints `8080` through `scatto run`.

The executable `examples/user_id.sctt` checks and runs through the CLI, builds
a distinct `UserId`, uses it as a Map key, compares nominal values and prints
`42`.

Verification on `main` at M5.1 refinement commit `c8305b3` (2026-12-01):

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked --offline
exit 0; all workspace targets passed, including 110 CLI integration tests,
the native alias/distinct/refinement cases, 10 native MIR tests (1 ignored),
and the native HTTP/server conformance suites
```

ADR 0084 scalar-underlying verification landed at commit `941b997` and used
archive SHA-256
`89caeaf45756523cbefd5899196c49320142c26872bffae714219c3a8fb607c2`.
On macOS arm64, formatter and workspace Clippy were clean and
`cargo test --workspace --all-targets --locked` passed, including 106 CLI
tests and the native Bool/I32 distinct test. On Linux x86_64, the formatter,
workspace Clippy, full workspace suite, `native_http` (6/6) and
`native_http_server` (4/4) also passed with the test-support adapters.

ADR 0085 managed-underlying verification landed at commit `11d1302` and used
Linux archive SHA-256
`cacc9b081f6efac8598d98b1b11720952f17870cee5d515bd56af831baaa3f4e`.
On macOS arm64, formatter, workspace Clippy and `cargo test --workspace
--all-targets --locked` passed; the native distinct managed test survived
`SCATTO_GC_STRESS=1`, and the `m5_1` and layout suites were green. On Linux
x86_64, formatter and workspace Clippy were clean; the focused `m5_1` (8/8),
layout (9/9) and native distinct (3/3) suites passed, and the complete
workspace suite was green with the test-support network adapter and the built
server adapter archive.

A follow-up CLI case exercises `distinct String` through a function parameter
and return, a struct field and an `Option<Name>` payload under
`SCATTO_GC_STRESS=1`, with map allocations between publication and use.
It passed on macOS arm64 and on Linux x86_64 from the `8c5d517` archive
(SHA-256
`2ba4f99d77b6574eb39e13d9223befea9c11a859ee11a984af215d2620c71816`),
where `m5_1` was 9/9 and workspace Clippy stayed clean.

ADR 0087 transparent-alias verification landed at commit `a3e47c1`. Alias
declarations resolve to their exact target types in parameters, returns,
struct fields, distinct annotations and Map keys; alias chains resolve, while
cycles and missing targets are rejected. On macOS arm64, formatter and
workspace Clippy were clean and `cargo test --workspace --all-targets
--locked` passed with 109 CLI tests, 11 `m5_1` tests and the native alias
program printing `42`. On Linux x86_64, formatter, workspace Clippy and the
full workspace suite passed from archive SHA-256
`cbd2f6c3ee9a7f355bfa70b53e5361a4b0b814694583cfb7f0c8e28b711bef8c`;
the native alias CLI case and `release_map_update_keeps_unique_and_aliased_values_correct`
also passed.

## M5.2 Typed holes and semantic CLI

Status: VERIFIED. ADR 0057 implements the first typed-hole slice:
`HOLE_EXPR` parsing, deterministic module-local `HoleId` values in HIR,
contextual `E5001` diagnostics, a poisoned continuation record and build/run
blocking before MIR. No runtime ABI or source code generation changed.

Implementation commit: `eb176ae` (`feat: check typed holes`).

Semantic query and MCP implementation commit: `1ff5b60` (`feat(m5.2): add
semantic queries and MCP stdio`).

Implemented:

- `??name` is an expression; `??` without a name is `E0002`.
- HIR preserves the source name and assigns `(module, ordinal)` identity across
  functions in the module.
- The checker records one `TypedHole` per ID with span and expected type when
  available. A missing expected type is reported explicitly.
- Holes poison their own result while checking continues, so independent type
  errors are retained.
- Generic template/instance visits do not duplicate the diagnostic or record.
- The canonical formatter keeps `??name` adjacent and idempotent.
- The checked-in `examples/hole.sctt` remains negative with `E5001`.

ADR 0058 adds diagnostics schema v2 and the bounded schema-v1 `inspect-hole`
contract. The checker retains checked bindings, moved state, allowed effects,
resource/task obligations and deterministic exact-type candidates; the CLI
rejects stale revisions and cross-query pagination tokens, caps responses at
64 KiB/200 candidates and shares the project revision algorithm with the
semantic database.

ADR 0063 adds read-only `context`, `inspect`, `references` and `impact` over a
checked project snapshot. Canonical IDs use
`package::module_path::function|struct|enum::name`; `module.name` is accepted
only when unique. The schemas are `schemas/context.schema.json`,
`schemas/inspect.schema.json`, `schemas/references.schema.json` and
`schemas/impact.schema.json`. Responses use the same 64 KiB/200-item bounds,
revision checks and opaque query-bound cursors.

ADR 0064 adds `scatto mcp`, using `rmcp` 3.12.0 with server, stdio and macro
features and Tokio 1.54.1. The server fixes its canonical project root and
exposes `scatto_context`, `scatto_inspect`, `scatto_check`,
`scatto_references`, `scatto_impact` and `scatto_inspect_hole`. The real-binary
integration test lists the exact tool set, invokes all six tools, verifies
typed-hole and diagnostics-v2 output, and rejects a root outside the server
scope.

ADR 0065 closes the remaining slice with explicit, revision-aware inputs:

- `scatto fix --safe --dry-run --json [--revision H]` is dry-run only and
  emits non-overlapping compiler-safe edits with exact BLAKE3 source hashes.
  Review fixes are counted, not emitted. The command never writes source.
- `scatto test-plan --changed PATH... --json [--revision H]`,
  `scatto test --affected --changed PATH... [--plan|--json]` and the normal
  `scatto test` share the checker's test inventory. Changed paths are explicit;
  no Git or other VCS state is inspected. Changed source modules propagate
  transitively through checked calls and module imports to dependent tests.
  Changed test modules select their own tests. Missing modules, a changed
  module without discoverable tests, a manifest/lock/non-source path, a path
  absent from the snapshot, or an incomplete check snapshot forces the full
  suite instead of a false-green empty selection.
- `--json` and `--plan` are read-only and never execute tests. A real
  `test --affected` run executes exactly the planned IDs.
- MCP exposes `scatto_propose_fix` and `scatto_test_plan` as read-only tools
  with the fixed root, stale-revision rejection and bounded output. No tool
  applies edits or executes tests.
- The schemas are `schemas/extensions/proposed-fix.schema.json` and
  `schemas/extensions/test-plan.schema.json`.

Closing verification:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked
exit 0; all workspace test binaries passed, including 82 CLI tests and
2 agent-action tests
```

Targeted evidence so far:

```text
./scripts/cargo test -p scatto-types --test m5_2 --locked
6 passed, 0 failed

./scripts/cargo test -p scatto-cli --test cli \
  typed_holes_are_reported_by_check_and_block_build --locked
1 passed, 0 failed

./scripts/cargo test -p scatto-fmt --test fixtures --locked
2 passed, 0 failed

./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test -p scatto-conformance --test type_fixtures --locked
2 passed, 0 failed

./scripts/cargo test -p scatto-conformance --test parse_fixtures --locked
3 passed, 0 failed

./scripts/cargo test --workspace --all-targets --locked
exit 0; all workspace test binaries passed, including 73 CLI tests and
6 scatto-types M5.2 tests
```

GitHub Actions run `46245556809` at commit `0a0bd8d` completed successfully in
3m43s. Linux x86_64 passed format, Clippy, serial runtime tests, all workspace
targets and native conformance; the release build remained skipped because the
push was not a version tag or manual dispatch.

Current M5.2 verification at `1ff5b60`:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test -p scatto-cli --test cli --locked
79 passed, 0 failed

./scripts/cargo test --workspace --all-targets --locked
exit 0; all workspace test binaries passed, including 79 CLI tests,
7 scatto-types M5.2 tests, 113 runtime tests with 19 ignored and the
native conformance suite

./scripts/cargo test -p scatto-conformance --locked
8 harness tests, 2 HIR, 8 native MIR with 1 ignored, 1 native spike,
3 parse fixtures and 2 type fixtures passed

./scripts/cargo build --release -p scatto-cli -p scatto-runtime \
  -p scatto-release --locked
exit 0 in 56.00s
```

## M5.3 Go importer: inventory and partial typed IR

Status: IN PROGRESS; bounded inventory, partial type facts, and seven narrow
deterministic rewrite rules are implemented; broader conversion and
equivalence gates remain open. Accepted ADR 0091/D127 records the no-execution
inventory protocol; ADR 0092/D128 bounds partial type facts and GO-008 through
GO-013. D149/ADR 0111 enables selected local workspace imports. Owner-approved
D156/ADR 0118 adds the bounded GO-002 sentinel subset; importer version
0.12.0 adds its verifier metadata while keeping protocol 2 and existing artifact schema versions. Importer tests,
`go vet`, the CLI all-targets suite and CLI Clippy pass on the current checkout.

`scatto rewrite scan SOURCE --from go --out NEW_DIR` invokes the standalone
`scatto-go-importer` through protocol 2 after checking helper identity and
protocol. It writes `manifest.json`, `inventory.json` and `migration-ir.json`.
The Go helper uses only standard-library parser/type packages. It resolves
standard-library export data under GOROOT and recursively checks same-module
source imports; cross-module/third-party imports and cycles remain blocked.
Scatto forwards only an explicitly configured `GOCACHE` and sets
`GOPROXY=off`/`GOSUMDB=off` for the helper. It does not execute project code,
run `go generate`, or access the network. If standard-library export data is
not cached, the package remains blocked while syntax inventory is retained.
The syntax inventory records source hashes, modules,
license file names, imports, declarations/ranges, tests, build constraints,
generated markers, cgo/unsafe, native files and parse diagnostics. The
partial IR resolves packages with standard-library or same-module imports,
provided they have no build variants, generated sources, cgo/unsafe or native
inputs; all other cases carry explicit block reasons. Bounds are 50,000 Go
files, 16 MiB per file and 512 MiB total.
Symlinks and common generated/build directories are not traversed. Output
must be a new, non-overlapping directory and is published from staging.

GO-008 emits the exact pure comparison of an `int64` parameter against a
decimal integer literal. Importer version 0.10.0 added GO-013 for zero-argument
functions returning one exact built-in `int64` decimal constant, GO-012 for pure `int64`
identity functions and GO-011 for zero-argument functions returning
predeclared Bool literals; GO-009 handles composed pure Bool predicates from
one to four parameters with `!`, `&&`, `||`, `==` and
`!=`, preserving Go AST grouping and limiting expression-tree depth to 64. The
verifier enumerates all Bool combinations, up to 16 per four-parameter function.
GO-010 compares two built-in `int64` parameters with `<`, `<=`, `>`, `>=`,
`==` or `!=`; it does no arithmetic and preserves operand order. GO-011 accepts
zero-argument functions returning only the predeclared Bool constants. GO-012
maps a direct single-parameter `int64` identity and never performs arithmetic,
preserving every signed input. The verifier records its results as JSON signed
integers alongside Bool results for the earlier predicates.
GO-013 accepts only a decimal literal or direct unary-minus decimal literal
whose resolved constant fits signed 64-bit; names, expressions, conversions
and calls remain manual.
Implementation commit `bbef59b` adds GO-012 import/conversion and typed Int64
verification support. GO-013 uses `go/types` to confirm the exact built-in
`int64` result and constant representability before rendering canonical decimal
Scatto source. It recognizes decimal literals and one direct unary minus only;
named constants, constant expressions, conversions and calls stay manual.
D129/GO-009 and D130/GO-010 are now LOCKED; their importer
near-miss tests and conversion tests passed, and M5.4 end-to-end verification
covers GO-009's complete four-parameter Bool matrix. D136/GO-011 and
D142/GO-012 are also LOCKED on the same recorded M5.4 end-to-end evidence;
D148/GO-013 amends D133 to add one zero-input Int fixture per constant helper.
D148/GO-013 is owner-approved; implementation and M5.4 signed-boundary
verification evidence are recorded below.

D156/ADR 0118 implements GO-002 only for the single `int64` guard/sentinel
shape: the non-nil error must be one immutable, unexported package-level
`errors.New` sentinel used only by that branch. Conversion emits
`Result<Int, FunctionError>` with a closed enum tag and preserved message;
dynamic, wrapped, typed-nil, reassigned and multiply-used errors stay manual.
Importer tests verify the candidate and keep unsafe near-misses manual. The
CLI integration test validates scan/plan/report/conversion schemas and
type-checks the generated target. Importer version 0.12.0 adds GO-002 verifier
metadata while preserving protocol 2 and artifact schema versions. The importer
suite and `go vet` pass on macOS and OrbStack Linux x86_64. The current GO-002
CLI integration and all CLI all-target tests pass on macOS (34 unit, 126 CLI,
1 LSP and 2 SQLite tests); CLI Clippy and formatter pass. A broader Linux CLI
all-targets attempt previously stalled in subprocess cleanup and is not counted
as passing; the full-workspace Linux evidence for D149 predates GO-002.

Verified on macOS arm64 with Rust 1.97.1 and Go 1.26.1:

```text
cd tools/scatto-go-importer && GOCACHE=/Volumes/SSD/Codex/scatto/.go-cache GOMODCACHE=/Volumes/SSD/Codex/scatto/.go-mod-cache GOTOOLCHAIN=local GOPROXY=off GOSUMDB=off go test -count=1 ./...
pass

cd tools/scatto-go-importer && GOCACHE=/Volumes/SSD/Codex/scatto/.go-cache GOMODCACHE=/Volumes/SSD/Codex/scatto/.go-mod-cache GOTOOLCHAIN=local GOPROXY=off GOSUMDB=off go vet ./...
pass

./scripts/cargo fmt --all -- --check
pass

./scripts/cargo test --locked --offline -p scatto-cli --all-targets
34 unit, 126 CLI, 1 LSP, 2 SQLite tests passed, including GO-002 automatic and custom fixtures

./scripts/cargo clippy --locked --offline -p scatto-cli --all-targets -- -D warnings
pass

Linux OrbStack, Go 1.26.1, Rust 1.97.1:
go test -count=1 ./... && go vet ./...
pass

cargo test --locked --offline -p scatto-cli --test cli go002_closed_sentinel_errors_convert_to_a_tagged_result -- --exact
1 passed after final message-comparison hardening. The test ran in the local
`scatto/m43c-linux:rust-1.97.1` container with SSD-mounted Go/Cargo caches and
`CARGO_TARGET_DIR=/workspace/scatto/target-linux-go002`.
```
`scatto rewrite convert` stages these candidates into a new Scatto library
after checking the scanned Go snapshot and type-checking the generated project.
Calls, literals, comments, methods and other unmatched symbols remain
manual/blocked. `scatto rewrite report` validates the same snapshot and reports
package/symbol readiness without modifying migration artifacts. Neither Go nor
generated Scatto programs are run by conversion; reports leave behavior
equivalence explicitly unverified. The IR records local `depends_on` edges
and a deterministic `conversion_order` that topologically orders resolved
packages, dependencies first, with lexical tie-breaking; blocked packages and
cycles are omitted. The helper remains optional and is not a compiler
dependency.

D146/ADR 0108 is owner-approved. The converter formats each candidate with
`scatto-fmt` before composing `src/converted.sctt`; schema-v2 reports record a
half-open generated UTF-8 byte range (`target_start_byte`, `target_end_byte`)
per converted symbol. `rewrite verify` reformats fresh candidates and checks
the ranges against the exact generated source. Version-1 conversion reports
must be regenerated with `scatto rewrite convert`; source and scan snapshot
remain unchanged. The finite fixture report still records
`equivalence: unverified`.

D148/ADR 0110 implements GO-013 for zero-parameter functions returning one
built-in `int64` decimal literal, optionally negated, with a value inside the
signed 64-bit range; named constants, constant expressions, conversions and
all calls remain manual.

D149/ADR 0111 is owner-approved. The implementation now parses a bounded root
`go.work`, validates selected local module roots/toolchains, requires declared
cross-module `require` edges, preserves Go `internal` visibility, and records
the workspace snapshot and dependency order. Go importer tests pass locally;
`go vet` and the CLI scan/plan/report/convert integration test pass on macOS
arm64. The integration test validates all seven artifact schemas, verifies a
GO-012 identity candidate in a cross-module workspace with five bounded
fixtures, and checks that editing `go.work` changes the snapshot hash. The full
CLI crate suite and Clippy pass. Full workspace `--all-targets` tests pass after building the
optional HTTP server adapter and supplying its archive explicitly. On Linux
x86_64 in OrbStack, the full workspace `--all-targets` suite passes with 1123
passed, 0 failed and 34 ignored across 78 test binaries; full-workspace Clippy
with `-D warnings`, formatter and Go importer tests/vet pass. Network, external
modules, replacements/exclusions and build hooks remain blocked.

After the full-workspace run, test-only commit `c584517` extended the workspace
integration test through `rewrite verify` for a GO-012 candidate in `app` with
a local `shared` import. The exact test
`go_workspace_scan_resolves_selected_local_modules_offline` passes on both
macOS arm64 and Linux x86_64; the latter ran against `main@c584517`.

Verified with Go 1.26.1 and SSD-backed Go caches:

```text
GOCACHE=/Volumes/SSD/Codex/scatto/.go-cache GOMODCACHE=/Volumes/SSD/Codex/scatto/.go-mod-cache GOTOOLCHAIN=local GOPROXY=off GOSUMDB=off go test -count=1 ./...
pass

GOCACHE=/Volumes/SSD/Codex/scatto/.go-cache GOMODCACHE=/Volumes/SSD/Codex/scatto/.go-mod-cache GOTOOLCHAIN=local GOPROXY=off GOSUMDB=off go vet ./...
pass

./scripts/cargo fmt --all -- --check
pass

./scripts/cargo test --locked --offline -p scatto-cli --test cli go_workspace_scan_resolves_selected_local_modules_offline -- --exact
1 passed

./scripts/cargo test --locked --offline -p scatto-cli --all-targets
33 unit, 125 CLI, 1 LSP, 2 SQLite tests passed

./scripts/cargo clippy --locked --offline -p scatto-cli --all-targets -- -D warnings
pass

./scripts/cargo build --locked --offline -p scatto-http-server-adapter --release
pass; target/release/libscatto_http_server_adapter.a

SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE=/Volumes/SSD/Codex/scatto/scatto-spec/target/release/libscatto_http_server_adapter.a ./scripts/cargo test --locked --offline --workspace --all-targets
exit 0; full workspace suite passed
```

Linux x86_64 used the official Go 1.26.1 archive
`go1.26.1.linux-amd64.tar.gz` (SHA-256
`031f088e5d955bab8657ede27ad4e3bc5b7c1ba281f05f245bcc304f327c987a`) mounted
read-only in the existing `scatto/m43c-linux:rust-1.97.1` OrbStack image.
The Linux workspace build used an SSD-local clean source archive, Cargo/Go
caches and target. Inside the container, with `GOROOT=/opt/go`,
`GOCACHE=/go-cache`, `GOMODCACHE=/go-mod-cache`,
`CARGO_HOME=/cargo-home`, `CARGO_TARGET_DIR=/workspace/scatto/target` and
`CARGO_INCREMENTAL=0`:

```text
cd tools/scatto-go-importer && go test -count=1 ./...
pass

cd tools/scatto-go-importer && go vet ./...
pass

cargo fmt --all -- --check
pass

cargo build --locked --offline -p scatto-http-server-adapter --release
pass

SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE=/workspace/scatto/target/release/libscatto_http_server_adapter.a cargo test --locked --offline --workspace --all-targets
78 test binaries; 1123 passed, 0 failed, 34 ignored

cargo clippy --locked --offline --workspace --all-targets -- -D warnings
pass

After test-only commit c584517:
cargo test --locked --offline -p scatto-cli --test cli go_workspace_scan_resolves_selected_local_modules_offline -- --exact
1 passed on Linux x86_64 and macOS arm64
```

Follow-up M5.3 slice implements the formatter requirement from `docs/08`: each
candidate is independently passed through `scatto-fmt` before concatenation,
and D146 target ranges are computed over those formatted bytes. Formatter
errors fail conversion before publication. Added coverage checks a deliberately
noncanonical two-function source, a multibyte `é`, disjoint byte ranges and
formatter idempotence; the end-to-end GO-010 conversion and GO differential
verifier continue to pass with the formatted output.

Verification on macOS arm64 with Rust 1.97.1 and SSD-backed Cargo paths:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo test --locked --offline -p scatto-cli --lib rewrite::tests::converted_source_is_formatted_before_utf8_ranges_are_recorded -- --exact
exit 0; formatter canonicalizes both candidates, UTF-8 byte ranges slice the exact functions, and formatting the combined output is idempotent.

./scripts/cargo test --locked --offline -p scatto-cli --test cli go010_convert_cli_writes_and_type_checks_integer_predicate_library -- --exact
exit 0

./scripts/cargo test --locked --offline -p scatto-cli --test cli rewrite_verify_compares_only_generated_pure_candidates_on_bounded_fixtures -- --exact
exit 0; finite GO-008..012 fixtures pass and a tampered target range is rejected.

./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D warnings
exit 0

./scripts/cargo test --locked --offline -p scatto-net --lib
exit 0; all 34 transport tests pass, including the TLS redirect case below.
```

The full workspace all-target run stopped in `scatto-net` at the unrelated
`duplicate_location_headers_are_rejected` test with zero server requests.
That exact test then passed in isolation and the complete 34-test `scatto-net`
suite passed; this first full-workspace run is not recorded as green. The
previous full-workspace pass predates only this formatter integration slice.

Verification on macOS arm64:

```text
(cd tools/scatto-go-importer && GOCACHE=/Volumes/SSD/Codex/scatto/.go-cache GOMODCACHE=/Volumes/SSD/Codex/scatto/.go-mod-cache GOTOOLCHAIN=local GOPROXY=off GOSUMDB=off go test ./...)
exit 0; 17 tests passed, including composed one-to-four-parameter GO-009 candidates, the depth bound and near-misses, GO-010 candidates, GO-011 constants, GO-012 identities and near-misses, dependency-first ordering and cycle exclusion

python3 -m json.tool schemas/extensions/go-importer-migration-ir.schema.json
exit 0

cargo fmt --all -- --check
exit 0

cargo build -p scatto-http-server-adapter --locked
exit 0; produced target/debug/libscatto_http_server_adapter.a for native server conformance

cargo test --workspace --locked
exit 0; all workspace tests passed, including 113 CLI integration tests, 180 runtime tests (22 ignored), 4 native HTTP server tests and conformance fixtures

CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/m53-go-dependency-plan/target cargo test -p scatto-cli --locked
exit 0 after plan and convert were added; 27 CLI library tests, 115 CLI integration tests and 1 LSP stdio test passed

CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/m53-go-dependency-plan/target cargo clippy -p scatto-cli --all-targets --locked -- -D warnings
exit 0

cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

(cd tools/scatto-go-importer && GOCACHE=/Volumes/SSD/Codex/scatto/.go-cache GOMODCACHE=/Volumes/SSD/Codex/scatto/.go-mod-cache GOTOOLCHAIN=local GOPROXY=off GOSUMDB=off go build -o ../../target/debug/scatto-go-importer .)
exit 0

GOCACHE=/Volumes/SSD/Codex/scatto/.go-cache SCATTO_GO_IMPORTER=/Volumes/SSD/Codex/scatto/scatto-spec/target/debug/scatto-go-importer /Volumes/SSD/Codex/scatto/m53-go-scan/target/debug/scatto rewrite scan <fixture> --from go --out <new-output>
exit 0; standard-library `strings` import resolved offline, hashes matched, GO-008 previewed and the arithmetic near-miss stayed manual.

SCATTO_GO_IMPORTER=/Volumes/SSD/Codex/scatto/scatto-spec/target/debug/scatto-go-importer /Volumes/SSD/Codex/scatto/m53-go-scan/target/debug/scatto rewrite scan <same-module-fixture> --from go --out <new-output>
exit 0; two packages in one module resolved recursively and the leaf predicate stayed a GO-008 preview.

scatto rewrite convert <migration-dir> --module example.test/adult --source <Go-root> --out <new-library> --mode deterministic --json
exit 0; GO-008 was type-checked into a fresh library, `Add` was listed as manual, LICENSE was copied after digest verification, report marked equivalence unverified, and original Go source SHA-256 remained unchanged.

```

GO-009 and migration report additions were checked separately:

```text
cargo test -p scatto-cli rewrite_
exit 0; 4 CLI library tests and 4 integration tests passed, including read-only report and stale-snapshot rejection.

cargo test -p scatto-cli --test cli go009_convert_cli_writes_and_type_checks_library -- --exact
exit 0; GO-009 was discovered by the real importer, converted into a new type-checked library, source remained unchanged, and the report left equivalence unverified.

go test ./...
exit 0; all 15 importer tests passed, including methods and named Bool types remaining manual.

cargo fmt --all -- --check
exit 0
```

GO-010 was checked separately:

```text
cargo test -p scatto-cli --test cli go010_convert_cli_writes_and_type_checks_integer_predicate_library -- --exact
exit 0; GO-009 and GO-010 were produced by the real importer, converted into one type-checked library, and the source remained unchanged.

go test ./...
exit 0; all 16 importer tests passed, covering six comparison operators, reversed operands, near-misses and target-name collisions.

cargo fmt --all -- --check
exit 0
```

The protocol-2 same-module smoke additionally confirmed two resolved packages,
the recorded local import edge, and the dependency-first order in CLI output.
This remains planning evidence, not source conversion or differential
equivalence.

D146 source-map verification on the integrated main checkout (`519a5d2` plus
uncommitted source-map changes, D145 and two local performance commits) used
Rust 1.97.1 and SSD-backed Cargo cache/target. The clean-source candidate
tests were previously exercised on `1cc8348`; the following targeted tests
were rerun after D145 was present on the shared checkout:

```text
./scripts/cargo test --locked --offline -p scatto-cli --lib rewrite::tests::go008_conversion_writes_a_new_type_checked_library_and_unverified_report -- --exact
exit 0; generated range slices match the exact emitted UTF-8 source.

./scripts/cargo test --locked --offline -p scatto-cli --test cli go_conversion_report_schema_keeps_conversion_equivalence_unverified -- --exact
exit 0; schema v2 requires target spans and still rejects equivalence overclaims.

./scripts/cargo test --locked --offline -p scatto-cli --test cli go010_convert_cli_writes_and_type_checks_integer_predicate_library -- --exact
exit 0; five supported candidates receive ordered, in-bounds generated ranges.

./scripts/cargo test --locked --offline -p scatto-cli --test cli rewrite_verify_compares_only_generated_pure_candidates_on_bounded_fixtures -- --exact
exit 0; 57 automatic and 6 custom fixtures pass; verifier rejects a tampered target start offset.

./scripts/cargo test --workspace --all-targets --locked --offline
exit 0 with `SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE=/Volumes/SSD/Codex/scatto/target/debug/libscatto_http_server_adapter.a`; all enabled workspace targets pass, including CLI 123/123, D145 SQL row-kind 2/2, runtime 199 passed/23 ignored, native HTTP 18/18 and native HTTP server 4/4.

./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --locked --offline -p scatto-cli --all-targets -- -D warnings
exit 0
```

The first workspace run without the explicit server-adapter archive had 122
CLI tests pass and stopped at the four HTTP-server fixtures because their
harness could not locate the archive. Rebuilding the adapter and setting the
`SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE` path resolved this test setup issue; the
complete rerun passed. The combined checkout also passed workspace Clippy
with `-D warnings` after this all-targets run.

`scatto rewrite plan MIGRATION_DIR [--json]` now reads the three artifacts
without writing. It checks matching snapshot hashes, rejects symlink/non-file
or over-128-MiB artifact inputs, verifies the dependency-first order, and emits
schema-v1 JSON or concise human output. The CLI test confirms a valid plan,
blocked-package/candidate reporting, no output files written, and rejection
of a mismatched snapshot.

## M5.4 Go differential fixture verification

Status: VERIFIED for deterministic differential fixtures. ADR 0095 defers the
optional model-assisted rewrite adapter; X2.4 model-assisted ask is a separate
planned slice.
ADR 0095/D133 was owner-approved on 2026-12-01; D148/ADR 0110 amends its
candidate set to include GO-013 zero-input Int constants. The verifier supports
bounded custom input cases and typed Int-result comparisons. D156/ADR 0118
authorizes GO-002 conversion; its tagged-result differential slice is implemented
with boundary inputs, exact sentinel identity/tag/message checks, and structured
report values. The importer tests, `go vet`, schema parsing and formatting pass.
The focused unit `go002_reports_sentinel_tag_and_message_mismatches` proves that
a different sentinel tag or a message mismatch yields `fixture_failed`. The
`go002_custom_expected_errors_require_the_exact_sentinel` unit rejects both a
wrong custom expected tag and message. The CLI integration validates the
custom fixture schema and rejects a wrong expected sentinel tag before
generated code executes. The Go package contains one candidate for each of the
six supported comparison operators; all 30 automatic boundary fixtures and 7
custom fixtures match on macOS and OrbStack Linux x86_64.
The exact GO-002 integration (six operators, 30 automatic and 7 custom cases)
passes on macOS and OrbStack Linux x86_64. A clean SSD source snapshot at
`4f10e67` passed CLI all-targets (37 unit, 127 CLI, 1 LSP, 2 SQLite), CLI
Clippy with `-D warnings`, and workspace formatter check. The Go importer tests
and `go vet` pass on macOS and Linux. The full Linux CLI suite was not rerun for
the latest GO-002 expansion; the exact integration passes there. Every report
remains finite fixture evidence and does not claim universal equivalence.

Final clean-snapshot gates (macOS arm64; archive of commit `4f10e67`, both
source snapshot and target on `/Volumes/SSD`):

```text
SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/scatto-spec/target-m54-verification ./scripts/cargo test --locked --offline -p scatto-cli --all-targets
exit 0; 37 unit, 127 CLI, 1 LSP, 2 SQLite tests passed

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/scatto-spec/target-m54-verification ./scripts/cargo clippy --locked --offline -p scatto-cli --all-targets -- -D warnings
exit 0

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/scatto-spec/target-m54-verification ./scripts/cargo fmt --all -- --check
exit 0
```

`scatto rewrite verify MIGRATION_DIR --module IMPORT_PATH --source GO_ROOT
--converted NEW_DIR --approve-execution --offline [--json]` rechecks the full
Go snapshot and individual source-file hash, validates the conversion report,
and rejects a converted target file that differs from the fresh candidates.
It copies only the exact accepted candidate declarations into generated Go and
Scatto harnesses under a temporary directory on the same volume. For GO-002 the
Go harness reconstructs only the immutable sentinel from its checked literal
metadata. It never runs the source project's entrypoint, test suite, imports,
generators or build scripts.
The report separates compile/type-check/run status from per-input results and
marks the original suite `not_run`; `fixture_passed` covers only finite
recorded inputs and is not a proof of universal equivalence. Bool and signed
Int results retain their JSON scalar types. Optional `--fixtures CASES.json`
adds validated Bool/Int64 inputs and expected results to the automatic matrix;
GO-002 also accepts structured expected success or exact sentinel error
objects. GO-011 adds one zero-input automatic fixture per accepted constant
helper; GO-012 checks signed identity boundaries and GO-013 checks exact
zero-input constants. Unsafe IDs and wrong-typed inputs are rejected before
harness generation. With `--json`, failed stages return a structured report.

Verification on macOS arm64:

```text
CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target cargo test --offline --locked -p scatto-cli rewrite_verify
exit 0; existing integration covers GO-009/011/012/010 in one type-checked library, all 16 inputs for a four-parameter GO-009 function, six custom typed cases and tamper/stale-snapshot rejection. A separate GO-013 integration test converts exact 0, `i64::MIN` and `i64::MAX` functions, leaves named-constant/arithmetic/hex/unary-plus/parameter near-misses manual, then runs one zero-input Int fixture per candidate and checks exact signed results.

CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target CARGO_BUILD_JOBS=1 cargo clippy --offline --locked -p scatto-cli --all-targets -- -D warnings
exit 0

(cd tools/scatto-go-importer && GOCACHE=/Volumes/SSD/Codex/scatto/.go-cache GOMODCACHE=/Volumes/SSD/Codex/scatto/.go-mod-cache GOTOOLCHAIN=local GOPROXY=off GOSUMDB=off go test -count=1 ./...)
exit 0; 19 importer tests passed, including GO-013 boundary candidates, exact signed-range rejection and manual near-misses.

cargo fmt --all -- --check
exit 0

python3 -m json.tool schemas/extensions/go-verification-report.schema.json
exit 0

python3 -m json.tool schemas/extensions/go-verification-fixtures.schema.json
exit 0
```

The complete workspace all-targets suite and workspace Clippy also pass with
D145 included; details are recorded in the M5.3 integration entry above.

GO-013 end-to-end verification is a separate `scatto-cli --test cli`
integration test. It scans, converts and verifies three zero-parameter
functions returning `0`, `i64::MIN` and `i64::MAX`; the generated report has
three GO-013 candidates and three passing typed Int fixtures. Named constants,
arithmetic, hex literals, unary plus and a parameterized constant function
remain manual.

Refreshed macOS arm64 verification from clean source snapshot `b29e858`:

```text
SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/scatto-spec/target/m54-go013 ./scripts/cargo test --offline --locked -p scatto-cli --all-targets
exit 0; CLI unit 38, CLI integration 127, LSP 1 and every CLI SQL/Map target passed, including GO-013 and GO-002.

SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/scatto-spec/target/m54-go013 ./scripts/cargo clippy --offline --locked -p scatto-cli --all-targets -- -D warnings
exit 0.

./scripts/cargo fmt --all -- --check
exit 0.

GOCACHE=/Volumes/SSD/Codex/scatto/.cache/go-build GOMODCACHE=/Volumes/SSD/Codex/scatto/.cache/go-mod GOTOOLCHAIN=local GOPROXY=off GOSUMDB=off go test -count=1 ./...
exit 0.

GOCACHE=/Volumes/SSD/Codex/scatto/.cache/go-build GOMODCACHE=/Volumes/SSD/Codex/scatto/.cache/go-mod GOTOOLCHAIN=local GOPROXY=off GOSUMDB=off go vet ./...
exit 0.
```

The D170 workspace all-targets and workspace Clippy gate was run after GO-013
landed and passed; its exact output is recorded in the M5.5 D170 evidence
above. Linux x86_64 hardware is not claimed; the GO-002 matrix has passed in
OrbStack `linux/amd64` emulation. `fixture_passed` remains finite evidence, not
universal equivalence.

## M5.5 SQL typed values and validation

Status: IN PROGRESS; the first codec slice is implemented without an ABI
change. ADR 0105/D143 defines driver-independent `std.sql` names over the
existing closed `SqlValue` representation and preserves `std.sqlite` aliases.
The API documents exact tag conversions and SQLite Bool-as-INTEGER behavior;
schema inference and reflection remain excluded. A generic driver interface
and explicit row-schema validation remain open design work. D170/ADR 0132
routes pure `std.sql` codecs through the base runtime under ABI `0.33.0`, so
they no longer require the optional SQLite adapter. Database operations remain on the SQLite dispatcher and retain their adapter
requirement. The SQLite fixture now has a manual two-column `ValueRow` decoder that checks width, decodes Int/Text by position,
and rejects short and wrong-tag projections without reflection or generated
mapping. ADR 0106/D144 records this explicit contract; declarative schemas and
generic drivers remain open.

Verification on macOS arm64:

```text
cargo fmt --all -- --check
exit 0

CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/m53-go-bool-predicate/target cargo test --offline --locked -p scatto-cli --test cli sql_value_codecs_type_check_without_sqlite_import -- --exact
exit 0; all six constructors/conversions type-check, a mismatched Bool tag propagates DbError, both namespace aliases accept the same SqlValue identity, and build without the optional adapter sidecar reports its requirement before linking.

CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target cargo test --offline --locked -p scatto-cli --test cli sqlite_source_fixture_checks_and_requires_optional_adapter -- --exact
exit 0; std.sqlite source API type-checks and runs, `std.sql`/`std.sqlite` codec aliases interoperate, and SQLite Bool binding reads back as Int 1.

CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target cargo test --offline --locked -p scatto-cli --test cli sqlite_explicit_row_decoder_checks_projection_and_tags -- --exact
exit 0; the caller-authored decoder maps a valid two-column row to `ValueRow` and rejects a one-column projection and a Text cell where Int is required.

Native CLI smoke (manual, macOS arm64; adapter built with rusqlite 0.43.0 into the SSD target directory):

```text
std.sql-only fixture with adapter archive: exit 0; stdout is `codecs-ok`, `tag-check-ok` and `codec-main-ok` on separate lines.
SQLite fixture with `--allow filesystem_read --allow filesystem_write`: exit 0; stdout `42\n0\n`; Bool binding reads back through query_int as SQLite INTEGER 1.
```

CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target CARGO_BUILD_JOBS=1 cargo clippy --offline --locked -p scatto-cli --all-targets -- -D warnings
exit 0
```

The full workspace test suite has not been run for this slice.

M5.5 D145/ADR 0107 is implemented: six closed `SqlKind` constructors and
`std.sql.validate_row` check exact row width and each positional storage tag.
The new end-to-end CLI test also verifies no-coercion behavior for SQLite
Bool bindings, all six positional tag mismatches, and rejects forging
`SqlKind` from Int. Declarative schemas and generic drivers remain open.

Verification on macOS arm64:

```text
CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target cargo test --offline --locked -p scatto-cli --test sql_row_kind sql_kind_validates_closed_tags_width_and_sqlite_bool_storage -- --exact
exit 0

CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target cargo test --offline --locked -p scatto-cli --test sql_row_kind sql_kind_descriptor_cannot_be_forged_from_int -- --exact
exit 0; E2001 at bytes 58..59.

CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/target CARGO_BUILD_JOBS=1 cargo clippy --offline --locked -p scatto-cli --all-targets -- -D warnings
exit 0
```

## Audit follow-up

The independent audit snapshot at `docs/archive/SCATTO-AUDIT-2026-11-28.md` remains historical evidence only. On
the live checkout:

- A01 is fixed: `let _ = Result` is rejected as `E2014` before MIR/codegen.
- A02 is fixed: poll wrappers are generated only for actual `TaskCreate`
  targets plus an async process entry, so an unused async declaration with
  parameters no longer breaks codegen.
- A06 is fixed: the design-example parse expectation and the HIR staged-syntax
  fixture reflect M4.1; fmt and Clippy pass.
- A04 is fixed in `8ac156a`: invalid or failed tuple/constructor patterns
  recover every nested binding to `Ty::Error`, suppress cascading local-read
  diagnostics and exclude the malformed arm from exhaustiveness. The
  regression checks that the `Option<String>` mismatch reports only `E2018`
  and that its span is exactly `Ok(value)`.
- A08 is fixed in `d4bb880`: the benchmark harness builds the runtime
  staticlib through Cargo with `--locked --offline --message-format=json`, so
  it uses the same toolchain/target directory and no longer searches for a
  debug `getrandom` rlib. A05 and A07 remain open and require TOCTOU hardening
  and persistent-container complexity work respectively. The current O(n^2)
  repeated-container-append cost remains documented and is not silently marked
  complete.

- A03 is fixed in `1bfa76b` under provisional ADR 0056: Salsa stores the
  immutable Rowan green tree per source, `analyzed_workspace` feeds those
  snapshots to HIR, and `AnalysisStats.syntax_parses` verifies that HIR performs
  no second parse. The project check loader uses the same query graph for its
  one-shot VFS snapshot. Whole-package HIR/check invalidation and lack of
  cross-process reuse remain explicit limits, not claimed as downstream reuse.

- A09 is fixed by `docs/26-getting-started.md`: it records the verified
  compiler/runtime revision and ABI, gives the two-step selective build that
  produces the runtime sidecar, and links two examples exercised through the
  public CLI. The checked-arithmetic source is
  `examples/getting-started/checked-arithmetic.sctt`; a workspace CLI test
  runs generated `hello`, then replaces its source with the checked example
  and executes `check`, `fmt --check`, `test` and `run`.

A03 verification on `1bfa76b`:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked
exit 0; all workspace test binaries passed, including 33 scatto-build
unit tests, 10 scatto-db tests, 5 scatto-lsp tests and 71 CLI tests

target/debug/scatto-bench run --profile quick \
  --case startup --case w0-check \
  --scatto target/release/scatto --runner-id a03-cached-syntax
startup: median 6.044 ms, p95 6.537 ms, 5 samples
w0-check: median 6.427 ms, p95 6.543 ms, 5 samples
2/2 cases executed successfully; no formal performance budget change is claimed
```

GitHub Actions run `46241014971` at commit `1bfa76b` completed successfully in
3m39s. Linux x86_64 passed format, Clippy, serial runtime tests and all workspace
targets. The release build was skipped because the optimized job is reserved
for version tags and manual dispatches.

GitHub Actions run `46241397617` at commit `d8f811d` verified the Rust path
allowlist and completed in 3m29s with the same green steps. Documentation-only
changes no longer match the workflow path filter.

A04 verification on `8ac156a`:

```text
cargo fmt --all -- --check
exit 0

cargo clippy -p scatto-types --all-targets --locked -- -D warnings
exit 0

cargo test -p scatto-types --test m2_1 \
  invalid_pattern_binding_recovers_without_cascading_diagnostics \
  --locked -- --exact
1 passed, 0 failed

cargo fmt --all -- --check && \
cargo clippy --workspace --all-targets --locked -- -D warnings && \
cargo test --workspace --all-targets --locked
exit 0
```

A08 verification on `d4bb880`:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy -p scatto-bench --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test -p scatto-bench --locked
9 passed, 0 failed

CARGO_TARGET_DIR=<empty SSD directory> target/debug/scatto-bench run \
  --profile quick --case startup --scatto target/release/scatto
status ok; ABI 0.18.0; runtime archive built under that target directory
```

A09 verification (compiler/runtime `71676f1`, A09 working tree):

```text
CARGO_TARGET_DIR=<empty SSD directory> \
  ./scripts/cargo build -p scatto-runtime --locked
CARGO_TARGET_DIR=<same empty SSD directory> \
  ./scripts/cargo build -p scatto-cli --bin scatto --locked
exit 0; libscatto_runtime.a and scatto created beside each other

target/debug/scatto --version --json
{"abi":"0.18.0","compiler":"0.1.0","edition":"2026","schema":1,
 "std":"0.1.0","target":"aarch64-apple-darwin"}

target/debug/scatto new hello
created hello
target/debug/scatto check
target/debug/scatto fmt --check
target/debug/scatto test
test tests.smoke::test_smoke ... ok
1 tests passed
target/debug/scatto run
42

# Replace src/main.sctt with the checked-arithmetic example.
target/debug/scatto check
target/debug/scatto fmt --check
target/debug/scatto test
test tests.smoke::test_smoke ... ok
1 tests passed
target/debug/scatto run
42

./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --all-targets --locked
exit 0; all workspace test binaries passed, including 71 CLI tests
and the A09 getting-started test
```

GitHub Actions run `46189460169` at commit `eba5bbd` completed successfully in
8m07s. The Linux x86_64 job passed format, Clippy, serial runtime tests,
workspace tests, native conformance and the release build. It used
`actions/checkout@v7` and `actions/cache@v6`; the obsolete Node.js 20 runtime
warning is absent from the executed steps.

GitHub Actions run `46190882837` at commit `d97af44` verified the optimized
workflow in 3m44s. Format, Clippy, serial runtime tests and all workspace
targets passed; the release build was skipped because this was not a version
tag or manual dispatch. Native conformance remains covered by the all-targets
workspace suite.

## Next ticket

### M6.2 / X3.1-X3.2 SQLite source bridge (partial; remaining work open)

`crates/scatto-sqlite-adapter` is an isolated Rust foundation using pinned
`rusqlite` 0.43.0 and bundled `libsqlite3-sys` 0.40.0. Its local integration
tests use real temporary SQLite files and cover prepared binding of
injection-shaped text, NULL and runtime SQLite type copying, explicit
read-only opens, query statement/parameter validation, bounded busy timeout,
transaction commit/rollback, prevention of writes after an implicit rollback,
raw ATTACH/DETACH/PRAGMA/transaction/savepoint
rejection and single-statement enforcement. SQLite's authorizer provides the
action policy; the `Transaction` wrapper exposes no commit/rollback operation
to the callback. SQL text remains trusted input and this crate is not an SQL
or OS sandbox. Its standalone checks passed 20 unit tests and one doctest.

ADR 0097 adds a first Scatto source bridge: compiler-recognized
`std.sqlite.open_readonly/open_readwrite/query/execute/close`, the closed
`SqlValue` codec/conversion set, typed `DbError`, an affine connection, copied
bounded ABI buffers, optional native archive selection/linkage, and a runtime
bridge that materializes nested arrays with GC-safe rooting. The adapter stays
outside the Scatto workspace and is linked only when checked source reaches
`std.sqlite`. Read-only opens keep SQLite's primary-database readonly flag but
require `FileRead` and `FileWrite` roots and grants because WAL may create or
update `-shm`/`-wal` sidecars. Canonical path/sidecar checks are policy
preflight and retain TOCTOU exposure; they are not an OS sandbox.

Evidence on macOS arm64: `cargo check -p scatto-cli --locked` passed;
`scatto check --locked` on `crates/scatto-cli/tests/fixtures/sqlite-basic`
passed; `scatto build` linked the runtime and adapter archives; restricted
`scatto run --allow filesystem_read --allow filesystem_write` printed `42`
and `0` after a real CREATE/INSERT/SELECT flow. The runtime child reports six
focused SQLite tests, GC stress and Clippy `-D warnings` passed. The adapter
reports 20 unit tests, one doctest and Clippy `-D warnings` passed.

This remains a partial M6.2/X3.1/X3.2 slice. D162 reusable statement
resources are implemented and verified below. D163 source transactions are
implemented and verified on macOS plus local `linux/amd64` emulation; native
x86_64 hardware remains untested. Owner-approved D164 source and adapter gates
pass on macOS and local `linux/amd64` emulation; native x86_64 hardware remains
untested. D165/ADR 0127 now defines cached schema reprepare and the existing
error mapping. Declarative schema/query binding, migration tooling, broader
native Linux coverage and target release packaging remain open.
The adapter's SQL authorizer and Scatto's path preflight do not make SQL text
or the process an OS sandbox.

M3.5 is verified under ADR 0059; its CLI/testkit subset is explicitly moved to
M6.1. M3.6 is verified under ADR 0030. M4.1 is verified for its sequential
scope under ADR 0035. M4.2 is verified for the approved N=1 two-child
join/try_join2/timeout surface under ADR 0060, including sibling cancellation,
first-cause priority, monotonic deadlines and ABI `0.20.0`. Arbitrary scope
blocks, composite resource cleanup, the 256-child/64-MiB scope limits, reactor
I/O and N>1 remain separate contracts; P2a/P2b now provide the registry and
STW rendezvous reference, while production still permits exactly one managed
worker.
M4.3 has a verified internal HTTPS transport foundation under ADR 0066, with
bounded GET, TLS/hostname verification, timeout/redirect/body limits and a
local TLS fixture. ADR 0067 now executes the compiler-recognised `std.http`
surface: a builtin module with trusted Task-returning signatures, an affine
opaque `Response`, an immutable `RequestOptions`, the closed `HttpError` tag
set, lazy HTTP tasks and a generation-checked reactor completion path. Slice S1a
landed at commit
`88e4d6c`: the opaque `RequestOptions`/`Header`/`HttpError` types, the
affine `Response` resource and the http result types are interned with managed
handle layouts `(8, 8)`; `cargo fmt --all -- --check`, Clippy `-D warnings` for
the touched crates and `cargo test --workspace --all-targets --locked` pass.
Slice S1b landed at commit `3a5d31d`: `std.http` is a recognised builtin module
with the five trusted signatures from `17-library-api.md`; `await
std.http.get/body_bytes/body_text` type-check to the awaited Result, require the
`Network`/`Task` effects, consume the affine `Response` (`E4001` on reuse,
`E4002` on a live dropped response) and reject an un-awaited call with `E2001`;
`std.http.defaults()`/`close()` use the synchronous path. MIR now lowers all
five members to dedicated instructions, and the checker wraps Task-returning
HTTP calls before `await` so the awaited value has the documented Result type.
`HttpError.<Variant>` is observable in expressions and patterns, with
exhaustiveness over the ten documented variants, MIR tag verification and a
scalar Cranelift switch; the native timeout matrix matches
`HttpError.Timeout` end to end; this M4.3b slice landed at commit `a14aac6`.
The `Response` close-path
hazard flagged by the
multicore track is closed: only `ReadFile` is closable (`is_closable_resource`),
the checker rejects `using` on a non-closable resource with `E4003` and the MIR
verifier rejects `ResourceClose` on a non-closable resource (unit test plus a
hand-built verifier fixture). `std.http` execution needs an opt-in network
adapter because the default `libscatto_runtime.a` stays TLS-free (ADR 0066).
The owner chose packaging option 2 (decision D102/ADR 0067): an opt-in
`libscatto_net_adapter.a` with `scatto_net_`-prefixed symbols and adapter ABI
`2`. The `scatto-net-adapter` static-library crate
(handshake plus a verified transport entry point that rejects non-HTTPS URLs
before network access) and the thread-safe bounded reactor ingress
`scatto_runtime::reactor::ReactorInbox` (post from any thread, managed-side
drain, generation-checked) are landed and tested. ABI `0.22.0` adds
`scatto_rt_reactor_post`/`scatto_rt_reactor_drain`: post is callable from any
thread without touching the task table, drain runs on the managed thread and
settles a completion under a generation check (stale generation, unknown handle
and terminal task are discarded without touching managed state); applying
records the status and wakes the task through the existing queue.
The execution slice landed at commit `447da60` and adds
`scatto_rt_http_defaults`, `scatto_rt_http_get_task`,
`scatto_rt_http_body_task`, `scatto_rt_http_close` and
`scatto_rt_http_complete`; at that landing `RequestOptions` was a managed
16-byte payload,
`Response` is a generation-checked scalar table handle, and the 24-byte HTTP task
payload holds the 16-byte Result plus a request id. HTTP task creation copies
the URL/options before submitting a function pointer to the adapter reactor;
the adapter copies its input, returns without blocking and calls the runtime
completion callback with an owned body. The top-level await loop drains reactor
completions and waits on the inbox condition variable when no timer is armed,
so the managed poll never performs network I/O. Runtime tests cover success,
timeout, cancellation release, `body_bytes`, `body_text`, UTF-8/body limits and
close consumption; the compiler emits a native object for `examples/http.sctt`
and a manual `scatto run --allow network` against `https://example.com` returned
the live verified body. The committed native local-TLS matrix now covers
`get` + `body_text`, `get` + `body_bytes` through `std.text.from_utf8`,
`std.task.timeout` cancellation of a stalled request and the adapter timeout
path; this matrix landed at commit `114dadd`. The timeout fixture uses the test-support-only
`SCATTO_NET_TEST_TIMEOUT_MS` clamp; ordinary builds keep the documented
30-second default. At that slice no public `RequestOptions` setter existed;
M4.3b now adds the bounded `options`/`header`/`with_header` helpers. The link
plumbing is in place: `SystemLinker::link_objects_with_adapter` links an optional
adapter archive after the base runtime and `resolve_net_adapter_archive` finds
`libscatto_net_adapter.a` beside the compiler (returning `None` when absent);
selection is wired at the precise trigger: the builder links the adapter only
when the checked program actually calls a `std.http` operation (not merely when
it declares the broader `Network` effect), the CLI resolves the adapter beside
the compiler or from `SCATTO_NET_ADAPTER_ARCHIVE`, and a network program without
the adapter fails with `MissingNetworkAdapter`. M4.5 internal release
packaging is verified under ADR 0061, including successful hosted run
`46258877158` on both supported hosts; SPDX SBOM generation is locally verified
under ADR 0089/D125 as amended by D169/ADR 0131: tag publication may proceed
unsigned with unresolved notice entries disclosed and `complete=false`. No tag
release has been created; Sigstore remains optional. X1.1 is verified
under ADR 0047. The X1.2 deterministic public documentation core is verified
under ADR 0048 and its missing-doc plus local-reference check under ADR 0050,
while doctests, external-link checks, doc diff and richer metadata remain
deferred. M5.2 is verified: typed-hole syntax, bounded `inspect-hole`,
read-only `context`/`inspect`/`references`/`impact`, dry-run safe fixes,
explicit-path affected-test planning and eight stdio MCP tools under ADR
0057/0058/0063/0064/0065.
X2.2 now includes the read-only `scatto schema COMMAND... [--json]` slice,
implemented from the live Clap registry and the existing side-effect catalog.
It emits schema v1 with usage, actual arguments, availability and side effects;
unknown commands exit 2. The read-only `scatto explain CODE [--json]` slice
resolves exact code, condition and expected repair from the shared diagnostic
registry under ADR 0069; malformed and unknown codes exit 2. Both outputs are
covered by CLI tests and their checked-in schema-v1 contracts. ADR 0072 adds
the versioned `scatto skills show` guide and Markdown export under OPEN D109.
ADR 0073 adds deterministic human-output `scatto ask QUERY` over the same
verified search evidence under OPEN D110. Owner review remains open; X2.2 is
not complete, and model-assisted ask remains X2.4.

P2a landed at commits `4b8e4c8`/`c6c32d2`: stable worker IDs, published roots,
stop epochs, a serialized STW collector with watchdog and coalesced concurrent
requests. P2b adds worker-exit and native-quiescence rendezvous tests at
`7fe27e3`; the allocation-stress case at `42f2f2c` passed 500 consecutive runs.
The P2c three-worker regression at `20f310c` exercises successful coalesced
collection and a watchdog-aborted rendezvous with 100 repetitions per case;
the latter checks that no epoch or sweep is published and the stop request is
cleared. `./scripts/cargo test -p scatto-runtime --locked p2c_three_worker --
--test-threads=1` passed (2 tests, 200 repetitions total) on macOS arm64.
K=2 remains test-only and no ABI changed. A fresh quick B0/B1 comparison against
`dfcb5bc` recorded `w0-run` +5.52%, `w4-data-run` +1.81% and
`w4-gc-stress-run` +16.45%; build/Go deltas were discarded as host/cache noise.
Raw evidence is under `benches/raw/m4.3b-p2-quick*` and the full ledger is
`docs/implementation/multicore/STATUS.md`.
M3.4 resource and permission tests, managed-runtime tests, async native/CLI
tests, release checks and the B0/B1 harness must remain green.

## R2 proof-gated Map updates

Integrated on the M4.3b `main` base (`f75eb86`) in local branch
`opt/r2-main-integration`. The Release MIR pass selects in-place updates only
for a locally constructed scalar Map whose loaded values and insert results
remain within the same local update chain; all unproven cases keep the
immutable path. Unique insertion uses spare capacity and geometric growth.
The runtime reuses the vacancy from its first probe and performs one table
rebuild after growth. The MIR use analysis also accounts for the M4.4 HTTP
server and request-options instructions.

Validation on the merged head: `cargo fmt --all -- --check`,
`cargo test --workspace --all-targets --locked`, and
`cargo clippy --workspace --all-targets --locked -- -D warnings` passed with
Homebrew Rust/Cargo 1.97.1; the repo wrapper could not find its isolated rustup
toolchain. The full test run used the local HTTP server and network adapter
archives, with `test-support` enabled for local TLS. The performance fixtures
and raw samples are in
`benches/opt/map_growth/` and `benches/raw/opt-map-growth-sweep-*.json`.
On the recorded M4 Pro workload, probe reuse improved paired medians 5.35%
at 4,000 keys and 8.17% at 16,000 keys (8/10 pairs each); Scatto remained
about 12% slower than Rust at 4,000 keys and 38% slower at 16,000. These
results do not support a general speed claim. Runtime-owner review remains
open under ADR 0086.

## R2 object-view cache follow-up

The runtime caches one resolved object view per worker thread, keyed by payload
and the global GC epoch. Worker ownership and safepoint checks still run on
every lookup. The epoch advances at the stop-the-world boundary, invalidating
views on every worker before reclaimed object addresses can be reused. A
cross-worker regression test passes: the second worker's cached view is
rejected after the main worker collects.

On the M4 Pro cache-isolated paired workload, both builds use the same Scatto
compiler binary and differ in the runtime archive. The cache improves median
process time over R2 without the cache by 15.12% at 4,000 keys, 9.56% at 16,000
keys and 15.22% at 4,000 keys × 8. The runtime test, raw data and reproduction runner
are `crates/scatto-runtime/src/lib.rs`,
`benches/raw/map-object-view-cache-ab.json` and
`benches/opt/map_growth/object_view_cache_ab.py`. Relative to Rust, the
candidate is about 10% slower at 4,000 keys, 19% at 16,000 and 32% in the
repeated workload; no general speed claim is made. `cargo fmt --all -- --check`,
`cargo test --workspace --all-targets --locked`, and workspace Clippy with
`-D warnings` passed on the M4.3b merge head using Homebrew Rust/Cargo 1.97.1
and local HTTP server/network adapter archives on SSD.

The follow-up `a80e135` reuses the descriptor layout across map geometry
checks. A cache-isolated A/B on `cefde74` used the same compiler binary and
different runtime archives, with 30 alternating samples per workload. Paired
median wall time improved 10.67% at 4,000 keys, 16.17% at 16,000 and 13.38% at
4,000 × 8 (27/30, 28/30 and 30/30 pairs). The candidate remained about 13%
slower than Rust at 4,000 keys, 22% at 16,000 and 39% in the repeated
workload. Raw samples are in
`benches/raw/map-layout-cache-ab.json`; this is one host and one integer-map
workload.

The merged performance and M5.1 head `485ffac` passed formatter, workspace
Clippy and workspace all-target tests on macOS arm64 and Linux x86_64. Linux
used archive SHA-256
`bc820fc73552bc1699f4156d7d4417440da7ae0dbf0d1bdbc739fea7d0b16221`
and ran `release_map_update_keeps_unique_and_aliased_values_correct` against
the native runtime.

## R2 resize-copy follow-up

Unique Map growth copies the occupied entries as one checked byte range after
validating capacity, stride and table bounds. The table still rebuilds from
the copied keys. A regression inserts 20 managed String keys through two
growth boundaries with GC stress enabled, then collects and verifies all
lookups. Map runtime tests and workspace checks are recorded alongside the
change.

On the M4 Pro, the bulk-copy runtime improved paired median wall time over the
layout-only runtime by 7.22% at 4,000 keys, 7.45% at 16,000 and 5.19% at
4,000 × 8 (30 alternating pairs). The power-of-two stride specialization
measured separately at 8.98%, 7.28% and 7.98% over the bulk-copy runtime (20
pairs); stride 24 remains on the division fallback. Raw evidence:
`benches/raw/map-growth-bulk-copy-ab.json` and
`benches/raw/map-capacity-power-two-ab.json`. Rust remains faster in these
workloads, so the results stay workload-specific.

With both optimizations enabled, a 20-pair comparison against the layout-only
runtime improved paired medians 8.53% at 4,000 keys, 7.95% at 16,000 and
8.28% at 4,000 keys × 8. The combined build remained about 6%, 16% and 27%
slower than Rust respectively. Raw data is in
`benches/raw/map-growth-final-ab.json`.

## M6.2 SQLite scalar query fast path

Ticket: D137 / ADR 0099. SQLite adapter ABI 2 adds
`std.sqlite.query_int(connection, sql, params)` which
returns the first row's single SQLite INTEGER value through a scalar adapter
ABI, avoiding nested `Array<Array<SqlValue>>` materialization. Empty results
map to `DbError.NotFound`; non-INTEGER storage classes and multiple columns
map to `TypeMismatch`. The call retains read-only statement checks, parameter
binding/count limits, the adapter authorizer and panic boundary, runtime native
boundary, and the same GC-rooted connection/SQL/parameters inputs.

Evidence: adapter tests cover first-row behavior, NotFound, multiple columns,
REAL storage class, parameter-count mismatch and rejected write statements.
The CLI SQLite fixture type-checks with this API. A release Scatto build and
run linked the release runtime/adapter archives in a temporary project and
printed `42` then `0`. Workspace test/Clippy/fmt evidence is recorded in the
implementation commit. The performance effect is unmeasured pending the
separate benchmark runner; no speed claim is made here.

## M6.2 SQLite direct two-integer scalar query

Ticket: D138 / ADR 0100. Adapter ABI 3 adds
`std.sqlite.query_int2(connection, sql, first, second) -> Result<Int, DbError>`.
It accepts exactly two integer bind parameters and returns the first row's one
SQLite INTEGER column using a direct two-i64 adapter ABI call. It preserves
the read-only policy, authorizer, first-row/NotFound behavior, exact-SQL cache
policy, one-entry prepared-statement cache, panic/native boundaries and GC
roots for the connection and SQL. It avoids the managed parameter array and
parameter wire encode/decode used by `query_int`.

Evidence: all 26 SQLite adapter tests pass, including direct ABI, scalar
contract, parameter-count, column-count, storage-class, write rejection and
cache-key separation cases. `cargo check` and Clippy with warnings denied pass
for HIR, MIR, runtime and Cranelift; adapter tests and Clippy pass. The CLI
SQLite fixture type-checks. A release native Scatto build linked release
runtime and adapter archives and printed `42` then `0` with the fixture's
manifest filesystem roots granted. Comparative performance remains pending;
no speed claim is made before the cached-scalar profile.

## M6.2 D162 reusable SQLite statements — VERIFIED

Implementation commit: `8702cdf` (`feat(sqlite): add reusable prepared statements`).

Owner-approved ADR 0124 adds affine `std.sqlite.Statement` handles bound to
one generation-checked connection: `prepare`, `statement_query`,
`statement_execute` and `close_statement`. `prepare` copies one bounded SQL
statement without executing it; each connection allows at most 64 live
handles. Query and execute validate exact parameter arity, bind positional
`SqlValue`s through the bounded rusqlite statement cache and clear bindings
after success or failure. Query remains read-only and returns bounded copied
rows; the existing authorizer continues to govern execute. Adapter ABI v4
adds statement handle operations and `SQLITE_STATUS_CLOSED`; runtime ABI is
unchanged. A previously issued handle invalidated by statement close, parent
close or slot-generation reuse returns `DbError.Closed`; malformed,
out-of-range, foreign or future-generation tokens return
`DbError.InvalidHandle`.

Verification on the local macOS arm64 host:

```text
`CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/scatto-spec/target ./scripts/cargo test --locked --offline --manifest-path crates/scatto-sqlite-adapter/Cargo.toml`
passed: 40 unit tests and 1 doctest on macOS arm64.

`CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/scatto-spec/target/d162-workspace ./scripts/cargo test --locked --offline --workspace --all-targets`
passed with exit 0, including 127 `cli.rs` tests, 2 `sql_row_kind` tests and
the D162 CLI fixture in Debug and Release.

`./scripts/cargo test --locked --offline -p scatto-cli --test sqlite_statements`
passed: 1 integration test covering repeated binds, SQL-error recovery,
read-only and arity errors, exact `DbError.Closed`, implicit child cleanup,
Debug/Release under GC stress, and E4001 at bytes 414..423 after explicit
close.

`CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/scatto-spec/target ./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings`
and
`CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/scatto-spec/target ./scripts/cargo clippy --locked --offline --manifest-path crates/scatto-sqlite-adapter/Cargo.toml --all-targets -- -D warnings`
both passed with exit 0.

`./scripts/cargo fmt --all -- --check`,
`./scripts/cargo fmt --manifest-path crates/scatto-sqlite-adapter/Cargo.toml -- --check`
and `git diff --check` all passed.
```

An additional Linux compatibility probe passed under OrbStack on the local
ARM host, using `linux/amd64` emulation. The container used rustc 1.97.1
(`8bab26f4f`, 2026-07-14), Cargo 1.97.1 (`c980f4866`, 2026-06-30), and image
digest
`sha256:0e2bcaef56d041a486784e54104a81aebe0da44bd03019bd70bc0401e42e4a97`.
This is a targeted emulated gate, not a native x86_64 result, and used neither
CI nor the home server.

```text
docker run --platform linux/amd64 --rm --workdir /ssd/scatto/scatto-spec \
  --mount type=bind,src=/Volumes/SSD/Codex/scatto,dst=/ssd/scatto \
  --env CARGO_HOME=/ssd/scatto/.cache/cargo \
  --env CARGO_TARGET_DIR=/ssd/scatto/target-m6.2-linux-amd64 \
  --env RUSTUP_HOME=/usr/local/rustup rust:1.97.1-bookworm \
  cargo test --offline --locked -p scatto-cli --test sqlite_statements
exit 0; 1 passed in 100.39 s.

docker run --platform linux/amd64 --rm --workdir /ssd/scatto/scatto-spec \
  --mount type=bind,src=/Volumes/SSD/Codex/scatto,dst=/ssd/scatto \
  --env CARGO_HOME=/ssd/scatto/.cache/cargo \
  --env CARGO_TARGET_DIR=/ssd/scatto/target-m6.2-linux-amd64 \
  --env RUSTUP_HOME=/usr/local/rustup rust:1.97.1-bookworm \
  cargo test --offline --locked --manifest-path crates/scatto-sqlite-adapter/Cargo.toml
exit 0; 41 unit tests and 1 doctest passed (3.24 s + 0.32 s).
```

Adapter tests also cover bounded-handle reuse, C ABI arity and zero-token
errors, single-statement validation, write rejection for statement
queries, cache eviction, connection-close invalidation and cached schema
reprepare (including empty results). This verifies D162 only. D165 later adds
source-level confirmation of the schema-change contract. M6.2 remains open
for declarative schema binding, D163's native x86_64 host coverage, migration
tooling, broader native Linux coverage and release packaging. The opt-in
`statement-scalar-v1` profile completed 20 warmups and
20 measured samples per variant on AC power. Scatto's median was 12.8% slower
than Rust `query_row` and 31.1% slower than Rust `prepare_cached`, while
faster than Go and Python in this workload. The manifest and raw samples are
in `benches/raw/sqlite-statement-scalar-v1-2026-12-03.{json,jsonl}`. This does not
support a general language-performance claim.

## M6.2 D163 source SQLite transactions — macOS and emulated Linux verified

Owner-approved ADR 0125 adds `std.sqlite.begin`, `commit` and `rollback` over
one affine `Transaction` resource. A connection permits one active
transaction; existing connection and statement operations on it participate.
Explicit completion consumes the handle on success or failure. A `using`
transaction rolls back on normal scope exit, return, `?`, `break` and
`continue`. Raw transaction, savepoint, attach/detach and pragma SQL remain
denied. Failed commit attempts rollback; an uncertain completion or FFI panic
retires the parent connection so an active transaction cannot remain without
an owner. ABI v5 adds transaction tokens and three opcodes; runtime call ABI is
unchanged.

Local verification on macOS arm64:

```text
`CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/scatto-spec/target/sqlite-d163-adapter-test ./scripts/cargo test --locked --offline --manifest-path crates/scatto-sqlite-adapter/Cargo.toml`
passed: 51 adapter unit tests and 1 doctest. Coverage includes deferred
commit failure and rollback, completion-error consumption, parent close,
independent connections, generation-checked C ABI handles, raw SQL control
denial, rollback-failure connection retirement, and injected FFI panics during
begin/commit/rollback. The standalone adapter suite also rejects nested begin.

`./scripts/cargo test --locked --offline -p scatto-cli --test sqlite_statements sqlite_transactions_commit_rollback_and_using_cleanup`
passed: Debug and Release source execution with GC stress, explicit commit and
rollback, transaction participation by a prepared statement, rollback after
normal scope exit, return, `?`, `break` and `continue`, parent-close cleanup,
and E4001 spans for use after commit and rollback. The Release
executable was copied to an extraction directory before execution.

`./scripts/cargo test --locked --offline -p scatto-types --test m4_3c sqlite_transaction_cannot_cross_await`
passed: a live source transaction is rejected across `await` with E4002.

`CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/scatto-spec/target ./scripts/cargo test --locked --offline --workspace --all-targets`
passed with exit 0. The suite includes both `sqlite_statements` CLI tests and
the checker E4002 case.

`./scripts/cargo clippy --locked --offline --all-targets -p scatto-cli -p scatto-hir -p scatto-mir -p scatto-cranelift -p scatto-runtime -- -D warnings`
and the adapter's standalone `clippy --all-targets -- -D warnings` both passed.
Root and adapter `cargo fmt --check` plus `git diff --check` passed.
```

Linux target verification used the locally installed OrbStack Docker engine on
the ARM Mac with a `linux/amd64` container (emulated x86_64), rustc 1.97.1
(`8bab26f4f`, 2026-07-14), Cargo 1.97.1 (`c980f4866`, 2026-06-30), and image
digest
`sha256:0e2bcaef56d041a486784e54104a81aebe0da44bd03019bd70bc0401e42e4a97`.
This verifies the Linux x86_64 target under emulation; native x86_64 hardware
has not been tested. No CI or home server was used.

```text
docker run --platform linux/amd64 --rm --workdir /ssd/scatto/scatto-spec \
  --mount type=bind,src=/Volumes/SSD/Codex/scatto,dst=/ssd/scatto \
  --env CARGO_HOME=/ssd/scatto/.cache/cargo \
  --env CARGO_TARGET_DIR=/ssd/scatto/target-m6.2-linux-amd64 \
  --env RUSTUP_HOME=/usr/local/rustup rust:1.97.1-bookworm \
  cargo test --offline --locked -p scatto-cli --test sqlite_statements \
    sqlite_transactions_commit_rollback_and_using_cleanup -- --exact
exit 0; 1 passed; the Release program was copied to an isolated package directory
and ran there with GC stress enabled.

docker run --platform linux/amd64 --rm --workdir /ssd/scatto/scatto-spec \
  --mount type=bind,src=/Volumes/SSD/Codex/scatto,dst=/ssd/scatto \
  --env CARGO_HOME=/ssd/scatto/.cache/cargo \
  --env CARGO_TARGET_DIR=/ssd/scatto/target-m6.2-linux-amd64 \
  --env RUSTUP_HOME=/usr/local/rustup rust:1.97.1-bookworm \
  cargo test --offline --locked --manifest-path crates/scatto-sqlite-adapter/Cargo.toml
exit 0; 51 adapter unit tests and 1 doctest passed.
```

Release static archive sizes from the same D163 working source snapshot are:

| Target | Archive | Bytes | SHA-256 |
|---|---|---:|---|
| macOS arm64 | `libscatto_runtime.a` | 8,178,648 | `af79c871ee536622d4eda1ba87b30f7dcefbd49e724c58bcb3b64d691afbfcbf` |
| macOS arm64 | `libscatto_sqlite_adapter.a` | 10,283,016 | `b1934fd34e1c8884844f69a9f1820cd62369aa8aacd2ef69e96d63515ca08ba0` |
| Linux x86_64 emulated | `libscatto_runtime.a` | 23,433,696 | `26f326c6c536f77589060f96cae9dcd2b4bb671290bf1a68a105dce9166d0e66` |
| Linux x86_64 emulated | `libscatto_sqlite_adapter.a` | 26,065,216 | `cb2396abda7427c7fb6dc34f6636181a48bd3dc0dc9563b85b813444a2c3df21` |

These are raw Release static archives, not final linked program or bundle sizes.
The copied-executable smoke passes, but the release distribution bundle and
its complete size inventory remain open. M6.2 also remains in progress for a
native x86_64 host, declarative schema binding and migrations. No
transaction performance claim is made.

## M6.2 D164 prepared scalar statement query — owner-approved; local gates pass

ADR 0126/D164 was owner-approved on 2026-12-03. The operation is accepted in
the source API; M6.2 remains in progress for broader distribution and schema
work.

Owner-approved ADR 0126 defines
`std.sqlite.statement_query_int2(statement, first, second) -> Result<Int, DbError>`.
It borrows the D162 affine `Statement`, binds two integers directly and returns
the first single-column INTEGER without constructing `SqlValue` arrays or a
copied result-row buffer. It preserves `query_int2` read-only, arity, width,
storage-class and NotFound behavior, and retains FileWrite for WAL/SHM sidecar
policy. Adapter ABI v6 adds opcode 34; runtime ABI and Statement ownership
remain unchanged.

Local verification on macOS arm64:

```text
`CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/scatto-spec/target/sqlite-d163-adapter-test ./scripts/cargo test --locked --offline --manifest-path crates/scatto-sqlite-adapter/Cargo.toml`
passed: 51 adapter unit tests and 1 doctest, including direct C ABI output,
closed handles, scalar result validation and repeated bindings.

`./scripts/cargo test --locked --offline -p scatto-cli --test sqlite_statements`
passed: 2 integration tests. The D164 source fixture reuses one Statement for
two scalar queries; Debug and Release run under GC stress.

`./scripts/cargo test --locked --offline -p scatto-hir --lib`
passed: 8 HIR tests for builtin type, modes, return type and effects.

`./scripts/cargo clippy --locked --offline --all-targets -p scatto-cli -p scatto-hir -p scatto-mir -p scatto-cranelift -p scatto-runtime -- -D warnings`
and the adapter's standalone Clippy command passed. Root and adapter
`cargo fmt --check` passed.
```

Linux emulation on the same local OrbStack image passed:

```text
docker run --platform linux/amd64 --rm --workdir /ssd/scatto/scatto-spec \
  --mount type=bind,src=/Volumes/SSD/Codex/scatto,dst=/ssd/scatto \
  --env CARGO_HOME=/ssd/scatto/.cache/cargo \
  --env CARGO_TARGET_DIR=/ssd/scatto/target-m6.2-linux-amd64 \
  --env RUSTUP_HOME=/usr/local/rustup rust:1.97.1-bookworm \
  cargo test --offline --locked -p scatto-cli --test sqlite_statements
exit 0; 2 passed. The test built and ran Debug and Release programs under GC
stress and copied the Release executable into an extracted package directory.

docker run --platform linux/amd64 --rm --workdir /ssd/scatto/scatto-spec \
  --mount type=bind,src=/Volumes/SSD/Codex/scatto,dst=/ssd/scatto \
  --env CARGO_HOME=/ssd/scatto/.cache/cargo \
  --env CARGO_TARGET_DIR=/ssd/scatto/target-m6.2-linux-amd64 \
  --env RUSTUP_HOME=/usr/local/rustup rust:1.97.1-bookworm \
  cargo test --offline --locked --manifest-path crates/scatto-sqlite-adapter/Cargo.toml
exit 0; 51 adapter tests and 1 doctest passed.
```

The new `statement-int2-v1` profile completed 20 warmups and 20 measured
samples per variant on an Apple M4 Pro under AC power. All 280 rows passed the
checksum, SQLite identity and read-only hash checks. Scatto's median was
12.019 ms; Rust `prepare_cached` was 12.104 ms. The paired median ratio was
1.00008 with a bootstrap 95% interval [0.98581, 1.01438], showing parity, not a
significant win. Scatto was 13.9% faster than Rust `query_row`, 60.4% faster
than prepared Go and 82.3% faster than cached Python in this workload. The raw
manifest and samples are in
`benches/raw/sqlite-statement-int2-v1-2026-12-03.{json,jsonl}`; this result is
not a general language-performance claim.

Local Linux verification used the owner-approved OrbStack Docker engine on the
ARM Mac with `linux/amd64` emulation, rustc 1.97.1 and image digest
`sha256:0e2bcaef56d041a486784e54104a81aebe0da44bd03019bd70bc0401e42e4a97`.
The `sqlite_statements` integration suite passed 2/2, including Debug/Release
source execution under GC stress and extracted Release executable smoke. The
standalone adapter suite passed 51 tests plus one doctest. Native x86_64
hardware remains untested; no home server or CI was used.

Release static archives were rebuilt from the D164 source with Rust 1.97.1
and `--release --locked --offline`. Sizes and SHA-256:

| Target | Archive | Bytes | SHA-256 |
|---|---|---:|---|
| macOS arm64 | `libscatto_runtime.a` | 8,178,648 | `af79c871ee536622d4eda1ba87b30f7dcefbd49e724c58bcb3b64d691afbfcbf` |
| macOS arm64 | `libscatto_sqlite_adapter.a` | 10,301,544 | `1ac5d20e873d572467a4199eea9e12a0ec941c03fcab69efba215995a1ac7fad` |
| Linux x86_64 emulated | `libscatto_runtime.a` | 23,433,696 | `26f326c6c536f77589060f96cae9dcd2b4bb671290bf1a68a105dce9166d0e66` |
| Linux x86_64 emulated | `libscatto_sqlite_adapter.a` | 26,065,216 | `cb2396abda7427c7fb6dc34f6636181a48bd3dc0dc9563b85b813444a2c3df21` |

These are raw static archives, not the linked executable or a distributable
bundle. Final package composition and size remain open. M6.2 remains in
progress for native x86_64 coverage, declarative schema binding and migrations.

## M6.2 D165 cached SQLite schema reprepare — owner-approved; source gates pass

Owner-approved ADR 0127/D165 defines SQLite's behavior when a prepared handle
is reused after schema changes. The test reuses `SELECT *` after `ALTER TABLE`,
validates the new Int/Text width with D145 `std.sql.validate_row`, confirms the
old one-column descriptor returns `TypeMismatch`, exercises
`statement_query_int2` across the schema change, then drops the table and
checks the invalidated query maps to `DbError.Sqlite`. No source operation,
`StaleSchema` error or ABI change was added.

Verification on macOS arm64:

```text
./scripts/cargo test --locked --offline -p scatto-cli --test sqlite_statements sqlite_reusable_statements_bind_query_close_and_cleanup -- --exact
passed: 1 test; Debug and Release program runs under GC stress passed.

./scripts/cargo fmt --all -- --check
passed.

./scripts/cargo clippy --locked --offline --all-targets -p scatto-cli -- -D warnings
passed.
```

Linux emulation on the ARM Mac, OrbStack Docker, Rust 1.97.1, image
`sha256:0e2bcaef56d041a486784e54104a81aebe0da44bd03019bd70bc0401e42e4a97`:

```text
docker run --platform linux/amd64 --rm --workdir /ssd/scatto/scatto-spec \
  --mount type=bind,src=/Volumes/SSD/Codex/scatto,dst=/ssd/scatto \
  --env CARGO_HOME=/ssd/scatto/.cache/cargo \
  --env CARGO_TARGET_DIR=/ssd/scatto/target-m6.2-linux-amd64 \
  --env RUSTUP_HOME=/usr/local/rustup rust:1.97.1-bookworm \
  cargo test --offline --locked -p scatto-cli --test sqlite_statements \
    sqlite_reusable_statements_bind_query_close_and_cleanup -- --exact
passed: 1 test; Debug and Release program runs under GC stress passed.
```

Native x86_64 hardware and declarative schema binding remain open. No native
migration runner was added; app-owned source migrations are verified on both
macOS arm64 and local Linux emulation.

## M6.2 D167 app-owned SQLite migrations — source example verified

Owner-approved ADR 0129/D167 keeps migration policy in application source and
uses the existing affine `Transaction`, parameterized `execute/query` and
`std.sql.validate_row` APIs. The new `.sctt` fixture creates its own version
ledger, applies two ordered migrations atomically, reruns the migration
function idempotently, and proves a failed migration step rolls back its
schema change without advancing the version. It reads and validates the
resulting Int/Int/Text row. No migration API, runtime symbol or ABI change was
added.

`CARGO_BUILD_JOBS=1 ./scripts/cargo test --locked --offline -p scatto-cli --test sqlite_app_migrations`
passed 1/1 on macOS arm64. The test performs source checking and
`scatto fmt --check`, Debug execution under GC stress, Release build and an
extracted Release executable smoke with the SQLite/runtime archive environment
variables removed at run time.
`CARGO_BUILD_JOBS=1 ./scripts/cargo clippy --locked --offline --all-targets -p scatto-cli -- -D warnings`
passed. The full workspace all-targets suite, workspace
`cargo fmt --all -- --check` and workspace Clippy with `-D warnings` also pass
on macOS arm64 with Go 1.26.1 selected for importer tests.

Linux emulation on the ARM Mac, OrbStack Docker, Rust 1.97.1, image
`sha256:0e2bcaef56d041a486784e54104a81aebe0da44bd03019bd70bc0401e42e4a97`:

```text
docker run --platform linux/amd64 --rm --workdir /ssd/scatto/scatto-spec \
  --mount type=bind,src=/Volumes/SSD/Codex/scatto,dst=/ssd/scatto \
  --env CARGO_HOME=/ssd/scatto/.cache/cargo \
  --env CARGO_TARGET_DIR=/ssd/scatto/target-m6.2-linux-amd64 \
  --env RUSTUP_HOME=/usr/local/rustup rust:1.97.1-bookworm \
  cargo test --offline --locked -p scatto-cli --test sqlite_app_migrations
passed 1/1; the extracted Release executable ran without archive variables.
```

## M6.2 D168 task-owned SQLite connections across async checkpoints

Owner-approved ADR 0130/D168 is implemented without a runtime or SQLite
adapter ABI change. A direct `Connection` opened by the active task is
registered to that task; every connection operation checks the active owner.
Explicit close removes the cleanup obligation. Any remaining connection closes
once after task completion, terminal error, cancellation, timeout or task
removal, with the adapter callback run after releasing the task-table lock.
The checker permits this direct task-local across `await` and async-loop
checkpoints, while task parameters/results, aggregates, wrappers and
cross-task adoption remain rejected. `Statement` and `Transaction` receive no
D168 task-ownership exception and remain forbidden across `await` and
async-loop checkpoints, including `using`; direct `using` resources of other
kinds continue under D101/ADR 0054 cleanup.

The CLI fixture checks connection use after resume and a `using Connection`
across an async-loop checkpoint. Its cleanup stress makes 1100 attempts in
three classes: timeout-cancelled children, children that propagate a SQLite
error after opening/writing, and children timeout-cancelled inside a generated
async-loop checkpoint. It requires at least 1025 successful rows per class,
exceeding the adapter's 1024 live-connection capacity. A deadline that fires
before a child's first poll does not count as a checkpoint-cleanup pass.

macOS arm64 verification:

```text
./scripts/cargo test --locked --offline -p scatto-types --test sqlite_async_connection
10 passed, 0 failed; includes rejected using Statement/Transaction at async-loop headers.

./scripts/cargo test --locked --offline -p scatto-runtime --lib sqlite
14 passed, 0 failed.

./scripts/cargo test --locked --offline -p scatto-cli --test sqlite_async_connection
2 passed, 0 failed; resume/query and three 1100-attempt cleanup paths
(timeout, propagated SQLite error and async-loop checkpoint), each with at
least 1025 successful opens.

./scripts/cargo clippy --locked --offline -p scatto-cli --test sqlite_async_connection -- -D warnings
exit 0.

./scripts/cargo test --locked --offline --workspace --all-targets
exit 0; local network test-support and HTTP server archives were supplied.

./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
exit 0.

./scripts/cargo fmt --all -- --check
exit 0.
```

The final workspace all-targets run passed with the checker, async-loop fixture
and three-path 1100-attempt stress. It included 127 CLI tests, 18 native HTTP tests, 4
native HTTP server tests, 10 checker ownership tests and 227 runtime tests
(26 ignored). Workspace Clippy and fmt also passed on this source tree.

Linux verification used Rust 1.97.1 in OrbStack Docker `linux/amd64`
emulation on the ARM Mac, with the workspace, Cargo cache and target under
`/Volumes/SSD`. `cargo test --locked --offline -p scatto-cli --test
sqlite_async_connection` passed 2/2 with the same timeout/error cleanup stress.
The checker suite also passed 10/10 in the same Linux/amd64 container.
The container used image `rust:1.97.1-bookworm`, `--platform linux/amd64`,
`CARGO_HOME=/cache/cargo` and `CARGO_TARGET_DIR=/cache/target` mounted under
`/Volumes/SSD`.
Native Linux hardware and hosted Linux CI remain open.

#### Linux x86_64 extracted SQLite package smoke (OrbStack emulation)

The release workflow's Linux sequence was exercised on the clean source
commit `2e7b986f9054de59754a73723e032c53e043c909` with Rust 1.97.1 and
`--platform linux/amd64`:

```text
cargo fetch --locked
cargo fetch --locked --target x86_64-unknown-linux-gnu --manifest-path crates/scatto-sqlite-adapter/Cargo.toml
cargo test -p scatto-release --locked
26 passed, 0 failed, 2 ignored.
cargo test -p scatto-conformance --test native_mir --release --locked
10 passed, 0 failed, 1 ignored.
cargo build --release --locked --offline -p scatto-cli -p scatto-runtime -p scatto-release
cargo build --release --locked --offline --target x86_64-unknown-linux-gnu --manifest-path crates/scatto-sqlite-adapter/Cargo.toml
python3 scripts/write_sqlite_adapter_metadata.py --archive /cache/target/x86_64-unknown-linux-gnu/release/libscatto_sqlite_adapter.a --target x86_64-unknown-linux-gnu
/cache/target/release/scatto-release package --compiler /cache/target/release/scatto --runtime /cache/target/release/libscatto_runtime.a --sqlite-adapter /cache/target/x86_64-unknown-linux-gnu/release/libscatto_sqlite_adapter.a --source-root /work/scatto --output /cache/package --source-commit 2e7b986f9054de59754a73723e032c53e043c909 --sbom-created 2026-12-03T00:00:00Z
/cache/target/release/scatto-release smoke --archive /cache/package/scatto-0.1.0-x86_64-unknown-linux-gnu.tar.gz --work-dir /cache/release-smoke
status=ok; extracted version/ABI/target matched; task-owned SQLite await-resume smoke passed.
```

Linux toolchain archive SHA-256: `6d0900e23092cda0593525b69112a2603bb5138c5acd6fd875c7c918f482e781` (22,764,095 bytes). Target kit SHA-256: `e41988b2761d82a973e95c68064c180efb8ba497d4df4c50b90686d075f38c5c` (13,761,083 bytes). The package manifest reports 314 SBOM entries, 16 `NOASSERTION`, and 281 unresolved notices of 286 (`complete=false`). This is emulated x86_64 on an ARM Mac, not native Linux hardware. No tag or GitHub Actions run was started.

#### Historical extracted SQLite release smoke with task-owned connection (ABI 0.32.0)

Before D170's runtime ABI `0.33.0` bump, the release packager was rebuilt after
commit `8b2edd8` and generated the macOS arm64 toolchain and target-kit archives
with the optional SQLite adapter ABI v6. The extracted SQLite smoke opened a
connection, wrote a row, awaited a lazy child task, then reused that connection
for prepared scalar and row queries under GC stress. `scatto-release smoke`
returned `status=ok` with compiler ABI `0.32.0`. This is historical evidence
for D168 only; D170's base-runtime verification is recorded below. No version tag or
GitHub Release was created.

```text
./scripts/cargo build --release --locked --offline -p scatto-cli -p scatto-runtime -p scatto-release
exit 0.

target/release/scatto-release package --compiler target/release/scatto --runtime target/release/libscatto_runtime.a --sqlite-adapter target/release/libscatto_sqlite_adapter.a --source-root . --output target/m62-d168-package-committed --source-commit 8b2edd8d1801b726707b494b0e415d845e55af46 --sbom-created 2026-12-03T00:00:00Z
exit 0; optional SQLite adapter bundled.

target/release/scatto-release smoke --archive /Volumes/SSD/Codex/scatto/scatto-spec/target/m62-d168-package-committed/scatto-0.1.0-aarch64-apple-darwin.tar.gz --work-dir /Volumes/SSD/Codex/scatto/scatto-spec/target/m62-d168-release-smoke-committed
status=ok; extracted version/ABI/target matched; SQLite smoke passed with connection reuse after await.
```

Toolchain archive SHA-256: `53cb64f2834f83adf658f95d427ce0408dda2a4934d250d60d5aa02de6038557` (14,014,671 bytes). Target kit SHA-256: `853878194319313344a08abe62a6254e23d33bf8d2fd10168c37906941a6c41e` (6,440,133 bytes). `notices.complete=false` remains disclosed in the package. No tag or release was created.

## M5.5 D170 pure SQL codecs in the base runtime

D170/ADR 0132 separates pure `SqlValue`, optional decoder, `SqlKind` and
`validate_row` calls into `scatto_rt_sql_value_call`; database operations
remain behind `scatto_rt_sqlite_call` and optional SQLite adapter ABI v6.
Runtime/compiler ABI is now `0.33.0`. The CLI fixture builds and runs without
`SCATTO_SQLITE_ADAPTER_ARCHIVE`, including both `std.sql` and the legacy
`std.sqlite.int_value` alias. A separate fixture still rejects a real database
operation when the SQLite adapter is absent.

Focused macOS arm64 verification:

```text
./scripts/cargo test --locked --offline -p scatto-cli --test cli sql_value_codecs_build_and_run_without_sqlite_adapter -- --exact
1 passed; pure codecs built and ran without the adapter.

./scripts/cargo test --locked --offline -p scatto-cli --test cli sqlite_source_fixture_checks_and_requires_optional_adapter -- --exact
1 passed; database source still requires the adapter.

./scripts/cargo test --locked --offline -p scatto-runtime sqlite_value::tests --lib
2 passed.

./scripts/cargo clippy --locked --offline -p scatto-abi -p scatto-runtime -p scatto-cranelift -p scatto-build -p scatto-cli --all-targets -- -D warnings
exit 0.

./scripts/cargo fmt --all -- --check
exit 0.

python3 scripts/test_prepare_release_assets.py
3 passed.
```

The full macOS arm64 workspace all-targets suite, workspace Clippy with
`-D warnings`, formatter and conformance suite passed on ABI 0.33.0. D171 was
added afterward and has its own focused gates below/in its implementation
record; do not infer its completion from the earlier workspace run.

#### Adapter-free Release smoke (clean source commit `32c891b`)

The clean SSD snapshot compiled the Release compiler and base runtime, built the
`.sctt` codec fixture with the SQLite archive environment variable removed,
and ran its generated executable under GC stress. Both the `std.sql` API and
legacy `std.sqlite.int_value` alias worked without the optional adapter.

```text
SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/scatto-spec/target/d170-release ./scripts/cargo build --release --offline --locked -p scatto-cli -p scatto-runtime
exit 0.

env -u SCATTO_SQLITE_ADAPTER_ARCHIVE SCATTO_RUNTIME_ARCHIVE=/Volumes/SSD/Codex/scatto/scatto-spec/target/d170-release/release/libscatto_runtime.a SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/.cache /Volumes/SSD/Codex/scatto/scatto-spec/target/d170-release/release/scatto build --release --locked
exit 0.

env -u SCATTO_SQLITE_ADAPTER_ARCHIVE SCATTO_GC_STRESS=1 ./dist/program
exit 0; stdout: `codecs-ok`, `tag-check-ok`, `codec-main-ok`.
```

#### Linux x86_64 emulation (OrbStack, clean source commit `48e1edb`)

Rust `1.97.1` in OrbStack Docker `linux/amd64`, with source snapshot, Cargo
cache, and target directory mounted under the Mac SSD. One container run
passed the D171 map-length CLI fixture under GC stress (1/1), the D170 pure
codec CLI test without the optional SQLite adapter (1/1), and rebuilt the
Release compiler/runtime. The Release compiler then built the same SQL codec
fixture with `--release` while `SCATTO_SQLITE_ADAPTER_ARCHIVE` was unset; the
executable ran under GC stress and printed `codecs-ok`, `tag-check-ok`, and
`codec-main-ok` with exit 0. This is OrbStack x86_64 emulation on an ARM Mac,
not native Linux hardware. No hosted CI or release tag was used.

Docker command:

```text
docker run --platform linux/amd64 --rm --workdir /work/scatto --mount type=bind,src=/Volumes/SSD/Codex/scatto/scatto-spec/target/tmp/d171-linux-source,dst=/work/scatto --mount type=bind,src=/Volumes/SSD/Codex/scatto/.cache/cargo,dst=/ssd/cargo --mount type=bind,src=/Volumes/SSD/Codex/scatto/scatto-spec/target/d171-linux-amd64,dst=/ssd/target --mount type=bind,src=/Volumes/SSD/Codex/scatto/scatto-spec/target/d171-linux-sc-cache,dst=/ssd/scatto-cache --mount type=bind,src=/Volumes/SSD/Codex/scatto/scatto-spec/target/d171-linux-smoke.sh,dst=/tmp/d171-linux-smoke.sh,readonly --env CARGO_HOME=/ssd/cargo --env CARGO_TARGET_DIR=/ssd/target rust:1.97.1-bookworm sh /tmp/d171-linux-smoke.sh
exit 0; map_len 1/1, adapter-free codec CLI 1/1, Release build and smoke passed.
```

No release tag or GitHub Release was created.

## M5.5 D166 nullable SQL codecs — workspace verified

Owner-approved ADR 0128/D166 adds `nullable_kind(SqlKind)` and exact typed
`as_optional_int/float/text/blob/bool` decoders. Null becomes `None`; only the
matching value tag becomes `Some(T)`. Existing exact decoders, positional row
width checks, SQLite INTEGER-versus-Bool behavior and adapter C ABI remain
unchanged. Reflection and declarative schema/query binding remain open.

The new `.sctt` CLI fixture covers all five decoders, wrong tags, nullable and
Null-only row descriptors, idempotence, non-nullable rejection and SQLite
INTEGER 0/1 decoding as Int rather than Bool. The CLI helper runs with
`SCATTO_GC_STRESS=1` and checks exact output and the wrong-argument diagnostic.

macOS arm64, target and caches on SSD:

```text
CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/scatto-spec/target/d166-workspace \
  ./scripts/cargo test --locked --offline --workspace --all-targets --quiet
exit 0

CARGO_TARGET_DIR=/Volumes/SSD/Codex/scatto/scatto-spec/target/d166-workspace \
  ./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
exit 0

./scripts/cargo fmt --all -- --check
git diff --check
exit 0 for both
```

The workspace run also passes D167's app-owned migration fixture (1/1) and
`scatto-release` tests (24 passed, 2 ignored), including source-aware SBOM
lockfile merging, SQLite archive validation and deterministic package staging.

`scatto-release package --sqlite-adapter` validates a real `ar` archive,
object architecture, exported ABI marker, and adjacent target/ABI/SHA-256
sidecar. It bundles the SQLite archive in host and target artifacts and merges
its separately locked dependency graph into SPDX. Missing Cargo license fields
remain `NOASSERTION`; optional notice gaps remain listed and keep
`complete=false`, rather than fabricating a conclusion or preventing internal
packaging. Failed package attempts stage privately and leave no partial output.

A real release archive build plus metadata sidecar was packaged on macOS arm64;
the SQLite adapter appeared in both archives with SHA-256 verification. The
extracted host toolchain smoke returned `status=ok`. D169/ADR 0131 permits
tag publication while the manifest reports incomplete third-party notices;
the release must disclose `complete=false`.
The SQLite archive metadata sidecar is an unsigned local attestation; a
producer-integrated signed provenance chain is future work.

Local verification package for source commit `19866233fb0d84d55b1c250c26125e4bf204c2fd`:

| Archive | Bytes | SHA-256 |
|---|---:|---|
| `scatto-0.1.0-aarch64-apple-darwin.tar.gz` | 14,002,653 | `3a0dece2f86583c3dc09cf5dc0f2ff4588df04efbcbe1a99d29d5322a48674f4` |
| `scatto-target-aarch64-apple-darwin-abi-0.32.0-0.1.0.tar.gz` | 6,428,530 | `0785d0eb37d1250f816883bf135b5daf249242823c9a9fe4003a2e5fbd5f08dc` |

The SBOM contains 314 packages with 16 `NOASSERTION` license entries. The
notices inventory lists 281 unresolved packages and `complete=false`; this is
why the package remains internal and is not publication-ready.

## Runtime JSON borrowed scalars and single-pass document building

Unescaped strings, object keys and numeric lexemes remain borrowed while the
parser builds the final flat document directly. The recursive temporary
`ParsedValue` tree and the separate node-count, size-measure and fill traversals
are removed. Escaped strings remain owned. Scalar and key bytes are copied into
Rust-owned buffers before `alloc_raw`; the caller frame roots the input and
D010's collector is non-moving. Initial reservations are capped at 4,096 nodes,
16,384 references and 64 KiB of data, including for whitespace-heavy inputs.
JSON limits, UTF-8 checks, diagnostics, managed layout and runtime ABI remain
unchanged.

Verification on macOS arm64: all 202 runtime library tests passed (23 ignored),
including the JSON round-trip, limit, error-path, borrowing and nested-reference
cases; `cargo fmt --all -- --check` and runtime Clippy with `-D warnings` passed.

A paired JSON workload run (21 rounds, 3 executions per sample, alternating
baseline/candidate) measured median wall times of 1,436.99 ms for the baseline
at `91e2f71` and 1,270.90 ms for this parser, with a paired median speedup of
1.137x. Median peak RSS was 34,373,632 bytes baseline and 36,257,792 bytes for
the candidate (+5.5%). This result is specific to the JSON report workload and
does not claim a general speedup. Raw evidence:
`benches/raw/json-parser-paired-ab-2026-12-01.json`.

## O4 bounded scalar inlining follow-up

Release MIR inlining uses at most two snapshots of call-free scalar callees,
with a default maximum callee size of 64 original instructions. Each caller
retains cumulative limits of 128 added instructions and 64 call sites across
both passes. Async/frame functions, resource-bearing locals, non-scalar
signatures and non-scalar instructions remain excluded; checked arithmetic
and trap terminators keep their existing MIR forms. This port passed static
diff review only; current-main tests and benchmarks remain to be run, so it is
not release-verified and makes no current-main performance claim.

## O5 conservative constant range proofs

Status: VERIFIED for a narrow Release-only slice. ADR 0109/D147 adds signed
`Int` intervals derived from literals and same-block local stores/loads, with
`+`, `-` and `*` propagation only when the complete result interval fits in
i64. Each block starts with unknown locals. Parameters, calls, cross-block
values, fixed-width types, loop induction, branch facts, sign plans and
division remain unsupported. A separate MIR traversal reconstructs the
complete expected proof set; Release Cranelift discards it on any verification
error, and unproven sites retain the existing checked overflow lowering. No
language syntax, public API or ABI changed. Performance has not been measured.

Verification on macOS arm64:

```text
cargo fmt --all -- --check
exit 0

cargo test --locked -p scatto-mir
exit 0; all 86 MIR unit and integration tests passed, including valid add/sub/mul proofs, same-block local propagation, overflow and parameter rejection, cross-block reset, and tampered-proof rejection.

cargo test --locked -p scatto-cranelift
exit 0; all 7 backend unit tests and doc tests passed.

cargo test --locked -p scatto-conformance --test native_range
exit 0; native Debug/Release results match for a safe constant-derived addition and an overflowing addition; the latter traps with the existing integer-overflow diagnostic.

cargo clippy --locked -p scatto-mir -p scatto-cranelift -p scatto-conformance --all-targets -- -D warnings
exit 0
```

## O5 fixed-width exact range proofs (ADR 0114/D152)

Status: IMPLEMENTED for checked `Binary` add, subtract and multiply on signed
`Int`, `I8`, `I16`, `I32` and unsigned `U8`, `U16`, `U32`. The proof pass binds
each tracked value to its MIR integer type, uses checked `i128` endpoint
arithmetic, and emits only ranges wholly inside that exact type domain. The
independent verifier reconstructs the complete expected set, including typed
constant/local propagation, and rejects both altered and omitted proofs.
Release Cranelift omits the overflow flag only at these verified sites; Debug
and every unproven site retain checked arithmetic. `U64`, `CheckedNumeric`,
branch/loop facts, sign plans and division/remainder remain outside this slice.
No syntax, public API, ABI or performance claim is added.

Verification on macOS arm64 with Rust 1.97.1 and SSD target
`/Volumes/SSD/Codex/scatto/target-o5-fixed-width`:

```text
cargo fmt --all -- --check
exit 0

cargo test --offline --locked -p scatto-mir range::tests
exit 0; 8 focused MIR tests passed, including signed/unsigned min/max, valid
add/subtract/multiply, overflow rejection, tampered proof and omitted proof.

cargo test --offline --locked -p scatto-cranelift --lib
exit 0; 7 backend unit tests passed.

cargo test --offline --locked -p scatto-conformance --test native_range -- --nocapture
exit 0; native Debug and Release match for safe and overflowing I8, I32, U8,
U16 and U32 boundary additions, safe I8 subtraction/multiplication and
overflowing I8 multiplication. Trap cases preserve the integer-overflow
diagnostic.

cargo clippy --offline --locked -p scatto-mir -p scatto-cranelift -p scatto-conformance --all-targets -- -D warnings
exit 0
```

## Release-only unique `Array.set` chains (ADR 0112/D150)

Status: VERIFIED for a narrow Release-only slice. ABI `0.30.0` adds the
private `scatto_rt_array_set_unique` entry point. MIR considers only fresh
scalar-element chains seeded by `array.empty` or the sole-use result of
immutable `array.push`. A particular set site is eligible only when its `Ok`
payload is committed to that same local without reading the old local first;
ignored results, values stored elsewhere, aliases, parameters, async/checkpoint
and resource paths remain on the immutable runtime. The helper checks the
descriptor and bounds, writes no managed pointers, allocates nothing, and
returns the same array address. Public `Array` value semantics are unchanged.

Verification on macOS arm64, after rebase onto `main` at `fdf53fa`:

```text
cargo fmt --all -- --check
exit 0

cargo test -p scatto-mir --lib array_update --locked --offline
exit 0; all 7 focused MIR tests passed, including ignored-result and
other-local regressions.

cargo test -p scatto-runtime --lib array_push_get_set_and_bounds_are_persistent --locked --offline
exit 0

cargo test -p scatto-runtime --test p_ticket_docs --locked --offline
exit 0; 3 tests passed, including complete ABI inventory coverage.

cargo test -p scatto-conformance --test native_array_unique --locked --offline
exit 0; Debug and Release agree under GC stress for the fresh chain, ignored
result, other-local result and observable-alias fallback.

cargo clippy -p scatto-mir -p scatto-runtime -p scatto-cranelift -p scatto-conformance --all-targets --locked --offline -- -D warnings
exit 0
```

No dedicated benchmark has been run, so no performance result is claimed.

## Release-only amortized scalar `Array.push` (ADR 0113/D151)

Status: implemented and locally verified as a narrow Release-only optimization.
ABI `0.31.0` adds `scatto_rt_array_push_unique` and interprets the former
reserved array-header word as capacity, with zero retaining the legacy
`capacity == length` meaning. MIR accepts only a fresh `array.empty` scalar
local with one static push site in a cyclic block. The input load has exactly
that push as its only consumer; the result has exactly one use, a direct store
back to the candidate local before any subsequent local read. Aliases, ignored
or diverted results, managed elements and unsupported control/resource paths
remain immutable. Growth is geometric with exact-length fallback when geometric
slack exceeds `GC_MAX_ALLOCATION` but the exact append fits. A paired A/B run
for 4,096 scalar appends measured 6.564 ms immutable versus 2.515 ms optimized,
a 2.684x median speedup on macOS arm64. The run includes process startup and
does not establish general Array performance. Raw samples:
`benches/raw/array-push-paired-ab-2026-12-01.json`.

Verification on macOS arm64, using `/Volumes/SSD/Codex/scatto/target/array-push`:

```text
cargo fmt --all -- --check
exit 0

cargo test --offline --locked -p scatto-mir --lib array_update
exit 0; 11 focused tests passed, including committed loop push, ignored later
push, diverted result and live-alias rejection.

cargo test --offline --locked -p scatto-runtime --lib legacy_zero_capacity_means_length
exit 0

cargo test --offline --locked -p scatto-runtime --lib push_growth_uses_exact_capacity_when_geometric_slack_exceeds_limit
exit 0

cargo test --offline --locked -p scatto-runtime --test p_ticket_docs
exit 0; 3 tests passed, including ABI version and inventory coverage.

cargo test --offline --locked -p scatto-conformance --test native_array_unique
exit 0; Debug/Release behavior matches under GC stress for Array.set and
Array.push; push coverage includes growth, aliases, ignored/diverted results
and managed-element fallback.

cargo test --offline --locked -p scatto-runtime --lib
exit 0

cargo test --offline --locked -p scatto-cranelift
exit 0; 7 backend tests passed.

cargo clippy --offline --locked -p scatto-mir -p scatto-runtime -p scatto-cranelift -p scatto-conformance --all-targets -- -D warnings
exit 0
```

`benches/opt/array_push` contains the isolated on/off 4,096-append workload,
paired runner and raw measurements.

## JSON duplicate-key lookup table reuse (ADR 0115/D153)

Status: IMPLEMENTED in `4366a31`.

The parser now uses a standard randomized `HashSet` for decoded object keys
and reuses cleared tables for later objects during one parser invocation.
Duplicate rejection, error paths, limits, public API and runtime ABI remain
unchanged. The large-object regression checks 1,024 unique keys and a duplicate
created through JSON escape decoding. No current A/B measurement is available;
no performance claim is made.

Verification on macOS arm64:

```text
cargo test -p scatto-runtime json::tests --locked --offline
exit 0; 8 passed, 1 ignored (manual benchmark).

cargo fmt --all -- --check
exit 0

cargo clippy -p scatto-runtime --all-targets --locked --offline -- -D warnings
exit 0
```

## Bounded CFG loop proofs (ADR 0116/D154)

Status: IMPLEMENTED in `4ead640` and verifier follow-up `bfb8ec7`.

D154 extends O5 range facts through synchronous CFG edges and guarded loops.
The MIR pass joins predecessor intervals, refines direct local comparisons on
both branch edges (including reversed comparisons), and uses bounded widening
at natural loop headers plus narrowing. It abandons oversized or
non-convergent control flow and keeps async/checkpoint state, duplicate branch
targets, stale comparison aliases, unknown seeds, and unsupported facts
checked. The independent proof verifier reconstructs block-entry facts and
walks candidate arithmetic sites separately from the producer's proof
collection. Debug keeps checked arithmetic; Release removes overflow checks
only at verified sites. No syntax, public API, runtime ABI or source-level
integer semantics changed.

Verification on macOS arm64 with Cargo target and caches on SSD:

```text
./scripts/cargo test --locked --offline -p scatto-mir range::tests
exit 0; 15 focused range tests passed, including positive/negative seeded
loops, reversed comparison, false edge, joins, stale guards, duplicate branch
targets, U32 fallback and non-convergent CFG fallback.

./scripts/cargo test --locked --offline -p scatto-conformance --test native_range release_range_proofs_preserve_values_and_overflow_traps -- --exact
exit 0; Debug and Release results match across the existing arithmetic cases
and six `.sctt` CFG/loop fixtures, including U32 overflow trap preservation.

./scripts/cargo clippy --locked --offline -p scatto-mir -p scatto-cranelift -p scatto-conformance --all-targets -- -D warnings
exit 0

./scripts/cargo fmt --all -- --check
exit 0

SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE=/Volumes/SSD/Codex/scatto/scatto-spec/target/release/libscatto_http_server_adapter.a ./scripts/cargo test --locked --offline --workspace --all-targets
exit 0; full workspace suite passed with D154 and D149 integrated; the
optional HTTP server archive was supplied explicitly for its four native
server tests.
```

Workspace Clippy is tracked separately from the targeted D154 Clippy result.

## D154 paired Release A/B

Measured on macOS arm64 with the same Release compiler and the existing paired
switch runner. Each pair changes only `SCATTO_OPT_RANGE`; all other optimizer
switches stay fixed. Process startup is included, each workload has 21 paired
rounds, three executions per sample and three warmups, and every run checks
exact stdout.

The dedicated arithmetic loop in
`benches/opt/codegen_switch/scatto/o5_range/src/main.sctt` measured 3.897 ms
with range proofs disabled and 3.182 ms enabled. Its paired median speedup is
1.238x with a 95% bootstrap interval of [1.188, 1.307]. Median retired
instructions across five samples fell from 45.23M to 28.18M.

The existing workloads show smaller results. `stats_workload` measured 1.020x
[0.995, 1.056], `sort_workload` 0.996x [0.986, 1.015], and `map_events` 1.091x
[0.985, 1.160]. Each result applies to its workload and this host. Compiler
and executable hashes, source hashes and raw samples are in
`benches/raw/o5-range-*-paired-ab-2026-12-03.json`.

Local Release builds can set `SCATTO_OPT_RANGE=0` to measure the checked
baseline. The targeted `scatto-build` integration test
`release_cache_separates_effective_optimization_switches` passed on macOS
arm64, including distinct cache keys for the enabled and disabled settings and
cache reuse between equivalent disabled settings. Workspace formatting passed.

## Reuse validated UTF-8 slices in JSON parsing (ADR 0117/D155)

Status: IMPLEMENTED in `af7f3f0`.

`scatto_rt_json_parse` continues to validate the full input at its boundary,
then passes that validated `&str` to the parser. Raw chunks use safe `str::get`
on byte offsets; no `unsafe` was added. The checked test path still reports
invalid nested UTF-8 at `/bad`. No current A/B result is available, so no speed
claim is made.

Verification on macOS arm64:

```text
cargo test -p scatto-runtime json::tests --locked --offline
exit 0; 9 passed, 1 ignored (manual benchmark).

cargo fmt --all -- --check
exit 0

cargo clippy -p scatto-runtime --all-targets --locked --offline -- -D warnings
exit 0

git diff --check HEAD^ HEAD
exit 0
```

## Release trusted Array and Map reads (ADR 0119/D157)

Status: IMPLEMENTED on the rebased `integration/trusted-container-read` branch.

Runtime ABI `0.32.0` adds descriptor-backed trusted helpers for synchronous
Release `Array.len/get` and opt-in scalar-key `Map.get`. Array trusted reads are
enabled by default behind `SCATTO_OPT_TRUSTED_ACCESS`; Map trusted reads need
`SCATTO_OPT_TRUSTED_MAP_ACCESS=1` and remain disabled by default. String/Bytes
Map keys, Debug, async and checkpoint code keep checked helpers. The runtime
validates descriptor identity, object header/kind, payload size and container
geometry; generated code roots the object across the helper call. The cache
identity includes both optimization switches, and unused trusted imports are
omitted.

The native Debug/Release conformance test covers Array length/get, managed
element roots, Map hit/miss, String/Bytes checked fallback and GC stress. It
passes with the runtime and Cranelift switch tests. Focused verification after
rebasing:

```text
./scripts/cargo test -p scatto-runtime trusted_ --locked --offline -j1
exit 0; 6 passed, 3 child-process fixtures ignored by the harness.

./scripts/cargo test -p scatto-cranelift trusted_ --locked --offline -j1
exit 0; 4 passed.

./scripts/cargo test -p scatto-conformance --test native_trusted_access --locked --offline -j1
exit 0; 1 passed.

./scripts/cargo test -p scatto-abi --locked --offline -j1
exit 0; 7 passed, including the native ABI inventory match.

./scripts/cargo test -p scatto-runtime --test p_ticket_docs --locked --offline -j1
exit 0; 3 passed, including the P7 classification count and ABI version checks.

./scripts/cargo fmt --all -- --check
exit 0.

./scripts/cargo clippy -p scatto-abi -p scatto-runtime -p scatto-cranelift -p scatto-cli -p scatto-conformance --all-targets --locked --offline -- -D warnings
exit 0.

./scripts/cargo build --locked --offline --release -p scatto-cli -p scatto-runtime
exit 0.

python3 benches/opt/trusted_access/run.py --rounds 21 --executions 3 --warmups 3
exit 0; four workloads, three variants, outputs and raw samples verified.
```

The paired Release benchmark ran on macOS 27.3 arm64 (Apple M4 Pro), with 21 rounds, 3 executions
per sample, 3 warmups and process startup included:

| Workload / variant | Median | Paired speedup vs checked | 95% bootstrap interval | Instructions retired |
|---|---:|---:|---:|---:|
| `sort_workload`, Array-only | 5.665 ms | 1.081x | [1.075, 1.093] | 78.9M vs 91.1M |
| `map_many_reads`, Map trusted | 2.935 ms | 1.147x | [1.118, 1.160] | 33.6M vs 42.8M |
| `map_reads`, Map trusted | 4.120 ms | 0.977x | [0.971, 0.997] | 66.5M vs 61.8M |
| `map_events`, Array-only | 3.018 ms | 0.991x | [0.971, 1.010] | 38.6M vs 38.8M |
| `map_events`, Map trusted | 3.104 ms | 0.992x | [0.966, 0.996] | 39.7M vs 38.8M |

Array access improves the array-heavy sort workload. Map access gains 14.7%
when rotating among sixteen maps, but regresses about 2.3% on one repeatedly
read map and slightly regresses on the insert-heavy `map_events` case. Keep the
Map switch off by default. Peak RSS was unchanged or lower in the optimized
variants. No general language-speed claim is made. Raw samples are saved in
`benches/raw/trusted-access-three-way-paired-ab-2026-12-02.json`.
Executable hashes are provenance only; macOS linker UUIDs make whole-binary
hash equality unsuitable for deciding whether a trusted helper was selected.

## Managed elements in proof-gated `Array.push` (ADR 0120/D158)

Status: IMPLEMENTED. Runtime ABI remains `0.32.0`; no symbol or layout change.

The MIR proof now allows recursively copyable, non-affine managed elements on
fresh local `Array.push` chains. Nested Error/Unit/type-parameter/Task/Resource
types fail closed. Parameters, aliases/escapes, async/checkpoint and resource
paths remain immutable; managed `Array.set` remains excluded. The runtime
copies the complete element into an unpublished slot before increasing length,
and the caller roots the array and element through capacity-growth allocation.

Verification on macOS arm64:

```text
./scripts/cargo test -p scatto-mir --lib marks_fresh_string_array_push_but_keeps_set_ineligible --locked --offline -j1
exit 0; 1 passed.

./scripts/cargo test -p scatto-mir --lib rejects_nested_unresolved_push_element_types --locked --offline -j1
exit 0; 1 passed.

./scripts/cargo test -p scatto-runtime --lib unique_array_push_preserves_managed_elements_under_gc_stress --locked --offline -j1
exit 0; 1 passed; 24 managed Strings survive collection at each growth.

./scripts/cargo test -p scatto-conformance --test native_array_unique unique_array_push_matches_immutable_path_under_gc_stress --locked --offline -j1
exit 0; 1 passed; Debug/Release outputs match with GC stress.
```

Paired Release A/B on macOS 27.3 arm64 (Apple M4 Pro), using 4,096 Strings,
21 rounds, 3 warmups, 5 RSS/instruction samples and startup-inclusive timing:

| Variant | Median | Paired speedup | 95% bootstrap interval | Instructions | Peak RSS |
|---|---:|---:|---:|---:|---:|
| Immutable push | 8.482 ms | — | — | 84.6M | 36.4 MiB |
| Unique managed push | 3.183 ms | 2.743x | [2.497, 2.769] | 22.4M | 2.3 MiB |

Output matched on all samples. Reproduction instructions and raw samples are
in `benches/opt/array_push_managed/` and
`benches/raw/array-push-managed-paired-ab-2026-12-02.json`. This result covers
the measured loop only.

## Synchronous scalar locals in Cranelift SSA (ADR 0121/D159)

Status: IMPLEMENTED; no MIR or ABI change.

Synchronous scalar Parameter/Let/Temporary locals use Cranelift SSA variables.
Unit, aggregates, managed types, Using and async/frame functions retain their
prior storage path. `SCATTO_OPT_LOCAL_SSA=0|off|false` disables the pass in
Debug and Release and changes both artifact-cache identities.

`native_scalar_local_ssa` executes a parameter plus mutable locals across loop
and branch joins in Debug and Release, both with the pass enabled and disabled.
The paired Release `stats_workload` A/B on macOS 27.3 arm64 (Apple M4 Pro),
with 21 rounds, 3 executions per round and 3 warmups, measured 3.268 ms off and
3.180 ms on: 1.016x median paired speedup, bootstrap 95% interval
[1.004, 1.074]. Retired instructions fell from 29.5M to 27.6M; peak RSS fell
by 16 KiB. Raw samples and switch settings are recorded in
`benches/raw/local-ssa-stats-workload-paired-ab-2026-12-02.json` and the
reusable runner is `benches/opt/codegen_switch/run.py`.

## Direct CFG branches for short-circuit conditions (ADR 0122/D160)

Status: IMPLEMENTED; no syntax or ABI change.

Short-circuit `&&`/`||` conditions in if/while recursively branch through MIR
CFG edges without a Bool temporary. Logical expressions used as values keep
the existing materialized path. `SCATTO_OPT_CONDITION=0|off|false` restores the
old lowering and is part of Debug/Release cache identity.

MIR tests verify direct CFG shape, value-context materialization, right-side
effects, and skipping a potentially trapping division. The existing native MIR
conformance case also executes the skipped-trap behavior. Paired Release
Digit Squares on macOS 27.3 arm64 (Apple M4 Pro), with 21 rounds, 3 executions
per round and 3 warmups, measured 47.169 ms off and 44.845 ms on: 1.051x median
paired speedup, bootstrap 95% interval [1.045, 1.053]. Retired instructions
fell from 522.6M to 506.6M; peak RSS was unchanged. The raw report is
`benches/raw/condition-branch-digit89-paired-ab-2026-12-02.json`.

## Consolidated verification for D158-D160

```text
./scripts/cargo test -p scatto-mir --test mir --locked --offline -j1
exit 0; 40 passed.

./scripts/cargo test -p scatto-cranelift --locked --offline -j1
exit 0; 16 passed.

./scripts/cargo test -p scatto-build --test project release_cache_separates_effective_optimization_switches --locked --offline -j1
exit 0; cache-switch subprocess cases passed.

./scripts/cargo test -p scatto-conformance --test native_mir verified_mir_executes_with_checked_native_semantics --locked --offline -j1 -- --exact
exit 0; 1 passed.

./scripts/cargo fmt -p scatto-mir -p scatto-runtime -p scatto-cranelift -p scatto-build -p scatto-conformance -- --check
exit 0.

./scripts/cargo clippy -p scatto-mir -p scatto-runtime -p scatto-cranelift -p scatto-build --all-targets --locked --offline -- -D warnings
exit 0.
```

Full workspace verification for source tree `97cf782d` completed in the
separate SSD checkout `/Volumes/SSD/Codex/scatto/sprint-p2`; at the time, its
tree hash matched `main`. `cargo fmt --all -- --check` and workspace Clippy with
`-D warnings` passed. The all-targets suite reported 95 test groups, 1,176
passed, 0 failed and 37 ignored. Adapter archives were built locally and
provided to HTTP conformance tests. Since that run, only this status text and a
native SSA test fixture differ; the latest fixture passed its focused native
test. Raw logs are under that checkout's ignored
`target/sprint-validation-6d9f010a0d36d453cc4dbf527a96604c6d49e5af/`.

## SQLite adapter SQL borrowing and optional handle cache

The adapter's `query` and `query_int` FFI entry points now validate UTF-8 over
the caller's readable SQL slice and borrow it through the synchronous query,
avoiding an intermediate SQL byte vector and owned string. Parameter records
are still decoded into owned values and query results still use copied output
buffers. `query_int2` already borrowed SQL. The SQLite ABI remains v3; no
source API or ABI signature changed. FFI `# Safety` docs state the caller
lifetime/immutability contract, and bad-pointer/length/UTF-8 tests cover all
three query entry points.

Adapter verification after this slice: **32 unit tests, 1 doctest and offline
Clippy with `-D warnings` passed**. The C boundary tests returned the expected
invalid-argument/limit/invalid-UTF-8 status without changing output slots.

A local adapter microbenchmark compares the new borrowed-slice `query_int`
path with the former SQL byte-vector plus owned-String copies, using the same
prepared query and handle-cache-off setting. Over 60 paired blocks of 2,000
calls, borrowed SQL measured 331,312 ns per block versus 423,125 ns with the
reproduced copies (1.274x, bootstrap 95% interval [1.269, 1.283]). This is a
constant-query microbenchmark on an M4 Pro running on battery, not a
cross-language or full database workload. Raw rounds and artifact hashes are
in `benches/raw/sqlite-adapter-sql-borrow-ab-2026-12-02.json`.

The per-thread single-handle lookup cache remains an explicit experiment at
`SCATTO_SQLITE_HANDLE_CACHE=1`; default is off. Its paired 20-sample A/B on
the current borrowed-SQL adapter measured 12.215 ms off and 12.210 ms on,
paired speedup 0.9995x (95% interval [0.9896, 1.0069]); neither CPU nor RSS
improved measurably. There is no basis to enable it by default. Raw evidence:
`benches/raw/sqlite-handle-cache-ab-2026-12-02.json`.

The existing full cross-language cached-scalar profile was rerun with the
updated Release adapter and the handle cache off by default. On Apple M4 Pro,
macOS 27.3, battery power, SQLite 3.54.1, 20 warmups and 20 samples: Scatto
median was 13.441 ms, Rust `prepare_cached` 12.990 ms, Rust `query_row`
14.961 ms, prepared Go 32.254 ms, cached Python 72.869 ms. All output checks,
engine identity and read-only database hashes passed. In paired samples
Rust-prepared/Scatto was 0.960 (95% bootstrap interval [0.949, 0.998]), so
Scatto was slightly slower than prepared Rust in this run and faster than
uncached Rust. The host ran on battery; repeat on AC before treating small
differences as a performance gate. Full manifest and JSONL samples are in
`benches/raw/sqlite-cached-scalar-final-2026-12-02.json` and `.jsonl`.

## Crawl SQLite batch-16 source optimization

The Scatto/Rust/Go/Python crawler now keeps one SQLite connection per crawl,
collects up to 16 fetched and decoded pages, and writes each batch in one short
transaction. The transaction begins only after the network awaits; the prepared
insert is reused within the batch, then the batch commits before the next fetch.
The final partial batch commits before verification. Failure injection checks
the committed full-batch prefix; a malformed response at page 20 in a 40-page
crawl left exactly 16 rows and ID checksum 136 in all four languages.

The final batch-16 matrix completed all 11 configured cases: 128 pages close
and keep-alive (2 warm-ups, 9 rotated rounds), 1k (3 rounds), 10k (one
exploratory sample), three payload sizes and four failure modes. SQLite
identity was 3.54.1, and all page-count/checksum or expected-prefix checks
passed. Matrix summary: `benches/raw/crawl-sqlite-2026-12-03-batch16-matrix-195420-summary.json`.
Additional independent batch-16 raw captures under the `crawl-sqlite-*-batch16`
names have the same Scatto source hash and are linked from the benchmark README.

For the close profile, the matrix run measured Scatto's SQLite insert phase at
12 ms / 376 ms / 1,402 ms for 128 / 1k / 10k pages, down from the pre-batch
62 ms / 2,490 ms / 7,459 ms. Independent captures also show large run-to-run
variance, especially in the 128-page and 10k cases, so these are measured
source improvements but not stable cross-language performance claims. At
10k, network fetch dominates Scatto at about 8.7 seconds; batched inserts are
about 1.05 seconds in the independent close capture. Scatto remains slightly
slower end-to-end than Rust at this exploratory size.

Both `close` and `keep-alive` use identical row count, checksum, SQLite build,
and transaction batch size. The fixture's TCP counter confirms 128 accepted
connections in close mode and one in keep-alive for every language. Keep-alive
reduces measured fetch time, while insert timings vary substantially across
runs; no claim is made that pooling caused the increase. Reports, phase
timings, source hashes and TCP counts are retained under `benches/raw/`.

## M4.3c drained stream transport reuse

The optional adapter keeps active `session_stream` agents isolated. After
successful EOF completion and worker join, it can retain one fully drained
stream client per live session; a later sequential stream can reuse that
transport. Partial reads, protocol/timeout errors and cancellation do not
enter the idle cache. Session close drains any cached agent. Buffered
`session_get` and active streams continue to use separate agents.

Focused local TLS verification:

```text
./scripts/cargo test --locked --offline -p scatto-net-adapter --features test-support completed_session_stream_reuses_connection_and_session_close_drains_idle_pool
1 passed; two sequential streams used the same TCP connection, then session close removed the cached stream client.

./scripts/cargo clippy --locked --offline -p scatto-net-adapter --features test-support --all-targets -- -D warnings
exit 0.

./scripts/cargo build --locked --offline --release -p scatto-net-adapter --features test-support
exit 0.
```
## X3.9 native adapter manifest v1 — IN PROGRESS

ADR 0134 records the owner-directed two-mode integration model: reviewed
versioned C-ABI packages for in-process libraries, and bounded framed-process
packages for external tools or runtimes. D172 records that direction. Tickets
X3.9–X3.23 separate manifest validation, package linking, bind tooling,
process adapters, standard library gaps and the curated native catalog.
Datastampa is a separate application for a later parity check.

The v1 JSON Schema is
`schemas/extensions/native-adapter-manifest.schema.json`. The offline
`scatto-build` validator rejects unknown fields, invalid target/bridge fields,
bad versions/digests, unsafe artifact paths, symlink components, oversized
files and SHA-256 mismatches. It checks declared symbols, ownership/error and
threading metadata, process limits, effects and permission syntax. C-ABI
archives must be static and non-thin; every member is parsed and checked for
the declared target, and each declared C symbol must be a global definition.
Process artifacts must be executable target binaries. `scatto adapter validate`
exposes these checks offline without linking, loading or launching the artifact.
The D172 `adapter pin` and `adapter unpin` commands are also registered in the
agent command-discovery catalog as `writes_project`; the catalog regression
ensures every visible leaf command has a discoverable entry.

```text
cargo test --locked --offline -p scatto-cli --lib catalog_covers_every_visible_leaf_command
1 passed; adapter pin/unpin are present in the discoverable command catalog.
```

Focused checks on macOS arm64:

```text
./scripts/cargo check --locked --offline -p scatto-cli --test cli
passed

./scripts/cargo test --locked --offline -p scatto-cli --test cli adapter_validate_checks_offline_manifest_and_artifact_integrity -- --exact
1 passed: real C archive and process binary accepted; both manifests match the JSON Schema; wrong target and bridge ABI, wrong binary architecture, missing global symbol, digest mismatch, non-normalized path and unknown fields are rejected.

./scripts/cargo clippy --locked --offline -p scatto-build -p scatto-cli --all-targets -- -D warnings
passed
```

The bridge-field parity test checks 15 invalid manifests against both the
published schema and the validator using valid C-ABI and process artifacts.
The loader rejects explicit JSON null on the optional bridge fields.
The schema checks the `u32` ABI-number range, nonempty C-ABI symbol lists
and error-tag cardinality for each error convention. The positive fixtures
include a C-ABI symbol with an empty tag list and a `none` error convention.
SemVer parsing, byte limits, logical identifier uniqueness, target and ABI
expectations and artifact verification are separate loader checks.

On macOS arm64, four focused adapter CLI tests passed alongside
1,480 workspace unit and integration tests, with 45 ignored and no
failures in the workspace run. Scoped Clippy with warnings denied,
formatting and Markdown checks passed.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test cli adapter
./scripts/cargo clippy --locked --offline -p scatto-build -p scatto-cli --all-targets -- -D warnings
./scripts/cargo test --locked --offline --workspace --lib --tests --no-fail-fast
```

The [native ABI probe suite](docs/implementation/09-native-ecosystem-ticket-plan.md#x39-native-c-abi-probes)
validates one archive each for C, a Rust `repr(C)` shim and a C++ facade.
Its C consumer compares 15 size, alignment and offset values per archive,
then verifies by-value calls with mixed scalar and aggregate values.
All three compilers reject the deliberately wrong signature. The C
consumer rejects a Rust record with reordered fields before calling the
adapter, even though its size and alignment match.

On macOS arm64 with Apple Clang 21 and Rust 1.97.1, the native
probe and all 61 `scatto-build` tests passed. Scoped Clippy with
warnings denied passed.

The same native probe passed on Linux x86_64 emulated through
OrbStack with GCC/G++ 12.2.0 and Rust 1.97.1. The container used
`--network none`, read-only source and Cargo output on the Mac
SSD. The probe creates its temporary files in Cargo's test directory.

```sh
./scripts/cargo test --locked --offline -p scatto-build --test native_adapter_abi -- --nocapture
./scripts/cargo test --locked --offline -p scatto-build --lib --tests
./scripts/cargo clippy --locked --offline -p scatto-build --all-targets -- -D warnings
```

#### D223 / ADR 0187 ABI probe reports

`scatto adapter validate`, `adapter pin` and locked builds verify an
optional [C ABI probe report](adr/0187-native-adapter-abi-probe-reports.md).
The closed report format records the exact manifest SHA-256, archive
SHA-256, target, bridge ABI and the publisher's probe executable hash.
The loader checks those bindings offline and bounds report reads to
4 KiB. A manifest without the optional field uses the previous flow.

The native suite passed on macOS arm64 and on Linux x86_64 emulated
with OrbStack, using Rust 1.97.1 and network disabled in the Linux
container. All three native fixtures produce reports after successful
execution. Rejection cases include stale signatures, changed archive
identity, invalid probe digests, missing files and symlinks. The CLI
schema matrix also checks path validation and C ABI bridge scope.

A separate macOS smoke published a controlled fixture to a temporary
local registry, then fetched, pinned, built offline and ran it. A
package with a stale manifest digest was rejected during pinning and
its lockfile remained byte-identical.

Workspace Clippy and formatting passed. The first workspace test build
ended during compilation with a bus error. A fresh SSD target completed
the suite with 1,465 passing tests, 45 ignored and one compression test
that failed to start its Scatto process. Both compression tests passed
in the isolated rerun.

```sh
./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
./scripts/cargo test --locked --offline --workspace --lib --tests --no-fail-fast
./scripts/cargo test --locked --offline -p scatto-cli --test compress
```

Broader schema coverage and catalog resolution remain open for X3.9.
The [extracted-toolchain replay](#x310-pinned-adapter-release-smoke-d225--adr-0189)
covers a C ABI manifest and probe report.

## X3.10 pinned adapter registry export (D224 / ADR 0188)

[D224](adr/0188-validate-native-adapters-on-registry-export.md) validates
each pinned adapter against its lock entry using the copied archive
during `scatto adapter export-registry`. The check uses the locked
target and bridge ABI together with the existing manifest, artifact and
probe-report validator. Each package tree used for the check is temporary.
Export uses the local registry and the project lock as inputs.

The CLI regression test pins a C archive with an ABI report, exports it
from an empty cache, fetches it into a second empty cache and builds and
runs a locked Scatto application offline. The test also links and calls
the fetched C archive with a controlled consumer. An archive with a
valid package digest and a stale ABI report is rejected. The test verifies
the report diagnostic, cleanup of the failed export and unchanged lock
bytes.

The registry replay passed on macOS arm64 and on Linux x86_64 emulated
with OrbStack, using Rust 1.97.1 and network disabled in the Linux
container. The macOS run also passed five focused adapter CLI tests,
77 `scatto-package` and `scatto-build` tests, and scoped Clippy with
warnings denied. The macOS workspace suite passed 1,467 tests with
45 ignored and no failures.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test cli adapter_export_registry_checks_probe_reports_and_replays_in_a_clean_cache -- --exact
./scripts/cargo test --locked --offline -p scatto-cli --test cli adapter
./scripts/cargo test --locked --offline -p scatto-package -p scatto-build --lib --tests
./scripts/cargo clippy --locked --offline -p scatto-package -p scatto-build -p scatto-cli --all-targets -- -D warnings
./scripts/cargo test --locked --offline --workspace --lib --tests --no-fail-fast
```

## X3.10 pinned adapter release smoke (D225 / ADR 0189)

`5ad9322` extends the [extracted-toolchain smoke](adr/0189-extracted-toolchain-native-adapter-smoke.md)
on both release jobs. It builds a controlled C
archive, executes its probe and creates the bound report. The extracted
compiler pins the package and exports a registry. In a separate
`SCATTO_HOME`, the locked offline build rejects the missing package,
then builds and runs after an explicit fetch. The smoke compares the
lockfile byte for byte and checks the program output.

Verification with Rust 1.97.1:

- The first adapter merge (`7025083`, ABI 0.59.0) passed the macOS arm64
  workspace suite with 1,476 passing tests, 45 ignored and no failures,
  counting the final result of each test suite once.
- Optimized host archives passed the extracted smoke on macOS arm64
  and OrbStack-emulated Linux x86_64 at ABI 0.59.0. Linux used
  `--network none`. At ABI 0.60.0 (`a562731`), the optimized macOS
  archive passed the smoke and Linux passed the registry replay and
  the C, C++ and Rust signature/layout probes.
- The final combined source (`25ea42e`, ABI 0.61.0) passed the five
  adapter CLI tests, the native `map.entries` fixture, five release
  asset tests, formatting, Markdown links, workspace Clippy and the
  optimized macOS arm64 archive smoke. The extracted smoke ran with
  a cleared environment and system `PATH`. Hosted release jobs cover
  both release targets.

```sh
./scripts/cargo test --locked --offline --workspace
./scripts/cargo test --locked --offline -p scatto-cli --test cli adapter
./scripts/cargo test --locked --offline -p scatto-cli --test cli map_entries
./scripts/cargo test --locked --offline -p scatto-build --test native_adapter_abi
./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
./scripts/cargo build --release --locked --offline -p scatto-cli -p scatto-runtime -p scatto-release
scatto-release smoke --archive PATH --work-dir DIRECTORY
```

General native catalog integration and application policy enforcement
remain open under X3.10.

## X3.10 offline audit of pinned adapters (D226 / ADR 0190)

`261b7f2` adds [pinned adapter integrity checks](adr/0190-audit-pinned-native-adapter-integrity.md)
to `scatto audit` and MCP `scatto_audit`. The shared validator checks the
manifest, artifact, locked metadata and any declared ABI probe report in
the verified package cache. Audit rule version 2 reports
`native_adapter.invalid` for a failed check and records incomplete
coverage when a pinned package cannot be inspected.

On macOS arm64 with Rust 1.97.1, the full workspace result was 1,481 passed,
45 ignored and no failures across 144 suites. The targeted replay fixture
checks an intact pin, an empty cache, a stale ABI report and a permission
mismatch in the lock. It verifies the rule, package and evidence and
compares the cache and lock contents after audit. The CLI and MCP report
parity fixture also passed.

The replay fixture passed on OrbStack-emulated Linux x86_64 with Rust 1.97.1
and `--network none`. The merged source (`ace6f61`) passed the targeted
replay, workspace Clippy with warnings denied, formatting and Markdown
links on macOS arm64.

```sh
./scripts/cargo test --locked --offline --workspace
./scripts/cargo test --locked --offline -p scatto-cli --test cli adapter_export_registry_checks_probe_reports_and_replays_in_a_clean_cache -- --exact
./scripts/cargo test --locked --offline -p scatto-cli --test cli audit
./scripts/cargo test --locked --offline -p scatto-cli --test cli mcp
./scripts/cargo fmt --all -- --check
./scripts/cargo clippy --locked --offline --workspace --all-targets -- -D warnings
python3 scripts/check_markdown_links.py
```

## Native adapter fetch and binding diagnostics (X3.10 / X3.11)

`b0318d0` validates [pinned adapters during fetch](adr/0191-check-native-pins-during-fetch.md)
before publishing a fresh package tree and when reusing an existing entry.
`scatto bind doctor` reports pinned package hashes, target, bridge version
and cache health. It and `scatto adapter validate` provide
[versioned JSON and optional required ABI reports](adr/0192-native-bind-doctor.md).
The following macOS arm64 checks used Rust 1.97.1.

- CLI and package unit tests passed 55/55.
- The two adapter CLI tests passed. They cover a rejected fresh install
  with no committed tree, a rejected cache hit with unchanged files,
  lock and target diagnostics, and absent, valid and stale ABI reports.
- The 60-query CLI discovery fixture passed. Formatting, Markdown links
  and scoped Clippy with warnings denied passed.

```sh
./scripts/cargo test --locked --offline -p scatto-package -p scatto-cli --lib
./scripts/cargo test --locked --offline -p scatto-cli --test cli adapter_
./scripts/cargo test --locked --offline -p scatto-cli --test cli unified_search_passes_the_60_query_relevance_gate -- --exact
./scripts/cargo clippy --locked --offline -p scatto-package -p scatto-build -p scatto-cli --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

Header inspection, binding generation and native execution verification
remain open under X3.11. This slice used targeted checks on macOS.

## X3.11 scalar C header inspection and binding plans (D229 / ADR 0193)

`8417a8f` adds [`scatto bind inspect` and `scatto bind plan`](adr/0193-inspect-and-plan-scalar-c-bindings.md).
The inspector uses a bounded syntax-only Clang invocation and reports
fixed-width scalar prototypes and unsupported declarations with byte spans.
The planner drafts v1 C ABI metadata for the symbols selected by a TOML
policy and records SHA-256 digests of the exact header and policy bytes.

On macOS arm64 with Rust 1.97.1 and Apple Clang 21.0.0, twelve targeted
tests passed. The two binding fixtures covered both supported target triples
using Clang on macOS, deterministic read-only reports, unsupported prototype
diagnostics, preprocessing rejection and valid and invalid symbol policies.
Four process tests, three discovery tests, two adapter regression fixtures
and the 60-query relevance fixture passed. Scoped Clippy with warnings
denied, formatting and Markdown links passed.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test cli bind_c_
./scripts/cargo test --locked --offline -p scatto-build --lib process::tests
./scripts/cargo test --locked --offline -p scatto-cli --lib discovery::tests
./scripts/cargo test --locked --offline -p scatto-cli --test cli adapter_
./scripts/cargo test --locked --offline -p scatto-cli --test cli unified_search_passes_the_60_query_relevance_gate -- --exact
./scripts/cargo clippy --locked --offline -p scatto-build -p scatto-cli --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

Wrapper generation, richer C types and execution of ABI verification probes
remain separate X3.11 stages.

## X3.11 scalar C facade generation and verification (D230 / ADR 0194)

`0131178` adds [`scatto bind generate` and `scatto bind verify`](adr/0194-generate-scalar-c-facades.md).
The commands rebuild the saved plan from the explicit header and policy.
Generation writes a C scalar facade, interface, manifest draft, exact
upstream snapshot and a syntax-only signature check. Verification compares
the five generated files with a fresh bundle.

On the merged source `a86fc8a`, nine targeted tests passed on macOS arm64
with Rust 1.97.1 and Apple Clang 21.0.0. The facade fixture compiled the
signature checks and called the built wrapper for a controlled C library.
The existing adapter validator accepted the resulting static archive and
its publisher ABI report. The fixture also rejected signature drift,
changed generated bytes, an altered plan, a stale policy and an existing
output directory. Three binding cases, three discovery tests, two adapter
regressions and the relevance fixture passed. Scoped Clippy with warnings
denied, formatting and Markdown links passed.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test cli bind_c_
./scripts/cargo test --locked --offline -p scatto-cli --lib discovery::tests
./scripts/cargo test --locked --offline -p scatto-cli --test cli adapter_
./scripts/cargo test --locked --offline -p scatto-cli --test cli unified_search_passes_the_60_query_relevance_gate -- --exact
./scripts/cargo clippy --locked --offline -p scatto-build -p scatto-cli --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

Scatto source wrappers, aggregate types and native probe execution from
the CLI remain separate X3.11 stages.

## X3.11 explicit native ABI probe execution (D231 / ADR 0195)

`17778d9` adds [opt-in native probes](adr/0195-run-approved-native-abi-probes.md)
to `bind verify`. The command rebuilds the plan, verifies the bundle and
adapter archive, pins the executable by SHA-256, compiles the signature
assertions and runs the approved host probe. A successful JSON report
includes the manifest, archive and executable digests.

On macOS arm64 with Rust 1.97.1 and Apple Clang 21.0.0, the focused
suite passed fifteen tests. The CLI fixture covered explicit approval,
publisher report replay, first-run digest approval, wrong executable
format, changed manifest signature, digest mismatch and a native layout
with changed offsets but equal size and alignment. The timeout fixture
and native C, C++ and Rust signature/layout fixture passed. The five
binding and adapter CLI regressions and scoped Clippy passed again after
the PIE change. Formatting and Markdown links passed.

On OrbStack-emulated Linux x86_64 with Rust 1.97.1 and `--network none`,
both native ABI tests passed. The ELF fixture ran the compiler-linked PIE
and rejected the shared library with an explicit entry point. The native
C, C++ and Rust probes passed signature, layout and call checks. The full
`bind verify --probe` CLI path was exercised on macOS.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test cli bind_c_
./scripts/cargo test --locked --offline -p scatto-build --test native_adapter_abi c_abi_probes_match_signatures_and_layouts -- --exact --nocapture
./scripts/cargo test --locked --offline -p scatto-build --lib process::tests
./scripts/cargo test --locked --offline -p scatto-cli --lib discovery::tests
./scripts/cargo test --locked --offline -p scatto-cli --test cli adapter_
./scripts/cargo test --locked --offline -p scatto-cli --test cli unified_search_passes_the_60_query_relevance_gate -- --exact
./scripts/cargo clippy --locked --offline -p scatto-build -p scatto-cli --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
# In the Linux x86_64 container
cargo test --locked --offline -p scatto-build --test native_adapter_abi -- --nocapture
```

Scatto source wrappers and richer types in the binding plan remain
separate X3.11 stages.

## X3.3 nullable fields and nested enums (D254 / ADR 0218)

[ADR 0218](adr/0218-bridge-options-and-nested-enums.md) extends the v1 IDL
and all four generators with nullable fields and nested enum payloads.
The shared `Inspection` fixture runs against both native profiles and
covers null, nullary and payload cases, numeric extrema, UTF-8 limits,
malformed replies, conflicting enum declarations and ambiguous options.

The seven process-bridge tests passed offline on macOS arm64 and on
OrbStack Linux x86_64 emulation, using Rust 1.97.1 and Go 1.26.1.
Scoped Clippy, formatting and repository Markdown links passed on macOS.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test process_bridge
./scripts/cargo clippy --locked --offline -p scatto-cli -p scatto-contracts --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

Other composite IDL types and performance evidence remain open. Verification
was scoped to the bridge and its generators.

## X3.3 Go host and native Scatto worker (D248 / ADR 0212)

The [local file profile](adr/0212-generated-go-host-and-scatto-worker.md)
generates a Go host and typed worker module from the same IDL as the existing
framed bridge. The [example](examples/extensions/scatto-worker/README.md)
builds offline and invokes the native artifact by its approved SHA-256. It
printed `true`, `9007199254740993`, `caffè` and `-2147483648` on macOS.

Six process-bridge integration tests passed on macOS arm64 and six passed in
an offline OrbStack Linux x86_64 container on the Mac. Both used Rust 1.97.1
and Go 1.26.1. The tests include both binding directions, strict payload
checks, IDL and executable mismatches, output limits, crash, deadlines and
cancellation. The historical ABI symbol check, scoped Clippy, formatting and
repository Markdown links also passed on macOS.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test process_bridge
./scripts/cargo test --locked --offline -p scatto-abi --lib bootstrap_symbols_are_ascii_and_unique
./scripts/cargo clippy --locked --offline -p scatto-cli -p scatto-contracts --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

Composite IDL fields, performance evidence and the X3.4 Temporal fixture
remain open. This verification used focused tests and Linux emulation.

## X3.3 typed Scatto client and Go worker (D246 / ADR 0210)

`b7e3b5f` adds [local IDL tooling](adr/0210-typed-local-bridge-bindings.md).
The CLI validates the interface, checks the generated Scatto module in
memory, emits typed clients or Go dispatchers and compares existing files
with a fresh generation. The [example](examples/extensions/go-worker/README.md)
exercises two methods using the X3.12 permission and transport contracts.

On macOS arm64 with Rust 1.97.1 and Go 1.26.1, eleven focused Rust tests
passed. The generated-worker fixture ran two Go tests with local toolchains
and module downloads disabled. Checks covered I64 extrema and decimal
encoding, Unicode and byte limits, undeclared and duplicate fields, method
dispatch, application errors, denied execution, digest mismatch, stale
output and preserving edits. Scoped Clippy, formatting and links passed.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test process_bridge
./scripts/cargo test --locked --offline -p scatto-cli --lib discovery::tests
./scripts/cargo test --locked --offline -p scatto-contracts --test contracts publishes_
./scripts/cargo test --locked --offline -p scatto-cli --test cli unified_search_passes_the_60_query_relevance_gate -- --exact
./scripts/cargo clippy --locked --offline -p scatto-build -p scatto-cli -p scatto-contracts --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
```

In an offline OrbStack Linux x86_64 container on the Mac, the Linux CLI
checked the Go source emitted on macOS and generated and checked the Scatto
client. The worker was cross-compiled on macOS with `GOOS=linux`,
`GOARCH=amd64`, `CGO_ENABLED=0`. The offline build and run printed
`ready`, `9007199254740993` and `caffè` exactly. Go-hosted Scatto workers
and richer wire types remain separate X3.3 work.

## X3.12 bounded local process bridge (D241 / ADR 0205)

`81704ed` adds [`std.process.call`](adr/0205-local-framed-process-bridge.md)
on runtime ABI 0.63.0. The restricted launcher pins project-approved
executables, and the runtime checks the staged bytes before launching a
private worker. The v1 handshake verifies the interface and negotiates
frame limits. Typed application payloads use the existing ServiceContract
JSON codecs, and the task returns a closed process error with exit status
and remote detail when available. Owned groups are terminated and reaped
on timeout and task cancellation.

On `6a67bdd`, 25 focused Rust tests and the five release asset script
tests passed on macOS arm64 with Rust 1.97.1. The three end-to-end CLI
tests covered the example's typed I64 round trip, manifest and operator
grants, malformed frames, negotiated limits, stderr bounds, remote
errors, exit status, and timeout and cancellation with PID and descendant
cleanup. The runtime, MIR, checker, roots and ABI metadata checks,
scoped Clippy, formatting and Markdown links passed. The same three CLI
tests passed on OrbStack-emulated Linux x86_64 with Rust 1.97.1 and
`--network none`.

After merging the JSON integer encoder change, `847a269` passed the
three CLI checks and scoped Clippy again on macOS. The typed I64 round
trip also passed on emulated Linux x86_64 in the offline container.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test process_bridge
./scripts/cargo test --locked --offline -p scatto-runtime --lib process_bridge::transport
./scripts/cargo test --locked --offline -p scatto-runtime --test p_ticket_docs p7_classification_covers_the_complete_native_inventory -- --exact
./scripts/cargo test --locked --offline -p scatto-types -p scatto-mir --test x3_12
./scripts/cargo test --locked --offline -p scatto-cranelift --lib process_call_roots_both_result_variants_and_imports_the_runtime
./scripts/cargo test --locked --offline -p scatto-conformance --lib
./scripts/cargo clippy --locked --offline -p scatto-runtime -p scatto-build -p scatto-cli --all-targets -- -D warnings
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
python3 scripts/test_prepare_release_assets.py
```

See the [working example](examples/extensions/process-bridge/README.md)
and [maturity plan](docs/implementation/10-maturity-plan.md) for the next
catalog, project and operations acceptance gates.

## X3.13 JSON arrays and scalar decoding — IN PROGRESS

Owner-approved ADR 0135/D173 and ADR 0137/D175 add pure access to arrays,
Bool, finite Float and Null over the existing immutable JSON document. The
array and scalar values remain shared/typed; wrong types, invalid indices and
float overflow return path-aware `JsonError`s. Runtime ABIs 0.35.0 and 0.36.0
add the corresponding native entries. Later X3.13 slices add JSON
construction and typed record decoding.

Targeted verification on macOS arm64:

```text
./scripts/cargo check --locked --offline -p scatto-cli --test cli
passed

./scripts/cargo test --locked --offline -p scatto-types --test m3_5 json_builtins
2 passed, 0 failed

./scripts/cargo test --locked --offline -p scatto-mir --test mir json_builtins
1 passed, 0 failed

./scripts/cargo test --locked --offline -p scatto-cli --test cli json_program_builds_runs_and_survives_gc_stress -- --exact
1 passed, including normal execution and SCATTO_GC_STRESS=1

./scripts/cargo clippy --locked --offline --all-targets -p scatto-abi -p scatto-hir -p scatto-types -p scatto-mir -p scatto-runtime -p scatto-cranelift -p scatto-build -p scatto-cli -- -D warnings
passed
```

The earlier full-workspace attempt stopped at two skills-export integration
failures, so no full-workspace pass is claimed. Release package and Linux
hardware gates remain open.

## Release 0.2.0 HTTP adapter packaging

The release workflow builds the production `scatto-net-adapter` without
`test-support` and includes it in both host packages. The extracted-toolchain
smoke checks the HTTP client by handling a refused loopback connection without
Rust or custom CA configuration. The workspace and standard-library versions
advance to 0.2.0. Local macOS evidence before publication: the extracted package
smoke passed with HTTP and SQLite; a production adapter also fetched a public
HTTPS resource with certificate verification. Hosted macOS/Linux packaging and
publication remain separate release gates.
