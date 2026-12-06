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

## Batched lookups and ASCII counting on 2026-12-06

Apple M4 Pro, macOS 27.3 arm64, Rust 1.97.1 and Python 3.14.7.
Medians are in milliseconds per 24,000 iterations from 15 rotated samples
per workload. Both Scatto archives used the same compiler, build profile and
Cargo package selection. The baseline runtime came from `3d27109`.

| Workload | Scatto before | Scatto after | Rust | Python |
|---|---:|---:|---:|---:|
| Redact 128 session IDs | 196 | 190 | 165.7 | 317.7 |
| Scan logs without a match | 33 | 25 | 21.4 | 174.7 |

Every process matched the expected output and accumulated score.
No-match loop samples ranged from 32–47 ms before and 25–26 ms after.
The redaction ranges overlap. [Raw interleaved results](../raw/regex-managed-views-ab-2026-12-06.json)
include both runtime hashes, input hashes and whole-process timings.
To reproduce, build the baseline runtime from `3d27109` with
`./scripts/cargo build --locked --offline --release -p scatto-cli -p scatto-runtime`
and pass its archive to `--baseline-runtime`.

The profile used the same no-match fixture, with the loop extended to
4,800,000 iterations. macOS `sample` captured three seconds at
one-millisecond intervals from each build:

| Main thread leaf frames | Baseline | Updated |
|---|---:|---:|
| Total samples | 2,526 | 2,540 |
| Character count function | 507 | 99 |
| Literal search in the shared regex engine | 1,069 | 1,421 |

Literal search accounts for the largest share of the remaining samples.
The counts are samples, while the paired loop timings above measure elapsed time.

## Repeated misses on 2026-12-06

Apple M4 Pro, macOS 27.3 arm64, Rust 1.97.1 and Python 3.14.7.
Two campaigns used 15 rotated samples each, with 24,000 iterations per
sample and `f3be1d3` as the Scatto baseline. Background CPU load varied
between campaigns. The table gives median loop milliseconds.

| Workload and campaign | Scatto before | Scatto after | Rust | Python |
|---|---:|---:|---:|---:|
| Repeated miss, first | 39 | 28 | 32.7 | 267.4 |
| Repeated miss, repeat | 41 | 31 | 32.2 | 265.0 |
| Redaction, first | 302 | 293 | 254.5 | 508.2 |
| Redaction, repeat | 417 | 420 | 365.3 | 688.1 |

Outputs matched across the three languages in every sample. These campaigns
show a reproducible gain on the repeated miss and overlapping redaction
samples. Additional Scatto A/B tests use alternating distinct 8 KiB+
subjects that differ at the end. Median time stayed at 20 ms per 48,000
searches. When each record contains the literal prefix followed by an
invalid hex digit, the corresponding medians were 158 and 160 ms.

The no-match profile at 4,800,000 iterations had 1,272 literal-search
leaf samples out of 2,470 in the baseline. Byte comparison took 1,550
leaf samples out of 2,501 in the candidate. A fast case now proves the
miss using exact bytes from a previously validated subject.

Use the main command above with `--baseline-runtime` set to the Release
runtime built at `f3be1d3`. Use `python3 benches/regex/alternating.py`
with the same `--scatto`, `--runtime`, `--baseline-runtime`, `--scratch`
and `--out` flags for the alternating cases. Add `--near-miss` for the
literal-prefix case.
[Raw comparison and profiles](../raw/regex-confirmed-miss-ab-2026-12-06.json)
include both campaigns, the separate Scatto A/B samples and runtime hashes.

## Bounded literal substitutions on 2026-12-06

Two macOS Release campaigns on Apple M4 Pro each ran 15 rotated samples per
workload, with 24,000 iterations in each sample. Both Scatto binaries used the
same compiler, with the baseline runtime built at `2ee8e84`. The table gives
median loop times in milliseconds.

