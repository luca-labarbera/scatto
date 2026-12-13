# API contracts for initial libraries

Design signatures; implementation must preserve exact types/effects unless ADR. These are not available packages. Module qualifiers omitted for local types. Generic APIs available only after M2. Public enum error variants listed as minimum; exact payload layout chosen before implementation with fixtures. All returned strings/bytes immutable. No extension methods or implicit error conversions. For resource operations `borrow` in prose is trusted adapter metadata, not language syntax. `Unit` return for infallible operations only; failed I/O always Result. Generic callbacks and stream types require later grammar/ownership ADR; do not invent signatures with unsupported function type syntax.

## std core

```text
std.io.print(text: String) -> Unit effects [Console]         # M3
std.io.print_int(n: Int) -> Unit effects [Console]          # M1
std.num.checked_add(a: Int, b: Int) -> Result<Int, NumericError>
std.num.checked_sub(a: Int, b: Int) -> Result<Int, NumericError>
std.num.checked_mul(a: Int, b: Int) -> Result<Int, NumericError>
std.num.checked_div(a: Int, b: Int) -> Result<Int, NumericError>
std.num.to_i32(n: Int) -> Result<I32, NumericError>
std.text.char_count(s: String) -> Int
std.text.slice_bytes(s: String, start: Int, end: Int) -> Result<String, TextError>
std.text.from_utf8(b: Bytes) -> Result<String, TextError>
std.text.decode(input: Bytes, charset: String) -> Result<String, CharsetError>
std.text.decode_http(input: Bytes, content_types: Array<String>) -> Result<String, CharsetError>
std.text.decode_html(input: Bytes, content_types: Array<String>) -> Result<String, CharsetError>
std.text.to_utf8(s: String) -> Bytes
std.array.empty<T>() -> Array<T>
std.array.len<T>(xs: Array<T>) -> Int
std.array.is_empty<T>(xs: Array<T>) -> Bool
std.array.get<T>(xs: Array<T>, i: Int) -> Option<T>
std.array.push<T>(xs: Array<T>, x: T) -> Array<T>
std.array.set<T>(xs: Array<T>, i: Int, x: T) -> Result<Array<T>, IndexError>
std.array.slice<T>(xs: Array<T>, start: Int, end: Int) -> Result<Array<T>, IndexError>
std.array.reverse<T>(xs: Array<T>) -> Array<T>
std.array.concat<T>(left: Array<T>, right: Array<T>) -> Result<Array<T>, CollectionError>
std.array.contains<T: Eq>(xs: Array<T>, needle: T) -> Bool
std.map.empty<K: Hash,V>() -> Map<K,V>
std.map.len<K: Hash,V>(m: Map<K,V>) -> Int
std.map.is_empty<K: Hash,V>(m: Map<K,V>) -> Bool
std.map.keys<K: Hash,V>(m: Map<K,V>) -> Array<K>
std.map.values<K: Hash,V>(m: Map<K,V>) -> Array<V>
std.map.entries<K: Hash,V>(m: Map<K,V>) -> Array<(K,V)>
std.map.get<K: Hash,V>(m: Map<K,V>, key: K) -> Option<V>
std.map.contains_key<K: Hash,V>(m: Map<K,V>, key: K) -> Bool
std.map.insert<K: Hash,V>(m: Map<K,V>, key: K, value: V) -> Map<K,V>
std.map.remove<K: Hash,V>(m: Map<K,V>, key: K) -> Map<K,V>
```

Numeric errors Overflow, DivisionByZero, OutOfRange, NotIntegral. TextError InvalidUtf8, InvalidBoundary, OutOfRange. Half-open byte ranges, get out of range None, set out of range Err; array push no mutation of original. Hash implies equality capability for allowed key types. Console print emits newline, terminal failure in first intrinsic may trap; production fallible writer API separate.

D214 adds the pure `array.slice` operation. The result contains elements from
`start` up to but excluding `end`. Bounds must satisfy
`0 <= start <= end <= array.len(xs)` and other bounds return
`IndexError.OutOfBounds`. Equal bounds produce an empty array.

D216 adds pure `array.reverse`, preserving the source order for its aliases
and returning the same elements in reverse order.

D217 adds pure `array.concat`. It returns left elements followed by right
elements and preserves both input arrays. A result above the managed
allocation cap returns `CollectionError.Limit`.

D218 adds pure `map.values`. A replacement supplies the current value at
the key’s original insertion position. The values form an immutable array.

D220 adds pure `map.entries` for immutable `(K, V)` pairs in the same
insertion order, with the retained key and current value.

D232 adds pure `array.contains`. It returns true on the first element equal
to the needle, using the same rules as `==`. The bound describes the built-in
equality capability for concrete element types.

D210 adds `decode_http`. Copy the values with
`http.response_header_values(response, "content-type")` before awaiting
`http.body_bytes`. A missing declaration defaults to UTF-8. With valid
metadata, a supported BOM takes precedence. Malformed or repeated declarations
return `CharsetError.InvalidSequence`. The field limit is 4,096 bytes. The
body and decoded output limits are each 16 MiB. See [ADR 0174](../adr/0174-http-content-type-charset.md).

D213 adds `decode_html`. With valid header metadata, it tries a supported BOM,
the HTTP charset, then `meta charset` or `meta http-equiv="content-type"` in
the initial head. The scan is limited to 1,024 original bytes. Pass an empty
array for bytes without an HTTP header. See [ADR 0177](../adr/0177-bounded-html-charset-discovery.md).

