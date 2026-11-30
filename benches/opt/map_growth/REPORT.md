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
