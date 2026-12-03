# SQLite cross-language benchmark (B4 draft)

This is a local, opt-in benchmark fixture. Quick results are exploratory and
are not a performance claim. The Scatto fixture uses the integrated
`std.sqlite` API and requires matching Release compiler, runtime, and SQLite
adapter artifacts.

## Workload

The `autocommit-v1` profile uses one SQLite file per sample, copied from the
same deterministic 10,000-row seed database before the timer starts. Each
program opens the copied file, performs 2,000 parameterized point reads, 128
parameterized inserts, updates 128 rows, checks the resulting row count and
aggregate sum, then closes the connection. SQLite's normal autocommit behavior
is retained for every statement. This uses the Scatto surface
(`open_readwrite`, `execute`, `query`, `query_int`, `close`); it does not
measure explicit transaction APIs or reusable prepared statements. Scatto uses
`query_int` for point reads; Rust uses `query_row` with an INTEGER result, and
Go/Python scan the INTEGER result through their ordinary parameterized APIs.
The SQL and bound parameter values match. Python's statement cache is disabled
to avoid an extra cache advantage.

All implementations use the same schema, deterministic seed, equivalent SQL
statements, bound values, operation order, SQLite database file, and
verification outputs.
SQLite identity and compile options are collected in untimed preflight runs;
the 51 option-enumeration queries are excluded from every timed sample. Timed
runs retain a single version/source-id query so the runner can verify engine
identity for each sample. Placeholder notation varies by driver; result type
and query semantics are held constant.
The verification oracle checks read checksum, final count, final sum, and a
post-update row. A failed oracle invalidates the sample.

## Reproduction

Requires Python 3.11+, Rust/Cargo, Go with CGO enabled, and a C compiler. The runner
builds a private dynamic SQLite 3.54.1 library from the pinned
`libsqlite3-sys` amalgamation, then links Rust and Go against it and loads it
into Python. It verifies the loaded library path for native drivers and
compares source ID, version, and full compile-option lists across all four
implementations before timing. To include Scatto, first build Release artifacts from the checkout containing
`std.sqlite`:

```sh
SCATTO_BIN=/path/to/release/scatto \
SCATTO_RUNTIME_ARCHIVE=/path/to/release/libscatto_runtime.a \
SCATTO_SQLITE_ADAPTER_ARCHIVE=/path/to/release/libscatto_sqlite_adapter.a \
python3 benches/sqlite/run.py --profile quick --languages python,rust,go,scatto
```

The runner builds the Scatto fixture once in Release mode, outside timing, then
launches its `dist/program` directly with a cleared environment and only the
manifest filesystem roots and argument grant. It checks missing-Env denial,
out-of-root denial, and a permitted-fixture correctness oracle before timing.
The runner creates a temporary build directory and removes it on exit.

```sh
python3 benches/sqlite/run.py --profile quick --languages python,rust,go
```

Pass `--seed-db PATH` to reuse a preserved seed file, or `--profile full` for
the longer profile.

`run.py` alternates language order by sample, copies the seed before each
timed process, records monotonic wall time and child CPU time/peak RSS, and
preserves raw JSONL samples and the environment manifest under
`benches/sqlite/results/` (ignored locally). It reports SQLite and driver
versions, compiler versions, host, sample counts, build flags, resolved SQLite
library paths, and the database hash. Setup and compilation for Rust/Go are
outside runtime timing. Process startup and
connection open/close are included; these are single-shot process results, not
steady-state query throughput. Host page-cache state is uncontrolled and is
reported as warm/OS-managed rather than called cold.

CPU and peak RSS are collected with `wait4` for each launched process.
Compilation and linking are excluded from all timed samples.

The default quick profile is a smoke profile (3 warmups, 5 measured samples)
and supports no claim that one language is faster. Full runs need at least 20
warmups and 10 measured samples, preferably on a quiet AC-powered machine.
Repeat on a dedicated host before making a performance claim. Raw samples are
never silently discarded; failed runs retain their status and reason.

