# P1 worker execution-budget microbenchmark

Recorded 2026-11-28 on the reference host. This measures the private
`ExecutionBudget`/`charge_work` path and the dispatch-time reset introduced by
ADR 0044. It does not measure compiler-generated checkpoints: no generated
backedge emits `Yield` yet.

Environment:

| Field | Value |
|---|---|
| Commit under test | `db176f1` |
| Host | macOS 27.3, Apple M4 Pro, arm64, 12 logical CPUs |
| Rust | `rustc 1.97.1 (8bab26f4f 2026-07-14)` |
| Cargo | `cargo 1.97.1 (c980f4866 2026-06-30)` |
| Build | release unit-test binary |
| Warmup | 3 quanta per sample |
| Sample count | 20 |
| Work units per sample | 128,000 (1,000 quanta of 128 units) |

Command:

```sh
./scripts/cargo test --release -p scatto-runtime \
  p1_worker_budget_charge_microbenchmark -- --ignored --nocapture
```

Three independent runs:

```text
samples=20 units_per_sample=128000 baseline_ns_per_unit=0.433 direct_ns_per_unit=1.468 runtime_ns_per_unit=4.609 overhead_ns_per_unit=4.176 runtime_units_per_second=216964230
samples=20 units_per_sample=128000 baseline_ns_per_unit=0.348 direct_ns_per_unit=1.182 runtime_ns_per_unit=3.788 overhead_ns_per_unit=3.440 runtime_units_per_second=263985563
samples=20 units_per_sample=128000 baseline_ns_per_unit=0.356 direct_ns_per_unit=1.206 runtime_ns_per_unit=3.865 overhead_ns_per_unit=3.508 runtime_units_per_second=258738488
```

Median of the three run medians:

| Measure | Value |
|---|---:|
| Baseline | 0.356 ns/unit |
| Direct budget arithmetic | 1.206 ns/unit |
| Runtime charge path | 3.865 ns/unit |
| Runtime overhead over baseline | 3.508 ns/unit |
| Runtime throughput | 258,738,488 units/s |

The runtime path uses a TLS fast-path ownership check and samples
`Instant::now()` only every 16 charged units. The baseline is an empty
arithmetic loop with `black_box`; it is not a scheduler or application
throughput claim.

## Existing C `Yield` benchmark rerun

The existing synthetic C ABI benchmark was rerun on the same commit to record
the dispatch-time budget reset:

```sh
./scripts/cargo test --release -p scatto-conformance --test native_mir \
  p1_yield_dispatch_microbenchmark -- --ignored --nocapture
```

Three independent runs produced these median-of-run medians:

| Yields | Median ns/task | p95 range across runs |
|---:|---:|---:|
| 0 | 96.50 | 98.70-364.80 |
| 1 | 146.80 | 146.60-152.20 |
| 2 | 188.30 | 193.10-912.90 |
| 4 | 278.40 | 293.00-1508.30 |

The earlier report in `p1-yield-dispatch-microbench.md` recorded
88.10/114.10/152.80/214.50 ns for 0/1/2/4 yields. The current medians are
therefore about 10-30% higher across this synthetic path, while p95 is noisy
and unsuitable for a fine-grained gate. The increase is recorded as a real
dispatch-cost observation; it is not hidden or converted into a fairness or
speedup claim. A dedicated low-noise rerun is required before setting a
release regression gate.
