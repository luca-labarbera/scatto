# Testing, conformance and performance budgets

## Layers

Lexer/parser unit tests: every token, trivia, precedence, CRLF/Unicode spans, malformed source, resource bounds, recovery, lossless CST and formatter roundtrip/idempotence. Golden CST and HIR snapshots stable by logical ID, no nondeterministic pointers. Type positive/negative fixture pairs for every diagnostic, patterns nested and exhaustive, all return paths, generic inference/limits, visibility/cycles. MIR verifier deliberately malformed test IR (dominance, types, tags, roots, resource edges). Native end-to-end run fixtures assert stdout/stderr/exit, release/debug same semantics, checked overflow/min-int, cross-module ABI and runtime traps. Runtime stress GC every allocation, cycles, nested aggregate roots, task cancellation, resource cleanup all exit edges, native handles and malformed data. Fuzz lexer/parser/checker/cache/manifest/JSON/ABI; bounded memory/time, never crash on source input. Property tests for roundtrip parser/formatter and reference arithmetic. Differential execution between MIR reference evaluator (test-only, not production VM) and native backend for supported pure subset; never use Rust semantics blindly as reference. Mutation tests optional for compiler checks. Integration tests use local services/mock, no credentials/network by default. Rewrite differential fixtures across source semantics, blocked cases and false-positive prevention. Security tests path traversal, cache poisoning, tampered lock, package decompression, permission denial, symlink/redirect, stale patch, hostile MCP input.

## Fixture format

`fixtures/pass/<feature>/main.sctt` + `expect.json` (stage, stdout, exit); `fixtures/fail/<code>/main.sctt` + `expect.json` (stage, code, byte span, optional related). `fixtures/rewrite/<language>/<case>/source`, `expected-plan.json`, `expected-target`, `inputs`, `expected-behavior.json`. Test runner sorts paths, copies to temp dirs, uses isolated SCATTO_HOME and environment, checks exit/timeouts, captures actual output. Never automatically update goldens on mismatch; explicit `--update` review. Target-specific skip with reason; no unconditional skip of feature claimed supported. CI stages Rust fmt/clippy/tests, conformance, native execution arm64 macOS and Linux x86_64 when supported, fuzz smoke, sanitizer runtime, cache reproducibility. Release gate requires all supported targets green, no known critical correctness/security bug.

M0.3 provides the isolated `TestWorkspace` and timeout-bounded subprocess
runner used by later fixtures. M1.1 fixes the initial declarative parser
schema: a pass fixture has a `.sctt` source and `.tree` snapshot; a fail
fixture has a `.sctt` source and `.diagnostics` lines in
`CODE:start..end` form. The conformance runner sorts fixture paths and never
updates goldens automatically. Later stages add stage/stdout/exit fields
without changing the parser fixture meaning.

M1.2 adds resolved-HIR snapshots under `fixtures/hir/`. M1.3 adds
`fixtures/type/pass/*/expected.checked` AST/type snapshots and
`fixtures/type/fail/*/expected.diagnostics` exact code/span snapshots. The same
no-auto-update rule applies; a golden change is reviewed with its semantic
source change.

M1.4 adds `crates/scatto-mir/tests/mir.rs` for lowering determinism, CFG shape
and deliberately malformed MIR, plus
`crates/scatto-conformance/tests/native_mir.rs` for exports called by an
external C harness with exact I64/I8/void declarations. The native matrix
covers Bool/Unit boundaries, cross-function calls, branches, loops,
short-circuit skipping, arithmetic boundaries and exact stdout/stderr/exit-70
behavior for every checked trap in debug and release test profiles. Tests are
target-gated to `aarch64-apple-darwin`; unsupported hosts exercise the explicit
backend error instead.

M1.5 adds public-process tests in `scatto-cli` and build-boundary tests in
`scatto-build`. They assert schema-v1 `check --json`, exact hello stdout and
exit, Console effect denial, E6003 entry failures, missing runtime and linker
configuration, release execution, failed-rebuild stale-artifact safety,
sidecar lookup, symlink source rejection and serialized concurrent builds.
The runtime archive used by CLI tests is built once into SSD-local test output
and reused until its source changes. This is functional coverage, not a
compiler-speed benchmark.

