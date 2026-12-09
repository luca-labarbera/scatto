# Native adapter and runtime entry-point inventory

Status: P0 inventory for runtime ABI `0.63.0`. This is a point-in-time audit,
not evidence that any entry point is safe under multiple managed workers.
ADR 0053 adds the internal native-quiescent transition used by the current
blocking filesystem and entropy rows; it does not complete their P7 worker
ownership or completion-queue work.

This inventory is machine-checked against `scatto_abi::ALL_RUNTIME_SYMBOLS`;
adding or renaming a runtime symbol without updating both fails the ABI tests.

Scope: every `#[unsafe(no_mangle)]` `extern "C"` entry point in
`crates/scatto-runtime/src` at the M4.1 working tree. Generated code may call
these symbols; user Scatto code has no raw native-pointer ABI.

## Classification key

| Field | Values |
|---|---|
| Affinity | `H` shared heap/root state; `T` task table; `F` read-file table; `P` process/global state; `I` stateless scalar helper |
| Blocking | `N` no blocking wait; `A` allocator/lock/GC path may stop the caller; `O` native I/O or entropy wait; `S` stdout write; `R` recursive task polling; `X` process termination; `C` CPU work |
| Managed | `create`, `read`, `root`, or `none` |
| Effect | Source effect when exposed, otherwise `internal`/`test` |
| N>1 gate | Earliest ticket that must make the entry point worker-safe before enabling it |

All rows currently have effective affinity to the single managed execution
thread. The `N>1 gate` describes the required change, not a completed property.
None of these classifications authorizes shared mutable managed values in
source code.

Test-support instrumentation is not part of the production adapter contract.
When `scatto-net-adapter` is built with `test-support`, `SCATTO_NET_TEST_CA`
installs a fixture CA and `SCATTO_NET_TEST_TIMEOUT_MS` clamps a submitted HTTP
deadline to at most the documented default. The native conformance suite uses
both to exercise the real TLS and timeout paths without exposing a source-level
options setter that the API contract does not define.

## Entry points

