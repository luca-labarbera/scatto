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
| `std.time.sleep` | X3.18 | cancellable monotonic sleep in async functions via `await`, with Clock and Task effects |
| `std.json` | M3 | bounded parser, encoder and typed construction over opaque `Value`, path-aware `JsonError`, typed access to object fields and arrays; generic codecs deferred |
| `std.compress` | X3.20 | bounded single-member gzip and zlib on Bytes via the optional static adapter |
| `std.toml` | X3.17 | bounded parser, typed String/Int/Bool lookup, and scalar schema validation with explicit defaults |
| `std.log` | M3 | structured logs, redact secrets, Console effect |
| `std.cli` | M3 | typed args/options, help, validation, no reflection requirement |
| `std.crypto` | M4 | hash/HMAC/secure random; mature native implementation, no homemade crypto |
| `std.net`, `std.http` | M4 | sockets/basic HTTP client/server, TLS verification, bounded streams; ADR 0066 verifies the internal transport, ADR 0067 executes the bounded GET/body/close surface and ADR 0083 adds immutable options/custom headers, with advanced net settings still staged |
| `std.task` | M4 | affine tasks; `await`-only `join2`, `try_join2`, monotonic `timeout`; cancellation; arbitrary bounded scope deferred |
| `std.test` | M1+ | compiler-discovered test functions in tests directory, deterministic runner |
| `std.sql` | M5 | driver-independent closed `SqlValue` codecs; positional typed parameters, explicit schema policy, no string interpolation SQL or inferred rows |

Detailed signatures in 17; APIs not listed are not assumed. M1 bootstrap `std.io` effect checker limited to Console (full finite set M3). `std.test` recognizes parameterless `test_*() -> Unit` functions in `tests/` modules with no syntax attributes. Its M1 signatures are `assert_eq_int(expected: Int, actual: Int) -> Unit` and `assert_bool(condition: Bool) -> Unit`; both are effect-free from the language view and lower to stable runtime assertions. Failure writes `scatto test assertion failed: expected E, found A` or `scatto test assertion failed: condition is false` and exits that isolated test process with 1. Tests run sequentially by sorted source path and declaration order, with one process per test and a manifest-configured timeout. Failure snapshots are escaped and bounded. Test modules may import public project modules; no private access magic. Later property testing is an external package.

Implemented status (2026-12-01): `std.io.print_int`, `std.io.print`, the
initial `std.text` subset, the testing-only `std.test` assertions, the five
`std.num` helpers and the documented `std.array`/`std.map` subset are
available. The text subset is `char_count`, `slice_bytes`, `from_utf8` and
`to_utf8`, with the fixed `TextError` variants under ADR 0016. The collection
subset is `array.empty`/`len`/`get`/`push`/`set` and
`map.empty`/`len`/`get`/`insert`/`remove`, with persistent semantics, checked indices, the
fixed `IndexError.OutOfBounds` variant and the Hash-capable key set under ADR
0017. Map entries retain insertion order, but no public iteration function is
available yet. ADR 0093 adds `for value in array { ... }` over `Array<T>`.
[ADR 0178](../adr/0178-be03-array-slice.md) adds pure `std.array.slice` for
checked half-open intervals over immutable arrays. The result retains element
order and invalid bounds yield `IndexError.OutOfBounds`.

[ADR 0180](../adr/0180-be03-array-reverse.md) adds pure
`std.array.reverse` with the same element type and immutable value semantics.

[ADR 0181](../adr/0181-be03-array-concat.md) adds pure `std.array.concat`
with a typed limit checked before allocation.

[ADR 0182](../adr/0182-be03-map-values.md) adds pure `std.map.values`
for immutable snapshots of the current values in insertion order.

[ADR 0184](../adr/0184-be03-map-entries.md) adds pure `std.map.entries`
for immutable key/value pairs in insertion order.

[ADR 0196](../adr/0196-be03-array-contains.md) adds pure `std.array.contains`
for elements that support the existing `==` operation.

