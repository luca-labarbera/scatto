# P3a work-stealing queue microbenchmark

Status: implementation evidence for the isolated queue core, not a T-P01 or
T-P03 result.

- Date: 2026-11-30
- Branch: `p3a/scheduler`
- Queue-core implementation already on main: `81c2612` (unchanged by this PR)
- Benchmark commit: `f54e277`
- Base: `529a433`
- Host: Apple M4 Pro, macOS 27.3, arm64
- Toolchain: Homebrew rustc/cargo 1.97.1
- Profile: `--release`
- Samples: 23; first 3 discarded; 20 raw measured samples reported
- Each local/injector sample: 100,000 push/pop cycles
- Steal sample: 65,536 successful one-probe steals across 256 victims

Command:

```sh
cargo test -p scatto-runtime --release --lib \
  p3a_work_stealing_microbenchmark --locked -- --ignored --nocapture
```

Observed output:

```text
sample=0 local_push_pop_ns=9.672 injector_push_take_ns=10.390 steal_ns=20.015
sample=1 local_push_pop_ns=9.363 injector_push_take_ns=10.856 steal_ns=20.203
sample=2 local_push_pop_ns=9.365 injector_push_take_ns=10.714 steal_ns=19.875
sample=3 local_push_pop_ns=9.548 injector_push_take_ns=10.730 steal_ns=19.764
sample=4 local_push_pop_ns=9.469 injector_push_take_ns=10.935 steal_ns=20.084
sample=5 local_push_pop_ns=9.514 injector_push_take_ns=10.760 steal_ns=20.299
sample=6 local_push_pop_ns=9.472 injector_push_take_ns=10.485 steal_ns=19.464
sample=7 local_push_pop_ns=9.156 injector_push_take_ns=10.462 steal_ns=19.334
sample=8 local_push_pop_ns=9.220 injector_push_take_ns=10.596 steal_ns=20.068
sample=9 local_push_pop_ns=9.216 injector_push_take_ns=10.519 steal_ns=19.770
sample=10 local_push_pop_ns=9.158 injector_push_take_ns=10.621 steal_ns=19.279
sample=11 local_push_pop_ns=9.198 injector_push_take_ns=10.482 steal_ns=20.082
sample=12 local_push_pop_ns=9.303 injector_push_take_ns=10.758 steal_ns=19.944
sample=13 local_push_pop_ns=9.441 injector_push_take_ns=10.701 steal_ns=20.146
sample=14 local_push_pop_ns=9.442 injector_push_take_ns=10.890 steal_ns=19.678
sample=15 local_push_pop_ns=9.196 injector_push_take_ns=10.465 steal_ns=19.431
sample=16 local_push_pop_ns=9.158 injector_push_take_ns=10.523 steal_ns=20.147
sample=17 local_push_pop_ns=9.238 injector_push_take_ns=10.970 steal_ns=19.622
sample=18 local_push_pop_ns=9.269 injector_push_take_ns=10.546 steal_ns=19.724
sample=19 local_push_pop_ns=9.198 injector_push_take_ns=10.461 steal_ns=20.019

Median across the 20 measured samples:
samples=23 cycles_per_sample=100000 local_push_pop_ns=9.303 injector_push_take_ns=10.621 steal_ns=19.944
```

The measurements exclude task-table state transitions, polling generated code,
GC rendezvous and timer/park behavior. They establish the relative cost of the
queue primitives only.
