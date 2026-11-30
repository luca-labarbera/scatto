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
| 4,000 keys | 77.057 ms | 3.444 ms | 2.887 ms | 2.630 ms | 3.086 ms |
| 16,000 keys | 1,186.469 ms | 4.140 ms | 3.680 ms | 3.100 ms | 3.521 ms |
| 4,000 keys × 8 | 591.791 ms | 5.532 ms | 4.690 ms | 3.548 ms | 4.395 ms |

This is a cache-isolated A/B between adjacent commits `4bcf97f` and `6956cc1`:
both builds use the same Scatto compiler binary (matching SHA-256), while the
runtime archive hash differs. Across 10 alternating samples per workload, the
cache improved paired median wall time 15.12% at 4,000 keys, 9.56% at 16,000,
and 15.22% at 4,000 × 8. The cache candidate was faster in 9/10, 9/10 and
10/10 paired samples respectively. It remained about 10% slower than Rust at
4,000 keys, 19% slower at 16,000 and 32% slower in the repeated workload. It
was about 6% faster than Go at 4,000 keys and slower at 16,000 and 4,000 × 8.
These results are specific to this host and these integer-map loops.

The reproducible runner is [`object_view_cache_ab.py`](object_view_cache_ab.py).
It ran 3 warmups and 10 alternating samples for each size, checked exact
stdout on every execution and recorded binary/source hashes, host, toolchains
and raw order in
[`benches/raw/map-object-view-cache-ab.json`](../../raw/map-object-view-cache-ab.json).

## Map layout reuse

The runtime used to call `map_layout` from `map_geometry` and then call it
again in the same `map.get`, `map.insert`, `map.insert_unique` and GC scan to
obtain offsets and key kind. These paths now compute the validated layout once
and pass it into geometry validation and the rest of the operation. Descriptor
checks and header geometry checks remain in place; there is no ABI or
observable-behavior change. The A/B uses the same Scatto compiler binary and
different runtime archive hashes, with 30 alternating samples.

| Workload | Prior layout | Reused layout | Rust | Go |
| --- | ---: | ---: | ---: | ---: |
| 4,000 keys | 3.207 ms | 2.835 ms | 2.511 ms | 3.098 ms |
| 16,000 keys | 4.161 ms | 3.484 ms | 2.855 ms | 3.546 ms |
| 4,000 keys × 8 | 5.344 ms | 4.595 ms | 3.311 ms | 4.231 ms |

Paired median improvement was 10.67% at 4,000 keys, 16.17% at 16,000, and
13.38% at 4,000 × 8, with the candidate faster in 27/30, 28/30 and 30/30
pairs. Rust remained faster by about 13% at 4,000 keys, 22% at 16,000 and
39% in the repeated workload. Raw samples and hashes are in
[`benches/raw/map-layout-cache-ab.json`](../../raw/map-layout-cache-ab.json).

## Bulk-copy Map growth

On a geometric resize, all existing entries share one descriptor, entry
offset, and stride. The runtime now copies the occupied entry region in one
checked byte transfer, then appends the new entry and rebuilds the hash table.
It checks the source length against derived entry capacity, checked-multiplies
the occupied byte count, and verifies both ranges end before the respective
hash table. The source remains rooted across allocation; the collector is
non-moving. The bulk copy preserves managed key handles and entry padding for
the descriptor-guided scan.

The A/B compared the runtime with layout reuse against the same candidate plus
bulk growth copy, using an identical Scatto compiler binary and different
runtime archive hashes. Across 30 alternating samples, paired median process
time improved 7.22% at 4,000 keys, 7.45% at 16,000 keys, and 5.19% at 4,000 × 8.
The bulk-copy candidate won 22/30, 24/30 and 24/30 pairs respectively.

| Workload | Layout-only runtime | Bulk-copy runtime | Rust | Go |
| --- | ---: | ---: | ---: | ---: |
| 4,000 keys | 3.550 ms | 3.279 ms | 2.978 ms | 3.584 ms |
| 16,000 keys | 4.468 ms | 4.005 ms | 3.548 ms | 4.057 ms |
| 4,000 keys × 8 | 5.534 ms | 5.337 ms | 4.260 ms | 5.222 ms |

The GC-stress regression grows a String-key Map beyond two capacity boundaries
and verifies every key and value after a collection. Raw samples and artifact
hashes are in
[`benches/raw/map-growth-bulk-copy-ab.json`](../../raw/map-growth-bulk-copy-ab.json).

## Power-of-two Capacity

When `entry_stride` is a power of two, the runtime checks divisibility with a
bit mask and derives capacity with a shift. Other valid strides retain the
checked remainder/division path. Unit coverage exercises stride 32 and the
non-power-of-two stride 24.

Against the same bulk-copy runtime without this specialization, a 20-sample
alternating A/B improved paired median wall time 8.98% at 4,000 keys, 7.28% at
16,000 keys, and 7.98% at 4,000 × 8. The candidate won 17/20, 14/20 and 16/20
pairs respectively. Raw data is in
[`benches/raw/map-capacity-power-two-ab.json`](../../raw/map-capacity-power-two-ab.json).

## Combined R2 Runtime Follow-up

The final candidate combines layout reuse, bulk growth copy, and the
power-of-two capacity path. Against layout reuse alone, a 20-sample alternating
A/B improved paired median wall time 8.53% at 4,000 keys, 7.95% at 16,000,
and 8.28% at 4,000 × 8. The candidate won 15/20, 14/20 and 18/20 pairs.

| Workload | Layout-only runtime | Combined runtime | Rust | Go |
| --- | ---: | ---: | ---: | ---: |
| 4,000 keys | 3.859 ms | 3.449 ms | 3.255 ms | 3.687 ms |
| 16,000 keys | 4.580 ms | 4.254 ms | 3.655 ms | 4.580 ms |
| 4,000 keys × 8 | 5.546 ms | 5.108 ms | 4.031 ms | 5.213 ms |

The combined candidate remained about 6% slower than Rust at 4,000 keys, 16%
slower at 16,000 and 27% slower in the repeated workload. Raw samples are in
[`benches/raw/map-growth-final-ab.json`](../../raw/map-growth-final-ab.json).