| Workload and campaign | Scatto before | Scatto after | Rust | Python |
|---|---:|---:|---:|---:|
| Redact 128 session IDs, first | 191 | 183 | 166.7 | 319.4 |
| Redact 128 session IDs, repeat | 189 | 182 | 165.2 | 314.9 |
| No match, first | 18 | 18 | 21.2 | 173.4 |
| No match, repeat | 18 | 18 | 21.0 | 171.9 |

Every sample matched the expected output and score. The redaction loop
includes match, first-match extraction, replacement and character count.
Scatto reduced its median by 3.7–4.2% and ran about 10% longer than Rust.
To reproduce, use the main command with `--samples 15` and
`--baseline-runtime` pointing to the Release archive built at `2ee8e84`.
[Raw measurements](../raw/regex-replacement-ab-2026-12-06.json) include both
campaigns, input and runtime hashes, and the profile summary.

The macOS sampling runs used the same redaction fixture, with the loop
extended to 960,000 iterations. Each capture sampled for three seconds at
one-millisecond intervals. The baseline had 262 `Regex::find_at` leaf samples
out of 2,563 main-thread samples. The updated capture had fewer than five
out of 2,013. The engine's forward and reverse searches still accounted for
roughly 45% of samples in both captures.

## Fixed-width substitutions on 2026-12-06

Apple M4 Pro, macOS 27.3 arm64, Rust 1.97.1 and Python 3.14.7. Two
Release campaigns compared `2de3e8d` with the updated runtime using the same
Scatto compiler, 15 rotated samples per workload and the original fixtures.
Times are median loop milliseconds per 24,000 iterations.

| Workload and campaign | Scatto before | Scatto after | Rust | Python |
|---|---:|---:|---:|---:|
| Redact 128 session IDs, first | 182 | 125 | 165.4 | 320.4 |
| Redact 128 session IDs, repeat | 183 | 125 | 166.2 | 324.1 |
| No match, first | 18 | 18 | 21.1 | 173.1 |
| No match, repeat | 18 | 18 | 21.1 | 173.3 |

Every sample matched the expected output and score. Use `--samples 15`
and `--baseline-runtime` with the Release archive built at `2de3e8d` to
repeat the main comparison.

Separate diagnostic runs used nine rotated samples. The first retains
replacement and the output character count inside the timed loop. The
second retains `is_match`, `find` and the count of the first match. Both
keep the same preview and adapt the score to the timed operations. The
third restores the full loop and uses `[0-9a-f]{11,13}` with ID length
rotating among 11, 12 and 13 digits.

| Redaction diagnostic | Scatto before | Scatto after | Rust | Python |
|---|---:|---:|---:|---:|
| Replacement and output count | 173 | 115 | 162.6 | 312.4 |
| Search and first-match count | 9 | 8 | 1.6 | 9.1 |
| Variable-width IDs, full loop | 185 | 183 | 166.6 | 327.5 |

The variable-width Scatto ranges overlap. The search-only row includes
Scatto's first-match String allocation while Rust counts a borrowed slice.
The baseline spent 451 of 2,452 main-thread leaf samples in the hybrid
engine's reverse search. The revised runtime had fewer than five reverse
samples out of 2,410, and the Rust reference had 524 out of 2,478. Each
capture ran for three seconds at one-millisecond intervals on the same
fixture, with the loop extended to 1,200,000 iterations separately from the
timed campaigns. [Raw timings and profile counts](../raw/regex-fixed-width-ab-2026-12-06.json)
include both runtime hashes, input hashes and verified scores.

A nine-sample confirmation with Scatto 0.2.0 compared the updated runtime
with `fd76b39`. Redaction took 125 ms after and 183 ms before, with Rust
at 166.6 ms and Python at 319.0 ms. Both Scatto builds took 18 ms on misses.

## Variable-width substitutions on 2026-12-06

