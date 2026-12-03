# HTTP crawl + SQLite comparison

This benchmark runs a complete sequential crawl against an ephemeral local
HTTPS fixture. Each JSON response links to the next page. All four programs
parse each page, insert it into a fresh SQLite database, and verify row count
and ID checksum. All implementations use SQLite 3.54.1 and keep one database
connection open for the crawl. They collect at most 16 decoded pages, then
reuse a prepared insert in one short transaction and commit before fetching
the next batch. A final partial batch is committed before verification. No
write transaction or prepared statement crosses an HTTP await.

The `close` profile (the default) sends `Connection: close` and closes every
HTTP connection, preserving the original fixture's transport behavior. The
`keep-alive` profile allows one idle connection per host for up to 15 seconds;
the fixture serves multiple HTTP/1.1 requests on one TLS socket. The report
includes the fixture's accepted TCP connection count per sample, so reuse can
be checked directly.

This crawler benchmark uses buffered `session_get`. Separately, the adapter
may reuse at most one `session_stream` transport per session after EOF and
worker completion. Partial reads, errors and cancellation discard the stream
transport; that stream-pool behavior is not measured by these crawl reports.

The timed interval includes executable startup, 128 requests and inserts, and
the final SQLite verification query. The output also reports accumulated
`fetch_ms`, `json_decode_ms`, `sqlite_open_ms`, `sqlite_insert_ms`, and
`sqlite_verify_ms`, after the three correctness lines. Fetch includes the
response body read; JSON decode includes field extraction; SQLite open includes
connection open and schema creation; insert includes batch transaction setup,
statement preparation/cache use, inserts, and commits; verify includes the
final query and correctness comparison. Scatto's `monotonic_ms` has millisecond resolution, so
do not infer sub-millisecond differences from its phase values. These phase
timings help locate costs; their sum does not include every part of process
startup.

## Run

Run the close profile:

```sh
python3 benches/crawl-sqlite/run.py \
  --pages 128 --warmups 2 --rounds 9 \
  --http-profile close \
  --output benches/raw/crawl-sqlite-close-YYYY-MM-DD.json
```

To measure persistent HTTPS connections, run the same workload with:

```sh
python3 benches/crawl-sqlite/run.py \
  --pages 128 --warmups 2 --rounds 9 \
  --http-profile keep-alive \
  --output benches/raw/crawl-sqlite-keep-alive-YYYY-MM-DD.json
```

The runner builds with repository-local Cargo caches, creates and removes a
temporary SQLite shared library and certificate, and deletes the temporary
server, database files and build directory after the run. Sources and lockfiles
remain in this directory. The report contains raw end-to-end and phase samples,
TCP connection counts, source hashes, compiler and SQLite versions, and the
workload and HTTP settings.

## Historical baseline: macOS arm64, 2026-12-03

All correctness checks passed: 128 pages, ID checksum 8256, SQLite 3.54.1.
Each language had two warm-ups and nine timed samples, run in rotated order.

| Program | Median | P95 | Pages/s from median |
| --- | ---: | ---: | ---: |
| Scatto | 1,200.8 ms | 2,124.5 ms | 106.60 |
| Rust | 1,059.0 ms | 1,271.0 ms | 120.87 |
| Go | 1,068.3 ms | 2,104.3 ms | 119.82 |
| Python | 2,089.2 ms | 3,907.1 ms | 61.27 |

This is the historical baseline from before reusing one SQLite connection per
crawl; the programs opened SQLite for each page insert. Preserve it as a
reference and compare it separately from new runner reports, which use one
connection and a prepared insert in every language. Scatto's median was 13.4%
above Rust and 12.4% above Go in that original profile. The sample spread is
wide, particularly in P95, so treat the medians as an initial comparison
rather than a stable performance claim. Full raw data:
[`crawl-sqlite-128-pages-2026-12-03.json`](../raw/crawl-sqlite-128-pages-2026-12-03.json).