ADR 0094 adds the pure `std.array.is_empty` predicate with the existing runtime
ABI. Map and integer-range iteration remain staged. `std.num` uses fixed
prelude types `Result<Int, NumericError>`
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
explicit `FileWrite` permission. ADR 0059 adds the pure `std.path` subset:
POSIX lexical normalization, join, parent, file name, extension, stem and
absolute-path detection over `String`, with closed `PathError` variants
`Invalid` and `TooLong` and no filesystem or capability access. Other
filesystem signatures remain staged. ADR 0023
adds `std.time.monotonic_ms` and `std.time.unix_ms` with the opaque monotonic
origin and signed Unix milliseconds described in 17. ADR 0024 adds
`std.env.get` with exact manifest-name allowlisting and `EnvError.Denied`.
ADR 0027 adds `std.random.secure_bytes` with a bounded managed `Bytes` result,
closed `RandomError` variants `Limit` and `Unavailable`, and no non-cryptographic
fallback. The `Random` effect is required but has no manifest capability in the
closed permission table. ADR 0028 adds the five documented `std.json`
functions over an opaque managed `Value`, with six path-carrying `JsonError`
variants, RFC 6901 paths and fixed parse/serialization limits. Owner-approved
ADR 0135/D173 adds read-only `array_len` and `array_get` access to parsed JSON
arrays; they share the immutable document and report wrong-type/index failures
with RFC 6901 paths. Owner-approved ADR 0137/D175 adds strict Bool/Float
decoders and `is_null` under runtime ABI 0.36.0; construction and typed record
decoding remain separate work. Owner-authorized ADR 0140/D178 adds object-key
presence; ADR 0141/D179 adds object length under runtime ABI 0.40.0. ADR 0029
adds `std.env.args` with an arguments-only manifest request, UTF-8-only bounded
values and no environment-variable exposure. Other modules and signatures in
this document remain staged contracts.

## SQL values and codecs (M5.5 first slice)

`SqlValue` is a closed opaque prelude type with exactly six constructors:
Null, Int, Float, Text, Blob and Bool. The driver-independent `std.sql`
namespace owns these codec operations:

```text
std.sql.null_value() -> SqlValue
std.sql.int_value(value: Int) -> SqlValue
std.sql.float_value(value: Float) -> SqlValue
std.sql.text_value(value: String) -> SqlValue
std.sql.blob_value(value: Bytes) -> SqlValue
std.sql.bool_value(value: Bool) -> SqlValue
std.sql.as_int(value: SqlValue) -> Result<Int, DbError>
std.sql.as_float(value: SqlValue) -> Result<Float, DbError>
std.sql.as_text(value: SqlValue) -> Result<String, DbError>
std.sql.as_blob(value: SqlValue) -> Result<Bytes, DbError>
std.sql.as_bool(value: SqlValue) -> Result<Bool, DbError>
std.sql.as_optional_int(value: SqlValue) -> Result<Option<Int>, DbError>
std.sql.as_optional_float(value: SqlValue) -> Result<Option<Float>, DbError>
std.sql.as_optional_text(value: SqlValue) -> Result<Option<String>, DbError>
std.sql.as_optional_blob(value: SqlValue) -> Result<Option<Bytes>, DbError>
std.sql.as_optional_bool(value: SqlValue) -> Result<Option<Bool>, DbError>
std.sql.is_null(value: SqlValue) -> Bool
std.sql.null_kind() -> SqlKind
std.sql.int_kind() -> SqlKind
std.sql.float_kind() -> SqlKind
std.sql.text_kind() -> SqlKind
std.sql.blob_kind() -> SqlKind
std.sql.bool_kind() -> SqlKind
std.sql.nullable_kind(kind: SqlKind) -> SqlKind
std.sql.validate_row(row: Array<SqlValue>, schema: Array<SqlKind>) -> Result<Unit, DbError>
```

Constructors are pure and produce the opaque value they return. The original
exact `as_*` operations decode only their matching tag and return
`DbError.TypeMismatch` for any other tag; no numeric, text, Bool or NULL
coercions are implicit.
`is_null` returns true only for the Null tag and false for each other
well-formed `SqlValue`. Float values must be finite; text and blobs preserve
their UTF-8 string and byte contents respectively.