| Entry point | Affinity | Blocking | Managed | Effect | N>1 gate |
|---|---|---|---|---|---|
| `scatto_rt_alloc` | H | A | create | internal | P2: registered worker allocation and safepoint |
| `scatto_rt_roots_push` | H | N | root | internal | P1/P2: per-worker root stack |
| `scatto_rt_roots_pop` | H | N | root | internal | P1/P2: per-worker root stack |
| `scatto_rt_sql_value_call` | H | A | create/read | pure | ABI 0.33.0: rooted managed values and descriptor validation; worker-safe allocation under P2 |
| `scatto_rt_sqlite_call` | H/P | O+A | create/read | Database/internal | P7: adapter-bound I/O and worker-owned database state |
| `scatto_rt_string_new` | H | A | create | pure | P2: worker-safe allocation |
| `scatto_rt_bytes_new` | H | A | create | pure | P2: worker-safe allocation |
| `scatto_rt_string_len` | H | N | read | pure | P2: frozen-object validation |
| `scatto_rt_text_equal` | H | N | read | pure | P2: frozen-object validation |
| `scatto_rt_text_char_count` | H | C | read | pure | P2: frozen-object validation |
| `scatto_rt_text_from_utf8` | H | A | create/read | pure | P2: worker-safe allocation |
| `scatto_rt_text_decode` | H | C+A | read/create | pure | ABI 0.42.0: bounded charset decoding; P2/P7 gates worker-safe allocation |
| `scatto_rt_text_decode_http` | H | C+A | read/create | pure | ABI 0.55.0: bounded HTTP Content-Type charset parsing and decoding |
| `scatto_rt_text_decode_html` | H | C+A | read/create | pure | ABI 0.56.0: bounded initial HTML head charset discovery and decoding |
| `scatto_rt_toml_parse` | H | C+A | read/create | pure | ABI 0.45.0: bounded TOML parsing and immutable managed snapshot |
| `scatto_rt_toml_get` | H | C+A | read/create | pure | ABI 0.45.0: bounded typed lookup; String results own their text |
| `scatto_rt_toml_apply_schema` | H | C+A | read/create | pure | ABI 0.47.0: validates an immutable snapshot, applies defaults and reports bounded paths |
| `scatto_rt_text_to_utf8` | H | A | create/read | pure | P2: worker-safe allocation |
| `scatto_rt_text_slice` | H | A | create/read | pure | P2: worker-safe allocation |
| `scatto_rt_path_normalize` | H | A | create/read | pure | P2: worker-safe allocation |
| `scatto_rt_path_join` | H | A | create/read | pure | P2: worker-safe allocation |
| `scatto_rt_path_parent` | H | A | create/read | pure | P2: worker-safe allocation |
| `scatto_rt_path_file_name` | H | A | create/read | pure | P2: worker-safe allocation |
| `scatto_rt_path_extension` | H | A | create/read | pure | P2: worker-safe allocation |
| `scatto_rt_path_stem` | H | A | create/read | pure | P2: worker-safe allocation |
| `scatto_rt_path_is_absolute` | H | N | read | pure | P2: frozen-object validation |
| `scatto_rt_console_print_i64` | P | S | none | Console | P7: bounded worker output path |
| `scatto_rt_console_print_string` | P | S | read | Console | P7: bounded worker output path |
| `scatto_rt_test_assert_eq_i64` | P | X | none | test | P0/P3: test harness only; no worker claim |
| `scatto_rt_test_assert_bool` | P | X | none | test | P0/P3: test harness only; no worker claim |
| `scatto_rt_trap` | P | X | none | Trap/internal | P3: terminal failure coordination |
| `scatto_rt_int_add` | I | N | none | pure | P3: no heap access; traps remain process-wide |
| `scatto_rt_int_sub` | I | N | none | pure | P3: no heap access; traps remain process-wide |
| `scatto_rt_int_mul` | I | N | none | pure | P3: no heap access; traps remain process-wide |
| `scatto_rt_int_div` | I | N | none | pure | P3: no heap access; traps remain process-wide |
| `scatto_rt_int_rem` | I | N | none | pure | P3: no heap access; traps remain process-wide |
| `scatto_rt_int_neg` | I | N | none | pure | P3: no heap access; traps remain process-wide |
| `scatto_rt_copy_bytes` | I | N | none | internal | P2: caller-owned ranges only; no collection |
| `scatto_rt_fs_open` | F | O | read | FileRead | P1 native transition; P7 blocking pool plus opaque handle ownership |
| `scatto_rt_fs_read` | F/H | O+A | create/read | FileRead | P1 native transition and post-exit allocation; P7 blocking pool |
| `scatto_rt_fs_read_chunk` | F/H | O+A | create/read | FileRead | P1 native transition; P7 no table lock during I/O |
| `scatto_rt_fs_close_read` | F | N | none | FileRead | P7: handle affinity and close rendezvous |
| `scatto_rt_fs_write_atomic` | F/H | O+A | read | FileWrite | P1 copied input and native transition; P7 blocking pool and worker path policy |
| `scatto_rt_random_secure_bytes` | P/H | O+A | create | Random | P1 native transition; P7 bounded entropy path and worker-safe allocation |
| `scatto_rt_reactor_post` | T | A | publish | Task | M4.3a: cross-thread bounded completion ingress; never touches the task table |
| `scatto_rt_reactor_drain` | T | M | settle | Task | M4.3a: managed-thread drain; generation-checked settle, stale completions discarded |
| `scatto_rt_http_defaults` | H | A | create | pure | M4.3a/M4.3b: managed 32-byte versioned options object; worker-safe allocation later |
| `scatto_rt_http_options` | H | A | create | pure | M4.3b: bounded immutable options blob; worker-safe allocation later |
| `scatto_rt_http_header` | H | A | create | pure | M4.3b: bounded immutable header record; rejects invalid and hop-by-hop names |
| `scatto_rt_http_with_header` | H | A | create/read | pure | M4.3b: appends one header to a bounded options blob; fail-closed on overflow |
| `scatto_rt_http_session_options` | H | A | create | pure | M4.3c slice 1: bounded immutable session options payload; invalid pool settings fail closed as Protocol |
| `scatto_rt_http_with_redirect_origin` | H | A | create/read | pure | M4.3c slice 1: canonical HTTPS origin append with duplicate, count and payload revalidation |
| `scatto_rt_http_session` | H | A | create/read | Network | M4.3c ABI 0.28.0: validates options, calls adapter open, and registers the close callback with the owning task for exactly-once cleanup |
| `scatto_rt_http_session_close` | H | O | release | Network | M4.3c: closes the matching adapter client, pool and opt-in cookie jar exactly once |
| `scatto_rt_http_response_status` | H | A | read | pure | ABI 0.48.0: reads the status of a live generation-checked buffered response without consuming it |
| `scatto_rt_http_response_header_values` | H | A | create/read | pure | M4.3c: bounded, rooted `Array<String>` snapshot preserving repeated response header values |
| `scatto_rt_http_stream_next_task` | T/H | A | read/create | Network, Task | M4.3c ABI 0.29.0: admits one bounded pull and copies each chunk into a rooted managed `Bytes` result |
| `scatto_rt_http_stream_status` | H | A | read | pure | M4.3c ABI 0.29.0: reads status from an opened generation-checked stream owned by the active task |
| `scatto_rt_http_stream_header_values` | H | A | read/create | pure | M4.3c ABI 0.29.0: allocates rooted header values with the compiler's exact `Array<String>` descriptor |
| `scatto_rt_http_stream_close` | H | O | release | Network | M4.3c ABI 0.29.0: closes one stream worker outside runtime locks and interrupts only its body read |
| `scatto_rt_http_request_task` | T/H | A | create/read | Network, Task | ABI 0.49.0 stages a bounded request and dispatches through adapter ABI 6 on first poll |
| `scatto_rt_http_value` | H | A | read/create | pure or Network | Bounded response metadata, form and URL values, and explicit session cookie snapshots |
| `scatto_rt_http_body_task` | T/H | A | create/read | Network, Task | M4.3a: consumes one response and creates a lazy body task |
| `scatto_rt_http_close` | F | N | none | Network | M4.3a: consumes a Response table handle; no managed heap access |
| `scatto_rt_http_complete` | T | A | publish | internal | M4.3a: adapter reactor callback; copies the body and posts a generation-checked completion |
| `scatto_rt_http_server_value` | H | C+A | create/read | pure | M4.4: bounded value validation and rooted managed allocation |
| `scatto_rt_http_server_start_task` | T/H | A | create | Network, Task | M4.4: policy-checked bind task; adapter submit copied before return |
| `scatto_rt_http_server_stop_task` | T/H | A | create | Network, Task | M4.4: generation-checked stop task; listener cleanup owned by adapter |
| `scatto_rt_http_server_run_task` | T/H | R | root/create | Network, Task | M4.4: sequential structured driver; handler and child cleanup are owned by the task table |
| `scatto_rt_http_server_complete` | T | A | publish | internal | M4.4: adapter callback; copies native data and posts a generation-checked completion |
| `scatto_rt_json_build` | H | C+A | read/create | pure | ABI 0.50.0: builds a fresh bounded JSON document from typed scalar or rooted Value inputs |
| `scatto_rt_json_decode` | H | C+A | read/create | pure | ABI 0.51.0: parses bounded JSON and materializes a concrete typed result using a compiler descriptor |
| `scatto_rt_json_encode` | H | C+A | read/create | pure | ABI 0.52.0: reads initialized fields of a rooted typed input and allocates one bounded output String |
| `scatto_rt_compress_call` | H | O+A | read/create | pure | ABI 0.53.0: copies bounded Bytes into a native-quiescent compression adapter call, then allocates bounded managed output |
| `scatto_rt_json_decode_service` | H | C+A | read/create | pure | ABI 0.54.0: typed ServiceContract v1 decode with explicit request/response field policy |
| `scatto_rt_json_encode_service` | H | C+A | read/create | pure | ABI 0.54.0: typed ServiceContract v1 encode with bounded output |
| `scatto_rt_json_parse` | H | C+A | create/read | pure | P2/P7: bounded CPU work and safepoints |
| `scatto_rt_json_stringify` | H | C+A | create/read | pure | P2/P7: bounded CPU work and safepoints |
| `scatto_rt_json_field` | H | C+A | read/create | pure | P2/P7: frozen input and worker-safe allocation |
| `scatto_rt_json_has_field` | H | C+A | read/create | pure | ABI 0.39.0: exact decoded object-key presence with path-aware WrongType |
| `scatto_rt_json_object_len` | H | C+A | read/create | pure | ABI 0.40.0: object member count with path-aware WrongType; no node copy |
| `scatto_rt_json_object_keys` | H | C+A | read/create | pure | ABI 0.41.0: decoded keys in a rooted immutable String array |
| `scatto_rt_json_as_string` | H | C+A | read/create | pure | P2/P7: frozen input and worker-safe allocation |
| `scatto_rt_json_as_int` | H | C+A | read/create | pure | P2/P7: frozen input and worker-safe allocation |
| `scatto_rt_json_as_bool` | H | C+A | read/create | pure | ABI 0.36.0: exact Bool-node decoder; path-aware WrongType |
| `scatto_rt_json_as_float` | H | C+A | read/create | pure | ABI 0.36.0: finite binary64 decoder; path-aware WrongType/Range |
| `scatto_rt_json_is_null` | H | N | read | pure | ABI 0.36.0: true only for JSON Null |
| `scatto_rt_html_parse` | H | C+A | read/create | pure | ABI 0.43.0: bounded HTML5 parser and immutable managed DOM snapshot |
| `scatto_rt_html_select` | H | C+A | read/create | pure | ABI 0.43.0: rooted array of managed element handles in document order |
| `scatto_rt_html_text` | H | C+A | read/create | pure | ABI 0.43.0: copied, bounded descendant text |
| `scatto_rt_html_attribute` | H | C+A | read/create | pure | ABI 0.43.0: optional copied attribute value |
| `scatto_rt_regex_compile` | H | C+A | read | pure | ABI 0.44.0: bounded compilation and managed pattern reference |
| `scatto_rt_regex_is_match` | H | C+A | read | pure | ABI 0.44.0: bounded match predicate |
| `scatto_rt_regex_find` | H | C+A | read/create | pure | ABI 0.44.0: optional first match copied to a managed String |
| `scatto_rt_regex_replace_all` | H | C+A | read/create | pure | ABI 0.44.0: bounded literal replacement |
| `scatto_rt_time_monotonic_ms` | P | N | none | Clock | P3/P7: process clock read is not a managed boundary |
| `scatto_rt_time_unix_ms` | P | N | none | Clock | P3/P7: process clock read is not a managed boundary |
| `scatto_rt_time_sleep` | T | A | create | Clock, Task | ABI 0.46.0: lazy monotonic timer task; waiter and cancellation use the task table |
| `scatto_rt_process_call` | T/H | A | create | Process, Task | ABI 0.63.0: copies bounded input into a lazy task; the native worker owns executable staging, framed transport and process-group reaping |
| `scatto_rt_env_get` | P/H | N | read/create | Env | P7: process policy and worker-safe result allocation |
| `scatto_rt_env_args` | P/H | N | create/read | Env | P7: process policy, bounded copies and allocation |
| `scatto_rt_array_empty` | H | A | create | pure | P2: worker-safe allocation |
| `scatto_rt_array_len` | H | N | read | pure | P2: frozen-object validation |
| `scatto_rt_array_get` | H | N | read | pure | P2: frozen-object validation |
| `scatto_rt_array_len_trusted` | H | N | read | pure | ABI 0.32.0: synchronous Release codegen only; exact descriptor and rooted base required |
| `scatto_rt_array_get_trusted` | H | N | read | pure | ABI 0.32.0: synchronous Release codegen only; exact descriptor and rooted base required |
| `scatto_rt_array_push` | H | A | read/create | pure | P2: worker-safe allocation and root publication |
| `scatto_rt_array_push_unique` | H | A | read/write/create | pure | ABI 0.31.0 symbol; Release MIR proof permits one fresh local push chain with no observable aliases. Copyable non-affine managed elements are published before length advances; roots cover array and source across growth allocation. Async/checkpoint/resource paths and `Array.set` managed elements stay immutable/checked |
| `scatto_rt_array_set` | H | A | read/create | pure | P2: worker-safe allocation and root publication |
| `scatto_rt_array_set_unique` | H | A | write | pure | ABI 0.30.0: Release codegen only after MIR proves a fresh scalar array chain has no observable alias; preserves checked index behavior and returns the same array |
| `scatto_rt_array_slice` | H | A | read/create | pure | ABI 0.57.0: checked immutable half-open slice |
| `scatto_rt_array_reverse` | H | A | read/create | pure | ABI 0.58.0: immutable reverse order |
| `scatto_rt_array_concat` | H | A | read/create | pure | ABI 0.59.0: checked concatenation of two rooted arrays |
| `scatto_rt_map_empty` | H | A | create | pure | P2: worker-safe allocation |
| `scatto_rt_map_get` | H | N | read | pure | P2: frozen-object validation |
| `scatto_rt_map_get_trusted` | H | N | read | pure | ABI 0.32.0: opt-in synchronous Release codegen for unmanaged keys; exact descriptor and rooted base required |
| `scatto_rt_map_insert` | H | A | read/create | pure | P2: worker-safe allocation and root publication |
| `scatto_rt_map_insert_unique` | H | A | read/write/create | pure | Internal proof-gated unique Map path; P2 review pending |
| `scatto_rt_map_len` | H | N | read | pure | ABI 0.34.0: validates Map geometry and returns logical distinct-key count |
| `scatto_rt_map_keys` | H | A | read/create | pure | ABI 0.38.0: validates Map/Array descriptors and copies insertion-order keys into a managed Array |
| `scatto_rt_map_values` | H | A | read/create | pure | ABI 0.60.0: immutable insertion-order value snapshot |
| `scatto_rt_map_entries` | H | A | read/create | pure | ABI 0.61.0: immutable insertion-order key/value pairs |
| `scatto_rt_map_entry_at` | H | C | read | pure | ABI 0.62.0: copies a bounds-checked insertion-order entry into a compiler-owned tuple slot |
| `scatto_rt_map_remove` | H | A | read/create | pure | ABI 0.37.0: checked persistent removal; absent key returns source without allocation |
| `scatto_rt_json_array_len` | H | N | read | pure | ABI 0.35.0: reads JSON array length and returns typed WrongType/path errors |
| `scatto_rt_json_array_get` | H | N | read | pure | ABI 0.35.0: returns a shared document view or typed index/path error |
| `scatto_rt_gc_collect` | H | A/X | root/read | internal/test | P2: coordinator-only collection |
| `scatto_rt_gc_stress` | H | N | none | internal/test | P2: test coordinator only |
| `scatto_rt_gc_live_bytes` | H | N | read | internal/test | P2: coordinator-only accounting |
| `scatto_rt_task_new` | T | A | root/copy | Task | P1/P3: frame publication and bounded scheduler admission |
| `scatto_rt_task_await` | T | R | root/copy | Task | P3: replace recursive polling with suspend/resume |
| `scatto_rt_task_await_into` | T | N | root/copy | Task | P3: scheduler-owned per-worker dispatch |
| `scatto_rt_task_checkpoint` | T | N | none | internal | P3: per-worker scheduler dispatch and checkpoint policy |
| `scatto_rt_task_cancel` | T | N | none | Task | P3: full cancellation state machine |
| `scatto_rt_task_join` | T | R | root/copy | Task | P3: scheduler-owned bounded scope dispatch |

