# P1 yield dispatch microbenchmark

Recorded 2026-11-28 on the reference host. This measures the synthetic
single-worker C ABI path `task_new` + `task_await` with a poll that returns
`Yield` a fixed number of times before `Ready`. It does not measure a
compiler-generated resumable frame, scheduler fairness, or N greater than 1.

Environment:

| Field | Value |
|---|---|
| Commit under test | `ad5a7e755436da8d7c0739eae9d68668993441aa` |
| Host | macOS 27.3, Apple M4 Pro, arm64 |
| Rust | `rustc 1.97.1 (8bab26f4f 2026-07-14)` |
| Cargo | `cargo 1.97.1 (c980f4866 2026-06-30)` |
| Build | release test binary; runtime staticlib built with `rustc -O` |
| Warmup | 3 samples per mode |
| Sample count | 20 |
| Tasks per sample | 10,000 |

Command:

```sh
./scripts/cargo test --release -p scatto-conformance --test native_mir \
  p1_yield_dispatch_microbenchmark -- --ignored --nocapture
```

Observed output:

```text
yields=0 samples=20 tasks_per_sample=10000 median_ns=88.10 p95_ns=98.50
yields=1 samples=20 tasks_per_sample=10000 median_ns=114.10 p95_ns=128.70
yields=2 samples=20 tasks_per_sample=10000 median_ns=152.80 p95_ns=162.80
yields=4 samples=20 tasks_per_sample=10000 median_ns=214.50 p95_ns=228.80
test p1_yield_dispatch_microbenchmark ... ok
```

These are single-run reference-host observations. The test is ignored by
default so it does not add timing noise to the normal suite; a comparable
measurement must repeat the same command and build configuration.

## Rerun with the per-worker budget (`db176f1`)

The same command was run three times after ADR 0044 installed the dispatch
budget reset. The median-of-run medians were:

| Yields | Median ns/task | p95 range across runs |
|---:|---:|---:|
| 0 | 96.50 | 98.70-364.80 |
| 1 | 146.80 | 146.60-152.20 |
| 2 | 188.30 | 193.10-912.90 |
| 4 | 278.40 | 293.00-1508.30 |

This is a measured increase over the earlier single run, not a successful
fairness measurement. Raw per-run lines, the private charge benchmark and the
environment details are in `p1-worker-budget-microbench.md`. The p95 values were
noisy and must be recollected on an idle host before any release gate.
