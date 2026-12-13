# Benchmark record

These measurements are implementation evidence, not release claims.

## Local HTTPS comparison

The opt-in Scatto/Rust/Go one-request TLS benchmark runs against a loopback-only
server and verifies each client's output. It requires the current Scatto
runtime ABI and a `test-support` network adapter. See
[`opt/http/README.md`](opt/http/README.md) for reproduction and limits.

## Local Go and Scatto bridge

The [X3.3 harness](opt/local_bridge/README.md) measures checked native
startup, codec batches and typed round trips through both local profiles.
It reuses the same compound IDL as the bidirectional conformance fixture.

## Realistic cross-language workloads

The five Scatto/Rust/Go workloads under `opt/realistic` validate exact stdout
before timing, then use warmups, rotating workload/language order, and medians
across samples. The runner writes its raw JSON report to
`raw/realistic-cross-language.json`; retain it with any comparison. Results
are specific to each workload and recorded host, toolchain, and build state,
not general language rankings. See [`opt/realistic/README.md`](opt/realistic/README.md)
for reproduction details.

## Optimizer switch comparisons

The managed Array push benchmark measures `Array<String>` growth with isolated
`SCATTO_OPT_ARRAY_UNIQUE` variants and checks exact outputs, peak RSS and
retired instructions. Reproduce it from
[`opt/array_push_managed/README.md`](opt/array_push_managed/README.md). The
generic [`opt/codegen_switch/run.py`](opt/codegen_switch/run.py) harness records
paired A/B results for cache-keyed lowering/codegen switches; the condition
branch and local-SSA raw reports identify their workload, compiler binary,
switch values and host.

## M0.2 native spike

Recorded 2026-11-27.

Environment:

| Field | Value |
|---|---|
| Host | macOS 27.3, Apple M4 Pro |
| Target | `aarch64-apple-darwin` |
| Rust | 1.97.1 (`8bab26f4f`, 2026-07-14) |
| Cranelift | 0.138.0 |
| Linker | Apple clang 21.0.0 through system `cc` |
| Workspace and caches | `/Volumes/SSD/Codex/scatto/` |
| Rust profile for harness | test profile, unoptimized |
| Runtime build | `rustc -O -C panic=abort --crate-type=staticlib` |
| Samples | 10 sequential runs |

The measured codegen, link and execution intervals exclude Cargo process
startup. The implementation is a scalar bootstrap spike; it does not measure
source parsing, HIR, type checking, MIR or general Scatto compilation. The
unoptimized test harness makes the codegen interval unsuitable as a release
compiler benchmark.

Raw samples: `raw/m0.2-native-spike.csv`.

| Metric | Median | Maximum in sample |
|---|---:|---:|
| Codegen | 0.758 ms | 0.792 ms |
| Link | 35.718 ms | 39.187 ms |
| Program execution | 163.507 ms | 246.741 ms |
| Runtime staticlib build | 52.781 ms | 68.713 ms |

Fixed artifact observations:

| Artifact | Bytes |
|---|---:|
| Cranelift Mach-O object | 440 |
| Rust runtime archive | 7,151,624 |
| Linked spike executable | 409,104 |
| M0.1 `scatto` CLI release binary | 914,544 |

The runtime archive includes Rust std but only required members are dead
stripped by the linker. The 914,544-byte CLI does not yet link Cranelift, so it
is not a future compiler-size estimate.

## CLI startup

Raw samples: `raw/m0.2-cli-startup.csv`.

Twenty process launches used the release `scatto --version` binary. The first
launch was cold at 227.237 ms. Across the 19 subsequent launches, the median
was 2.761 ms and the maximum was 3.529 ms. The first launch is reported
separately and is not silently discarded.

`/usr/bin/time -l target/release/scatto --version` reported 1,966,080 bytes of
maximum resident set size. This is only the M0.1 CLI shell because Cranelift is
not linked into that binary yet.

## Reproduction

```sh
./scripts/cargo test -p scatto-conformance --test native_spike --locked -- --nocapture
```