## Immediate blockers revealed by the inventory

1. `scatto_rt_roots_push` and `_pop` operate on one global frame vector. They
   cannot be called concurrently by independent workers until P1/P2.
2. `scatto_rt_fs_read_chunk` now performs I/O under a native transition and
   allocates only after exit, but still holds the read-file table lock during
   I/O. P7 must move the operation to an owned blocking/completion path before
   exposing N>1.
3. `scatto_rt_task_await` recursively polls a child and immediately loops on
   Pending. It is a sequential reference implementation, not an M:N executor.
4. JSON, array/map and text helpers can allocate and therefore can trigger GC;
   they require the worker/safepoint protocol before N>1 exposure.
5. `scatto_rt_gc_collect`, `_gc_stress` and `_gc_live_bytes` are test/internal
   controls. They must not become a public way to manipulate collector state.

## Re-audit rule

Any new `scatto_rt_*` symbol, changed blocking classification, changed managed
pointer use or changed thread affinity requires an update to this document,
`docs/04-runtime-abi.md`, the relevant ADR and the N>1 gate tests in the same
change. An unclassified symbol is unsupported under N>1 and fails closed.

## Optional SQLite adapter (current ABI 6)

These are adapter-owned symbols, outside `ALL_RUNTIME_SYMBOLS`. The runtime
calls `scatto_sqlite_adapter_abi() -> u64` and requires an exact match to
`SQLITE_ADAPTER_ABI_VERSION = 6` before dispatch. A mismatch fails closed and
maps to `DbError.Sqlite`. ABIs 2 through 5 are historical: ABI 2 added
`query_int` and `NOT_FOUND`; ABI 3 added `query_int2` and typed `SqlKind` row
validation; ABI 4 added reusable statements; ABI 5 added source transactions.
ABI 6 retains those operations and adds a prepared scalar query. SQLite
operations execute synchronously on the managed owner thread behind
`NativeBoundary`; no adapter thread calls generated Scatto code.