D166 adds exact optional decoders. Each `as_optional_T` returns `Ok(None)` for
the Null tag, `Ok(Some(value))` for exactly the matching `T` tag, and
`DbError.TypeMismatch` for any other tag. Existing `as_*` decoders stay exact
and continue to reject Null. In particular, `as_optional_bool` accepts the
closed SqlValue Bool tag only; a SQLite INTEGER 0 or 1 remains `SqlValue.Int`.

`std.sqlite` retains these same twelve names as compatibility exports during
the SQLite transition. Both namespaces use the exact same `SqlValue` type
identity, payload representation, validation and runtime operation; importing
both does not create duplicate or convertible value types. SQLite operations
continue to accept `Array<SqlValue>` and bind values positionally. SQL text is
not a value codec: callers must bind values rather than interpolate them.

Codec calls add no `Database`, `FileRead` or `FileWrite` effect and do not
require a `std.sqlite` source import. In this first native implementation,
their runtime entrypoint shares the SQLite dispatcher, so programs that call
`std.sql` codecs must still link the optional SQLite adapter archive. Splitting
the codec runtime from the database adapter is a follow-up packaging task; the
source API and value identity are driver-neutral.

SQLite has storage classes NULL, INTEGER, REAL, TEXT and BLOB; it has no Bool
storage class. `std.sql.bool_value` binds as INTEGER 0 or 1. A queried SQLite
INTEGER is represented as `SqlValue.Int`, including 0 and 1, so `as_bool` on
that result returns `DbError.TypeMismatch`; callers must explicitly use
`as_int` and decide how to interpret it. Backend statement policy, parameter
count and size limits, copied result bounds and storage-class validation remain
in force.

Rows remain `Array<Array<SqlValue>>`. A caller may write an explicit typed
decoder for a query projection: check `array.len(row)` against the expected
column count, retrieve each position with `array.get`, decode it with the
matching `sql.as_*` function, then construct the caller's record. SQL
projection order and decoder positions form the schema contract. Missing
positions return `DbError.NotFound`; wrong arity or storage tags return
`DbError.TypeMismatch`. No column names are returned, and no mapper is
generated automatically. ADR 0106/D144 records this explicit decoding
contract; the CLI SQL fixture exercises a two-column Int/Text projection.

`SqlKind` is a closed opaque descriptor; only its constructors above can
create one, and it cannot be converted to an integer. `nullable_kind(kind)`
marks the given tag as accepting either that exact tag or Null in one column.
It is idempotent; `nullable_kind(null_kind())` remains Null-only. It performs
no coercion and does not change `SqlValue` representations. `validate_row`
requires exact width and matching per-position tags, except that a nullable
descriptor also permits Null. Every other mismatch returns
`DbError.TypeMismatch`; validation performs no allocation. These descriptors
do not infer SQL schemas or generate record decoders.

ADR 0128/D166 records the nullable codec contract. Declarative record mapping,
reflection, query binding and migrations remain separate features.

This slice does not define a driver trait, generic query API, schema inference,
reflection, transactions or migrations. Reusable SQLite statements are a
separate approved `std.sqlite` resource contract under ADR 0124; they do not
change this driver-independent codec or positional row-decoding contract.

## Reusable SQLite statements (M6.2 / D162, implemented; milestone in progress)

ADR 0124 approves an affine, connection-bound `Statement` for repeated
parameterized operations:

```text
std.sqlite.prepare(connection: Connection, sql: String) -> Result<Statement, DbError>
std.sqlite.statement_query(statement: Statement, parameters: Array<SqlValue>) -> Result<Array<Array<SqlValue>>, DbError>
std.sqlite.statement_execute(statement: Statement, parameters: Array<SqlValue>) -> Result<Int, DbError>
std.sqlite.close_statement(statement: Statement) -> Result<Unit, DbError>
```

All four operations have `Database`, `FileRead` and `FileWrite` effects.
`prepare` validates one nonempty SQL statement within the existing 1 MiB
limit and does not execute it. The resulting local resource supports `using`,
is affine, and cannot be copied, captured, stored in an aggregate or kept
across an async checkpoint. It belongs to the exact generation of the
connection that prepared it. The contract allows at most 64 live statement
handles per connection.

