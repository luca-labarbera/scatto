# P3a work-stealing queue microbenchmark

Status: implementation evidence for the isolated queue core, not a T-P01 or
T-P03 result.

- Date: 2026-11-30
- Branch: `p3a/scheduler`
- Queue-core commit: `9e56f3d`
- Base: `1b027fe`
- Host: Apple M4 Pro, macOS 27.3, arm64
- Toolchain: rustc/cargo 1.97.1
- Profile: `--release`
- Samples: 23; first 3 discarded; median reported
- Each local/injector sample: 100,000 push/pop cycles
- Steal sample: 65,536 successful one-probe steals across 256 victims

Command:

```sh
SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache \
  ./scripts/cargo test -p scatto-runtime --release --lib \
  p3a_work_stealing_microbenchmark --locked -- --ignored --nocapture
```

Observed output:

```text
samples=23 cycles_per_sample=100000 local_push_pop_ns=9.393 injector_push_take_ns=10.784 steal_ns=20.734
```

The measurements exclude task-table state transitions, polling generated code,
GC rendezvous and timer/park behavior. They establish the relative cost of the
queue primitives only.
