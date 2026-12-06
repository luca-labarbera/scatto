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