Each use checks the handle generations and exact SQL parameter count, binds
the supplied `SqlValue`s positionally, and clears bindings after success or
failure. `statement_query` accepts only read-only SQL and returns copied,
bounded positional rows (`Array<Array<SqlValue>>`) under the existing SQLite
row, column and transfer limits. `statement_execute` uses the existing SQL
authorizer and returns the affected-row count. Closing a statement consumes
it. Closing its connection invalidates all child statements; later use of a
previously issued statement token after explicit close, parent close or
generation reuse returns `DbError.Closed`. Malformed, foreign, out-of-range or
future-generation tokens return `DbError.InvalidHandle`.

D162 is implemented and locally verified; focused test and tool results are
recorded in [STATUS.md](../STATUS.md). The opt-in `statement-scalar-v1`
cross-language profile completed 20 warmups and 20 measured samples per
variant on AC power. Scatto was 12.8% slower than Rust `query_row` and 31.1%
slower than Rust `prepare_cached`, but faster than Go/Python for that workload.
See the benchmark README and raw artifacts; no general speed claim is made.
The wider M6.2 milestone remains in progress. This D162 slice does not add
schema binding, an explicit stale-schema error, transactions, migrations,
reflection or generated row mapping. D165/ADR 0127 separately defines cached
statement reprepare after schema changes.

## SQLite source transactions (M6.2 / D163, implemented; milestone in progress)

ADR 0125 approves a connection-owned affine transaction resource:

```text
std.sqlite.begin(connection: Connection) -> Result<Transaction, DbError>
std.sqlite.commit(transaction: Transaction) -> Result<Unit, DbError>
std.sqlite.rollback(transaction: Transaction) -> Result<Unit, DbError>
```

The API permits one active transaction per connection. Query, execute and
prepared-`Statement` operations on that connection participate in it. Commit
and rollback consume an ordinary `let` transaction; `using` performs
best-effort rollback on scope exit and is rollback-only. Parent connection
close invalidates the transaction token. Transactions cannot cross an async
checkpoint. The adapter ABI advances to v5; the runtime ABI remains unchanged.
Debug and Release source execution, adapter error recovery, compiler
diagnostics and a copied Release executable smoke pass on macOS arm64 and
local `linux/amd64` emulation on ARM. Native x86_64 hardware remains untested;
M6.2 stays in progress. See [STATUS.md](../STATUS.md) for verification details.

## Prepared scalar SQLite statement query (M6.2 / D164, owner-approved)

`std.sqlite.statement_query_int2(statement, first, second)` borrows a prepared
`Statement`, binds exactly two `Int` values and returns a scalar `Int` in a
`Result`. It uses the same read-only, arity, one-column, INTEGER-storage and
`NotFound` rules as `query_int2`, without materializing query rows or
`SqlValue` arrays. Its effects remain `[Database, FileRead, FileWrite]` to
preserve the WAL/SHM sidecar policy.

D164 advances the optional adapter ABI to v6, operation 34; the runtime ABI
and affine Statement ownership remain unchanged. Owner approval was recorded
on 2026-12-03. Its 20x20 AC benchmark
measured parity with Rust `prepare_cached` and 13.9% lower wall time than Rust
`query_row` for this workload. See the benchmark README and raw records; this
is not a general language-performance claim. Source and adapter tests pass
under local OrbStack `linux/amd64` emulation; native x86_64 hardware remains
untested.

## Cached statement behavior after schema changes (M6.2 / D165)

Owner-approved D165/ADR 0127 defines the behavior when a prepared `Statement`
is reused after a database schema change. SQLite may transparently reprepare
the cached SQL. If it remains valid, the query returns the current positional
projection; callers use their explicit D144 decoder or D145
`std.sql.validate_row` to detect width/tag changes. If the SQL is no longer
valid, the existing `DbError.Sqlite` mapping is returned. There is no
`StaleSchema` variant, new source operation, or ABI change. Declarative schema
binding and migrations remain staged.

## App-owned SQLite migrations (M6.2 / D167)

