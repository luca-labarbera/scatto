# Proof-gated Map insert/growth: local A/B

## Result

On this workload, the candidate was substantially faster than the baseline:
the median paired improvement was **96.00% (25.04x)** across 10 alternating
baseline/candidate pairs. Median process wall time was 76.30 ms for baseline
and 3.03 ms for candidate. These figures apply only to this synthetic
workload; they do not establish general Scatto performance or Rust/Go parity.

The workload inserts 4,000 distinct integer keys, then looks up all 4,000 keys
and prints their summed values. The exact stdout was `19986\n` for Scatto,
Rust, and Go in all three warmup rounds and all 10 measured rounds. Its SHA-256
is `00985b423e191e6c3d53bc6caa531b9b7de006476812a18c3153057c90684603`. The
Scatto source SHA-256 is
`212d763d678a950ba0133cabe6140aad4034930028becf07bd6c1e3b19a59c8a`.

## Rust and Go reference run

I also ran equivalent insert/lookup loops using Rust's `std::collections::HashMap`
and Go's built-in `map[int]int`. Each implementation used its standard dynamic
growth behavior. This is an end-to-end executable comparison, including
process startup, with 3 warmup rounds and 10 measured rounds rotating order
across Scatto, Rust, and Go. Median process times were:

| Implementation | Median |
| --- | ---: |
| Scatto candidate | 2.68 ms |
| Rust | 2.32 ms |
| Go | 3.16 ms |

On this workload, Scatto was about 15% slower than Rust and about 15% faster
than Go by median process time. The raw samples vary, and this one small
integer-map workload does not support a general speed or parity claim. Raw
measurements, source and binary hashes, compiler versions, host, and sample
order are in [`benches/raw/opt-map-growth-cross-language.json`](../../raw/opt-map-growth-cross-language.json).

## Reproduction and evidence

- Baseline commit: `0604a2acadc2873d88c087b816bd078c98be3c31`.
- Candidate commit: `1e4d95cb2c79858be68251c81127d3f5ae184ec3`.
- Host: Apple M4 Pro, arm64, macOS 27.3, 24 GiB RAM.
- Toolchain: Homebrew Rust/Cargo 1.97.1, LLVM 22.1.8; Go 1.26.1; Apple clang 21.0.0.
- Both project binaries were built with `scatto build --release`, using separate
  `SCATTO_HOME` directories and the runtime archive built from the matching
  worktree. Candidate compilation set `SCATTO_OPT_MAP_UNIQUE=1`; baseline set
  it to `0`. The candidate runtime archive was checked with `nm` to confirm it
  exports `_scatto_rt_map_insert_unique` before linking.
- Timing uses process wall time (`perf_counter_ns`), including process startup.
  The Scatto A/B runner performed 3 warmup pairs, then 10 measured pairs in
  alternating baseline/candidate order.
- Scatto A/B raw measurements, commit IDs, host details, binary/source/output
  hashes, and sample order are in
  [`benches/raw/opt-map-growth-ab.json`](../../raw/opt-map-growth-ab.json).

Run the workload from the repository root with:

```sh
python3 benches/opt/map_growth/run.py \
  --baseline /path/to/baseline/dist/program \
  --candidate /path/to/candidate/dist/program \
  --baseline-commit 0604a2acadc2873d88c087b816bd078c98be3c31 \
  --candidate-commit 1e4d95cb2c79858be68251c81127d3f5ae184ec3 \
  --baseline-home /path/to/baseline/scatto-home \
  --candidate-home /path/to/candidate/scatto-home \
  --source benches/opt/map_growth/scatto/insert_distinct/src/main.sctt \
  --output benches/raw/opt-map-growth-ab.json
```

The cross-language run is reproducible with:

```sh
rustc -C opt-level=3 -C target-cpu=native benches/opt/map_growth/rust/main.rs \
  -o /tmp/map-growth-rust
GO111MODULE=off go build -trimpath -ldflags='-s -w' \
  -o /tmp/map-growth-go ./benches/opt/map_growth/go
python3 benches/opt/map_growth/compare_refs.py \
  --scatto benches/opt/map_growth/scatto/insert_distinct/dist/program \
  --rust /tmp/map-growth-rust \
  --go /tmp/map-growth-go \
  --scatto-commit 1e4d95cb2c79858be68251c81127d3f5ae184ec3 \
  --output benches/raw/opt-map-growth-cross-language.json
```

## Cardinality sweep and probe reuse

The proven-unique insert path used to probe the table once to determine whether
the key existed, then probe it again to find the vacant bucket. On growth it
also inserted the new entry into the freshly allocated table before clearing
and rebuilding that table. The follow-up reuses the vacancy returned by the
first probe and skips the redundant insertion before the growth rebuild. It
does not change live-object validation, ownership proofs, or GC rooting.

The targeted runtime checks passed: both unique-insert growth/pointer tests and
the unique-versus-immutable differential lookup test. No broader test suite was
rerun for this follow-up.

The same cardinality sweep compared main, the prior candidate runtime, the
updated runtime, Rust, and Go with 10 alternating samples and 3 warmups. Every
implementation produced identical output in all warmups and measured rounds.

| Workload | Original Scatto | Prior unique path | Probe reuse | Rust | Go |
| --- | ---: | ---: | ---: | ---: | ---: |
| 32 keys | 2.284 ms | 2.077 ms | 2.269 ms | 2.080 ms | 2.849 ms |
| 256 keys | 2.700 ms | 2.355 ms | 2.367 ms | 2.287 ms | 2.764 ms |
| 4,000 keys | 77.054 ms | 3.260 ms | 2.907 ms | 2.602 ms | 3.104 ms |
| 16,000 keys | 1,187.551 ms | 4.265 ms | 3.962 ms | 2.877 ms | 3.686 ms |
| 4,000 keys × 8 | 594.498 ms | n/a | 5.496 ms | 3.707 ms | 4.336 ms |

