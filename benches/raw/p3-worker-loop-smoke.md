# P3 worker-loop functional and benchmark smoke

Date: 2026-11-30

Base: `2ca2263c35bf0cfce4bcbb5f585f0ce0fd9a6d8b` (`p3b/task-table`, after PR #4 CI passed)

Status: candidate evidence only. The real two-worker loop is compiled with
`cfg(test)`; production still creates one managed worker and uses the FIFO
reference queue. This is not an N>1 availability or scaling claim.

## Functional gate

Command:

```sh
cargo test -p scatto-runtime --lib --locked --offline -- --test-threads=1
```

Observed: 153 passed, 0 failed, 21 ignored.

The new functional cases cover:

- two different OS threads and two different managed worker IDs reaching a
  barrier concurrently;
- per-worker active-stack ownership and one poll per barrier task;
- a worker parked on `ParkGate` waking on a new admission;
- 100 deterministic enqueue/wake cycles with exactly one poll per task;
- monotonic timer park and resume;
- cooperative cancellation of a running task;
- a registered worker completing a real GC rendezvous while executing a task;
- transfer of a departing worker's local runnable handles to the injector.

## Release smoke

Host: Apple M4 Pro, 12 logical CPUs (8 performance, 4 efficiency), macOS
27.3, `aarch64-apple-darwin`, Rust 1.97.1, LLVM 22.1.8.

P-B0 command:

```sh
cargo test --release -p scatto-runtime --lib \
  task::tests::p3_worker_loop_dispatch_benchmark \
  --locked --offline -- --ignored --exact --nocapture --test-threads=1
```

Observed:

```text
p-b0,n=1,tasks=1000,elapsed_ns=178750,ns_per_task=178
p-b0,n=1,tasks=10000,elapsed_ns=1834000,ns_per_task=183
p-b0,n=2,tasks=1000,elapsed_ns=545833,ns_per_task=545,polls=1000,main_polls=896,helper_polls=104
p-b0,n=2,tasks=10000,elapsed_ns=17854292,ns_per_task=1785,polls=10000,main_polls=4149,helper_polls=5851
```

An immediately preceding run showed a `102086625 ns` N=2/1000 startup
outlier while N=2/10000 remained `129807458 ns`; the 1000-task row is highly
sensitive to first-park scheduling and is not suitable for a performance
conclusion from one sample.

P-B6 command:

```sh
cargo test --release -p scatto-runtime --lib \
  task::tests::p3_mixed_cpu_timer_cancellation_benchmark \
  --locked --offline -- --ignored --exact --nocapture --test-threads=1
```

Observed:

```text
p-b6,n=2,timers=32,cpu_tasks=4,cpu_steps=200000,elapsed_ns=127204833,timer_p50_ns=25009666,timer_p95_ns=25018958,cancellation_ns=7209,cancel_result=2,main_polls=2037,helper_polls=914,cpu_polls=1566
```

`SCATTO_P3_BENCH_MAX=100000` enables the prepared 100k P-B0 case. These are
single-run smoke measurements. Full P-B evidence still needs the repository's
normal repeated-sample protocol, raw samples, CPU/RSS/thread counters, and a
dedicated stable host before any performance conclusion.