Owner-approved D167/ADR 0129 keeps migration sequencing and version history in
application source. Applications can use `std.sqlite.execute/query` and
`std.sqlite.Transaction` to run each versioned schema change and its ledger
update in one explicit transaction. A failure rolls back only that step;
earlier committed migrations remain applied. The application invokes its
migration functions explicitly. Scatto provides no migration resource,
discovery, automatic startup execution, checksum guarantee or down migration.
See the `.sctt` integration example and [STATUS.md](../STATUS.md) for the
verified application-owned pattern.

## Bounded charset decoding (X3.14)

`std.text.decode(Bytes, String) -> Result<String, CharsetError>` handles UTF-8,
Windows-1252 and UTF-16 LE/BE. A supported BOM selects the decoder and is
removed. Otherwise the supplied charset selects the decoder, with an empty
label defaulting to UTF-8. Both input and UTF-8 output are capped at 16 MiB.
The closed errors are `UnknownEncoding`, `InvalidSequence` and `Limit`.
See [ADR 0143](../adr/0143-bounded-charset-decoding.md) for accepted labels and
byte decoding rules.

`std.text.decode_http(Bytes, Array<String>) -> Result<String, CharsetError>`
accepts all the values of an HTTP response's `Content-Type` header. It uses
the same decoder with a UTF-8 default when the header has no charset. A
malformed or repeated declaration yields `InvalidSequence`. See [ADR 0174](../adr/0174-http-content-type-charset.md).

`std.text.decode_html(Bytes, Array<String>) -> Result<String, CharsetError>`
also inspects the initial HTML head when a BOM and transport charset are
absent. It scans at most 1,024 bytes. Pass an empty array for a local file.
Use the decoded String with `std.html.parse`. See [ADR 0177](../adr/0177-bounded-html-charset-discovery.md).

## JSON design

ADR 0028 resolves G024 provisionally for this slice by implementing the more
concrete five-function signature set. `Value` is a fixed built-in managed type
and is opaque at the source boundary. Programs use library functions to create
and inspect values. The runtime stores one immutable flat document with tagged Null, Bool, Number, String, Array and
Object nodes. `JsonNumber` is internal and the original valid JSON number
token is preserved; parsing never narrows through floating point.

`JsonError` is a fixed prelude enum with
`Syntax(path)`, `MissingField(path)`, `WrongType(path)`, `Range(path)`,
`Limit(path)` and `DuplicateKey(path)`. Paths use RFC 6901 JSON Pointer;
object keys escape `~` as `~0` and `/` as `~1`. Duplicate decoded object keys
are rejected. Input and parsed documents are bounded to 64 MiB, nesting to 128
containers and documents to 1,000,000 nodes. Error paths are bounded to 1 MiB.
`as_int` accepts only an exact base-10 signed 64-bit integer token; fractions,
exponent tokens and out-of-range values return `Range`. `stringify` emits
compact JSON, preserves object insertion order and number tokens, and escapes
the required JSON control characters. No sorted-mode argument is added because
no documented signature accepts one.

Owner-authorized D178/ADR 0140 adds
`std.json.has_field(value: Value, name: String) -> Result<Bool, JsonError>`.
It returns `Ok(false)` for an absent member, `Ok(true)` for an exact decoded
key, and `WrongType` at the selected RFC 6901 path when the value is not an
object. It reads the existing document; it does not allocate a JSON node or
change the missing-field behavior of `json.field`. Runtime ABI advances to
`0.39.0` after D177's Map key API.

Owner-authorized D179/ADR 0141 adds
`std.json.object_len(value: Value) -> Result<Int, JsonError>`. It returns the
number of members for an object, including zero for an empty object, and
returns path-aware `WrongType` for any other JSON node. The runtime reads the
same immutable document without constructing a node or exposing object keys;
runtime ABI advances to `0.40.0`.

D180/ADR 0142 adds `std.json.object_keys(Value) -> Result<Array<String>, JsonError>`.
It copies decoded keys in document order, returns an empty array for an empty
object and reports `WrongType` at the selected path for non-objects.