Status (2026-12-01): the five `std.num` signatures above are implemented as
compiler builtins under ADR 0015. `NumericError` is a fixed prelude algebraic
type with variants `Overflow`, `DivisionByZero`, `OutOfRange` and
`NotIntegral`. The testing-only `std.test` subset and `std.io.print_int` remain
implemented. M3.1 adds `std.io.print` and the four `std.text` signatures shown
above as compiler/runtime builtins with the fixed `TextError` type under ADR
0016. The M3.1 surface has no constructor for arbitrary invalid Bytes, so a
Scatto program cannot yet produce `TextError.InvalidUtf8` from source; the
runtime conversion path is tested directly. M3.2 adds the initial `std.array`
and `std.map` compiler/runtime builtins under provisional ADR 0017.
ADR 0094 adds the pure `std.array.is_empty` predicate using the existing length
operation. `IndexError` is a fixed prelude enum with the sole variant
`OutOfBounds`; Array/Map updates return new immutable values. Hash keys are
limited to `Bool`, fixed-width integers, `String` and `Bytes`. Map insertion
order is preserved by Map snapshots and direct iteration. ADR 0093 enables
`for value in array`. ADR 0197 adds `for pair in map` and
`for i in range(start, end)`, with no intermediate collection allocation.
D171/ADR 0133 adds `std.map.len`: it returns the logical number
of distinct keys, is pure and non-allocating, and does not expose hash-table
capacity. Runtime ABI advances to `0.34.0` for its checked native entry point.
Owner-approved D174/ADR 0136 adds pure `std.map.remove`: it preserves the
source and insertion order, and a missing key returns an observationally
equal Map without allocating. Its checked runtime entry is ABI `0.37.0`. The JSON array and scalar accessor
signatures are owner-approved under D173/D175.
Owner-authorized D176/ADR 0138 adds pure `std.map.is_empty`, derived from the
logical Map length and without an ABI change.
Owner-authorized D177/ADR 0139 adds pure `std.map.keys`: it returns a new
immutable Array containing keys in insertion order, preserving the source Map
and its aliases. Managed String/Bytes keys remain live through GC because the
result Array uses the exact key descriptor. This snapshots keys; it does not
enable `for key in map` iteration.
Remaining unlisted signatures in this document remain design contracts.

M3.4 implements the three `std.fs` resource functions shown below as compiler
builtins with a generation-safe opaque `ReadFile` handle under provisional ADR
0019. `read_chunk` is a trusted borrowed operation, `close_read` consumes, and
`using` supplies best-effort reverse-order cleanup. Negative or oversized read
limits return `FsError.Limit` before allocation; EOF is `Ok` with empty `Bytes`.
`std.fs.read` is implemented by the M3.5 whole-file adapter under ADR 0021.
`std.fs.write_atomic` is implemented by ADR 0022 with directory-only write
roots and same-directory temp/rename. `std.path` and all other filesystem
signatures remain M3.5 contracts. The M3.4 adapter alone did not enforce
manifest path values or canonical roots.

The M3.5 path-policy slice applies canonical `filesystem_read` roots to
`std.fs.open` and `std.fs.read` during `scatto run` under provisional ADR 0020.
Directory roots permit descendants, file roots permit one exact file, and
missing policy or an outside target returns `FsError.Denied`. The
canonical-check/open sequence still has a TOCTOU window. For
`filesystem_write`, roots are directories; the destination parent must resolve
below one such root and a final symlink is rejected. Atomic replacement does not
promise crash durability.

ADR 0023 implements `std.time.monotonic_ms()` and `std.time.unix_ms()` with the
documented `Clock` effect. The monotonic origin is process-local and opaque;
Unix milliseconds are signed. Clock access has no manifest capability, and
deterministic clock injection remains testkit work.

ADR 0024 implements `std.env.get(name)` with the documented `Env` effect. An
authorized present variable returns `Ok(Some(value))`, an authorized absent
variable returns `Ok(None)`, and an unauthorized name returns
`Err(EnvError.Denied)`. The fixed `EnvError` type currently has only the
`Denied` variant. The runner forwards only exact manifest-authorized names
after the operator grant; direct execution denies lookup. ADR 0029 implements
`std.env.args()` under `[permissions] args = true`; the result contains the
arguments after the executable path in order, with empty arguments preserved.
The [CLI arguments recipe](../examples/extensions/cli-arguments/src/main.sctt)
uses `array.get(env.args(), 0)` to distinguish an empty argument from an
absent one. Retrieve the full project with `scatto recipes show cli/arguments`.
Arguments must be UTF-8, at most 4,096 in number and at most 64 MiB in total.
The runner adds the internal `SCATTO_ENV_ARGS_ALLOWED` marker only after the
request and operator grant; `std.env.get` cannot see it. Direct execution
fails closed with runtime exit code `70`.

## std I/O and data

```text
std.fs.read(path: String, max_bytes: Int) -> Result<Bytes, FsError> effects [FileRead]
std.fs.write_atomic(path: String, data: Bytes) -> Result<Unit, FsError> effects [FileWrite]
std.fs.open(path: String) -> Result<ReadFile, FsError> effects [FileRead]
std.fs.read_chunk(file: ReadFile, max_bytes: Int) -> Result<Bytes, FsError> effects [FileRead]
std.fs.close_read(file: ReadFile) -> Unit effects [FileRead]
std.path.normalize(path: String) -> Result<String, PathError>
std.path.join(base: String, child: String) -> Result<String, PathError>
std.path.parent(path: String) -> Result<Option<String>, PathError>
std.path.file_name(path: String) -> Result<Option<String>, PathError>
std.path.extension(path: String) -> Result<Option<String>, PathError>
std.path.stem(path: String) -> Result<Option<String>, PathError>
std.path.is_absolute(path: String) -> Result<Bool, PathError>
std.env.get(name: String) -> Result<Option<String>, EnvError> effects [Env]
std.env.args() -> Array<String> effects [Env]
std.time.monotonic_ms() -> Int effects [Clock]
std.time.unix_ms() -> Int effects [Clock]
await std.time.sleep(delay_ms: Int) -> Result<Unit, TaskError> effects [Clock, Task]
std.random.secure_bytes(n: Int) -> Result<Bytes, RandomError> effects [Random]
std.json.parse(input: String) -> Result<Value, JsonError>
std.json.decode<T>(text: String) -> Result<T, JsonError>
std.json.encode<T>(value: T) -> Result<String, JsonError>
std.json.null_value() -> Result<Value, JsonError>
std.json.bool_value(value: Bool) -> Result<Value, JsonError>
std.json.int_value(value: Int) -> Result<Value, JsonError>
std.json.float_value(value: Float) -> Result<Value, JsonError>
std.json.string_value(value: String) -> Result<Value, JsonError>
std.json.array() -> Result<Value, JsonError>
std.json.object() -> Result<Value, JsonError>
std.json.array_append(array: Value, value: Value) -> Result<Value, JsonError>
std.json.object_set(object: Value, key: String, value: Value) -> Result<Value, JsonError>
std.json.stringify(value: Value) -> Result<String, JsonError>
std.json.field(value: Value, name: String) -> Result<Value, JsonError>
std.json.has_field(value: Value, name: String) -> Result<Bool, JsonError>
std.json.object_len(value: Value) -> Result<Int, JsonError>
std.json.object_keys(value: Value) -> Result<Array<String>, JsonError>
std.json.as_string(value: Value) -> Result<String, JsonError>
std.json.as_int(value: Value) -> Result<Int, JsonError>
std.json.array_len(value: Value) -> Result<Int, JsonError>
std.json.array_get(value: Value, index: Int) -> Result<Value, JsonError>
std.json.as_bool(value: Value) -> Result<Bool, JsonError>
std.json.as_float(value: Value) -> Result<Float, JsonError>
std.json.is_null(value: Value) -> Bool
await std.task.join2(a: Task<A>, b: Task<B>) -> Result<(A, B), TaskError>
await std.task.try_join2(
    a: Task<Result<A, E>>,
    b: Task<Result<B, E>>,
) -> Result<Result<(A, B), E>, TaskError>
await std.task.timeout(task: Task<T>, timeout_ms: Int) -> Result<T, TaskError>
```