M1.6 adds manifest boundary tests, formatter unit and golden fixtures, and
project-wide CLI coverage for `fmt`, isolated `test` and `new`. Formatter
fixtures cover the M1 surface, comments, CRLF input, blank-line limits,
unary/binary spacing and idempotence with a zero-diagnostic reparse. Test
coverage asserts source/declaration ordering, public source imports, E6004
signatures, sequential continuation after failure, bounded output capture,
timeouts, artifact cleanup and infrastructure exit 70. The generated project is
checked, formatter-clean, tested and run end to end without future syntax.

M2.1 adds fixed-width type/MIR tests, multi-field enum layout tests, aggregate
conformance fixtures and an expanded native matrix. The matrix covers every
integer width, both floats, cross-function scalar ABI values, struct copies,
multi-field enum payload extraction, Option/Result matches, both `?` edges,
checked overflow/underflow, division traps, IEEE NaN comparison, structural
equality and a final wildcard arm. A regression test asserts that a total
wildcard match does not leave an unreachable MIR trap block. The release native
matrix and a public CLI aggregate build/run/print test also pass.

M2.2 adds parser/type/MIR coverage for generic declarations, explicit and
inferred type arguments, generic struct literals, field substitution, enum
constructors, destructurable payloads, nominal identity, generic-to-generic
specialization and duplicate instance reuse. Negative tests cover ambiguous
inference, partial explicit lists, polymorphic recursion, recursive generic
layout and every monomorphization budget. `E2020` related spans assert the
specialization chain. A public CLI fixture builds and executes a generic
struct/enum/function program and prints `42`.

M2.3 adds interface-hash tests for body-only edits, signatures, layouts and
generic bodies. Cache tests cover atomic publication, digest verification,
tampered artifacts, missing manifest/artifact pairs and unsafe namespace/key
input. Build tests prove cross-project reuse, runnable permissions, debug versus
release separation, runtime-identity invalidation and automatic recovery after
an artifact is corrupted. These tests do not claim partial checking: source is
still parsed and checked on every build.

M2.4 adds semantic-database tests for per-file parse memo reuse, warm/clean
equivalence, stale-revision rejection, cancellation, checked hover/definition
and public/private interface separation across body edits. The stdio LSP test
uses an in-memory connection and covers initialize, incremental overlays,
diagnostics, hover, definition, close-time disk reload, UTF-16 positions,
file-URI round trips, queued cancellation, shutdown and exit. These tests do
not claim function-level invalidation or preemption of an active package check.

M0.4 adds negative tests for the retired `.scatto` source extension at project
discovery, HIR module mapping, package archives, the CLI and LSP path
validation. All fixture collectors now select `.sctt`. Historical benchmark
JSON and audit evidence retain their recorded paths because changing raw data
would falsify provenance.

M2.5 adds the separate `benches/scatto-bench` developer crate. It generates
deterministic W0-W4 projects under the SSD-local `target`/`benches/tmp` tree,
isolates `SCATTO_HOME`, uses the release `scatto` executable for process
measurements and reads phase durations from the same production build path.
`SCATTO_BENCH_TIMINGS_PATH` is an explicit benchmark-only diagnostic output:
the CLI writes the real `BuildTimings` for that invocation and never changes
compiler decisions when it is set.

The harness has `list`, `run`, `compare` and `report` subcommands. The report
matches `schemas/extensions/benchmark-report.schema.json`; raw JSON and
Markdown are generated from the same sample array. Cold runs clear project
artifacts and the isolated cache. Warm no-op, leaf-edit and interface-edit
conditions retain or deliberately mutate the same project. The 100k check is
limited to three full-profile samples to keep the local run bounded; the
limitation is written into the report instead of being hidden. HIR and checking
remain package-wide, so edit cases are not partial-check measurements.