The test emits one `native-spike` record with sizes and component timings.
Do not update this record from another host without recording its hardware,
OS, toolchain, flags and cache state.

## M2.5 B0/B1 compiler baseline

Recorded 2026-11-27 on the reference host. This is the first end-to-end
Scatto workload baseline after M2.4; it is not a cross-language release claim.

Environment:

| Field | Value |
|---|---|
| Host | macOS 27.3, Apple M4 Pro, 24 GiB |
| Target | `aarch64-apple-darwin` |
| Compiler | release `scatto`, Rust 1.97.1 |
| Linker | Apple clang 21.0.0 through system `cc` |
| Power | AC |
| Compiler/runtime distribution bytes | 15,159,152 |
| Samples | full profile: 20 warm samples where applicable; 100k check 3 |

Workloads:

| Case | Median wall | p95 | Notes |
|---|---:|---:|---|
| Startup (`--version`) | 7.741 ms | 7.788 ms | 20 samples |
| W0 check | 7.727 ms | 7.797 ms | 20 samples |
| W0 cold build | 108.591 ms | 118.899 ms | cache cleared, linker included |
| W0 warm cache build | 34.625 ms | 37.618 ms | verified executable-cache hit |
| W0 native run | 7.670 ms | 7.713 ms | 409,120-byte executable |
| W1 1k check | 7.689 ms | 12.360 ms | 20 samples |
| W1 1k cold build | 115.414 ms | 126.998 ms | linker included |
| W1 10k check | 22.464 ms | 25.717 ms | 20 samples |
| W1 10k cold build | 151.835 ms | 166.585 ms | linker included |
| W1 100k check | 169.829 ms | 170.036 ms | only 3 samples; p95 limited |
| W2 100-module no-op | 37.171 ms | 44.860 ms | executable-cache hit |
| W2 leaf edit | 125.027 ms | 133.564 ms | whole-package check |
| W2 public-layout edit | 73.245 ms | 83.774 ms | whole-package check |
| W3 generic check | 7.685 ms | 7.748 ms | 50 declarations |
| W3 generic run | 96.070 ms | 141.326 ms | build/cache plus execution |
| E2020 budget check | 7.846 ms | 13.707 ms | expected diagnostic |
| Rust hello compile | 83.181 ms | 474.489 ms | `rustc -O` |
| Go hello compile | 133.553 ms | 1,725.017 ms | Go cache warmup included; p95 is noisy |
| Rust hello run | 7.659 ms | 7.816 ms | equivalent scalar output |
| Go hello run | 7.677 ms | 7.780 ms | equivalent scalar output |

Observed budgets:

- startup is below the 30 ms stretch target;
- warm native rebuild/edit is below the 200 ms target on W2;
- 10k cold build is below the 2 s target;
- the scalar hello executable is 409,120 bytes, below 1 MiB;
- compiler plus runtime distribution is about 14.5 MiB, below the proposed
  base range after excluding the host Rust toolchain;
- the daemon-only 50 ms warm semantic check is not tested because no daemon
  exists;
- cache eviction/512 MiB enforcement and W1 100k build are not measured.

The complete raw report is
`raw/m2.5-baseline-full.json`; the reviewed copy is under
`baselines/aarch64-apple-darwin/full/`. Reproduce with:

```sh
./scripts/cargo build --release -p scatto-cli --bin scatto --locked
./scripts/cargo run -p scatto-bench --offline -- run \
  --profile full --scatto target/release/scatto \
  --output benches/raw/m2.5-baseline-full.json
./scripts/cargo run -p scatto-bench --offline -- report \
  --input benches/raw/m2.5-baseline-full.json --format markdown \
  --output benches/raw/m2.5-baseline-full.md
```

The harness builds `scatto-runtime` as a release static library through Cargo
with `--locked --offline --message-format=json`. It therefore uses the same
toolchain and target directory as the workspace and does not search for a
debug `getrandom` rlib. The initial runtime build is outside the measured
compiler intervals.

