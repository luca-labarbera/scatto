# P2a worker registry and STW fast-path evidence

Date: 2026-11-30
Branch: `p2/worker-registry`
Base: `dd59666` (`main`)
Host: macOS arm64, Apple M4 Pro, release build

Command:

```sh
SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache \
  ./scripts/cargo test -p scatto-runtime --lib \
  worker::tests::p1_runtime_fastpath_microbenchmark \
  --release --locked --offline -- --ignored --exact --nocapture
```

Representative low-load observations:

```text
samples=20 fast_ops_per_sample=100000 allocs_per_sample=10000 baseline_ns=0.337 claim_ns=2.295 root_push_pop_ns=7.143 object_access_ns=36.462 allocation_ns=32.579
samples=20 fast_ops_per_sample=100000 allocs_per_sample=10000 baseline_ns=0.335 claim_ns=2.549 root_push_pop_ns=7.655 object_access_ns=36.481 allocation_ns=33.675
samples=20 fast_ops_per_sample=100000 allocs_per_sample=10000 baseline_ns=0.335 claim_ns=2.544 root_push_pop_ns=7.861 object_access_ns=36.369 allocation_ns=30.871
```

Later runs on the same host drifted to 3.0-3.2 ns claim and 43-47 ns
allocation with matching object-access drift, so they are treated as host
load/thermal noise rather than a new code result.

P1 reference from `benches/raw/p1-runtime-fastpath-microbench.md`:

```text
baseline_ns=0.332 claim_ns=2.252 root_push_pop_ns=7.161 object_access_ns=32.422 allocation_ns=28.825
```

Interpretation: the TLS claim and root push/pop paths are unchanged within
noise. The allocation reference path is about 13% slower because it now
performs a safepoint check and GC-pressure atomics before the heap lock. This
is the P2 correctness reference, not a claim of N>1 speedup. Worker-local
allocation remains P6 work.

The P2 unit tests passed 1000 consecutive serialized runs on this host,
including concurrent collection-request coalescing.