M3.5 adds the `w4-data-run` and `w4-gc-stress-run` cases. Their generated
program constructs 256 records containing managed strings, checks persistent
array access, inserts and reads a managed map, applies Unicode-aware text
length, and performs 16,384 JSON parse/field/stringify rounds. The expected
stdout is derived independently as `33856`, `5` and `1146880`. The normal case
times only the native executable after a verified build. The stress case runs
the same executable with `SCATTO_GC_STRESS=1` and is labeled as a root-safety
condition, not as a normal throughput result. Both cases hash output and fail
on a wrong exit code or payload. They do not claim cycle collection because
the source language still cannot construct reference cycles.

The reviewed full W4 baseline from revision `544bd95` is stored as
`benches/baselines/aarch64-apple-darwin/full/m3.5-w4-baseline.{json,md}`.
It uses 20 samples per case and records medians/p95 of 28.429/30.390 ms for
normal execution and 455.597/464.165 ms for GC stress, with all 40 samples
correct. The generated executable is 491,984 bytes.

Baseline command and evidence:

```text
./scripts/cargo build --release -p scatto-cli --bin scatto --locked
./scripts/cargo run -p scatto-bench --offline -- run \
  --profile full --scatto target/release/scatto \
  --output benches/raw/m2.5-baseline-full.json
./scripts/cargo run -p scatto-bench --offline -- report \
  --input benches/raw/m2.5-baseline-full.json --format markdown \
  --output benches/baselines/aarch64-apple-darwin/full/m2.5-baseline.md
```

The reviewed baseline is in
`benches/baselines/aarch64-apple-darwin/full/`. It records the actual host,
toolchains, power source, cache state, raw samples, CPU/RSS and phase values.
Missing or unsupported measurements remain `null`; no budget is claimed as
passed beyond what the report shows.

## Full M3.5 baseline

The full B0/B1 baseline from clean revision
`e399b550162e60833112591ee7c785769594281c` is stored as
`benches/baselines/aarch64-apple-darwin/full/m3.5-full-baseline.{json,md}`.
It was recorded on 2026-11-28 on the M4 Pro reference host with Rust 1.97.1,
Go 1.26.1 and Apple clang 21.0.0. The full profile produced 22 `ok` cases.
W1-100k was limited to three samples; every other case used the declared
full-profile sample count.

| Case | Median ms | p95 ms | Binary bytes |
|---|---:|---:|---:|
| `startup` | 7.685 | 7.732 | null |
| `w0-check` | 7.665 | 7.684 | null |
| `w0-build-cold` | 56.231 | 60.906 | 409,120 |
| `w0-build-warm` | 15.266 | 21.830 | 409,120 |
| `w1-10k-check` | 22.700 | 22.786 | null |
| `w1-10k-build` | 91.687 | 97.176 | 409,120 |
| `w1-100k-check` | 165.473 | 172.734 | null |
| `w2-noop` | 21.882 | 22.755 | 433,136 |
| `w2-leaf-edit` | 66.605 | 70.568 | 433,136 |
| `w2-interface-edit` | 67.144 | 71.678 | 433,136 |
| `w3-generic-run` | 96.772 | 102.290 | 431,440 |
| `w4-data-run` | 28.972 | 30.240 | 491,984 |
| `w4-gc-stress-run` | 455.307 | 482.857 | 491,984 |
| `cmp-rust-compile` | 75.253 | 115.344 | 431,432 |
| `cmp-rust-run` | 7.638 | 7.658 | 431,432 |
| `cmp-go-compile` | 97.706 | 1417.783 | 2,492,450 |
| `cmp-go-run` | 7.689 | 7.799 | 2,492,450 |

Before `e399b55`, Rust and Go comparison fingerprints were computed from the
temporary project path. Two runs with identical source therefore received
different workload hashes and `compare` reported every pair as
`incomparable`. The harness now hashes the logical source path
`cmp/<source>`, while the actual compiler arguments still use the isolated
working directory. A unit regression asserts that the fingerprint is stable
across different run directories.

A second clean full run produced 22/22 matching case keys (`status: ok`).
Its median delta against the reviewed baseline was +0.10%, with a range from
-4.27% to +24.06%; `w0-build-warm` is the observed noisy outlier and
sub-percent differences are not treated as meaningful. The comparison output
is retained as `benches/raw/m3.5-self-compare.json`.