## `cached-scalar-v1` profile

This separate profile is read-only and isolates repeated integer point reads.
It copies the same seed, opens each sample read-only, executes the same
parameterized `SELECT amount FROM bench_rows WHERE id = ? AND kind = ?` 2,000
times with the same bound values, checks the same read checksum, and closes.
The timed region includes process and connection startup, the version/source
query, and the first prepare/cache miss. Engine-options enumeration and build
work remain in untimed preflight. The seed database hash is checked after every
sample to prove that it remained unchanged.

Run all variants with:

```sh
SCATTO_BIN=/path/to/release/scatto \
SCATTO_RUNTIME_ARCHIVE=/path/to/release/libscatto_runtime.a \
SCATTO_SQLITE_ADAPTER_ARCHIVE=/path/to/release/libscatto_sqlite_adapter.a \
python3 benches/sqlite/run.py --workload cached-scalar-v1 --profile full
```

The variants are separate result rows: `rust` is uncached `query_row`,
`rust_cached` calls `prepare_cached` per point read with rusqlite cache
capacity 1, `go` uses `DB.QueryRow`, `go_prepared` prepares one `Stmt` then
reuses `Stmt.QueryRow`, `python` uses `cached_statements=0`, and
`python_cached` uses `cached_statements=1`. The latest Scatto `scatto` row uses
`std.sqlite.query_int2(connection, sql, id, id % 17)` and its one-entry
per-connection LRU, binding both integers directly. The first recorded run
used the earlier `query_int` parameter-array API. The languages use
idiomatic but different lookup paths: Rust and Scatto look up the cached
statement on each call, Go does one `DB.Prepare` then reuses a persistent
statement, and Python's sqlite3 connection performs its internal lookup on
each `execute`. Every mode starts with a cold per-process statement cache; no
warmup process carries statement state into a measured sample. This profile
shows both Rust's normal and cached paths, so Scatto's result is compared to
the closest prepared baseline as well as `query_row`.

## `statement-scalar-v1` profile

This opt-in profile reuses the same seed, read-only database, 2,000 point-read
SQL statements, bound values, checksum oracle, SQLite 3.54.1 build, and
cross-language variants as `cached-scalar-v1`. Its Scatto row comes from the
separate `scatto_statement` fixture and uses the D162 source API:
`std.sqlite.prepare` once before the loop, `statement_query` and `SqlValue`
integer decoding for each lookup, then automatic handle close at scope exit.
Each call resolves the generation-checked handle through the adapter registry
to its parent connection and SQL text; execution then uses the 64-entry
per-connection rusqlite statement cache. `prepare` validates the SQL and primes
that cache before the loop. The Scatto handle stores the connection reference
and SQL text, not a rusqlite statement object.
The named Rust and Go variants retain their existing query and cache behavior;
Python uses the existing uncached and one-entry cache modes. The profile
compares these concrete APIs and policies, rather than treating statement
lifecycle as equivalent across languages.

The timed process includes executable startup, read-only connection open, the
SQLite version/source query, Scatto's one explicit prepare, all point reads,
statement/connection close, and process exit. Database copies, compilation,
policy/oracle setup, and untimed engine preflight are excluded. Each sample
starts a new process and database copy, checks the checksum and SQLite source
identity, and verifies the read-only database hash is unchanged. The full
20-by-20 run is summarized below; it is local evidence for this workload, not
a general language-performance claim.

Run all variants with:

```sh
SCATTO_BIN=/path/to/release/scatto \
SCATTO_RUNTIME_ARCHIVE=/path/to/release/libscatto_runtime.a \
SCATTO_SQLITE_ADAPTER_ARCHIVE=/path/to/release/libscatto_sqlite_adapter.a \
python3 benches/sqlite/run.py --workload statement-scalar-v1 --profile full --samples 20 --warmups 20
```

## Full `statement-scalar-v1` run (2026-12-03)