| Entry point | Runtime op | Affinity | Blocking | Managed | Effect | N>1 gate |
|---|---:|---|---|---|---|---|
| `scatto_sqlite_adapter_abi` | — | I | N | none | internal | exact ABI-v6 handshake |
| `scatto_sqlite_adapter_open` | 1/2 | P | O | none | Database | P7: bounded native I/O ownership |
| `scatto_sqlite_adapter_close` | 5 | P | O | none | Database | P7: bounded native I/O ownership |
| `scatto_sqlite_adapter_execute` | 4 | P | O | none | Database | P7: bounded native I/O ownership |
| `scatto_sqlite_adapter_query_int` | 18 | P | O | none | Database | P7: bounded native I/O ownership |
| `scatto_sqlite_adapter_query_int2` | 19 | P | O | none | Database | P7: bounded native I/O ownership |
| `scatto_sqlite_adapter_query` | 3 | P | O | none | Database | P7: bounded native I/O ownership |
| `scatto_sqlite_adapter_free_buffer` | — | P | N | none | Database | adapter-owned buffer lifetime |
| `scatto_sqlite_adapter_prepare` | 27 | P | O | none | Database | copied SQL and generation-checked handle |
| `scatto_sqlite_adapter_statement_query` | 28 | P | O | none | Database | copied bounded result; buffer freed by caller |
| `scatto_sqlite_adapter_statement_execute` | 29 | P | O | none | Database | copied parameters; affected-row output |
| `scatto_sqlite_adapter_statement_close` | 30 | P | O | none | Database | consumes statement; invalidates token |
| `scatto_sqlite_adapter_transaction_begin` | 31 | P | O | none | Database | one generation-checked child transaction per connection |
| `scatto_sqlite_adapter_transaction_commit` | 32 | P | O | none | Database | consumes transaction; rollback or retires connection on failure |
| `scatto_sqlite_adapter_transaction_rollback` | 33 | P | O | none | Database | consumes transaction; also backs implicit cleanup |
| `scatto_sqlite_adapter_statement_query_int2` | 34 | P | O | none | Database | two direct integer bindings; scalar INTEGER output |

