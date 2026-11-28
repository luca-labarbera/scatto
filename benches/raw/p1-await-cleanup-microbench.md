# P1 await ownership cleanup microbenchmark

Date: 2026-11-28

## Environment

- Host: `Darwin arm64`, Apple M4 Pro, 12 logical CPUs.
- OS: macOS 27.3.
- Toolchain: `rustc 1.97.1` (`8bab26f4f`, Homebrew), LLVM `22.1.8`.
- Cargo: `1.97.1` (`c980f4866`, Homebrew).
- Repository base before the benchmark addition:
  `f8f6f1ae91fa017d247c9c3a1d1cd49587c3c2fe`.
- Test executable SHA-256:
  `08fb6b41cefccc2d0071ff1a093c354809db1a19178fb28e76e159bbe6089845`.
- Profile: Cargo `release`.
- Clock: three warmup samples discarded, then 20 measured samples.
- Fixture: an acyclic `await_destination` chain built before timing.
- Unit: removal of the complete owned chain, including queue and timer
  bookkeeping and record deallocation. Fixture construction is excluded.

## Command

```sh
cargo test -p scatto-runtime --release --lib \
  p1_await_cleanup_microbenchmark -- --ignored --nocapture
```

## Raw output

```text
depth=1 samples=20 median_remove_ns=42.0 median_ns_per_task=42.0
depth=64 samples=20 median_remove_ns=1000.0 median_ns_per_task=15.6
depth=512 samples=20 median_remove_ns=8000.0 median_ns_per_task=15.6
depth=8192 samples=20 median_remove_ns=134834.0 median_ns_per_task=16.5
```

## Interpretation

Removal remains linear and iterative through depth 8,192. The marginal cost is
about 15.6-16.5 ns per owned task on this host, while the single-record case is
42 ns. This is a correctness and stack-safety measurement for cancellation and
pre-resume failure cleanup, not a normal poll-path throughput result, a
multicore scaling claim or an admission-policy measurement.