`time.sleep` may appear as the direct operand of `await` in an async function.
A zero delay returns `Ok(())`. A negative or unrepresentable delay returns
`InvalidTimeout`. A positive delay parks the task until its monotonic
deadline. The task timer shares the existing limit and cancellation cleanup.
See [ADR 0153](../adr/0153-cancellable-monotonic-sleep.md).

The three `std.task` signatures are compiler-recognised intrinsics, valid only
as the direct operand of `await`; ordinary functions still cannot accept or
return tasks. They consume both affine operands. `join2` preserves application
errors as values, `try_join2` requires the same `E` on both child `Result`s and
is fail-fast on the first observed `Err`, and `timeout` uses a monotonic
millisecond deadline. `TaskError` is the closed enum
`{ Cancelled, Timeout, InvalidTimeout, Limit }`. Zero timeout does not start
the child; negative or overflowing deadlines return `InvalidTimeout`. The
first observed terminal cause wins, sibling cancellation is followed by
terminal cleanup, and no arbitrary scope or N>1 parallelism is implied.

ReadFile affine; read_chunk borrows, close_read consumes. EOF empty Bytes, error never empty fabricated result. FsError NotFound, Denied, Limit, InvalidPath, IO; atomic write temp in same directory then rename, sync durability separate documented policy. `read` limit enforced before allocation, negative limits error. `std.path` is pure: `/` is the only separator, backslash is ordinary data, empty/NUL input is `Invalid`, each input and result is capped at 1 MiB with `TooLong`, `..` is resolved lexically without crossing an absolute root, and no filesystem, cwd, symlink or environment state is consulted. Env missing vs denied distinct. Monotonic origin opaque, not persisted as timestamp. JSON Value as 09; JsonError path + kind (Syntax, MissingField, WrongType, Range, Limit, DuplicateKey); no secret-containing input body in error.

The original `std.json` surface is implemented under provisional ADR 0028;
D173/D175 add array access and strict scalar decoders, and D178 adds object
membership. `Value` is a built-in managed type but is opaque at the source
boundary. Construct and inspect it through `std.json` functions. The runtime
stores one immutable flat document. `JsonError` carries an RFC 6901 path and
has the closed variants `Syntax`, `MissingField`, `WrongType`, `Range`, `Limit`
and `DuplicateKey`. `parse` accepts one complete UTF-8 value and rejects
duplicate decoded object keys; `field` requires an object and returns a value
sharing the source document; `has_field` returns false for an absent exact
decoded key and reports `WrongType` with the selected path for a non-object;
`object_len` returns an object's member count and reports the selected path for
a non-object. `object_keys` returns the decoded keys in document order as an
immutable String array and reports the same `WrongType` for non-objects.
`as_string` copies a JSON string; `as_int` accepts only exact signed 64-bit
base-10 integer tokens; `stringify` emits
compact insertion-order JSON and preserves number tokens. Input and document
size are capped at 64 MiB, nesting at 128 containers and document size at
1,000,000 nodes.
The owner-approved ADR 0135/D173 array accessors inspect only JSON array
nodes. A wrong node type returns `WrongType` at the node path; negative and
out-of-range indices return `MissingField` at the attempted child path. `array_get`
returns a managed view of the existing immutable document and does not copy
the selected subtree. Runtime ABI 0.35.0 adds their two native entries.
ADR 0137/D175 adds strict `as_bool` and finite `as_float` decoding with
path-aware `WrongType`/`Range` errors; the underlying document still preserves
the original number token. `is_null` is a pure predicate. Runtime ABI 0.36.0
adds three native entries. The signatures are implemented under the approved
contracts.

D202/ADR 0166 adds pure scalar and empty-container builders plus immutable
append and set. A set compares exact decoded key bytes, retains the position
of a replaced member and appends a new member last. The result is a fresh
bounded document rooted at the selected container. Existing inputs and
subviews remain usable. Wrong-target errors report the original target path.
`float_value` returns `Range` for non-finite values. Oversized results return
`Limit`. The ABI change adds one base-runtime entry.

`RandomError` is closed: `Limit` rejects a negative or over-64-MiB length before
allocation, while `Unavailable` reports a complete source failure. The
operation requires `Random` but no manifest capability because the closed
permission table has no random key. Zero length returns empty managed `Bytes`.
No fallback PRNG, truncated buffer or partially filled success is exposed.

### Typed JSON decoding

Give `decode` one explicit target type. It parses a complete document and
returns a `Result` with the concrete Scatto value or a `JsonError`.

```scatto
import std.json as json

pub struct User {
    pub id: U64,
    pub name: String,
    pub nickname: Option<String>,
}

fn read_user() -> Result<User, JsonError> {
    return json.decode<User>("{\"id\":42,\"name\":\"Ada\",\"nickname\":null}")
}
```