All seven variants completed 20 warmups and 20 measured samples on an Apple M4
Pro, macOS 27.3 arm64, while connected to AC power. Python 3.12.13, Rust
1.97.1, Go 1.24.0 and SQLite 3.54.1 were used. All samples passed the
checksum, SQLite source/version and read-only database hash checks.

| Variant | Median wall time | P95 wall time | Paired median ratio: Scatto / variant |
| --- | ---: | ---: | ---: |
| Scatto `statement_query` | 16.743 ms | 17.360 ms | 1.000 |
| Rust `query_row` | 14.961 ms | 15.789 ms | 1.128 [1.111, 1.148] |
| Rust `prepare_cached`, capacity 1 | 12.774 ms | 13.584 ms | 1.311 [1.277, 1.339] |
| Go `QueryRow` | 35.102 ms | 36.328 ms | 0.476 [0.470, 0.485] |
| Go prepared `Stmt.QueryRow` | 31.656 ms | 32.729 ms | 0.531 [0.524, 0.537] |
| Python cache disabled | 73.919 ms | 75.840 ms | 0.226 [0.222, 0.231] |
| Python `cached_statements=1` | 71.077 ms | 74.615 ms | 0.234 [0.231, 0.238] |

Ratios pair samples by index and report the median of the 20 per-sample wall
time ratios; brackets give percentile-bootstrap 95% intervals over 50,000
resamples (seed 6312). Scatto was 12.8% slower than Rust's uncached path and
31.1% slower than Rust `prepare_cached` in this workload. It was faster than
the Go and Python variants. These results measure the current Scatto
`statement_query` plus copied-row decoding path; they are not a general
language-performance claim. The machine-readable manifest and every raw
sample, including warmups, are in
[`benches/raw/sqlite-statement-scalar-v1-2026-12-03.json`](../raw/sqlite-statement-scalar-v1-2026-12-03.json)
and
[`benches/raw/sqlite-statement-scalar-v1-2026-12-03.jsonl`](../raw/sqlite-statement-scalar-v1-2026-12-03.jsonl).

The mixed `autocommit-v1` workload remains a separate profile with inserts and
updates. The read-only cached profile deliberately excludes them so the native
drivers' insert-cache behavior cannot affect this comparison.

The first full `cached-scalar-v1` run, using Scatto's original `query_int`
path, is summarized in
[`results/cached-scalar-full-2026-12-01.json`](results/cached-scalar-full-2026-12-01.json).
Each variant has 20 warmups and 10 measured samples, all passing checksum,
SQLite-identity, and read-only checks:

| Variant | Median wall time |
| --- | ---: |
| Scatto `query_int` cached | 14.072 ms |
| Rust `query_row` uncached | 14.228 ms |
| Rust `prepare_cached`, capacity 1 | 12.180 ms |
| Go `QueryRow` | 34.093 ms |
| Go prepared `Stmt.QueryRow` | 31.299 ms |
| Python cache disabled | 73.527 ms |
| Python `cached_statements=1` | 70.646 ms |

That first run measured Scatto 1.1% below Rust's uncached path and 15.5% above
Rust's cached path. It is retained as a historical baseline; the raw sample
file remains temporary and is not committed.

### Follow-up with `query_int2`

After adding the direct two-integer binding API (adapter ABI 3), the same
profile was rebuilt from Release artifacts and rerun with the same database,
SQL, bound value sequence, SQLite engine, cache settings, and timing boundary.
The detailed summary is in
[`results/cached-scalar-query-int2-full-2026-12-01.json`](results/cached-scalar-query-int2-full-2026-12-01.json).
All seven variants completed 20 warmups and 10 measured samples. The runtime
oracle and read-only hash checks passed; all drivers reported SQLite 3.54.1,
the same source ID, and the same 51 compile options.

| Variant | Median wall time |
| --- | ---: |
| Scatto `query_int2` cached | 12.895 ms |
| Rust `query_row` uncached | 14.550 ms |
| Rust `prepare_cached`, capacity 1 | 12.672 ms |
| Go `QueryRow` | 35.430 ms |
| Go prepared `Stmt.QueryRow` | 31.952 ms |
| Python cache disabled | 74.268 ms |
| Python `cached_statements=1` | 71.612 ms |

