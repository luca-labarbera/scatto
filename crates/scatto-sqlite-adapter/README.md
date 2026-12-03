# Scatto SQLite adapter

This crate implements the optional native SQLite adapter linked by checked
Scatto programs that use `std.sqlite`. It uses pinned `rusqlite` 0.43.0 and
bundled SQLite source. The current adapter handshake is ABI v5. It retains
the connection API for opening, closing, executing, and querying with copied
typed parameter records and adds the reusable-statement operations specified
by owner-approved ADR 0124 (D162) and source transactions specified by
owner-approved ADR 0125 (D163). This reference describes the ABI contract;
implementation and local verification evidence are recorded in
[STATUS.md](../../STATUS.md). ABIs v2 through v4 are historical: v2 added
`query_int` and `NOT_FOUND`; v3 added `query_int2` and typed `SqlKind` row
validation; v4 added reusable statements. ABI v5 adds source-transaction
handles and begin/commit/rollback operations without changing the runtime call
signature.

`query` returns an adapter-owned bounded result buffer released through the
matching free function. `query_int` returns the first row's single SQLite
INTEGER column through an `i64` output slot without encoding rows or managed
`SqlValue` objects. It returns NotFound for no rows and rejects writes,
multiple result columns and non-INTEGER storage classes. Both query paths bind
all positional values, enforce parameter and transfer limits, and use the
same SQLite authorizer.
`query_int2` applies the same scalar contract with exactly two direct `i64`
bindings, avoiding the parameter wire buffer used by `query_int`.

## Reusable statements (ADR 0124 / D162, implemented)

The source API adds `prepare`, `statement_query`, `statement_execute` and
`close_statement`. A `Statement` is an affine local resource tied to the exact
generation of its parent connection. Handles are copied generation-checked
tokens; no SQLite or rusqlite pointer crosses the ABI. One connection may
have at most 64 live statement handles. `prepare` accepts one nonempty SQL
statement up to 1 MiB and does not execute it. Every operation checks exact
parameter arity and clears bindings after success or failure. Query requires
a read-only statement and returns bounded copied rows; execute preserves the
adapter authorizer and returns the affected-row count. Closing a connection
invalidates its child statements. A previously issued token used after
explicit close, parent close or generation reuse returns `DbError.Closed`;
malformed, foreign, out-of-range or future-generation tokens return
`DbError.InvalidHandle`. Schema binding, stale-schema errors and migrations
remain out of scope. See ADR 0124 for the complete accepted contract. The D162
baseline passed 41 unit tests and one doctest. The Scatto CLI
`sqlite_statements` fixture passed in Debug and Release with GC stress enabled;
see `STATUS.md` for the focused verification record. A full 20x20
statement-scalar run on AC found this Scatto path 12.8% slower than Rust
`query_row` and 31.1% slower than Rust `prepare_cached`; see
`benches/sqlite/README.md` and the raw records in `benches/raw` for this
workload's details. This is not a general language-performance claim.

## Source transactions (ADR 0125 / D163, locally verified)

The source API adds `begin(connection) -> Result<Transaction, DbError>`,
`commit(transaction)` and `rollback(transaction)`. A connection may own only
one active transaction. Existing connection and statement operations on that
connection participate in it; other connections remain independent. Explicit
completion consumes an ordinary affine binding on success and failure. A
`using` transaction rolls back on scope exit and on early control flow
including `?`, `return`, `break` and `continue`. Raw transaction, savepoint,
attach/detach and pragma SQL remain denied by the adapter authorizer.

Transactions are copied generation-checked tokens, not rusqlite pointers.
Parent close invalidates the transaction and dropping the connection rolls it
back. If commit fails, the adapter attempts rollback and retires the parent if
it cannot establish that the transaction ended. An FFI panic also retires the
parent, so an unreturned or uncompleted transaction cannot remain active
without an owner. The macOS Debug/Release and adapter checks pass; the required
Linux x86_64 gate remains open. See ADR 0125 and `STATUS.md` for the contract
and evidence. No transaction performance claim is made.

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

## SQL input copy microbenchmark

The adapter example compares the current borrowed SQL slice against a
copy-baseline that reproduces the former byte-vector plus owned-String copies,
while calling the same synchronous FFI `query_int` with the same warmed
one-entry statement cache. It is an adapter microbenchmark, not a full query
workload or cross-language result. Run it on the SSD checkout with the handle
cache disabled:

```sh
SCATTO_SQLITE_HANDLE_CACHE=0 CARGO_TARGET_DIR="$PWD/target" \
  ./scripts/cargo run --manifest-path crates/scatto-sqlite-adapter/Cargo.toml \
  --example ffi_sql_borrow_ab --release --locked --offline -- \
  target/sql-borrow-ab.json
```

The 2026-12-02 Apple M4 Pro run used 60 paired blocks of 2,000 calls after five
warmup blocks per mode. Borrowed SQL took 331,312 ns per block median versus
423,125 ns with the reproduced copies (1.274x, bootstrap 95% interval
[1.269, 1.283]). The host was on battery; treat the result as local evidence
for this constant-query microbenchmark only. Raw rounds and artifact hashes
are in `benches/raw/sqlite-adapter-sql-borrow-ab-2026-12-02.json`.