Peak RSS is the wrapped compiler process peak; linker child peaks are not
summed. All filesystem writes for the harness stay under the SSD workspace
except the platform temporary-file directory when the compiler itself needs it.

## M3.1 post-milestone quick smoke

Recorded 2026-11-27 from clean revision
`ded3f04cd1f554f6a6e03bb37c9ea1e50148f321`, after the managed heap and text
runtime landed. This is a regression smoke, not a replacement for the full
M2.5 baseline: the quick profile uses five samples except W1-100k (one).
All 20 cases reported `ok`.

| Case | Median wall | p95 | Notes |
|---|---:|---:|---|
| Startup | 6.731 ms | 11.995 ms | five samples |
| W0 cold build | 72.163 ms | 75.362 ms | cache cleared |
| W0 warm cache build | 24.975 ms | 25.558 ms | cache hit |
| W1 10k check | 30.215 ms | 31.139 ms | five samples |
| W1 10k cold build | 114.924 ms | 118.148 ms | linker included |
| W1 100k check | 207.213 ms | 207.213 ms | one sample; no p95 claim |
| W2 leaf edit | 80.271 ms | 86.275 ms | whole-package check |
| W2 interface edit | 79.571 ms | 85.916 ms | whole-package check |
| W3 generic run | 94.299 ms | 175.076 ms | build/cache plus execution |

Raw and generated evidence are `raw/m3.1-quick.json` and
`raw/m3.1-quick.md`. Release artifacts measured after the run are 8,149,296
bytes for the compiler and 7,165,632 bytes for the runtime archive.

## M3.2 post-milestone quick smoke

Recorded 2026-11-27 from `dcf489e-dirty`, after immutable Array/Map landed.
This is the same quick regression profile and is not a new B0/B1 baseline.
All 20 cases reported `ok`; raw and generated evidence are
`raw/m3.2-quick.json` and `raw/m3.2-quick.md`.

| Case | Median wall | p95 | Notes |
|---|---:|---:|---|
| Startup | 7.802 ms | 13.423 ms | five samples |
| W0 check | 8.001 ms | 13.522 ms | five samples |
| W0 cold build | 72.104 ms | 80.999 ms | cache cleared |
| W0 warm cache build | 22.769 ms | 27.895 ms | cache hit |
| W1 10k check | 28.332 ms | 30.307 ms | five samples |
| W1 10k cold build | 110.821 ms | 147.602 ms | linker included |
| W1 100k check | 196.840 ms | 196.840 ms | one sample; no p95 claim |
| W2 leaf edit | 82.703 ms | 86.397 ms | whole-package check |
| W2 interface edit | 88.573 ms | 93.275 ms | whole-package check |
| W3 generic run | 94.329 ms | 133.689 ms | build plus execution |

Release artifacts measured after the run are 8,196,672 bytes for the compiler
and 7,165,632 bytes for the runtime archive.

## M3.3 post-milestone quick smoke

Recorded 2026-11-27 from `cb4d203-dirty`, after closed effects and restricted
permission preflight landed. This is the same quick regression profile, not a
new B0/B1 baseline. All 20 cases reported `ok`; raw and generated evidence are
`raw/m3.3-quick.json` and `raw/m3.3-quick.md`.

| Case | Median wall | p95 | Notes |
|---|---:|---:|---|
| Startup | 7.788 ms | 7.882 ms | five samples |
| W0 check | 7.947 ms | 13.148 ms | five samples |
| W0 cold build | 82.390 ms | 84.170 ms | cache cleared |
| W0 warm cache build | 26.005 ms | 27.974 ms | cache hit |
| W1 10k check | 28.856 ms | 30.647 ms | five samples |
| W1 10k cold build | 111.939 ms | 115.129 ms | linker included |
| W1 100k check | 194.799 ms | 194.799 ms | one sample; no p95 claim |
| W2 leaf edit | 86.527 ms | 93.345 ms | whole-package check |
| W2 interface edit | 86.210 ms | 89.420 ms | whole-package check |
| W3 generic run | 96.894 ms | 179.957 ms | build plus execution |

