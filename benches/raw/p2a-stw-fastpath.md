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

Final observation:

```text
samples=20 fast_ops_per_sample=100000 allocs_per_sample=10000 baseline_ns=0.337 claim_ns=2.295 root_push_pop_ns=7.143 object_access_ns=36.462 allocation_ns=32.579
```

P1 reference from `benches/raw/p1-runtime-fastpath-microbench.md`:

```text
baseline_ns=0.332 claim_ns=2.252 root_push_pop_ns=7.161 object_access_ns=32.422 allocation_ns=28.825
```

Interpretation: the TLS claim and root push/pop paths are unchanged within
noise. The allocation reference path is about 13% slower because it now
performs a safepoint check and GC-pressure atomics before the heap lock. This
is the P2 correctness reference, not a claim of N>1 speedup. Worker-local
allocation remains P6 work.

The P2 unit tests passed 100 consecutive serialized runs on this host.