The old raw JSON has neither phase timings nor a persistent-connection sample;
its P95 is noisy, and its fixture explicitly closed each connection. New
reports preserve the 128-page workload, two warm-ups, nine rotated rounds,
correctness checks, and pinned SQLite version while exposing the updated
connection lifecycle and transport profile.

## Reused-connection comparison: macOS arm64, 2026-12-03

This pre-batch comparison opens SQLite once and uses one prepared insert in all
four programs. The `keep-alive` Scatto path uses one task-owned `HttpSession`
and `session_get`; both profiles were checked for 128 rows, ID checksum 8256
and SQLite 3.54.1 on every round. These reports remain the pre-batch reference.

| Profile | Program | Median | P95 | TCP connections per crawl |
| --- | --- | ---: | ---: | ---: |
| close | Scatto | 109.8 ms | 114.5 ms | 128 |
| close | Rust | 105.7 ms | 116.0 ms | 128 |
| close | Go | 124.0 ms | 130.6 ms | 128 |
| close | Python | 203.5 ms | 258.1 ms | 128 |
| keep-alive | Scatto | 243.5 ms | 284.4 ms | 1 |
| keep-alive | Rust | 217.1 ms | 236.2 ms | 1 |
| keep-alive | Go | 214.0 ms | 305.6 ms | 1 |
| keep-alive | Python | 384.2 ms | 447.1 ms | 1 |

The close-profile median puts Scatto about 3.9% behind Rust, 11.4% ahead of
Go, and 46.0% ahead of Python. Keep-alive successfully reduces Scatto's TCP
connections from 128 to one, but its end-to-end median is slower in this run:
Scatto 243.5 ms versus 109.8 ms in close mode. The same direction appears in
all four programs. Their phase data also shows much higher SQLite insert time
in the keep-alive run, so these samples do not isolate a causal transport
effect. Treat the result as a profiling lead, not as evidence that connection
pooling makes the workload slower. The environment had large unrelated host
load and noisy tails in the historical and matrix runs. Raw samples and source
hashes are in the two JSON reports linked below.

- [Close profile raw report](../raw/crawl-sqlite-128-pages-close-2026-12-03.json)
- [Keep-alive profile raw report](../raw/crawl-sqlite-128-pages-keep-alive-2026-12-03.json)

## Batch-16 transaction comparison: macOS arm64, 2026-12-03

The source accumulates at most 16 decoded pages, then starts one SQLite
transaction, reuses a prepared insert, and commits before fetching another
batch. Rust, Go and Python use the same batch size and transaction boundary.
No transaction overlaps an HTTP await. Failure handling leaves only complete
batches committed.

Two independent 128-page captures have the same Scatto source hash and
settings. Combined end-to-end samples (N=18) show substantial host variance:

| Profile | Program | Median | P95 | TCP connections | SQLite insert phase median |
| --- | --- | ---: | ---: | ---: | ---: |
| close | Scatto | 98.6 ms | 906.4 ms | 128 | 26.5 ms |
| close | Rust | 132.8 ms | 510.9 ms | 128 | 67.5 ms |
| close | Go | 122.0 ms | 437.1 ms | 128 | 20.2 ms |
| close | Python | 210.4 ms | 3,061.5 ms | 128 | 34.4 ms |
| keep-alive | Scatto | 117.9 ms | 188.7 ms | 1 | 83.0 ms |
| keep-alive | Rust | 125.2 ms | 185.9 ms | 1 | 89.3 ms |
| keep-alive | Go | 101.1 ms | 148.3 ms | 1 | 63.5 ms |
| keep-alive | Python | 200.5 ms | 263.2 ms | 1 | 94.0 ms |

At 1,000 pages, two close captures combined to N=6: median totals were
1,286 ms Scatto, 1,200 ms Rust, 960 ms Go and 2,406 ms Python. Scatto's SQLite
insert phase median was 118 ms, versus 2,490 ms in the pre-batch three-round
run. At 10,000 pages, two one-sample close captures had median totals of
9,719 ms Scatto, 9,258 ms Rust, 11,209 ms Go and 25,636 ms Python. Scatto's
insert phase median was 1,226 ms, versus 7,459 ms in the earlier single-sample
run. The 10k results remain exploratory.

