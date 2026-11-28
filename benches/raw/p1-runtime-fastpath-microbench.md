# P1 managed-runtime fast-path microbenchmark

Date: 2026-11-28

## Environment

- Host: `Darwin arm64`, Apple M4 Pro, 12 logical CPUs, macOS 27.3.
- Toolchain: `rustc 1.97.1` (`8bab26f4f`, Homebrew).
- Cargo: `1.97.1` (`c980f4866`, Homebrew).
- Commit under test: `d005158`.
- Profile: Cargo `release`.
- Test executable SHA-256:
  `d900eff7179a87b77c0f268670773c6dbfa8f4467ac5677afb2e7f86befa867b`.
- Build/cache state: one warm release build, then three consecutive runs of
  the same executable.
- Clock: one warmup set of three samples discarded, then 20 measured samples.
- Fast-path operations: 100,000 per sample.
- Allocation operations: 10,000 per sample.

## Measured operations

- `baseline`: an `#[inline(never)]` function returning a black-boxed constant.
- `claim`: the managed-thread fast-path check after the owner was already
  claimed.
- `root_push_pop`: one non-empty root-frame push followed by its matching pop,
  including the managed-thread check.
- `object_access`: `scatto_rt_string_len` on a rooted five-byte managed String,
  including the heap lock and live-object validation.
- `allocation`: `scatto_rt_string_new` for that same five-byte value. The
  collection before and after each allocation sample is outside the timed
  interval; 10,000 objects stay below the collection threshold during the
  sample.

## Command

```sh
./scripts/cargo test --release -p scatto-runtime --lib \
  p1_runtime_fastpath_microbenchmark -- --ignored --nocapture
```

## Raw output

```text
samples=20 fast_ops_per_sample=100000 allocs_per_sample=10000 baseline_ns=0.333 claim_ns=2.261 root_push_pop_ns=7.164 object_access_ns=33.038 allocation_ns=29.233
samples=20 fast_ops_per_sample=100000 allocs_per_sample=10000 baseline_ns=0.329 claim_ns=2.252 root_push_pop_ns=7.062 object_access_ns=32.440 allocation_ns=28.404
samples=20 fast_ops_per_sample=100000 allocs_per_sample=10000 baseline_ns=0.332 claim_ns=2.252 root_push_pop_ns=7.161 object_access_ns=32.422 allocation_ns=28.825
```

## Median of run medians

| Operation | ns/op |
|---|---:|
| Baseline function | 0.332 |
| Managed-thread claim fast path | 2.252 |
| Root push plus pop | 7.161 |
| Managed String length | 32.440 |
| Managed String allocation | 28.825 |

## Interpretation

The already-claimed owner check costs about 2.25 ns/op on this host. A balanced
root frame costs about 7.16 ns, a validated managed String length about 32.44
ns, and a five-byte String allocation about 28.83 ns.

These are single-host release microbenchmarks with a synchronized test guard,
not application throughput, compiler latency, GC pause or multicore speedup
claims. The object-access row includes the process-global heap lock; it is not
an isolated claim cost. The allocation row excludes forced collection and does
not claim an allocator steady state under collection pressure.
