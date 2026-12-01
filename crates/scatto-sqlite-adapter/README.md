# Scatto SQLite adapter foundation

This crate provides an isolated Rust adapter foundation backed by the pinned
`rusqlite` 0.43.0 and bundled SQLite source. It supports explicit read-only,
read-write and create modes, a capped busy timeout, prepared parameter binding,
read-only query execution, typed value copying and adapter-owned RAII
transactions. A SQLite authorizer denies `ATTACH`, `DETACH`, `PRAGMA`, SQL
transaction/savepoint control, extension-loading functions and unknown
authorizer actions. `query` also requires a read-only prepared statement.
rusqlite rejects multiple statements during preparation.

The crate also provides a bounded safe-Rust `ConnectionRegistry` with
process-unique registry IDs and opaque slot/generation identifiers. It rejects
cross-registry, stale, and repeated handles; retires slots at generation
overflow; and caps total slots (including retired slots) at 1024. Registry-ID
allocation fails closed at integer exhaustion. This is an internal foundation
for a later adapter boundary; it does not make handles affine in Scatto and
does not define a C ABI. The registry receives already-open `Database` values,
so it does not perform manifest path authorization.

The optional static archive exposes SQLite adapter ABI v1 for opening,
closing, executing, and querying with copied typed parameter records. Query
results use an adapter-owned buffer with an explicit matching free function;
buffers never retain Scatto managed pointers. The global handle table lock is
released before SQL runs; a per-connection mutex serializes rusqlite calls and
close. Its symbols are separate from the base runtime ABI inventory. Runtime
call sites must validate filesystem permissions before calling the adapter.
The source-level Scatto builtin and linkage selection are still staged; this
archive alone does not make SQLite available to Scatto programs.

SQL text is trusted application input. Value parameters are always bound, and
the authorizer blocks the listed SQLite actions, but this crate is not an SQL
sandbox. It is not an OS sandbox and does not authorize filesystem paths. A
future Scatto runtime integration must enforce the manifest's canonical
filesystem capabilities before opening a database.

It is not yet a Scatto language package or linkable Scatto adapter archive. The
repository has no SQLite adapter ABI, Scatto `Database` runtime lowering or
builder/linker selection path. Filesystem authorization
must be applied by that integration before opening user paths. The current
crate must therefore not be treated as an OS sandbox.

Run the local integration fixtures with `cargo test --locked --manifest-path
crates/scatto-sqlite-adapter/Cargo.toml`. The `bundled` feature includes SQLite
source in this Rust crate's build and avoids a system SQLite dependency. It
does not yet produce the target-specific Scatto runtime archive described by
the M6.2 release gate.