Records require every declared field and reject unknown keys. `null` represents
`None` for `Option` and a JSON null for `Unit` or `Value`. Option payloads that
can already represent null are unsupported. Arrays and tuples use JSON arrays,
with exact arity for tuples. `Map<String, T>` uses a JSON object and preserves
insertion order. Enums use case-sensitive tags and positional value arrays.
`Result` uses an `Ok` or `Err` tag with one direct payload. Fixed-width integers
are checked exactly, refinements enforce their predicates, and `Bytes` uses
standard Base64 with required padding. See [ADR 0167](../adr/0167-json-typed-decoding.md)
for the exact representations, type limits and error paths.

### Typed JSON encoding

`encode` writes compact JSON for the same types that `decode` accepts. It can
infer the type from a concrete value, or you can pass it explicitly. Records
use declaration order, maps retain insertion order and a nullary enum encodes
as `{"tag":"Case"}`. A non-finite Float returns `Range` with its wire path.
The output follows the decoder's bounds.

```scatto
fn round_trip(user: User) -> Result<User, JsonError> {
    let text = json.encode(user)?
    return json.decode<User>(text)
}
```

See [ADR 0170](../adr/0170-json-typed-encoding.md) for the encoding contract.

### ServiceContract v1 JSON

Use the explicit ServiceContract codecs with DTOs matching your `.service.json`:

```text
std.json.encode_service<T>(value: T) -> Result<String, JsonError>
std.json.decode_service_request<T>(text: String) -> Result<T, JsonError>
std.json.decode_service_response<T>(text: String) -> Result<T, JsonError>
```

`Int` and `I64` use canonical decimal strings. `I32` uses an exact JSON
number. A tagged enum emits `{"tag":"Case"}` or `{"tag":"Case","value":payload}`.
Records require every declared field. Request decoding rejects unknown fields
and response decoding ignores additions while checking the known fields.
Both enforce the same 4 MiB wire limit and require `null` for optional fields
without values. [Wire profile and limits](../adr/0173-service-contract-json-codecs.md)

## std.process (X3.12)

```text
std.process.call(executable: String, idl_sha256: String, method: String,
                 request: String, timeout_ms: Int)
    -> Task<Result<String, (ProcessError, Int, String)>> effects [Process, Task]
```

Import `std.process`, declare `Process` and `Task` on the async caller and
await the result. The executable identifier matches the project-relative
path listed in `[permissions] process` such as `./worker`. Grant the
capability at invocation with `scatto run --allow process`. Pass a
64-character lowercase hex IDL digest, one JSON request value and a
deadline of 1–60,000 ms. Use `json.encode_service<T>` and
`json.decode_service_response<T>` for a typed application exchange.

The failure tuple carries `Denied`, `InvalidRequest`, `Limit`, `Timeout`,
`Cancelled`, `Protocol`, `Spawn`, `Exit` or `Remote` from the closed
`ProcessError` enum. `Exit` carries a signed exit or signal status.
`Remote` carries the JSON error object `{code,message,retryable}` in its
detail. The default status is zero and the default detail is empty.

The worker receives one call per launch with bounded framing, stderr and
live-call count. See the [complete protocol](../adr/0205-local-framed-process-bridge.md)
and [runnable example](../examples/extensions/process-bridge/README.md).

## Crawler packages (X3.19)

`scatto_crawler` provides sequential bounded HTTPS GET retry and per-host
pacing. `scatto_crawler_store` adds `crawl`, `read_checkpoint` and `read_page`
for capped same-origin pagination with an atomic SQLite page-and-cursor
commit. In the same package, `put_once` and `read_write` provide idempotent
local records by stream and key. The store uses the existing SQLite adapter
and filesystem grants.
[Retry package](../packages/scatto-crawler/README.md) ·
[Durable store and installation](../packages/scatto-crawler-store/README.md)

## Gzip and zlib compression

```text
std.compress.gzip_compress(input: Bytes, max_output_bytes: Int) -> Result<Bytes, CompressError>
std.compress.gzip_decompress(input: Bytes, max_output_bytes: Int) -> Result<Bytes, CompressError>
std.compress.zlib_compress(input: Bytes, max_output_bytes: Int) -> Result<Bytes, CompressError>
std.compress.zlib_decompress(input: Bytes, max_output_bytes: Int) -> Result<Bytes, CompressError>
```

All four operations are pure and synchronous. Each reads and returns one
byte buffer of at most 64 MiB minus eight bytes. Set `max_output_bytes`
between one byte and that maximum. Decode accepts one complete gzip member
or zlib stream and checks the footer and checksum. Extra bytes and malformed streams return
`CompressError.InvalidData`. Invalid limits and cap violations return
`CompressError.Limit`. The toolchain selects the optional static adapter when
used. See [ADR 0172](../adr/0172-bounded-compression-adapter.md).

## Generic SQLite outbox

`scatto-labs/scatto-outbox` stores durable local messages and the source
checkpoint together. Import `scatto_outbox.lib` after fetching the package.
Callers read pending messages, perform their application handoff and
acknowledge it locally. The package retains acknowledged keys for exact replay.
See its [API and limits](../packages/scatto-outbox/README.md).

## std.http and advanced net

```text
std.http.get(url: String, options: RequestOptions) -> Task<Result<Response, HttpError>> effects [Network, Task]
std.http.defaults() -> RequestOptions
std.http.options(timeout_ms: Int, max_redirects: Int, max_body_bytes: Int) -> RequestOptions effects []
std.http.header(name: String, value: String) -> Header effects []
std.http.with_header(options: RequestOptions, header: Header) -> RequestOptions effects []
std.http.response_status(response: Response) -> Int effects []
std.http.body_bytes(response: Response, max_bytes: Int) -> Task<Result<Bytes, HttpError>> effects [Network, Task]
std.http.body_text(response: Response, max_bytes: Int) -> Task<Result<String, HttpError>> effects [Network, Task]
std.http.close(response: Response) -> Unit effects [Network]
```

`response_status` (D196/ADR 0158) borrows the buffered `Response` and returns
its captured HTTP status. The caller still consumes the response with a body
accessor or `close`. The [crawler package](../packages/scatto-crawler/README.md)
uses the status and response headers for bounded GET retries.

