# P3 worker-loop functional and benchmark smoke

Date: 2026-11-30

Base: `3be9e860f6221111fdd27841f101fbabf3085a70` (`main` after PR #4 merged)
Verified branch tip: `ee7b634` (`fix(p3): preserve capacity error semantics`)

Status: candidate evidence only. The real two-worker loop is compiled with
`cfg(test)`; production still creates one managed worker and uses the FIFO
reference queue. This is not an N>1 availability or scaling claim.

## Functional gate

Command:

```sh
cargo test -p scatto-runtime --lib --locked -- --test-threads=1
cargo test --workspace --all-targets --locked
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

Observed after rebase: 155 passed, 0 failed, 22 ignored.

The added functional cases cover:

- two different OS threads and two different managed worker IDs reaching a
  barrier concurrently;
- per-worker active-stack ownership and one poll per barrier task;
- a worker parked on `ParkGate` waking on a new admission;
- 100 deterministic enqueue/wake cycles with exactly one poll per task;
- monotonic timer park and resume;
- cooperative cancellation of a running task;
- a registered worker completing a real GC rendezvous while executing a task;
- TaskTable's direct unregister/transfer operation for a departing worker's
  local runnable handles (the OS thread guard does not yet invoke this path).
- reactor completion retained when runnable capacity is full;
- a GC request waking an idle worker parked on the scheduler gate despite a
  distant task timer.

## Release smoke

Host: Apple M4 Pro, 12 logical CPUs (8 performance, 4 efficiency), macOS
27.3, `aarch64-apple-darwin`, Rust 1.97.1, LLVM 22.1.8.

P-B0 command:

```sh
cargo test --release -p scatto-runtime --lib \
  task::tests::p3_worker_loop_dispatch_benchmark \
  --locked -- --ignored --exact --nocapture --test-threads=1
```

Observed:

```text
p-b0,n=1,tasks=1000,elapsed_ns=195750,ns_per_task=195
p-b0,n=1,tasks=10000,elapsed_ns=1969458,ns_per_task=196
p-b0,n=2,tasks=1000,elapsed_ns=216319083,ns_per_task=216319,polls=1000,main_polls=436,helper_polls=564
p-b0,n=2,tasks=10000,elapsed_ns=18175042,ns_per_task=1817,polls=10000,main_polls=4225,helper_polls=5775
```

The N=2/1000 row remains a large first-park/startup outlier. Both workers
participated and all 1,000 tasks were polled exactly once, but this single-run
smoke is not suitable for a performance conclusion.

P-B6 command:

```sh
cargo test --release -p scatto-runtime --lib \
  task::tests::p3_mixed_cpu_timer_cancellation_benchmark \
  --locked -- --ignored --exact --nocapture --test-threads=1
```

Observed:

```text
p-b6,n=2,timers=32,cpu_tasks=4,cpu_steps=200000,elapsed_ns=25046958,timer_p50_ns=25012333,timer_p95_ns=25023959,cancellation_ns=0,cancel_result=0,main_polls=2716,helper_polls=1321,cpu_polls=1566
```

In this run the cancellation request won before the target's first poll
(`cancel_result=0`); the zero latency is not a measurement of running-task
cancellation. The separate functional checkpoint test covers cancellation of
a running task.

`SCATTO_P3_BENCH_MAX=100000` enables the prepared 100k P-B0 case. These are
single-run smoke measurements. Full P-B evidence still needs the repository's
normal repeated-sample protocol, raw samples, CPU/RSS/thread counters, and a
dedicated stable host before any performance conclusion.