Release artifacts measured after the run are 8,324,368 bytes for the compiler
and 7,165,632 bytes for the runtime archive.

## M3.5 W4 managed data/JSON baseline

Recorded 2026-11-28 from clean revision
`544bd958c35c77612c7539e01ab817111455a27d`, after the bounded JSON adapter
landed. This is the first W4 runtime baseline. It is not a cross-language
comparison and it does not claim reference-cycle coverage.

Environment:

| Field | Value |
|---|---|
| Host | macOS 27.3, Apple M4 Pro, 24 GiB |
| Target | `aarch64-apple-darwin` |
| Compiler | release `scatto`, Rust 1.97.1 |
| Linker | Apple clang 21.0.0 through system `cc` |
| Power | AC |
| Profile | full, 3 warmups and 20 samples per case |
| Compiler/runtime distribution bytes | 16,184,296 |

The generated source builds 256 records containing managed strings, exercises
persistent array reads and a managed string map, applies Unicode-aware
text length, and performs 16,384 JSON parse/field/stringify rounds. The
independent expected stdout is `33856\n5\n1146880\n`.

| Case | Median wall | p95 | Peak RSS | Notes |
|---|---:|---:|---:|---|
| `w4-data-run` | 28.429 ms | 30.390 ms | 9.0 MiB | build excluded; 491,984-byte executable |
| `w4-gc-stress-run` | 455.597 ms | 464.165 ms | 2.4 MiB | collection before every allocation; safety condition, not throughput |

All 40 measured executions exited 0, produced the expected stdout and matched
the same output hash. Raw and reviewed evidence:

- `raw/m3.5-w4-baseline-full.json`
- `raw/m3.5-w4-baseline-full.md`
- `baselines/aarch64-apple-darwin/full/m3.5-w4-baseline.json`
- `baselines/aarch64-apple-darwin/full/m3.5-w4-baseline.md`

Reproduce with:

```sh
./scripts/cargo build --release -p scatto-cli --bin scatto --locked
./scripts/cargo run -p scatto-bench --offline -- run --profile full \
  --scatto target/release/scatto \
  --case w4-data-run --case w4-gc-stress-run \
  --output benches/raw/m3.5-w4-baseline-full.json
./scripts/cargo run -p scatto-bench --offline -- report \
  --input benches/raw/m3.5-w4-baseline-full.json --format markdown \
  --output benches/raw/m3.5-w4-baseline-full.md
```

## M3.5 full B0/B1 baseline

Recorded 2026-11-28 from clean revision
`e399b550162e60833112591ee7c785769594281c`. The full profile reports all 22
cases `ok`; raw samples, host/toolchain identity, RSS and generated Markdown
are in `raw/m3.5-full-baseline.{json,md}` and the reviewed copies under
`baselines/aarch64-apple-darwin/full/`.

| Case | Median wall | p95 | Notes |
|---|---:|---:|---|
| Startup | 7.685 ms | 7.732 ms | 20 samples |
| W0 cold build | 56.231 ms | 60.906 ms | cache cleared |
| W0 warm build | 15.266 ms | 21.830 ms | 20 samples |
| W1 10k check | 22.700 ms | 22.786 ms | 20 samples |
| W1 10k build | 91.687 ms | 97.176 ms | linker included |
| W1 100k check | 165.473 ms | 172.734 ms | three samples |
| W2 leaf edit | 66.605 ms | 70.568 ms | whole-package check |
| W2 interface edit | 67.144 ms | 71.678 ms | whole-package check |
| W3 generic run | 96.772 ms | 102.290 ms | build plus execution |
| W4 data run | 28.972 ms | 30.240 ms | build excluded |
| W4 GC stress | 455.307 ms | 482.857 ms | safety condition, not throughput |
| Rust compile | 75.253 ms | 115.344 ms | ten samples |
| Go compile | 97.706 ms | 1417.783 ms | ten samples |

