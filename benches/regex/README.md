# Regular expression benchmark

Scatto `std.regex`, Rust `regex` 1.13.2 and Python `re` perform the same
match, first-match extraction and literal replacement on synthetic ASCII logs.
The redaction workload contains 128 session IDs. The no-match workload uses
the same number of records without session IDs. Each sample runs 24,000
iterations with the pattern already compiled and validates the full output
plus the accumulated lengths. Whole-process time includes startup, input,
compilation and preview output. Loop time excludes those steps.

Run from the checkout with release artifacts on the SSD:

```sh
./scripts/cargo build --release --locked --offline -p scatto-cli -p scatto-runtime
./scripts/cargo build --release --locked --offline \
  --manifest-path benches/regex/rust/Cargo.toml --target-dir target/regex-rust
python3 benches/regex/run.py \
  --scatto target/release/scatto --runtime target/release/libscatto_runtime.a \
  --rust target/regex-rust/release/scatto-regex-bench-rust \
  --scratch target/tmp --out target/tmp/regex-bench-raw.json
```

The runner warms each program once per workload and rotates sample order. The
Rust baseline uses the same engine, without Scatto's managed String and
replacement budget overhead. Python uses its own engine. This measures the
documented compatible subset, not differences in worst-case regex behavior.

## Results on 2026-12-06

Apple M4 Pro, macOS 27.3 arm64, Scatto ABI 0.44.0, Rust 1.97.1 and Python
3.14.7. Median time in milliseconds per 24,000 iterations, from nine
samples per workload:

| Workload | Scatto | Rust | Python |
|---|---:|---:|---:|
| Redact 128 session IDs | 209 | 164 | 312 |
| Scan logs without a match | 47 | 20.8 | 170 |

Every process produced the expected output and accumulated score.
[Raw samples](../raw/regex-cross-language-2026-12-06.json) include
whole-process time and input hashes.

## UTF-8 validation A/B on 2026-12-06

The same optimized Scatto compiler linked the baseline runtime from
`6c94788` and the candidate. The runner rotated both Scatto variants with Rust
and Python, using nine timed samples per workload. Every sample matched the
same expected preview and score.

| Loop ms per 24,000 iterations | Scatto before | Scatto after | Rust | Python |
|---|---:|---:|---:|---:|
| Redact 128 session IDs | 220 | 201 | 170.5 | 332.1 |
| Scan logs without a match | 52 | 35 | 22.7 | 182.8 |

This campaign used a Mac M4 Pro, macOS 27.3 arm64, Rust 1.97.1 and Python
3.14.7. The no-match loop was 33% shorter and the redaction loop was 9%
shorter. [Raw interleaved samples](../raw/regex-utf8-ab-2026-12-06.json)
include both runtime hashes, input hashes and whole-process timings.

Add `--baseline-runtime /path/to/baseline-runtime.a` to the command above to
repeat the comparison with an ABI-compatible baseline built in Release at
`6c94788`.

The separate sampling run used the same no-match fixture, with the loop
extended to 4,800,000 iterations to give macOS `sample` time to attach.
Each capture lasted three seconds with a one-millisecond sampling interval.
The benchmark runs above kept their original 24,000 iterations.

| Leaf stack samples on the main thread | Baseline | Candidate |
|---|---:|---:|
| Total | 2,507 | 2,512 |
| UTF-8 validator frames (Rust std and SIMD) | 1,011 | 323 |

The candidate's ASCII check is in the character-count frame. These counts
show where the sampler landed, and the wall timings above measure the gain.