Comparing with the historical M2.5 baseline matches the 16 Scatto cases whose
workload definitions existed in both revisions. The four Rust/Go comparisons
remain `incomparable` because the old baseline contains the path-dependent
fingerprints from before the fix. The historical file is not rewritten.
Exact pairs and deltas are retained as
`benches/raw/m3.5-vs-m2.5-compare.json`; observed deltas are descriptive
because the two baselines were not recorded with a controlled randomized
interleaving.

Reproduce the clean full run and both comparisons:

```text
./scripts/cargo build --release -p scatto-cli --bin scatto --locked
./scripts/cargo run -q -p scatto-bench --offline -- run \
  --profile full --scatto target/release/scatto \
  --output benches/raw/m3.5-full-baseline.json
./scripts/cargo run -q -p scatto-bench --offline -- report \
  --input benches/raw/m3.5-full-baseline.json --format markdown \
  --output benches/raw/m3.5-full-baseline.md
./scripts/cargo run -q -p scatto-bench --offline -- compare \
  --baseline benches/baselines/aarch64-apple-darwin/full/m3.5-full-baseline.json \
  --candidate benches/raw/m3.5-full-baseline.json
./scripts/cargo run -q -p scatto-bench --offline -- compare \
  --baseline benches/baselines/aarch64-apple-darwin/full/m2.5-baseline.json \
  --candidate benches/raw/m3.5-full-baseline.json
```

## Benchmark protocol

Use M4 Pro macOS arm64 as first reference machine; document OS, CPU, RAM, power mode, Rust/Go/MoonBit/OCaml versions, compiler flags, target, linker/SDK. Workloads generated from same semantic graph and equivalent checks; no comparison of release Rust to debug Scatto without labeling. Compare cold empty artifact cache (dependencies already installed vs network separately), warm no-op, local function edit, public interface edit, generic body edit, full release, clean package rebuild. Record wall time, CPU time, peak RSS, disk bytes (toolchain/cache/packages/project), executable size, codegen/link/check breakdown, incremental invalidated queries, startup. At least 20 warm and 10 cold runs where feasible, report median/p95 and raw CSV; use temp dirs to avoid stale state, randomize order, pin power mode, note filesystem page cache not controllable. Measure with `hyperfine` or own monotonic runner and platform process RSS; verify binary actually runs. No synthetic compiler-only win claimed for application build.

| Workload | Shape |
|---|---|
| W0 | hello scalar console, startup/size |
| W1 | 1k/10k/100k LOC deterministic modules, no dependencies |
| W2 | 100 modules DAG, leaf edit and public layout edit |
| W3 | 50 generic declarations, controlled instantiations and adversarial budget |
| W4 | structs/enums/string/JSON data transformations, memory stress |
| W5 | local HTTP + SQLite service, cold start and throughput/p95 |
| W6 | CLI file transformation, package graph and cache cross-project reuse |
| W7 | agent tasks: add endpoint, fix type error, migrate pure Go library, handle missing API |

## Proposed budgets (not measured)

| Metric | Stretch target | Gate interpretation |
|---|---:|---|
| Compiler startup | <30 ms | report p50/p95 including process launch |
| Warm semantic check after local edit (daemon) | <=50 ms | 10k LOC W2; CLI process separately |
| Warm native rebuild after local edit | <=200 ms | includes link, 10k LOC W2 |
| Cold build 10k LOC | <=2 s | W1 native debug, installed dependencies |
| Toolchain base installed | 50–100 MiB | excludes SDK and optional target kits; report all categories |
| Hello executable | <1 MiB stripped | platform-specific; don't remove safety checks to win |
| Artifact cache | 512 MiB soft cap | separate from packages/toolchain; in-use/oversized reported |
| Runtime RSS | benchmark baseline first | no fabricated budget |

If targets fail, profile before redesign: startup, parsing, type checking, generic instantiations, object emission, link, runtime archive dead stripping. Evaluate per-module vs function objects, cache layout, linker behavior; document evidence. A missed performance target is a known gap, not an instruction to hide tests, relax typing or omit dependencies from disk accounting. Freeze formal release budgets after baseline. Compare agent productivity as 07; measure correctness with independent hidden tests (no test editing by agent). Publish raw results and benchmark scripts with revision.