D166 adds `std.sql` nullable-kind and optional-value operations at runtime
dispatcher tags 35..40. These tags have no `scatto_sqlite_adapter_*` export
and do not change adapter ABI v6. D170/ADR 0132 routes pure codec operations
through `scatto_rt_sql_value_call` under runtime ABI 0.33.0; only actual
`std.sqlite` database operations use `scatto_rt_sqlite_call` and require the
optional adapter archive.

`scatto-release package --sqlite-adapter PATH` can include the optional static
archive in both the host toolchain and target kit. It requires the pinned
archive basename and an adjacent `.metadata.json` sidecar with schema version,
target triple, SQLite adapter ABI and archive SHA-256; the package manifests
record the hash. The SPDX inventory merges the adapter's separate Cargo
metadata and lockfile, matching package identity by name, version and source.
The release workflow builds the adapter for its Linux x86_64 and macOS arm64
matrix, creates this sidecar and passes the archive to both package formats.
The extracted-toolchain smoke test also links and runs a SQLite program when
the adapter is present. A local macOS arm64 package and SQLite smoke pass;
the hosted Linux run and native x86_64 verification remain open. Missing
license text is recorded as `NOASSERTION`, and unresolved NOTICE files remain
visible in the inventory. D169/ADR 0131 permits a tag release with that
incomplete state disclosed; it does not establish license completeness. The
sidecar is unsigned and does not establish upstream artifact provenance.

