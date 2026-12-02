# Scatto SQLite adapter

This crate implements the optional native SQLite adapter linked by checked
Scatto programs that use `std.sqlite`. It uses pinned `rusqlite` 0.43.0 and
bundled SQLite source. The adapter exposes SQLite ABI v3 for opening,
closing, executing, and querying with copied typed parameter records.

`query` returns an adapter-owned bounded result buffer released through the
matching free function. `query_int` returns the first row's single SQLite
INTEGER column through an `i64` output slot without encoding rows or managed
`SqlValue` objects. It returns NotFound for no rows and rejects writes,
multiple result columns and non-INTEGER storage classes. Both query paths bind
all positional values, enforce parameter and transfer limits, and use the
same SQLite authorizer.
`query_int2` applies the same scalar contract with exactly two direct `i64`
bindings, avoiding the parameter wire buffer used by `query_int`.

The process-wide handle registry uses opaque generation-checked tokens and a
per-connection mutex. The runtime validates manifest filesystem roots before
opening paths, requires read and write directory grants for SQLite sidecars,
and checks the adapter ABI before dispatch. Those path checks are policy
preflight, not OS isolation, and retain the documented TOCTOU boundary.

A one-entry thread-local handle lookup cache is available behind the internal
`SCATTO_SQLITE_HANDLE_CACHE=1` switch. It defaults off because the measured
single-threaded `cached-scalar-v1` workload did not show a speedup over the
global-registry lookup. When enabled it caches only the exact generation-tagged
handle; each operation still locks the per-connection mutex and checks that
the connection remains live. Closing/reusing a slot cannot make a stale token
valid.

Run the local adapter suite with:

```sh
./scripts/cargo test --locked --offline --manifest-path crates/scatto-sqlite-adapter/Cargo.toml
```

The `bundled` feature includes SQLite source and avoids a system SQLite
dependency. The archive is optional and is linked only when a checked program
uses `std.sqlite`.