An additional keep-alive scale run measured 1,000-page medians of 214.6 ms
Scatto, 188.2 ms Rust and 168.7 ms Go, with one TCP connection each. At 10k,
medians were 1,616 ms Scatto, 1,454 ms Rust and 1,183 ms Go, again with one TCP
connection each. Keep-alive substantially reduces the network phase and total
crawl time, though Scatto remains behind Rust/Go at larger scale. Phase timing
shows its insert cost remains material; the data does not yet isolate the
remaining difference from SQLite library-call overhead or host load.

Relative to the pre-batch close runs, Scatto's measured insert phase is lower
by about 2.3x at 128 pages, 21x at 1,000 pages and 6.1x at 10,000 pages. This
is a source improvement from grouping commits after network awaits, not a
benchmark workload change. The wide P95 and run-to-run variance mean total
ratios are not a stable performance claim. Scatto's phase clock has millisecond
resolution.

Batch failure cases cover HTTP 429/503, malformed JSON and request timeout. A
malformed response at page 20 in a 40-page crawl leaves exactly the first 16
rows committed, with ID checksum 136. This checks full-batch checkpoint
integrity; fetched rows in the incomplete batch are intentionally not promised
to persist. Historical and pre-batch reports remain unchanged.

Batch16 raw reports:

- [128-page close, matrix capture](../raw/crawl-sqlite-2026-12-03-batch16-matrix-195420-scale-128-close.json)
- [128-page keep-alive, matrix capture](../raw/crawl-sqlite-2026-12-03-batch16-matrix-195420-scale-128-keep-alive.json)
- [1,000-page close, matrix capture](../raw/crawl-sqlite-2026-12-03-batch16-matrix-195420-scale-1000-close.json)
- [10,000-page close, matrix capture](../raw/crawl-sqlite-2026-12-03-batch16-matrix-195420-scale-10000-close.json)
- [1,000-page close, independent capture](../raw/crawl-sqlite-1000-pages-batch16-close-2026-12-03.json)
- [1,000-page keep-alive](../raw/crawl-sqlite-1000-pages-batch16-keep-alive-2026-12-03.json)
- [10,000-page close, independent capture](../raw/crawl-sqlite-10000-pages-batch16-close-2026-12-03.json)
- [10,000-page keep-alive](../raw/crawl-sqlite-10000-pages-batch16-keep-alive-2026-12-03.json)
- [Failure at page 20 after one committed batch](../raw/crawl-sqlite-batch16-failure-malformed-json-prefix16-2026-12-03.json)
- [Full batch-16 matrix summary](../raw/crawl-sqlite-2026-12-03-batch16-matrix-195420-summary.json)

## Extended local matrix

Run the supported scale, payload, pooling and fault matrix with:

```sh
python3 benches/crawl-sqlite/run-matrix.py
```

It measures 128, 1,000 and 10,000 pages; close and keep-alive at 128 pages;
64-byte, 4-KiB and near-1-MiB response padding; plus HTTP 429, HTTP 503,
malformed JSON and request-timeout failures. It keeps a unique build directory
for the matrix and removes it at the end. Each raw report remains under
`benches/raw/`, alongside a summary JSON.

The 10,000-page case has one timed sample and is exploratory. Failure cases
inject an error at the midpoint and check that SQLite contains exactly the
successfully committed prefix. They test fail-fast checkpoint integrity, not
automatic retries. Request timeout is not equivalent to explicit parent-task
cancellation.

Branching crawl is unsupported in Scatto because `std.json` has no array
traversal operation. Dynamic 2/4/8-worker frontier crawling is also unsupported:
production Scatto scheduling remains N=1 and this crawler has no dynamic
bounded frontier. The matrix records both as unsupported instead of reporting
partial native-only comparisons as four-language results.

The near-1-MiB case uses 1,048,000 padding bytes so the complete JSON response
fits in Scatto's current single 1-MiB stream chunk. It does not measure
multi-chunk body assembly.