In this run Scatto measured 11.4% below Rust's uncached `query_row` and 1.8%
above Rust's `prepare_cached` path. These figures describe this point-read
workload only; they do not establish a general language performance claim.
Raw per-sample data remains in the temporary run directory and is not
committed.

The initial quick run is recorded in
[`results/quick-2026-12-01.json`](results/quick-2026-12-01.json). It is a
summary artifact; temporary per-sample raw data and build products are not
checked in. In that run Scatto's median was 12.3% above Rust, and below Go and
Python. These initial quick and full records include compile-option queries in
the timed samples; the revised query-int record below uses preflight-only
metadata checks. Neither initial result is a performance conclusion.

The initial 10-sample full-profile run is recorded in
[`results/full-2026-12-01.json`](results/full-2026-12-01.json). Scatto's median
was 9.9% above Rust (4.8 ms slower) and below Go and Python. These figures are
superseded by the query-int run below. The raw samples remain in the temporary
run directory.

After adding `std.sqlite.query_int` for the 2,000 point reads and moving compile
option enumeration to untimed preflight, the 10-sample full-profile record is
[`results/full-query-int-2026-12-01.json`](results/full-query-int-2026-12-01.json).
Scatto's median was 5.7% above Rust (2.56 ms slower), while remaining below Go
and Python. It does not close the Rust gap; treat it as a result for this
workload and host, not a general language-performance claim.
A separate quick run is recorded in
[`results/quick-query-int-2026-12-01.json`](results/quick-query-int-2026-12-01.json);
it also has Scatto 5.1% above Rust and is exploratory only.

### ABI 0.31.0 cached-scalar baseline

This 20-warmup/20-sample rerun used the original `Rows`/`next` implementation
of `query_int2`, runtime ABI `0.31.0` and SQLite adapter ABI 3. Every driver
used the same private SQLite 3.54.1 engine/source ID and compile options. All
checksum, read-only database hash and engine-identity checks passed.

| Variant | Median wall time | Median peak RSS |
| --- | ---: | ---: |
| Scatto `query_int2` cached | 11.645 ms | 3.77 MiB |
| Rust `query_row` uncached | 13.490 ms | 3.55 MiB |
| Rust `prepare_cached`, capacity 1 | 11.451 ms | 3.56 MiB |
| Go `QueryRow` | 32.077 ms | 11.25 MiB |
| Go prepared `Stmt.QueryRow` | 28.999 ms | 11.04 MiB |
| Python cache disabled | 67.324 ms | 24.48 MiB |
| Python `cached_statements=1` | 65.267 ms | 24.48 MiB |

Scatto was 13.7% faster than uncached Rust, 59.8% faster than prepared Go and
82.2% faster than cached Python in this workload. It remained close to but
slower than Rust's prepared path: the paired median ratio was 1.036 for
Scatto/Rust, with an exploratory 95% bootstrap interval of 0.998–1.056 across
20 pairs. This run does not establish a speed win over prepared Rust or a
general language-wide advantage. The sanitized summary and complete per-sample
data are in
[`benches/raw/sqlite-cached-scalar-query-int2-current-2026-12-01.json`](../raw/sqlite-cached-scalar-query-int2-current-2026-12-01.json)
and
[`benches/raw/sqlite-cached-scalar-query-int2-current-2026-12-01.jsonl`](../raw/sqlite-cached-scalar-query-int2-current-2026-12-01.jsonl).

### `query_row` fetch follow-up

The adapter now fetches the first row with `Statement::query_row`, retaining
the same read-only/column/parameter checks, exact `ValueRef::Integer` check,
cache-key policy and `NotFound` mapping. Adapter tests cover TEXT/REAL
type-mismatch and empty-result behavior. A Scatto-only A/B with 40 warmups and
40 measurements per run recorded 11.385 ms for the baseline and 11.215 ms for
the new fetch path (1.49% lower); the candidate-minus-baseline interval was
[-0.238, -0.013] ms. The raw A/B samples were not retained.

