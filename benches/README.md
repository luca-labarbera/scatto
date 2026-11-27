# Benchmark record

These measurements are implementation evidence, not release claims.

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
| Startup (`--version`) | 7.701 ms | 7.933 ms | 20 samples |
| W0 check | 7.831 ms | 13.239 ms | 20 samples |
| W0 cold build | 73.907 ms | 78.064 ms | cache cleared, linker included |
| W0 warm cache build | 21.835 ms | 29.400 ms | verified executable-cache hit |
| W0 native run | 7.725 ms | 7.825 ms | 409,120-byte executable |
| W1 1k check | 7.741 ms | 12.251 ms | 20 samples |
| W1 10k check | 28.278 ms | 30.812 ms | 20 samples |
| W1 10k cold build | 109.092 ms | 116.326 ms | linker included |
| W1 100k check | 193.343 ms | 193.552 ms | only 3 samples; p95 limited |
| W2 100-module no-op | 28.618 ms | 30.329 ms | executable-cache hit |
| W2 leaf edit | 79.517 ms | 85.636 ms | whole-package check |
| W2 public-layout edit | 82.772 ms | 86.816 ms | whole-package check |
| W3 generic check | 7.691 ms | 8.042 ms | 50 declarations |
| W3 generic run | 107.951 ms | 190.234 ms | build/cache plus execution |
| E2020 budget check | 7.757 ms | 13.348 ms | expected diagnostic |
| Rust hello compile | 102.678 ms | 139.287 ms | `rustc -O` |
| Go hello compile | 125.321 ms | 1,896.058 ms | Go cache warmup included; p95 is noisy |
| Rust hello run | 7.688 ms | 7.752 ms | equivalent scalar output |
| Go hello run | 7.714 ms | 7.795 ms | equivalent scalar output |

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

Peak RSS is the wrapped compiler process peak; linker child peaks are not
summed. All filesystem writes for the harness stay under the SSD workspace
except the platform temporary-file directory when the compiler itself needs it.