Against the prior unique path, the paired median improvement was 5.35% at
4,000 keys and 8.17% at 16,000 keys; 8 of 10 pairs favored the change at each
size. There was no measurable gain at 32 or 256 keys, where process startup
dominates. This is a modest signal from one host and workload, not a general
performance claim. Rust remained faster by about 12% at 4,000 keys and 38% at
16,000 keys. The separate 4,000 × 8 run also remained slower than Rust and Go.

The separate 4,000-entry, 8-round run amortizes process startup but does not
include the prior runtime in its samples; it is therefore not used to estimate
the probe change. The raw sweep files record exact sample order, output hashes,
and compiler/runtime archive hashes:

- [`benches/raw/opt-map-growth-sweep-change.json`](../../raw/opt-map-growth-sweep-change.json)
- [`benches/raw/opt-map-growth-sweep-current.json`](../../raw/opt-map-growth-sweep-current.json)

The cardinality runner is [`sweep.py`](sweep.py). Its output timings include
process startup for every sample.

## GC-epoch object-view cache

The runtime now keeps the most recently resolved managed payload in a
thread-local one-entry cache. Every lookup still claims the managed worker and
passes the safepoint. The entry is accepted only when both the payload address
and global GC epoch match; the collector increments that epoch after its
stop-the-world rendezvous and before sweeping. A runtime test verifies that a
second worker cannot reuse its cached view after another worker collects.

| Workload | Original Scatto | R2 without cache | R2 with cache | Rust | Go |
| --- | ---: | ---: | ---: | ---: | ---: |
| 4,000 keys | 77.678 ms | 3.306 ms | 2.852 ms | 2.623 ms | 3.083 ms |
| 16,000 keys | 1,213.813 ms | 4.274 ms | 3.662 ms | 3.128 ms | 3.732 ms |
| 4,000 keys × 8 | 594.378 ms | 5.321 ms | 4.409 ms | 3.378 ms | 4.290 ms |

This is a cache-isolated A/B between adjacent commits `4bcf97f` and `6956cc1`:
both builds use the same Scatto compiler binary (matching SHA-256), while the
runtime archive hash differs. Across 30 alternating samples, the cache
improved paired median wall time 12.75% at 4,000 keys, 13.69% at 16,000, and
15.83% at 4,000 × 8. The cache candidate was faster in 25/30, 26/30 and 30/30
paired samples respectively. It remained about 9% slower than Rust at 4,000
keys, 17% slower at 16,000 and 31% slower in the repeated workload. It was
faster than Go at 4,000 and 16,000 keys, and about 3% slower in the repeated
workload. These results are specific to this host and these integer-map loops.

The reproducible runner is [`object_view_cache_ab.py`](object_view_cache_ab.py).
It ran 3 warmups and 10 alternating samples for each size, checked exact
stdout on every execution and recorded binary/source hashes, host, toolchains
and raw order in
[`benches/raw/map-object-view-cache-ab.json`](../../raw/map-object-view-cache-ab.json).

## Reuse validated Map layout

The runtime used to call `map_layout` from `map_geometry` and then call it
again in the same `map.get`, `map.insert`, `map.insert_unique` and GC scan to
obtain offsets and key kind. These paths now compute the validated layout once
and pass it into geometry validation and the rest of the operation. Descriptor
checks and header geometry checks remain in place.

An A/B between the unmodified `cefde74` runtime and this change used the same
Scatto compiler binary and different runtime archive hashes, with 30 alternating
samples. Paired median gains were **9.26%** at 4,000 keys, **6.37%** at 16,000,
and **8.66%** at 4,000 × 8; the candidate won 25/30, 23/30 and 25/30 pairs.
The raw samples and artifact hashes are in
[`benches/raw/map-layout-cache-ab.json`](../../raw/map-layout-cache-ab.json).

## Map layout reuse

The map geometry and insert/get helpers previously recomputed
`map_layout(descriptor)` at several points in one operation. The candidate
computes the layout once and passes it to `map_geometry_with_layout`. There is
no ABI, descriptor or observable-behavior change. The A/B uses the same Scatto
compiler binary (matching SHA-256) and differs only in the runtime archive:
`abcd9c36...` for prior `cefde74` and `75da6175...` for the candidate working
tree that became commit `a80e135`. It ran 3 warmups and 20 alternating samples
per workload.

| Workload | Prior `cefde74` | Layout reuse | Rust | Go |
| --- | ---: | ---: | ---: | ---: |
| 4,000 keys | 3.196 ms | 2.750 ms | 2.506 ms | 2.953 ms |
| 16,000 keys | 3.863 ms | 3.336 ms | 2.939 ms | 3.597 ms |
| 4,000 keys × 8 | 4.704 ms | 4.367 ms | 3.176 ms | 4.073 ms |

Paired median improvement over the prior runtime was 9.91% at 4,000 keys,
9.94% at 16,000, and 4.35% at 4,000 × 8, with the candidate faster in 17/20,
18/20 and 14/20 pairs. Against Rust the candidate remained about 9.7% slower
at 4,000 keys, 13.5% slower at 16,000 and 37.5% slower in the repeated
workload. It was about 6.9% faster than Go at 4,000 keys, 7.3% faster at
16,000 and 7.2% slower at 4,000 × 8. Raw samples and hashes are in
[`benches/raw/map-layout-cache-ab.json`](../../raw/map-layout-cache-ab.json).