D202/ADR 0166 adds typed scalar, empty-array and empty-object constructors,
plus immutable `array_append` and `object_set`. Both return a fresh bounded
`Value`. Key replacement uses the exact decoded name and preserves its slot.
The [library signatures](17-library-api.md) include all nine operations.

D203/ADR 0167 adds pure `json.decode<T>(String) -> Result<T, JsonError>`.
It uses a compiler-generated descriptor for the explicit concrete target.
The [library guide](17-library-api.md#typed-json-decoding) specifies the wire
shapes, public field rules and path-aware errors. Use `object_keys` and `field`
when inspecting an object dynamically. D206/ADR 0170 adds pure `json.encode<T>`
with the same wire profile, compact output and bounds for a typed round-trip.
See the [encoding guide](17-library-api.md#typed-json-encoding).

## HTML

`std.html` accepts decoded Unicode text. `parse` returns an immutable
`HtmlDocument` and `select` returns an `Array<HtmlNode>` in document order.
The selector subset includes tag names, `*`, IDs, classes, attribute
presence and equality, and child and descendant combinators. Invalid and
unsupported syntax returns `HtmlError.InvalidSelector` with its byte offset.

`text` concatenates descendant text in document order and
`attribute` returns `Some(value)` for a present attribute, including the
empty string, or `None` if it is absent. Nodes keep their document alive.
Parsing and selection are pure, and keep the input, DOM and output limits
specified in ADR 0144 and ADR 0145.

## Regular expressions

`std.regex.compile` accepts a UTF-8 pattern and returns a reusable
`RegexPattern`. `is_match` tests for any match, `find` returns the first
match as `Option<String>`, and `replace_all` replaces non-overlapping
matches with a literal String. The pure operations report `RegexError`
for invalid syntax or when a limit is exceeded. A first match of length zero
is present and distinct from a missing match. See ADR 0146 for limits.

## TOML configuration

`std.toml` parses a String into an immutable `TomlDocument`. The typed
getters read String, Int and Bool values at exact table paths. Callers handle
errors and choose their own defaults. This library reads no environment,
files or secrets. See [the library API](17-library-api.md#toml-configuration-x317)
and [ADR 0152](../adr/0152-bounded-toml-configuration.md).

## Networking design

Standard HTTP uses mature Rust stack candidates (hyper/reqwest/rustls, select after prototype), default verified TLS, bounded body/decompression, deadline, redirect policy, cancellation, connection pooling with per-host limits; no implicit retries on non-idempotent operations, no disabling verification in normal API. HTTP/1.1 + HTTP/2 initially only once tests pass; HTTP/3 optional package. Server request body streaming, graceful shutdown, header/body/time limits, typed status/headers; no web framework baked into compiler. Advanced transport settings live in optional `net` package. Native adapters return typed error, never expose Rust ABI. Use local TLS fixtures in tests, no live websites necessary. Cryptography only audited libraries; library licenses and CVEs reviewed. Database adapters parameterize queries, explicit transaction, roll back on unfinished using; migrations separate tool, no automatic destructive operations.
`std.map.contains_key<K: Hash,V>(m: Map<K,V>, key: K) -> Bool` is available
under ADR 0096/D134. It shares the checked native lookup with `map.get`, returns
only membership and adds no runtime ABI symbol. D171/ADR 0133 adds
`std.map.len<K: Hash,V>(m: Map<K,V>) -> Int`; it returns distinct-key count,
not capacity. Replacing a value keeps the count unchanged. It is pure and
non-allocating, backed by runtime ABI 0.34.0. Owner-approved D174/ADR 0136
adds pure `std.map.remove`: it leaves the source unchanged, preserves the
relative order of remaining entries, and returns the original Map without
allocation when the key is absent. Runtime ABI 0.37.0 adds its checked native
entry; Map layout is unchanged. Map iteration and other collection APIs
remain staged. Owner-authorized D176/ADR 0138 adds pure `std.map.is_empty`
using the existing logical length operation, without a new runtime ABI symbol.
D177/ADR 0139 adds pure `std.map.keys`, returning a managed Array snapshot in
insertion order. Runtime ABI 0.38.0 validates both descriptors and preserves
managed key liveness during the copy. Public Map iteration remains staged.