M4.3c contract (ADR 0090/D126, ADR 0102/D140 and ADR 0103/D141; session
lifecycle, task-owned sessions, repeated response headers and bounded pull
streams are implemented in this worktree; cross-platform/release verification
remains open):

```text
std.http.session_options(max_idle_connections: Int, max_idle_connections_per_host: Int, max_idle_age_ms: Int, cookie_jar: Bool) -> Result<SessionOptions, HttpError> effects []
std.http.with_redirect_origin(options: SessionOptions, origin: String) -> Result<SessionOptions, HttpError> effects []
std.http.session(options: SessionOptions) -> Result<HttpSession, HttpError> effects [Network]
std.http.session_get(session: HttpSession, url: String, options: RequestOptions) -> Task<Result<Response, HttpError>> effects [Network, Task]
std.http.session_stream(session: HttpSession, url: String, options: RequestOptions) -> Task<Result<ResponseStream, HttpError>> effects [Network, Task]
std.http.response_header_values(response: Response, name: String) -> Array<String> effects []
std.http.stream_next(stream: ResponseStream, max_chunk_bytes: Int) -> Task<Result<Option<Bytes>, HttpError>> effects [Network, Task]
std.http.stream_status(stream: ResponseStream) -> Int effects []
std.http.stream_header_values(stream: ResponseStream, name: String) -> Array<String> effects []
std.http.stream_close(stream: ResponseStream) -> Unit effects [Network]
std.http.session_close(session: HttpSession) -> Unit effects [Network]
```

ADR 0163 extends the client with the seven application methods in
`HttpMethod`. The request signatures all accept `Bytes`.

```text
std.http.request(method: HttpMethod, url: String, body: Bytes, options: RequestOptions) -> Task<Result<Response, HttpError>> effects [Network, Task]
std.http.post(url: String, body: Bytes, options: RequestOptions) -> Task<Result<Response, HttpError>> effects [Network, Task]
std.http.session_request(session: HttpSession, method: HttpMethod, url: String, body: Bytes, options: RequestOptions) -> Task<Result<Response, HttpError>> effects [Network, Task]
std.http.session_post(session: HttpSession, url: String, body: Bytes, options: RequestOptions) -> Task<Result<Response, HttpError>> effects [Network, Task]
std.http.session_request_stream(session: HttpSession, method: HttpMethod, url: String, body: Bytes, options: RequestOptions) -> Task<Result<ResponseStream, HttpError>> effects [Network, Task]
std.http.response_url(response: Response) -> String effects []
std.http.stream_url(stream: ResponseStream) -> String effects []
std.http.resolve_url(base: String, reference: String) -> Result<String, HttpError> effects []
std.http.form_encode(fields: Array<(String, String)>) -> Result<Bytes, HttpError> effects []
std.http.with_query(url: String, fields: Array<(String, String)>) -> Result<String, HttpError> effects []
std.http.cookie_snapshot(session: HttpSession) -> Result<Bytes, HttpError> effects [Network]
std.http.restore_cookies(session: HttpSession, data: Bytes) -> Result<Unit, HttpError> effects [Network]
```

The methods are `HttpMethod.Get`, `Head`, `Post`, `Put`, `Patch`, `Delete`
and `Options`. Compare methods with equality or match on the closed set.
GET and HEAD require empty bytes. A nonempty body on these methods yields
`HttpError.Protocol`. Uploads and encoded forms are limited to 1 MiB. Form
and query helpers accept at most 256 pairs, encode UTF-8 and preserve key
order and duplicates. `with_query` appends to existing query fields. URLs and
relative references are each limited to 8 KiB. Form or upload overflow
returns `BodyLimit`. URL overflow and invalid HTTPS URLs return `InvalidUrl`.
Use an explicit `Content-Type` header for form or JSON bodies.

For a typed JSON POST, encode the request record with `json.encode`, convert
the String with `text.to_utf8` and pass those bytes to `http.post` with
`Content-Type: application/json`. Read the status while the response handle
is live. `http.body_text` consumes the handle and enforces a response limit
before `json.decode<Reply>` checks the reply type. The
[catalog recipe](../examples/extensions/http-post-json/src/main.sctt)
is tested over native loopback TLS with a valid reply and an invalid field.

Requests dispatch on first poll. Queue wait counts against the timeout.
Redirects preserve or discard method and body according to status. 301 or
302 changes POST to GET and 303 changes any method except HEAD to GET.
307 and 308 preserve the method and body. A cross-origin redirect never
replays an upload or a state-changing method. Setting `max_redirects` to
zero returns the redirect status, URL and Location to the caller. Gzip is
decoded inside the adapter and the response limits apply to decoded bytes.

`response_status` and both URL accessors borrow the response handle.
`cookie_snapshot` and `restore_cookies` borrow a task-owned session with
cookies enabled. Snapshots are versioned, bounded to 512 KiB and retain
unexpired session cookies. Failed restoration leaves the live jar intact.
Snapshot storage is explicit and requires the application's file permissions.
Use a private directory for authentication data.

M4.3b implementation note: these calls execute through the opt-in network
adapter and a TLS-free runtime. `RequestOptions` is an immutable versioned
managed byte payload produced by `defaults()` (30 s timeout, 5 redirects, 8 MiB
body limit) or by the pure `options`/`header`/`with_header` helpers. Header
records preserve insertion order and reject invalid, framing or hop-by-hop
fields; version preference remains fixed at the HTTP/1.1 transport profile.
`Response` is
a generation-checked handle consumed by `body_bytes`, `body_text` or `close`.
`HttpError` is a closed ten-variant error set; `HttpError.<Variant>` is
available in expressions and patterns, and `match` exhaustiveness requires all
ten documented variants. Checked source can propagate it with `?`. Native tests build
the adapter with its `test-support` feature to trust a local fixture CA; that
feature also accepts the test-only `SCATTO_NET_TEST_TIMEOUT_MS` clamp so the
committed local-TLS timeout matrix finishes quickly. Neither facility is part
of the public language or adapter contract.

