# P1 checkpoint deadline microbenchmark

Date: 2026-11-28

## Environment

- Host: `Darwin arm64`, Apple M4 Pro, 12 logical CPUs.
- Toolchain: `rustc 1.97.1` (`8bab26f4f`, Homebrew), LLVM `22.1.8`.
- Cargo: `1.97.1` (`c980f4866`, Homebrew).
- Repository base before the implementation commit:
  `d6764127fc38e0cd92ed0b8bbfdd047a19f79a54`.
- Test executable SHA-256:
  `dc27070915bf7127e38b1ce8235a33a564c7adf85c3533538a350284f6d19524`.
- Profile: Cargo `release`.
- Clock: one warmup set of three samples discarded, then 20 measured samples.
- Unit: one full `scatto_rt_task_checkpoint` call, including the task-table
  lock, GC-epoch observation, cancellation/deadline check and one budget unit.
- Each sample executes 1,000 dispatches of 128 checkpoints, for 128,000
  checkpoints per sample.
- A deadline case arms an absolute `Instant` 60 seconds in the future, so no
  deadline fires during the run. The control case has no deadline armed.

## Command

```sh
cargo test -p scatto-runtime --release --lib \
  p1_checkpoint_deadline_microbenchmark -- --ignored --nocapture
```

## Raw output

```text
samples=20 checkpoints_per_sample=128000 without_deadline_ns=16.016 with_deadline_ns=25.497 overhead_ns=9.481 ratio=1.592
```

## Interpretation

The no-deadline hot path is the control for ordinary generated loop
checkpoints. Arming a deadline adds one `Instant::now` sample per checkpoint
and measured about 9.5 ns of overhead on this host. This is a single-host
microbenchmark, not a multicore speedup, a deadline-latency guarantee, or a
compiler-throughput result. The driver still sleeps cooperatively in N=1; it
does not claim scheduler parking or N>1 behavior.
