# SQLite cross-language benchmark (B4 draft)

This is a local, opt-in benchmark fixture. It is not a performance claim.
Scatto's SQLite implementation is still being integrated; the Scatto entry is
`unsupported` until the real compiler/runtime supports this fixture. Do not
replace it with a native stand-in.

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

Requires Python 3, Rust/Cargo, Go with CGO enabled, a C compiler, and SQLite
development headers/library. Rust and Go bundle SQLite through pinned
drivers, matching Scatto's current bundled SQLite dependency. Python uses its
standard-library SQLite build. The runner records the actual engine version
from each process; compare timings only inside a group with the same version.
It creates a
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
versions, compiler versions, host, sample counts, build flags, and the database
hash. Setup and compilation are outside runtime timing. Process startup and
connection open/close are included; these are single-shot process results, not
steady-state query throughput. Host page-cache state is uncontrolled and is
reported as warm/OS-managed rather than called cold.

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
matrices, JSON codecs, contention/latency distributions, or a full Scatto run.
It uses the host's default SQLite locking/synchronous settings and never
disables safety or durability options to improve timings.