Task-returning signatures here are synchronous function declarations returning lazy tasks (implemented through async lowering); call sites await them directly or through the documented await-only combinators. `Response` remains affine. `response_header_values` borrows Response and preserves repeated fields in wire order, including repeated `Set-Cookie`; it returns a bounded, rooted `Array<String>` under runtime ABI `0.27.0`. `body_bytes`/`body_text` consume the buffered response. `session_stream` opens a bounded pull stream; `stream_next` borrows it for one pull and returns `None` at EOF, which remains stable on later pulls. `stream_status` and `stream_header_values` read the captured response metadata. `using` owns stream cleanup; explicit close is available for a non-`using` local. A direct task-owned `ResponseStream` may remain live across await and generated async `while` checkpoints under ADR 0103/D141; budget Yield preserves it, while cancellation checkpoints close it exactly once. It is also closed on explicit/session close, task completion or task removal. Cancellation shuts down only that stream's isolated transport agent; one pending pull per stream is allowed. Other affine resources remain subject to E4002 across await. `HttpSession` and `ResponseStream` cannot be stored in user aggregates. `using` closes resources in reverse lexical order; closing a session cancels its operations and closes its streams exactly once. `SessionOptions` defaults to 10 idle connections, 3 per origin, 15 seconds idle age, and no cookie jar. Hard pool limits are 64 total, 16 per origin, idle age 1..=300 seconds; zero pool counts disable reuse. At most 64 response streams are admitted per session and process. A chunk request is 1..=1 MiB and the existing per-request body limit bounds total bytes. Redirects are same-origin by default; up to 32 exact canonical HTTPS origins may be added per session, with each origin <=2 KiB. Cross-origin caller headers never forward automatically; an explicitly enabled session cookie jar follows host/domain/path/secure scoping. ADR 0102/D140 permits a direct HttpSession local owned by the active async task to remain live across await; task completion, cancellation checkpoints and task removal close it exactly once. Its task may be awaited directly or wrapped by `task.timeout`. Cookie jars are capped at 300 cookies and 256 KiB estimated storage (serialized cookie plus 128 bytes bookkeeping per entry); overflow fails with HttpError.Protocol without committing partial Set-Cookie values. The generated Cookie header is capped at 8 KiB within the aggregate request header budget, and at most 4096 sessions are live per process. The runtime validates `SessionOptions`; the adapter revalidates the serialized payload and owns per-session clients plus an isolated bounded worker per active stream. Runtime ABI `0.29.0` and adapter ABI `5` add the stream implementation. The optional adapter performs all blocking network I/O; no managed poll blocks. No raw TCP/UDP socket API is defined here; “socket” in extension 31 refers to adapter-owned native connections.

The adapter keeps active `session_stream` transports isolated. After a response
reaches EOF and its worker has joined, it may retain one fully drained stream
client per live `HttpSession` for the next sequential stream. Errors, partial
reads and cancellation do not enter this idle cache; session close shuts down
the retained client. This stream transport cache is separate from the
session's buffered `session_get` pool, and does not change the one-pending-pull
or active-stream isolation guarantees.

### `std.sqlite` source API (M6.2 / X3.1-X3.2, D162 implemented; D163 locally verified)

```text
std.sqlite.open_readonly(path: String) -> Result<Connection, DbError> effects [Database, FileRead, FileWrite]
std.sqlite.open_readwrite(path: String) -> Result<Connection, DbError> effects [Database, FileRead, FileWrite]
std.sqlite.query(connection: Connection, sql: String, parameters: Array<SqlValue>) -> Result<Array<Array<SqlValue>>, DbError> effects [Database, FileRead, FileWrite]
std.sqlite.query_int(connection: Connection, sql: String, parameters: Array<SqlValue>) -> Result<Int, DbError> effects [Database, FileRead, FileWrite]
std.sqlite.query_int2(connection: Connection, sql: String, first: Int, second: Int) -> Result<Int, DbError> effects [Database, FileRead, FileWrite]
std.sqlite.execute(connection: Connection, sql: String, parameters: Array<SqlValue>) -> Result<Int, DbError> effects [Database, FileRead, FileWrite]
std.sqlite.close(connection: Connection) -> Result<Unit, DbError> effects [Database, FileRead, FileWrite]
std.sqlite.prepare(connection: Connection, sql: String) -> Result<Statement, DbError> effects [Database, FileRead, FileWrite]
std.sqlite.statement_query(statement: Statement, parameters: Array<SqlValue>) -> Result<Array<Array<SqlValue>>, DbError> effects [Database, FileRead, FileWrite]
std.sqlite.statement_query_int2(statement: Statement, first: Int, second: Int) -> Result<Int, DbError> effects [Database, FileRead, FileWrite]
std.sqlite.statement_execute(statement: Statement, parameters: Array<SqlValue>) -> Result<Int, DbError> effects [Database, FileRead, FileWrite]
std.sqlite.close_statement(statement: Statement) -> Result<Unit, DbError> effects [Database, FileRead, FileWrite]
std.sqlite.begin(connection: Connection) -> Result<Transaction, DbError> effects [Database, FileRead, FileWrite]
std.sqlite.commit(transaction: Transaction) -> Result<Unit, DbError> effects [Database, FileRead, FileWrite]
std.sqlite.rollback(transaction: Transaction) -> Result<Unit, DbError> effects [Database, FileRead, FileWrite]
```

The twelve pure value constructors and checked conversions shown in
`docs/09-stdlib.md` are also exported as `std.sql.*`. They have the same
signatures and the same opaque `SqlValue` identity as their retained
`std.sqlite.*` compatibility names. Codec construction and conversion are
effect-free; database operations remain under the signatures and effects
listed here. Runtime ABI `0.33.0` routes these pure codec operations through
`scatto_rt_sql_value_call`, which has no SQLite adapter references. A program
that only imports `std.sql` can build and run with the base runtime archive;
the optional SQLite adapter is selected only when the checked program calls a
database operation from `std.sqlite`.

D166 adds the pure `std.sql.nullable_kind(SqlKind)` constructor and five
`as_optional_*` decoders listed in `docs/09-stdlib.md`. They return `None` for
the Null tag and `Some(T)` only for the exact matching tag; `validate_row`
allows Null only in a position whose descriptor was wrapped as nullable.
Existing exact decoders and the Bool-versus-SQLite-INTEGER rule are unchanged.
The positional decoder contract remains explicit and does not infer a record
schema or generate field mapping.

