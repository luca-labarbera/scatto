# P1 runnable queue benchmark

Recorded 2026-11-28 from `8515a19-dirty`. This is a single-worker reference
measurement for Q-B1 and Q-B3, not a multicore speedup claim. Q-B2 parked-wait
CPU is blocked until a real scheduler park and external wake source exist.

## Environment

| Field | Value |
|---|---|
| Host | macOS 27.3, Apple M4 Pro, arm64, 12 logical CPUs, 24 GiB |
| Power | AC |
| Toolchain | Rust/Cargo 1.97.1 |
| Profile | release test profile |
| Warmups | 3 independent batches per sample |
| Samples | 20 |
| Queue | bounded FIFO `VecDeque<i64>`, one managed thread |

Because `Instant` is not precise enough for a single operation at this scale,
each sample contains independent batches and reports latency per operation.
The batch count is 1,000 at N=1, 10 at N=1,000 and 1 at N=10,000. Task and
queue setup is outside the timed region.

## Results

| Case | N | Median wall ns/op | Median CPU ns/op | p95 wall ns/op | Ops/s | Polls/sample | High-water | Queue bytes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| enqueue | 1 | 11 | 12 | 12 | 90,909,091 | 0 | 1 | 32 |
| dequeue | 1 | 2 | 3 | 3 | 500,000,000 | 0 | 1 | 32 |
| wake | 1 | 11 | 12 | 12 | 90,909,091 | 0 | 1 | 32 |
| enqueue | 1,000 | 2,370 | 2,500 | 3,704 | 421,940,928 | 0 | 1,000 | 8,192 |
| dequeue | 1,000 | 3,066 | 3,300 | 3,733 | 326,157,860 | 0 | 1,000 | 8,192 |
| wake | 1,000 | 2,304 | 2,400 | 2,500 | 434,027,778 | 0 | 1,000 | 8,192 |
| enqueue | 10,000 | 35,417 | 38,000 | 41,792 | 282,350,284 | 0 | 10,000 | 131,072 |
| dequeue | 10,000 | 28,709 | 30,000 | 32,458 | 348,322,826 | 0 | 10,000 | 131,072 |
| wake | 10,000 | 19,750 | 23,000 | 25,083 | 506,329,114 | 0 | 10,000 | 131,072 |
| ready task await | 1 | 83 | 84 | 85 | 12,048,193 | 1,000 | - | - |
| ready task await | 1,000 | 82,837 | 82,900 | 86,100 | 12,071,900 | 10,000 | - | - |
| ready task await | 10,000 | 831,500 | 832,000 | 874,709 | 12,026,458 | 10,000 | - | - |
| Pending/wake requeue | 1,000 | 164,716 | 164,900 | 167,845 | 6,071,056 tasks/s | 20,000 | - | - |

The queue storage column is the observed `VecDeque` capacity multiplied by the
eight-byte handle size. It excludes task records, boxed slots, payloads and
allocator overhead. The pending/requeue case makes two polls per task and its
median CPU/wall ratio is near one because the wake is published during the
first poll. That is expected for the immediate-requeue workload and is not
evidence of Q-B2 CPU idleness.

The poll column now records polls per sample, including batch iterations. The
pending/requeue case therefore records 20,000 polls for 1,000 tasks at 10
iterations per sample.

## Repeatability

A second run with the same binary and 20 samples is retained as
`benches/raw/p1-queue-bench-repeat.csv`. Ready-task medians moved by at most
5.0% and the pending/requeue case by 0.3%. Queue primitives were noisier:
the 10,000-task enqueue moved by 18.0% and wake by 28.3%. Those sub-40-
microsecond medians are reported as single-host reference measurements, not
stable throughput claims.

## Evidence

- Reviewed CSV:
  `benches/baselines/aarch64-apple-darwin/p1/p1-queue-bench.csv`
- Raw first run: `benches/raw/p1-queue-bench.csv`
- Raw repeat: `benches/raw/p1-queue-bench-repeat.csv`

Reproduce from the repository root:

```sh
SCATTO_QUEUE_BENCH_OUTPUT="$PWD/benches/raw/p1-queue-bench.csv" \
  ./scripts/cargo test --release -p scatto-runtime --locked --offline \
  p1_queue_benchmarks -- --ignored --nocapture
```
