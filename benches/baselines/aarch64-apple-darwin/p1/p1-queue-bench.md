# P1 runnable queue benchmark

Recorded 2026-11-28 from `5e2099c`. This is a single-worker reference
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

| Case | N | Median wall ns/op | Median CPU ns/op | p95 wall ns/op | Ops/s | Polls/sample (expected) | High-water | Queue bytes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| enqueue | 1 | 11 | 12 | 12 | 90,909,091 | 0 | 1 | 32 |
| dequeue | 1 | 3 | 3 | 3 | 333,333,333 | 0 | 1 | 32 |
| wake | 1 | 11 | 12 | 13 | 90,909,091 | 0 | 1 | 32 |
| enqueue | 1,000 | 2,508 | 2,600 | 2,983 | 398,724,083 | 0 | 1,000 | 8,192 |
| dequeue | 1,000 | 3,033 | 3,100 | 3,400 | 329,706,561 | 0 | 1,000 | 8,192 |
| wake | 1,000 | 2,450 | 2,600 | 3,358 | 408,163,265 | 0 | 1,000 | 8,192 |
| enqueue | 10,000 | 36,833 | 40,000 | 43,917 | 271,495,670 | 0 | 10,000 | 131,072 |
| dequeue | 10,000 | 30,333 | 32,000 | 34,916 | 329,673,952 | 0 | 10,000 | 131,072 |
| wake | 10,000 | 24,334 | 27,000 | 29,042 | 410,947,645 | 0 | 10,000 | 131,072 |
| ready task await | 1 | 84 | 85 | 87 | 11,904,762 | 1,000 | - | - |
| ready task await | 1,000 | 87,350 | 87,100 | 90,254 | 11,448,197 | 10,000 | - | - |
| ready task await | 10,000 | 875,542 | 877,000 | 913,625 | 11,421,497 | 10,000 | - | - |
| Pending/wake requeue | 1,000 | 168,345 | 168,500 | 177,095 | 5,940,182 tasks/s | 20,000 | - | - |

The queue storage column is the observed `VecDeque` capacity multiplied by the
eight-byte handle size. It excludes task records, boxed slots, payloads and
allocator overhead. The pending/requeue case makes two polls per task and its
median CPU/wall ratio is near one because the wake is published during the
first poll. That is expected for the immediate-requeue workload and is not
evidence of Q-B2 CPU idleness.

The raw CSV poll column is under correction: ready and pending cases record
per-task polls instead of per-sample polls. Until the harness is regenerated,
derive the expected count from `iterations_per_sample * N` (twice for pending).
Do not use the raw poll column as a gate.

## Repeatability

A second run with the same binary and 20 samples is retained as
`benches/raw/p1-queue-bench-repeat.csv`. Ready-task medians moved by at most
2.0% and the Pending case moved by 2.6%. The 1,000-task enqueue median moved
by 9.0%, the 10,000-task enqueue by 19.9%, and the 10,000-task wake by 7.7%.
Those sub-40-microsecond medians are reported as single-host reference
measurements, not stable throughput claims.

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