`Connection` is affine. `using` closes it on scope exit; explicit `close`
consumes it. `SqlValue` supports `null_value`, `int_value`, `float_value`,
`text_value`, `blob_value` and `bool_value`, with matching `as_*` conversions
and `is_null`. Queries and executions prepare one SQLite statement and bind
all values positionally; SQL values must not be interpolated into SQL text.
`query` returns copied rows as arrays of cells, preserving SQLite's runtime
storage class; `as_*` reports `DbError.TypeMismatch` on incompatible values.
`query_int` is the scalar fast path: it requires one result column whose first
row has SQLite INTEGER storage class, returns `DbError.NotFound` for no rows,
and returns the first matching row when more than one exists. It binds the same
bounded parameter array and rejects write statements; it does not materialize
query result arrays or inspect later rows.
`query_int2` applies the same scalar result and read-only rules while binding
exactly two `Int` values directly, without a temporary `Array<SqlValue>`.

Under ADR 0130/D168, a direct `Connection` local opened by the active async
task may remain live across `await` and generated async-loop checkpoints. The
runtime validates task ownership and closes any connection still owned by the
task on completion, cancellation or task removal; explicit `close` consumes
it and removes that cleanup obligation. This does not make queries
asynchronous: each SQLite call remains synchronous. Connections cannot be
passed as async parameters/results, stored in aggregates or adopted by another
task. A `Statement` or `Transaction` receives no task-ownership exception and
must be closed or completed before an `await` or an async-loop checkpoint,
including when declared with `using`. Other direct `using` bindings at
async-loop checkpoints continue to follow D101/ADR 0054: cancellation closes
them, while budget Yield preserves them for resume. That existing lexical
cleanup rule does not grant task ownership across `await`.

The implemented D162 API adds the reusable-statement signatures above.
`Statement` is local and affine, supports `using`, and cannot be copied,
captured, stored in an aggregate or live across an async checkpoint. It is tied
to the exact generation of the `Connection` that prepared it. `prepare`
accepts one nonempty SQL statement within the existing 1 MiB limit and does
not execute it; at most 64 statement handles may be live per connection.
Statement operations verify live generations and exact parameter count,
bind values positionally and clear bindings on success and failure. Query
requires read-only SQL and returns copied positional rows under existing
SQLite row, column and transfer limits. Execute preserves the existing
authorizer and returns the affected-row count. Closing a statement consumes
it; closing its connection invalidates its child statements. Later use of a
previously issued statement token after explicit close, parent close or
generation reuse returns `DbError.Closed`. Malformed, foreign, out-of-range
or future-generation tokens return `DbError.InvalidHandle`. D162 advances the
adapter ABI to v4; the runtime ABI remains unchanged.

ADR 0124 records the accepted and implemented source contract. Focused test and
tool evidence is recorded in [STATUS.md](../STATUS.md). Its opt-in
`statement-scalar-v1` profile completed 20x20 samples on AC power; Scatto was
12.8% slower than Rust `query_row` and 31.1% slower than Rust `prepare_cached`
for that workload. M6.2 remains in progress. This is not a general language
performance claim. Declarative schema binding, transactions and migrations
remain outside this D162 slice and do not complete the
milestone.

## Source transactions (M6.2 / D163, implemented; milestone in progress)

ADR 0125 approves an affine `Transaction` child of one `Connection`. At most
one transaction is active per connection. Existing query, execute and
prepared-`Statement` operations on that connection participate in it; other
connections remain independent. A nested `begin` returns `DbError.Sqlite`.
`commit` and `rollback` consume an ordinary `let` transaction. A `using`
transaction is rollback-only and performs one best-effort rollback on scope
exit, return, `?`, `break` or `continue`. Parent close invalidates the
transaction token. Transactions cannot cross an async checkpoint.

If commit fails, the adapter confirms rollback or retires the parent
connection, so no active transaction becomes untracked. Implicit cleanup may
ignore `DbError.Sqlite` only after the transaction ended or its connection was
retired. Adapter ABI v5 adds the transaction operations; the runtime ABI stays
unchanged. Debug and Release execution, failure recovery, source compiler
diagnostics and a copied Release executable smoke pass on macOS arm64 and
local `linux/amd64` emulation on ARM. Native x86_64 hardware remains untested,
so M6.2 is still in progress. See [STATUS.md](../STATUS.md) for focused
evidence.

## Prepared scalar statement query (M6.2 / D164, owner-approved)

Owner approval for this source API was recorded on 2026-12-03.

`std.sqlite.statement_query_int2` borrows a prepared `Statement`, binds exactly
two `Int` values and returns the first row's single SQLite INTEGER value as
`Result<Int, DbError>`. It rejects write statements, wrong parameter counts,
wrong result width and non-INTEGER storage; no row returns `NotFound`. Further
rows are ignored, matching `query_int2`. This path avoids constructing a
parameter `Array<SqlValue>`, nested result arrays or copied row buffers.

The adapter still resolves the generation-checked handle to its parent and
SQL text on each call, then uses the existing 64-entry per-connection
rusqlite statement cache. The handle is not a native rusqlite statement
pointer. Read operations retain the approved `Database`, `FileRead` and
`FileWrite` effects so the WAL/SHM sidecar policy does not weaken. Adapter ABI
v6 adds operation 34; runtime ABI and statement ownership remain unchanged.

The 2026-12-03 20x20 profile on AC measured 12.019 ms median on Scatto, at
statistical parity with Rust `prepare_cached` (paired ratio 1.000, 95% interval
0.986..1.014) and 13.9% below Rust `query_row`. It was faster than Go and
Python for this workload. See the benchmark README and raw records; these
results make no general language-performance claim. The source and adapter
tests pass under local OrbStack `linux/amd64` emulation; native x86_64 hardware
remains untested.

For `query`, callers define a typed row decoder explicitly in Scatto: check
the projected width with `array.len`, use `array.get` at selected column
positions, decode each cell with the corresponding `std.sql.as_*` function,
and construct the result record. Projection order plus decoder positions is
the schema contract; missing columns return `NotFound` and wrong width or
storage tags return `TypeMismatch`. The compiler performs no reflection,
column-name matching or generated row mapping. ADR 0106/D144 records this
manual-decoding contract. M5.5 also exposes the closed `SqlKind` descriptors
and `std.sql.validate_row` to reuse the width/tag check before a caller's
decoder; its exact signature is listed in `docs/09-stdlib.md`.