A separate 20-warmup/20-sample cross-language run with the new adapter produced:

| Variant | Median wall time | Median peak RSS |
| --- | ---: | ---: |
| Scatto `query_int2` via `query_row` | 11.579 ms | 3.75 MiB |
| Rust `query_row` uncached | 13.476 ms | 3.55 MiB |
| Rust `prepare_cached`, capacity 1 | 11.300 ms | 3.56 MiB |
| Go `QueryRow` | 31.589 ms | 11.23 MiB |
| Go prepared `Stmt.QueryRow` | 28.866 ms | 10.99 MiB |
| Python cache disabled | 66.568 ms | 24.49 MiB |
| Python `cached_statements=1` | 64.733 ms | 24.48 MiB |

Scatto remained 2.5% above Rust's prepared path in this full profile, while
remaining 14.1% below uncached Rust, 59.9% below prepared Go and 82.1% below
cached Python. The paired median Scatto/Rust-prepared ratio was 1.016 (20 pairs;
exploratory 95% bootstrap interval 1.012–1.034). This change narrows the
adapter path cost but does not close the Rust-prepared gap. Summary and raw
samples:
[`benches/raw/sqlite-cached-scalar-query-int2-queryrow-2026-12-01.json`](../raw/sqlite-cached-scalar-query-int2-queryrow-2026-12-01.json),
[`benches/raw/sqlite-cached-scalar-query-int2-queryrow-2026-12-01.jsonl`](../raw/sqlite-cached-scalar-query-int2-queryrow-2026-12-01.jsonl).

### `autocommit-v1` mixed workload (ABI 0.31.0)

A 40-warmup/50-sample run covered 2,000 point reads, 128 inserts and 128
updates using normal per-statement autocommit. It retained the same SQLite
3.54.1 identity/compile-option checks, seed-copy timing boundary and result
oracle; all variants passed. Medians were:

| Variant | Median wall time | Median peak RSS |
| --- | ---: | ---: |
| Scatto | 39.629 ms | 4.14 MiB |
| Rust | 41.384 ms | 3.67 MiB |
| Go | 58.958 ms | 11.56 MiB |
| Python | 96.967 ms | 24.56 MiB |

Scatto was 4.2% below Rust's median in this workload. The paired median ratio
was 0.959 for Scatto/Rust, with an exploratory 95% bootstrap interval of
0.946–0.970 across 50 pairs. This measures the mixed autocommit workload only;
the separate read-only prepared profile remains close to Rust. Summary and raw
samples:
[`benches/raw/sqlite-autocommit-v1-queryrow-abi0.31-2026-12-01.json`](../raw/sqlite-autocommit-v1-queryrow-abi0.31-2026-12-01.json),
[`benches/raw/sqlite-autocommit-v1-queryrow-abi0.31-2026-12-01.jsonl`](../raw/sqlite-autocommit-v1-queryrow-abi0.31-2026-12-01.jsonl).

## Transactional profile

The full B4 transactional profile is pending Scatto transaction support. The
`cached-scalar-v1` profile measures a read-only repeated point query with a
bounded one-statement cache. It does not measure transaction throughput.

## Limitations

The fixture does not yet include concurrent readers/writers, WAL durability
matrices, JSON codecs, or contention and latency distributions. The recorded
Scatto result is from the Apple M4 Pro and does not establish performance on
Linux or other targets. The benchmark uses the host's default SQLite
locking/synchronous settings and never disables safety or durability options
to improve timings.

## Adapter lookup-cache and borrowed-SQL follow-up (2026-12-02)

The adapter now has an internal, one-entry per-thread cache for the exact
generation-tagged connection handle. `SCATTO_SQLITE_HANDLE_CACHE` defaults to
off and `1`/`on`/`true` opts in. Every call still takes the per-connection
mutex and checks that the database is live. A 20-warmup/20-sample paired
`cached-scalar-v1` A/B measured 12.577 ms with cache off and 12.753 ms with it
on; the paired speedup median was 0.989x (95% bootstrap interval
[0.966, 1.004]). CPU and RSS were effectively unchanged, so the cache remains
opt-in. Raw data is in
[`benches/raw/sqlite-handle-cache-ab-2026-12-02.json`](../raw/sqlite-handle-cache-ab-2026-12-02.json).

