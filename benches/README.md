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