The operator must grant the manifest's `filesystem_read` and `filesystem_write`
capabilities at runtime. Both read-only and read-write opens require both
canonical directory roots: SQLite in WAL mode may create or update `-wal` and
`-shm` sidecars even when the main database is opened read-only. The main
database retains SQLite's read-only flag for `open_readonly`; final symlinks
for the database and sidecars are rejected. Path checks are preflight policy
checks, not an OS sandbox, and retain a check/open TOCTOU window. Limits are
1 MiB SQL/path, 256 parameters/columns, 10,000 rows and 64 MiB per copied
cell/transfer. The native adapter is an optional pinned archive linked only
when checked source reaches `std.sqlite`; consumers must distribute it beside
the compiler or set `SCATTO_SQLITE_ADAPTER_ARCHIVE`.

## App-owned SQLite migrations (M6.2 / D167)

Migrations are ordinary application code built from `std.sqlite` statements
and affine transactions. The application owns the ordered version ledger and
invokes migrations explicitly; each schema step and its ledger update share a
transaction. The current migration step rolls back on failure, while earlier
committed steps remain applied. There is no built-in discovery or runner,
automatic execution, checksum policy or migration API. D167 adds only a
verified source example; runtime and adapter ABI remain unchanged.

## Initial package contracts

| Package | First supported operation | Required result/ownership |
|---|---|---|
| html | `parse(String) -> Result<HtmlDocument, HtmlError>`, `select(HtmlDocument, String) -> Result<Array<HtmlNode>, HtmlError>`, `text(HtmlNode) -> Result<String, HtmlError>`, `attribute(HtmlNode, String) -> Option<String>` | Pure bounded parsing and extraction under ADR 0144 and ADR 0145. Nodes retain the immutable document. Invalid selectors report their byte offset. |
| sqlite | See the implemented source slice and D162 prepared-statement API above; D163 adds transactions and D165 defines cached schema reprepare; declarative schema binding and migrations remain staged | Connection, Statement and Transaction affine, bound parameters, Database + FileRead/FileWrite, no SQL interpolation |
| config | parse_toml(String) -> Result<ConfigValue, ConfigError> | explicit typed extraction, no automatic environment merge; path-aware errors |
| cli | parse(Array<String>, CommandSpec) -> Result<ParsedArgs, CliError> | no implicit exit, caller handles help/errors |
| regex | `compile(String) -> Result<RegexPattern, RegexError>`, `is_match(RegexPattern, String) -> Result<Bool, RegexError>`, `find(RegexPattern, String) -> Result<Option<String>, RegexError>`, `replace_all(RegexPattern, String, String) -> Result<String, RegexError>` | Pure bounded regex operations under ADR 0146. Replacement text is literal. |
| data | parse_csv(Bytes, CsvOptions) -> Result<Array<Row>, CsvError> | explicit delimiter/encoding/headers/limits; streaming later |
| validate | validate_port(Int) -> Result<Port, RefinementError> | delegates to same refinement constructor, no duplicate incompatible type |
| ai | provider client with typed completion, validated structured output | Network + Task, explicit model/key source, timeout, budget, cancellation, provider error and invalid JSON distinguished |
| crawl | bounded fetch/parse pipeline, checkpoints | Network + Task, opt-in file storage, allowlisted scope, rate-limit/robots compliance |
| web | route table, request limits, response builder | typed handler and middleware signatures after closure ADR, no callback syntax invented |
| jobs | persisted work, bounded retries | explicit idempotency, max attempts and cancellation, storage optional |
| mcp | typed tool registration, stdio transport | no shell default, tool allowlist and explicit approval |

For SQL the initial `SqlValue` codec is closed to Null, Int, Float, Text,
Blob and Bool; SQLite still determines the runtime storage class and decoding
is validated. Parameter count mismatch is an error. Transaction ownership,
consuming commit/rollback and rollback-on-scope-exit remain future work. Remote
database access additionally requires Network/Task. Additional packages in
10 each receive ADR/API contract when their gate is reached.

## TOML configuration (X3.17)

```text
std.toml.parse(source: String) -> Result<TomlDocument, TomlError>
std.toml.get_string(document: TomlDocument, path: String) -> Result<String, TomlError>
std.toml.get_int(document: TomlDocument, path: String) -> Result<Int, TomlError>
std.toml.get_bool(document: TomlDocument, path: String) -> Result<Bool, TomlError>
std.toml.apply_schema(document: TomlDocument, schema: String) -> Result<TomlDocument, TomlSchemaError>
```

All operations are pure. Paths use an empty string for the root table and
slash-delimited exact key segments. Encode a tilde as `~0` and a slash as
`~1`. For example, `/server/host` selects key `host` under table `server`,
while `/server.host` selects one literal key. A getter returns `Missing`
for a missing path and `WrongType` for a present value outside its exact
type. A malformed path returns `InvalidPath`.

`parse` uses the pinned TOML parser and reports `Syntax(offset)` with a
zero-based UTF-8 byte offset. `Limit` covers the input, snapshot, path and
structural limits listed in [ADR 0152](../adr/0152-bounded-toml-configuration.md).

Use `apply_schema` to validate a document and fill defaults. The second
argument is TOML text that describes the expected scalar fields:

~~~toml
unknown = "reject"

[[fields]]
path = "/server/port"
kind = "int"
default = 8080

[[fields]]
path = "/logging/enabled"
kind = "bool"
required = false
~~~

The result is a separate document. Existing values of the specified type
stay in place, including zero, false and empty strings. A missing field
without a default is an error unless `required = false`. Use
`unknown = "allow"` to preserve fields outside the schema. Without an
explicit setting, unknown fields are rejected.

`TomlSchemaError` reports a schema syntax byte offset, a path within an invalid
schema, or the path to a missing, wrongly typed or unknown config value.
`Limit` covers bounded input, output and rule counts. See
[ADR 0155](../adr/0155-toml-scalar-schemas-and-defaults.md).
