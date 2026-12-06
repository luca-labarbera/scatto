# HTML extraction benchmark

This benchmark runs the same extraction workload with Scatto `std.html`,
the Rust `scatto-html` snapshot API used by that binding, and Python Beautiful
Soup 4 (`html.parser`). It reads one saved HTML file, selects
`article.is-latest-news h3 a[href]` in document order, and emits each `href` and
text value. Every timed program parses the same input 20 times and outputs the
last extraction; exact ordered output is checked before and during samples.
There is no network access in the benchmark. Python requirements are pinned in
[`python/requirements.txt`](python/requirements.txt); the selected parser is the
Python standard-library `html.parser`.

Scatto and Rust share `scatto-html` and its snapshot data path, so their
comparison measures the cost of the Scatto binding and runtime. Python uses
a different parser. Timings are emitted both from
inside the loop and around the fresh process so loop cost can be separated from
startup, file access and output handling.

## Run

Install the pinned Python dependencies into the chosen Python environment:

```sh
python3 -m pip install -r benches/html-extract/python/requirements.txt
```

Set `ANSA_HTML` to the path of a saved UTF-8 page. Use the pinned Python
packages in `python/requirements.txt` and build Scatto and Rust from the SSD checkout.

```sh
./scripts/cargo build --release --locked -p scatto-cli -p scatto-runtime
./scripts/cargo build --release --locked --offline \
  --manifest-path benches/html-extract/rust/Cargo.toml \
  --target-dir benches/html-extract/.build/rust-target
python3 benches/html-extract/run.py \
  --scatto target/release/scatto \
  --runtime target/release/libscatto_runtime.a \
  --rust benches/html-extract/.build/rust-target/release/html-extract-bench \
  --input "$ANSA_HTML" \
  --samples 9 --warmups 2 \
  --out benches/html-extract/.build/html-extract-raw.json \
  --scratch benches/html-extract/.build
```

## Results on 2026-12-06

Median milliseconds per page over nine samples, each with 20 iterations.
Apple M4 Pro, macOS 27.3 arm64, Scatto ABI 0.44.0, Rust 1.97.1 and Python
3.14.7 with Beautiful Soup 4.14.2.

| Timer | Scatto | Rust | Python |
|---|---:|---:|---:|
| Parse, select and extract | 5.85 | 5.59 | 62.01 |
| Whole process, divided by 20 | 6.09 | 5.82 | 67.79 |

Each timed process produced the same eight title and URL pairs.
[Raw samples](../raw/html-extract-cross-language-2026-12-06.json) include
the input and output hashes and the exact samples.
