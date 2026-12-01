# SQLite cross-language benchmark (B4 draft)

This is a local, opt-in benchmark fixture. It is not a performance claim.
The Scatto source fixture uses the real `std.sqlite` API. The compiler branch
that provides this API is still being integrated into main, so Scatto runs are
opt-in and require a matching compiler/runtime/adapter build.

## Workload

The `autocommit-v1` profile uses one SQLite file per sample, copied from the
same deterministic 10,000-row seed database before the timer starts. Each
program opens the copied file, performs 2,000 parameterized point reads, 128
parameterized inserts, updates 128 rows, checks the resulting row count and
aggregate sum, then closes the connection. SQLite's normal autocommit behavior
is retained for every statement. This matches the currently planned Scatto
surface (`open_readwrite`, `execute`, `query`, `close`); it does not measure
explicit transaction APIs or reusable prepared statements, which Scatto does
not expose yet. The driver prepares/binds each statement using its ordinary
parameterized API. Python's statement cache is disabled to avoid an extra
cache advantage.

All implementations use the same schema, deterministic seed, SQL text,
parameters, operation order, SQLite database file, and verification outputs.
The verification oracle checks read checksum, final count, final sum, and a
post-update row. A failed oracle invalidates the sample.

## Reproduction

Requires Python 3, Rust/Cargo, Go with CGO enabled, a C compiler, SQLite
development headers/library, and `pkg-config` on Linux. On macOS, the runner
uses `brew --prefix sqlite`; on Linux, it resolves the library and header paths
through `pkg-config`. Rust gets explicit `SQLITE3_LIB_DIR` and
`SQLITE3_INCLUDE_DIR`; Go builds with mattn's `libsqlite3` tag; Python's
`_sqlite3` extension must already link to that same dynamic library. The runner
records each executable's resolved SQLite path and runtime version, and stops
if the three native-driver paths or versions differ. To include Scatto, provide
the compiler and archive paths from an SQLite-enabled build:

```sh
SCATTO_BIN=/path/to/scatto \
SCATTO_RUNTIME_ARCHIVE=/path/to/libscatto_runtime.a \
SCATTO_SQLITE_ADAPTER_ARCHIVE=/path/to/libscatto_sqlite_adapter.a \
python3 benches/sqlite/run.py --profile quick --languages python,rust,go,scatto
```

Scatto runs through restricted `scatto run` with explicit filesystem and
arguments grants. This preserves the runtime permission boundary; its timing
includes the compiler CLI's cached build/run overhead, so it remains separately
reported until an equivalent guarded native-launch path exists. The runner creates a
temporary directory and removes it on exit.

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

CPU and peak RSS are collected with `wait4` for each launched process. Descendant
process measurements are not summed; when `scatto run` starts compiler or linker
children, wall time includes them while CPU/RSS may not include their full use.

The default quick profile is a smoke profile (3 warmups, 5 measured samples)
and supports no claim that one language is faster. Full runs need at least 20
warmups and 10 measured samples, preferably on a quiet AC-powered machine.
Repeat on a dedicated host before making a performance claim. Raw samples are
never silently discarded; failed runs retain their status and reason.

## Transactional profile

The full B4 transactional profile is pending Scatto transaction support. Do
not compare competitors' explicit transactions against Scatto autocommit and
call the result equivalent. Add the profile only after Scatto exposes a safe,
checked transaction API. Persistent prepared-statement caching will be a
separate profile when Scatto exposes that behavior.

## Limitations

The fixture does not yet include concurrent readers/writers, WAL durability
matrices, JSON codecs, contention/latency distributions, or a checked-in Scatto
measurement from the integrated main branch.
It uses the host's default SQLite locking/synchronous settings and never
disables safety or durability options to improve timings.