`SqliteStatementHandle` is a copied opaque generation-checked token, never a
SQLite or Rust pointer; SQL bytes are copied into adapter-owned storage at
prepare time. The adapter resolves each statement through its parent
connection. Query output is adapter-owned until released with
`scatto_sqlite_adapter_free_buffer` and the exact returned length. Stable
status tags are `OK=0`, `INVALID_ARGUMENT=1`, `INVALID_HANDLE=2`, `LIMIT=3`,
`SQLITE=4`, `TYPE=5`, `INVALID_UTF8=6`, `PANIC=7`, `NOT_FOUND=8`, and
`CLOSED=9`. Previously issued handles used after explicit close, parent close
or generation reuse return `DbError.Closed`; malformed, foreign,
out-of-range or future-generation tokens return `DbError.InvalidHandle`.
`SqliteTransactionHandle` is a copied generation-checked token. One transaction
may be active per connection; existing Connection and Statement operations on
that connection participate. Commit/rollback consume the token, and parent
close invalidates it. See `docs/04-runtime-abi.md`, ADR 0124, ADR 0125, ADR
0126 and ADR 0127 for the source contract. D162, D163, D164 and D165 pass
local macOS and `linux/amd64`-emulated gates, including the copied executable
smoke; native
x86_64 hardware remains untested. D164's source and adapter tests also pass
under `linux/amd64` emulation. Its scalar profile is at parity with Rust
`prepare_cached` and beats Rust `query_row` for this workload.
For schema changes, D165 verifies transparent cached-statement reprepare,
caller validation of the current projection, and `DbError.Sqlite` when SQL is
invalidated.
Application-owned migrations under D167 use existing transaction and
statement operations; this adds no native adapter entry point or ABI change.
Adapter, CLI and archive-size evidence is recorded in [STATUS.md](../STATUS.md);
raw samples are in `benches/raw`. No general performance claim is made. M6.2
remains in progress.

## Optional HTTP server adapter (ABI 1)

These symbols belong to the independent, opt-in
`libscatto_http_server_adapter.a`; they are not part of
`ALL_RUNTIME_SYMBOLS`. They are only called from the adapter boundary and never
from a native thread into generated Scatto code.

| Entry point | Affinity | Blocking | Managed | Effect | N>1 gate |
|---|---|---|---|---|---|
| `scatto_http_server_adapter_abi` | I | N | none | internal | none; scalar handshake |
| `scatto_http_server_adapter_submit` | P | N | none | internal | bounded queue and copied native input; no GC access |
| `scatto_http_server_adapter_cancel` | P | N | none | internal | generation-checked op table; no GC access |

The adapter owns one native reactor thread and a bounded queue. It implements
bind, next, reply and stop; idle `next` accepts observe cooperative
cancellation. The managed runtime path and source API are documented in
`docs/27-http-server-abi-v1.md` and `STATUS.md`.