The Rust/Go fingerprints are now derived from logical source paths, not the
temporary run directory. A second clean full run matched all 22 cases when
compared. Its median delta was +0.10%, with a -4.27% to +24.06% range; the
warm-build case is the observed outlier. The historical M2.5 baseline matches
the 16 common Scatto cases; its four pre-fix Rust/Go keys remain intentionally
`incomparable` and the historical file is unchanged.

Comparison evidence:

- `raw/m3.5-self-compare.json`
- `raw/m3.5-vs-m2.5-compare.json`

Reproduce with:

```sh
./scripts/cargo build --release -p scatto-cli --bin scatto --locked
./scripts/cargo run -p scatto-bench --offline -- run --profile full \
  --scatto target/release/scatto \
  --output benches/raw/m3.5-full-baseline.json
./scripts/cargo run -p scatto-bench --offline -- report \
  --input benches/raw/m3.5-full-baseline.json --format markdown \
  --output benches/raw/m3.5-full-baseline.md
```

## P1 runnable queue benchmark

Recorded 2026-11-28 from `a40cc51` with the release test profile, three
warmup batches and 20 samples per case. This measures the runtime queue
primitives and public `task_await`, not compiler throughput or multicore
scaling.

| Case | N | Median wall ns/op | Median CPU ns/op | p95 wall ns/op |
|---|---:|---:|---:|---:|
| enqueue | 1 | 11 | 12 | 12 |
| dequeue | 1 | 2 | 3 | 3 |
| wake | 1 | 11 | 12 | 12 |
| enqueue | 1,000 | 2,370 | 2,500 | 3,704 |
| dequeue | 1,000 | 3,066 | 3,300 | 3,733 |
| wake | 1,000 | 2,304 | 2,400 | 2,500 |
| enqueue | 10,000 | 35,417 | 38,000 | 41,792 |
| dequeue | 10,000 | 28,709 | 30,000 | 32,458 |
| wake | 10,000 | 19,750 | 23,000 | 25,083 |
| ready task await | 1 | 83 | 84 | 85 |
| ready task await | 1,000 | 82,837 | 82,900 | 86,100 |
| ready task await | 10,000 | 831,500 | 832,000 | 874,709 |
| Pending/wake requeue | 1,000 | 164,716 | 164,900 | 167,845 |

The Pending/wake requeue case performs two polls per task and is an
overhead/correctness observation, not Q-B2. Q-B2 parked-wait CPU remains
blocked until a real scheduler park and external wake source exist. Queue
high-water reaches the configured task count; observed `VecDeque` storage is
32, 8,192 and 131,072 bytes for the 1, 1,000 and 10,000-task batches. Task
records, payloads and allocator overhead are excluded. The CSV poll column
records per-sample counts including batch iterations.

Reviewed summary:
`baselines/aarch64-apple-darwin/p1/p1-queue-bench.md`. Raw first and repeat runs:
`raw/p1-queue-bench.csv` and `raw/p1-queue-bench-repeat.csv`.

```sh
SCATTO_QUEUE_BENCH_OUTPUT="$PWD/benches/raw/p1-queue-bench.csv" \
  ./scripts/cargo test --release -p scatto-runtime --locked --offline \
  p1_queue_benchmarks -- --ignored --nocapture
```

## P1 async frame activation A/B

Recorded 2026-11-28 after activating ABI `0.14.0` full-frame payloads. Two
full-profile A/B pairs, with order reversed, ran W0 check/run and W1 10k
check/build with three warmups and 20 samples per case. Pooled medians stayed
within the provisional 10% regression gate: -0.70%, +1.33%, +3.43% and
+0.59% respectively. This is regression evidence, not a release or multicore
claim.

- summary: `raw/p1-frame-activation-full.md`
- candidate runs: `raw/p1-frame-activation-full*.json`
- prior `fe4ee75` runs: `raw/p1-frame-activation-prior-full*.json`