The C adapter's general `query` and scalar `query_int` paths now validate and
borrow the caller's SQL byte slice for the synchronous call instead of making
an intermediate byte vector and owned string. Parameter records and result
buffers keep their existing copies. `query_int2` already borrowed its SQL
slice. These changes do not alter the SQLite adapter ABI. The latest full
20-warmup/20-sample `cached-scalar-v1` comparison after these changes used
SQLite 3.54.1 and validated the database hash and read checksum on every
sample:

| Variant | Median wall time | Median peak RSS |
| --- | ---: | ---: |
| Scatto `query_int2` (handle cache off) | 13.441 ms | 3.81 MiB |
| Rust `query_row` uncached | 14.961 ms | 3.55 MiB |
| Rust `prepare_cached`, capacity 1 | 12.990 ms | 3.56 MiB |
| Go prepared `Stmt.QueryRow` | 32.254 ms | 10.97 MiB |
| Python `cached_statements=1` | 72.869 ms | 24.70 MiB |

In this run, Scatto beat uncached Rust by 10.2% but was 3.5% slower than
Rust's prepared path; the paired Rust-prepared/Scatto ratio was 0.960 with a
95% bootstrap interval [0.949, 0.998]. The M4 Pro was on battery, so treat
small cross-language differences as host-specific and repeat on AC before
using them as a gate. The full manifest and samples are in
[`benches/raw/sqlite-cached-scalar-final-2026-12-02.json`](../raw/sqlite-cached-scalar-final-2026-12-02.json)
and
[`benches/raw/sqlite-cached-scalar-final-2026-12-02.jsonl`](../raw/sqlite-cached-scalar-final-2026-12-02.jsonl).

The runner builds Go with `-mod=readonly`, `GOPROXY=off` and `GOSUMDB=off`; it
does not rewrite `go.mod`/`go.sum` or contact the module proxy. If the pinned Go
module is absent locally, populate the Go module cache on the SSD before
running the offline profile.

## `statement-int2-v1` profile (D164)

This new opt-in profile keeps the `statement-scalar-v1` read-only workload and
native variants, but gives Scatto a dedicated fixture that calls
`std.sqlite.statement_query_int2(statement, first, second)`. The fixture
prepares one affine `Statement` for the same point-read SQL, binds both integer
parameters directly on every iteration, and consumes the scalar integer result
without constructing a row or `SqlValue` array. The adapter resolves the
handle through its registry to the parent connection and SQL text, then
executes using the 64-entry per-connection rusqlite statement cache. The
handle stores the parent connection and SQL, not a rusqlite statement pointer.
The seed database, 2,000
deterministic point reads, checksum oracle, SQLite 3.54.1 build, engine identity
checks, read-only hash checks and native comparison variants are shared with
`statement-scalar-v1`. This is a separate profile; it does not replace or alter
the historical `statement-scalar-v1` samples or its 2026-12-03 baseline.

Each timed process includes Scatto executable startup, read-only connection
open, the SQLite version/source query, one explicit statement preparation,
2,000 direct scalar statement queries, statement/connection close and process
exit. Database copies, compilation, policy/oracle setup and engine preflight
remain outside timing. The named Rust, Go and Python variants keep their
existing query and cache policies. The manifest describes these API and cache
differences.

For a reproducible 20-warmup/20-measured comparison, build matching Release
artifacts from the checkout containing the D164 API, then run:

```sh
SCATTO_BIN=/path/to/release/scatto \
SCATTO_RUNTIME_ARCHIVE=/path/to/release/libscatto_runtime.a \
SCATTO_SQLITE_ADAPTER_ARCHIVE=/path/to/release/libscatto_sqlite_adapter.a \
python3 benches/sqlite/run.py \
  --workload statement-int2-v1 --profile full \
  --warmups 20 --samples 20 \
  --output-dir benches/sqlite/results/statement-int2-v1
```