Apple M4 Pro, macOS 27.3 arm64, Scatto 0.2.0 with runtime ABI 0.46.0,
Rust 1.97.1 and Python 3.14.7. The Release comparison used one Scatto
compiler and runtime archives built before and after the change, with
`65f4eec` as the baseline. Each series rotated 15 samples per
workload, with 24,000 iterations per sample. The redaction pattern was
`session=[0-9a-f]{11,13}` with ID widths of 11, 12 and 13 bytes. Every
sample matched the expected output and score.

| Workload | Scatto before | Scatto after | Rust | Python |
|---|---:|---:|---:|---:|
| Variable-width IDs, first series | 184 | 124 | 167.5 | 326.3 |
| Variable-width IDs, second series | 183 | 124 | 166.5 | 324.2 |
| Same logs, no match | 18 | 18 | 21.0 | 171.7 |

Median loop times are in milliseconds. The full loop measures match,
first-match extraction, replacement and character count. Additional
runs used nine rotated samples with the same compiler, build profile
and archive pair.

| Workload | Scatto before | Scatto after | Rust | Python |
|---|---:|---:|---:|---:|
| Variable-width replacement and output count | 173 | 115 | 164.5 | 317.5 |
| Variable-width redaction, one near miss in four records | 166 | 136 | 140.4 | 280.0 |
| Variable-width regex without a literal prefix | 357 | 353 | 337.1 | 1706.8 |
| Alternating near misses, two substitutions | 52 | 52 | 92.0 | 266.7 |
| Original fixed-width redaction | 125 | 126 | 165.6 | 319.1 |

The alternating near-miss subjects differ at the end so Scatto must search
both. The no-literal-prefix case uses `\b[0-9a-f]{11,13}\b`. The extra
fixtures use the same timed loop, except for the rows that time replacement
alone. The original fixed-width runner and fixture are unchanged.

macOS `sample` collected three seconds at one-millisecond intervals from
each build with the same variable-width fixture and the loop extended to
1,200,000 iterations. Reverse DFA search accounted for 437
of 2,473 main-thread leaf samples before and
8 of 2,428 after.
[Raw measurements](../raw/regex-variable-prefix-ab-2026-12-06.json) include
both runtime hashes, input hashes, scores and profile counts.

## ASCII whole-word substitutions on 2026-12-06

Apple M4 Pro, macOS 27.3 arm64, Scatto 0.2.0 with runtime ABI 0.46.0,
Rust 1.97.1 and Python 3.14.7. Both Scatto variants used the same compiler
and Release profile. The baseline runtime came from `184ae9b`. Two series
used 15 rotated samples per workload, with 24,000 iterations per sample.
The pattern `\b[0-9a-f]{11,13}\b` and the ASCII logs reproduce the
unprefixed case from the previous comparison. The timed loop includes
match, first-match extraction, replacement and character count.

| Workload | Scatto before | Scatto after | Rust | Python |
|---|---:|---:|---:|---:|
| Unprefixed redaction, first series | 430 | 173 | 413.1 | 2,082.8 |
| Unprefixed redaction, second series | 357 | 142 | 336.6 | 1,712.8 |
| Same pattern, no match | 18 | 19 | 874.9 | 4,982.7 |

Median loop times are in milliseconds. Additional runs used nine samples.
The second lexical class uses `\b[A-Z]{2,6}\b`. The Unicode fixture
places `é` before one ID in every four records to exercise full Unicode
word boundaries. Every sample matched the expected output and score.

| Workload | Scatto before | Scatto after | Rust | Python |
|---|---:|---:|---:|---:|
| Unprefixed replacement and output count | 346 | 131 | 336.6 | 1,698.4 |
| Uppercase word tokens | 303 | 138 | 279.6 | 1,422.5 |
| Unicode boundary fallback | 1,492 | 1,498 | 1,409.8 | 1,719.6 |
| Variable-width redaction with a prefix | 124 | 127 | 166.7 | 326.9 |
| Original fixed-width redaction | 125 | 125 | 166.1 | 320.2 |

