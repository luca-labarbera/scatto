# Standard library strategy

Minimal prelude always available: primitive types, Option/Result constructors, tuples. No globally imported I/O. `std` tied to toolchain edition, independently packaged optional official libraries not imported implicitly. Every public API has exact signature, effect declaration, error cases, resource ownership, examples, tests and complexity/limits. `std` must not depend on external package registry. Native wrappers precompiled per supported target, user source need not install Cargo or build C code. Split archive objects/features so basic CLI does not link HTTP/TLS/database. Do not promise size before measuring actual link.

| Module | Phase | Contract |
|---|---|---|
| `std.io` | M1 | Console print/print_int, newline defined; explicit Console effect |
| `std.num` | M2 | checked arithmetic and conversions; no silent overflow |
| `std.option`, `std.result` | M2 | explicit helpers; preserve errors, no implicit conversion |
| `std.text`, `std.bytes` | M3 | UTF-8 validation, byte/scalar operations, search, encode/decode |
| `std.array`, `std.map` | M3 | immutable API, checked index, deterministic iteration |
| `std.fs`, `std.path` | M3 | typed path/handle; bounded read, atomic write, cleanup |
| `std.env`, `std.process` | M3/4 | approved env/process, explicit args, no shell default |
| `std.time`, `std.random` | M3 | monotonic vs wall clock, secure random, deterministic test adapters |
| `std.json` | M3 | parser, encoder, explicit typed codec descriptors; no dynamic object type |
| `std.log` | M3 | structured logs, redact secrets, Console effect |
| `std.cli` | M3 | typed args/options, help, validation, no reflection requirement |
| `std.crypto` | M4 | hash/HMAC/secure random; mature native implementation, no homemade crypto |
| `std.net`, `std.http` | M4 | sockets/basic HTTP client/server, TLS verification, bounded streams |
| `std.task` | M4 | affine tasks, timeout, cancellation, bounded scope |
| `std.test` | M1+ | compiler-discovered test functions in tests directory, deterministic runner |
| `std.sql` | M5 | driver interface and typed values, no string interpolation SQL |

Detailed signatures in 17; APIs not listed are not assumed. M1 bootstrap `std.io` effect checker limited to Console (full finite set M3). `std.test` recognizes parameterless `test_*() -> Unit` functions in `tests/` modules with no syntax attributes. Its M1 signatures are `assert_eq_int(expected: Int, actual: Int) -> Unit` and `assert_bool(condition: Bool) -> Unit`; both are effect-free from the language view and lower to stable runtime assertions. Failure writes `scatto test assertion failed: expected E, found A` or `scatto test assertion failed: condition is false` and exits that isolated test process with 1. Tests run sequentially by sorted source path and declaration order, with one process per test and a manifest-configured timeout. Failure snapshots are escaped and bounded. Test modules may import public project modules; no private access magic. Later property testing is an external package.

Implemented status (2026-11-27): `std.io.print_int`, `std.io.print`, the
initial `std.text` subset, the testing-only `std.test` assertions, the five
`std.num` helpers and the eight documented `std.array`/`std.map` functions are
available. The text subset is `char_count`, `slice_bytes`, `from_utf8` and
`to_utf8`, with the fixed `TextError` variants under ADR 0016. The collection
subset is `array.empty`/`len`/`get`/`push`/`set` and
`map.empty`/`get`/`insert`, with persistent semantics, checked indices, the
fixed `IndexError.OutOfBounds` variant and the Hash-capable key set under ADR
0017. Map entries retain insertion order, but no public iteration function is
available yet. `std.num` uses fixed prelude types `Result<Int, NumericError>`
and `Result<I32, NumericError>`; recoverable numeric failures do not trap. See
ADR 0015. M3.4 implements `std.fs.open`, `std.fs.read_chunk` and
`std.fs.close_read` with the affine `ReadFile` handle, fixed `FsError` variants
and generation-safe runtime table under ADR 0019. `read_chunk` borrows;
`close_read` consumes; `using` auto-closes scoped handles in reverse order.
M3.5 adds bounded `std.fs.read` under ADR 0021: it returns managed `Bytes`,
creates no handle and shares the canonical path policy. The 64 MiB
managed-allocation limit bounds a single read. Path canonicalization now
constrains both `open` and `read` under `scatto run` through provisional ADR
0020; direct execution without that policy denies reads. ADR 0022 adds
`std.fs.write_atomic` with directory roots, same-directory temp/rename and
explicit `FileWrite` permission. `std.path` and all other filesystem signatures
remain staged for M3.5 because their exact API is not yet specified. ADR 0023
adds `std.time.monotonic_ms` and `std.time.unix_ms` with the opaque monotonic
origin and signed Unix milliseconds described in 17. ADR 0024 adds
`std.env.get` with exact manifest-name allowlisting and `EnvError.Denied`.
ADR 0027 adds `std.random.secure_bytes` with a bounded managed `Bytes` result,
closed `RandomError` variants `Limit` and `Unavailable`, and no non-cryptographic
fallback. The `Random` effect is required but has no manifest capability in the
closed permission table. `std.env.args` is blocked by G020 because the
permission schema has no arguments-only request. Other modules and signatures
in this document remain staged contracts.

## JSON design

`std.json` is not implemented. The module table above specifies explicit typed
codec descriptors with "no dynamic object type", while the design below and
the signature list in 17 expose a recursive dynamic `Value` and runtime field
access. Exact `JsonError` payloads, path grammar, number semantics and limits
are also unspecified. This conflict is tracked as G024; no JSON API is claimed
available until the owner chooses one representation and completes the
contract.

No `Any`. `Value` is recursive enum `Null`, `Bool(Bool)`, `Number(JsonNumber)`, `String(String)`, `Array(Array<Value>)`, `Object(Map<String,Value>)`; JSON null is a variant, not language null. Number stores original lexical token or validated decimal representation, avoid silently converting huge integers to Float. Duplicate object keys reject by default; strict UTF-8, max depth/size configurable. Decoding validates required/missing/unknown keys per explicit schema policy, returns path-aware error. M3 start explicit per-type decoder functions, no imaginary reflection/derive macro; M5 compiler intrinsic `json.decode<T>` may use compiler-generated static codec only for supported types with explicit versioned field policy. Until then use Value and explicit decoder; no generic API promised earlier. Serialization stable order insertion by default, canonical sorted mode explicit. Do not roundtrip native memory. Never log entire JSON error containing credentials.

## Networking design

Standard HTTP uses mature Rust stack candidates (hyper/reqwest/rustls, select after prototype), default verified TLS, bounded body/decompression, deadline, redirect policy, cancellation, connection pooling with per-host limits; no implicit retries on non-idempotent operations, no disabling verification in normal API. HTTP/1.1 + HTTP/2 initially only once tests pass; HTTP/3 optional package. Server request body streaming, graceful shutdown, header/body/time limits, typed status/headers; no web framework baked into compiler. Advanced transport settings live in optional `net` package. Native adapters return typed error, never expose Rust ABI. Use local TLS fixtures in tests, no live websites necessary. Cryptography only audited libraries; library licenses and CVEs reviewed. Database adapters parameterize queries, explicit transaction, roll back on unfinished using; migrations separate tool, no automatic destructive operations.