Use the same host, build artifacts and seed for comparisons. The runner checks
the full checksum oracle, SQLite version/source identity and unchanged database
hash for every timed sample; failed samples remain recorded with their status
and reason.

The 2026-12-03 full run completed on an M4 Pro, macOS 27.3 arm64, on AC power.
Python 3.12.13, Rust 1.97.1, Go 1.24.0 and SQLite 3.54.1 were used. All seven
variants passed 20 warmups and 20 measured samples with matching engine
identity, checksums and unchanged read-only database hashes.

| Variant | Median wall time | P95 wall time | Paired median ratio: Scatto / variant |
| --- | ---: | ---: | ---: |
| Scatto `statement_query_int2` | 12.019 ms | 12.691 ms | 1.000 |
| Rust `query_row` | 14.039 ms | 14.324 ms | 0.861 [0.852, 0.869] |
| Rust `prepare_cached`, capacity 1 | 12.104 ms | 13.040 ms | 1.000 [0.986, 1.014] |
| Go `QueryRow` | 33.465 ms | 34.371 ms | 0.359 [0.353, 0.362] |
| Go prepared `Stmt.QueryRow` | 30.261 ms | 32.406 ms | 0.396 [0.392, 0.399] |
| Python cache disabled | 69.803 ms | 73.226 ms | 0.173 [0.171, 0.175] |
| Python `cached_statements=1` | 67.368 ms | 69.924 ms | 0.177 [0.177, 0.181] |

Paired ratios use per-sample wall-time ratios at the same sample index; brackets
are percentile-bootstrap 95% intervals over 50,000 resamples (seed 6312).
Scatto's scalar prepared path was 13.9% faster than Rust `query_row`. It was
statistically at parity with Rust `prepare_cached` in this run; the interval
includes 1.0. Compared with the generic Scatto `statement_query` baseline,
`statement_query_int2` reduced median wall time from 16.743 ms to 12.019 ms
(28.2%). These results apply to this scalar point-read workload only and make
no general language-performance claim. Full machine-readable results are in
[`benches/raw/sqlite-statement-int2-v1-2026-12-03.json`](../raw/sqlite-statement-int2-v1-2026-12-03.json)
and
[`benches/raw/sqlite-statement-int2-v1-2026-12-03.jsonl`](../raw/sqlite-statement-int2-v1-2026-12-03.jsonl).

### Adapter connection-handle cache A/B

The focused cache A/B reuses the same `cached-scalar-v1` seed, SQL and checksum
while toggling only `SCATTO_SQLITE_HANDLE_CACHE`. The setting is read once per
Scatto process. For a full run, first build matching Release artifacts on the
SSD, then run:

```sh
./scripts/cargo build --locked --offline --release -p scatto-cli -p scatto-runtime
CARGO_TARGET_DIR="$PWD/target" ./scripts/cargo build \
  --manifest-path crates/scatto-sqlite-adapter/Cargo.toml --release --locked --offline

SCATTO_BIN="$PWD/target/release/scatto" \
SCATTO_RUNTIME_ARCHIVE="$PWD/target/release/libscatto_runtime.a" \
SCATTO_SQLITE_ADAPTER_ARCHIVE="$PWD/target/release/libscatto_sqlite_adapter.a" \
python3 benches/sqlite/registry_cache_ab.py \
  --profile full --samples 20 --warmups 20 \
  --output benches/raw/sqlite-handle-cache-ab.json
```

The recorded 2026-12-02 result is 12.215 ms with the cache disabled and
12.210 ms enabled, paired speedup 0.9995x (95% interval [0.9896, 1.0069]); the
cache therefore stays off by default. Per-sample raw data, the seed hash,
SQLite identity, artifacts and environment are stored in
`benches/raw/sqlite-handle-cache-ab-2026-12-02.json`.