The no-match case gives Scatto the same subject on each iteration, so it
can reuse the existing confirmed-miss cache. The fast path in ADR 0156
applies to substitutions with the documented ASCII word-class shape. The
Unicode case continues through the general engine.

The baseline spent 1,316 forward
and 322 reverse lazy-DFA leaf samples
out of 2,450 main-thread samples. The updated
runtime had 12 forward
and 5 reverse samples
out of 2,053. The separate profiles ran for
three seconds at one-millisecond intervals with the same fixture and
640,000 iterations. A bounded full DFA was also measured as an experiment.
[Raw measurements](../raw/regex-ascii-whole-word-ab-2026-12-06.json) include
platform, archive and Rust executable hashes, timings, scores and profile counts.

After the runtime moved to ABI 0.47.0, nine more samples with `df2fcac`
as the baseline measured 350 ms before and 136 ms after on the same redaction
fixture. Rust measured 333.5 ms and Python 1,727.3 ms.

## Whole-word substitutions with Unicode boundaries on 2026-12-06

Apple M4 Pro, macOS 27.3 arm64, Scatto 0.2.0 with runtime ABI 0.47.0,
Rust 1.97.1 and Python 3.14.7. Both Release builds used the same Scatto
compiler, with `adff018` as the baseline runtime. Two series used 15
rotated samples on the existing `\b[0-9a-f]{11,13}\b` fixture, with
`é` before one ID in every four records. The other workloads used nine
rotated samples. All samples verified the expected output and score.

| Workload | Scatto before | Scatto after | Rust | Python |
|---|---:|---:|---:|---:|
| Mixed UTF-8 redaction, first series | 1,495 | 165 | 1,421.9 | 1,757 |
| Mixed UTF-8 redaction, second series | 1,486 | 170 | 1,430.6 | 1,770.6 |
| Unicode-boundary replacement and output count | 1,462 | 148 | 1,435.2 | 1,713.8 |
| Unicode letters and punctuation on both sides | 2,935 | 305 | 2,810.1 | 2,263.5 |

Median loop times are in milliseconds per 24,000 iterations. The full loop
runs `is_match`, `find`, `replace_all` and character counts. The both-edges
fixture places letters, emoji or punctuation adjacent to the ID on both
sides. It uses characters for which the three engines agree on `\b` in
these positions. The runtime tests compare more Unicode boundary cases
against Rust, including combining marks and join controls.

| Workload | Scatto before | Scatto after | Rust | Python |
|---|---:|---:|---:|---:|
| Match and first-match count on mixed UTF-8 | 16 | 16 | 2.1 | 22.5 |
| Unprefixed ASCII redaction | 143 | 149 | 340.5 | 1,774.2 |
| Uppercase ASCII word tokens | 136 | 136 | 278.9 | 1,423.2 |
| Variable-width redaction with a prefix | 125 | 125 | 166.7 | 328 |
| Original fixed-width redaction | 124 | 125 | 164.7 | 317.7 |

The baseline profile recorded 932 bounded-backtracking and 404 Unicode
boundary leaf samples out of 2,439 main-thread samples. The updated
profile recorded fewer than five of each out of 2,452. Both captures
sampled for three seconds at one-millisecond intervals, with the original
fixture and 960,000 iterations. The scanner uses the engine's exact Unicode
word classification for candidates next to non-ASCII text at a Unicode
endpoint.

A focused Scatto A/B repeat on the unprefixed ASCII fixture measured 140 ms
before and 143 ms after, with 21 alternating samples per build. The
separate match and first-match operations on mixed UTF-8 stayed at 16 ms.
The speedup is in replacement for the documented word-class shape.
[Raw measurements](../raw/regex-unicode-boundary-ab-2026-12-06.json) include
platform, archive and Rust executable hashes, timings, scores and profile counts.
