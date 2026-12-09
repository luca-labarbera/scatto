# P7 adapter classification

Status: proposed P7 classification for runtime ABI `0.63.0`. It classifies all
135 `scatto_rt_*` entry points currently listed in
[`docs/22-native-adapter-inventory.md`](../../22-native-adapter-inventory.md).
It does not enable any adapter under N > 1.

The classification uses the categories required by extension 31 and the
P7 decision packet:

- **managed-safe**: no managed dereference, allocation, root mutation or GC
  transition. The call may still trap or terminate the process where that is
  its explicit contract.
- **bounded-managed**: may allocate, read frozen managed objects or mutate
  worker-owned roots. It requires a registered worker, the current heap epoch
  and the documented bounds/safepoints.
- **native-quiescent**: performs OS I/O, entropy or other potentially blocking
  work. Managed pointers must not cross the native wait; data is copied or
  represented by validated IDs.
- **affinity-required**: requires serialized process/handle ownership or a
  specific owner thread. Workers may call it only through the reviewed owner
  queue/proxy.
- **unsupported-under-n>1**: must fail closed until a later protocol replaces
  the current sequential or test-only behavior.

## Classification

| Class | Entry points | P7 rule |
|---|---|---|
| managed-safe | `scatto_rt_int_add`, `scatto_rt_int_sub`, `scatto_rt_int_mul`, `scatto_rt_int_div`, `scatto_rt_int_rem`, `scatto_rt_int_neg`, `scatto_rt_copy_bytes`, `scatto_rt_time_monotonic_ms`, `scatto_rt_time_unix_ms` | No heap lock or epoch transition. Checked-arithmetic traps and caller-owned byte ranges retain their existing contracts. |
| bounded-managed | `scatto_rt_alloc`, `scatto_rt_roots_push`, `scatto_rt_roots_pop`, `scatto_rt_string_new`, `scatto_rt_bytes_new`, `scatto_rt_string_len`, `scatto_rt_text_equal`, `scatto_rt_text_char_count`, `scatto_rt_text_from_utf8`, `scatto_rt_text_to_utf8`, `scatto_rt_text_slice`, `scatto_rt_path_normalize`, `scatto_rt_path_join`, `scatto_rt_path_parent`, `scatto_rt_path_file_name`, `scatto_rt_path_extension`, `scatto_rt_path_stem`, `scatto_rt_path_is_absolute`, `scatto_rt_json_parse`, `scatto_rt_json_stringify`, `scatto_rt_json_field`, `scatto_rt_json_has_field`, `scatto_rt_json_object_len`, `scatto_rt_json_object_keys`, `scatto_rt_json_array_len`, `scatto_rt_json_array_get`, `scatto_rt_json_as_string`, `scatto_rt_json_as_int`, `scatto_rt_json_as_bool`, `scatto_rt_json_as_float`, `scatto_rt_json_is_null`, `scatto_rt_env_get`, `scatto_rt_env_args`, `scatto_rt_array_empty`, `scatto_rt_array_len`, `scatto_rt_array_get`, `scatto_rt_array_len_trusted`, `scatto_rt_array_get_trusted`, `scatto_rt_array_push`, `scatto_rt_array_push_unique`, `scatto_rt_array_set`, `scatto_rt_array_slice`, `scatto_rt_array_reverse`, `scatto_rt_array_concat`, `scatto_rt_array_set_unique`, `scatto_rt_map_empty`, `scatto_rt_map_get`, `scatto_rt_map_get_trusted`, `scatto_rt_map_insert`, `scatto_rt_map_insert_unique`, `scatto_rt_map_len`, `scatto_rt_map_keys`, `scatto_rt_map_values`, `scatto_rt_map_entries`, `scatto_rt_map_entry_at`, `scatto_rt_map_remove`, `scatto_rt_task_new`, `scatto_rt_task_await_into`, `scatto_rt_task_checkpoint`, `scatto_rt_task_cancel`, `scatto_rt_reactor_drain`, `scatto_rt_http_defaults`, `scatto_rt_http_request_task`, `scatto_rt_http_value`, `scatto_rt_http_body_task`, `scatto_rt_http_server_value`, `scatto_rt_http_server_start_task`, `scatto_rt_http_server_stop_task` | Runs only on a registered managed worker with epoch/safepoint checks. Trusted Array/Map reads are restricted to synchronous Release compiler calls with a live root and exact static descriptor; they validate header, kind, size and container bounds but do not establish N>1 safety. Map length reads the validated logical count without allocation; `map.keys` allocates a descriptor-checked immutable Array snapshot in insertion order and relies on the rooted source Map across allocation; immutable removal returns the source without allocation for an absent key and otherwise copies remaining entries in order into a fresh Map. JSON array access reads the immutable document and publishes a rooted shared `Value`; object-presence and object-length checks read the same frozen document and allocate a path only for wrong-type errors; Object key snapshots keep the input document and output String array rooted through allocation; Bool/Float access validates the node and roots decoded managed error paths; P2 still gates worker-safe heap access. Trusted Map reads accept only unmanaged scalar keys. `map_insert_unique` is internal and requires the compiler's local uniqueness proof; it roots the source through growth allocation. `array_push_unique` requires a Release MIR proof for one fresh local push chain with no observable aliases and a recursively copyable, non-affine element; managed slots are copied before length advances and roots cover array/source across growth allocation. `array_set_unique` remains scalar-element only. Preserve checked behavior and the immutable fallback for all unproven sites. The checkpoint additionally requires an active dispatched task and may request a scheduler Yield. HTTP task creation stages bounded inputs for first-poll submission and never retains a managed pointer in the adapter; server start/stop validate `network_listen` and keep temporary managed values rooted. |
| bounded-managed | `scatto_rt_json_build` | Copies the selected JSON subtrees into a new bounded document. The compiler roots source values and names for the duration of the call. P2 gates worker-safe allocation. |
| bounded-managed | `scatto_rt_json_decode` | Validates bounded input and writes a concretely typed result, rooting the parsed document and partially initialized output. P2 gates worker-safe allocation. |
| bounded-managed | `scatto_rt_json_encode` | Traverses the rooted typed input using bounded scratch storage, then allocates one output String or a typed error path. P2 gates worker-safe allocation. |
| bounded-managed | `scatto_rt_json_decode_service` | Roots the parsed ServiceContract document and partially initialized typed output. P2 gates worker-safe allocation. |
| bounded-managed | `scatto_rt_json_encode_service` | Traverses the rooted ServiceContract input and allocates one bounded String or typed error path. P2 gates worker-safe allocation. |
| bounded-managed | `scatto_rt_text_decode`, `scatto_rt_text_decode_http`, `scatto_rt_text_decode_html` | X3.14 validates and decodes bounded rooted Bytes into a managed String. P2 gates worker-safe allocation. |
| bounded-managed | `scatto_rt_toml_parse`, `scatto_rt_toml_get` | X3.17 parses bounded text and reads rooted immutable TOML snapshots. String results are copied while the source root is live. |
| bounded-managed | `scatto_rt_toml_apply_schema` | Validates rooted immutable input and writes a managed configuration snapshot or managed error path. |
| bounded-managed | `scatto_rt_time_sleep` | X3.18 creates a bounded task and arms the monotonic timer on first poll. Cancellation removes the timer with the task. Production remains N=1. |
| bounded-managed | `scatto_rt_process_call` | X3.12 copies bounded JSON and identity values before native work begins. The process worker holds Rust-owned buffers only. Completion returns through the existing reactor, and cancellation joins process cleanup outside the task-table lock. |
| bounded-managed | `scatto_rt_html_parse`, `scatto_rt_html_select`, `scatto_rt_html_text`, `scatto_rt_html_attribute` | X3.15 uses immutable bounded managed HTML snapshots. Selected nodes trace their document. P2 gates worker-safe allocation. |
| bounded-managed | `scatto_rt_regex_compile`, `scatto_rt_regex_is_match`, `scatto_rt_regex_find`, `scatto_rt_regex_replace_all` | X3.16 uses a bounded cache of compiled patterns per worker and a budget for replacement. P2 gates worker-safe allocation. |
| bounded-managed | `scatto_rt_http_options`, `scatto_rt_http_header`, `scatto_rt_http_with_header`, `scatto_rt_http_session_options`, `scatto_rt_http_with_redirect_origin` | M4.3b/c immutable request/session option builders. Validate field bounds, origins and reserved payload words before publication; roots managed operands across allocation and no pointer crosses to the adapter. |
| bounded-managed | `scatto_rt_http_session` | M4.3c validates options and creates a task-owned affine session. It stores the adapter close callback with the generation-checked handle and defers cleanup outside the task-table lock. |
| bounded-managed | `scatto_rt_http_response_status` | Reads the captured HTTP status under the handle-table lock from a live generation-checked response. P7 gates handle ownership under multiple workers. |
| bounded-managed | `scatto_rt_http_response_header_values` | M4.3c reads a live generation-checked response and allocates a bounded, rooted string array using the compiler's exact `Array<String>` descriptor. |
| bounded-managed | `scatto_rt_http_stream_next_task`, `scatto_rt_http_stream_status`, `scatto_rt_http_stream_header_values` | M4.3c ABI 0.29.0 creates and reads generation-checked task-owned streams; request data is copied, one bounded pull is admitted at a time, and returned managed bytes/header arrays are rooted. Stream-cap overflow completes as `HttpError.Protocol`. |
| bounded-managed | `scatto_rt_sql_value_call` | ABI 0.33.0 pure `std.sql` codecs, `SqlKind`, and row validation; roots managed operands and validates static descriptors, with no adapter reference. P2 still gates worker-safe heap access. |
| native-quiescent | `scatto_rt_fs_open`, `scatto_rt_fs_read`, `scatto_rt_fs_read_chunk`, `scatto_rt_fs_write_atomic`, `scatto_rt_random_secure_bytes` | Copy data before the native wait, bound the request, release table locks during I/O and allocate/root only after re-entry through the epoch gate. |
| native-quiescent | `scatto_rt_compress_call` | Validates and copies the input before the bounded native call, then allocates the managed result after leaving the native boundary. |
| affinity-required | `scatto_rt_console_print_i64`, `scatto_rt_console_print_string`, `scatto_rt_test_assert_eq_i64`, `scatto_rt_test_assert_bool`, `scatto_rt_trap`, `scatto_rt_fs_close_read`, `scatto_rt_http_close` | Serialize process output/fatal paths and handle-close ownership through one reviewed owner. A worker must not hold managed/root/task locks while waiting for that owner. |
| affinity-required | `scatto_rt_http_session_close`, `scatto_rt_http_stream_close` | Closes generation-checked session/stream handles exactly once on their owner. Stream close enters the native-quiescent boundary, shuts down only its isolated transport agent and joins its worker outside runtime locks; N>1 still requires the P7 owner queue. |
| affinity-required | `scatto_rt_sqlite_call` | Database dispatcher uses generation-checked task-owned handles and serialized SQLite adapter access. Adapter calls cross the native boundary with copied values; P7 requires worker-owned handles and owner routing. |
| unsupported-under-n>1 | `scatto_rt_gc_collect`, `scatto_rt_gc_stress`, `scatto_rt_gc_live_bytes`, `scatto_rt_task_await`, `scatto_rt_task_join`, `scatto_rt_http_server_run_task` | Fail closed for managed workers until the collector coordinator and scheduler-owned await/join protocol replace the current single-worker/test-only paths. The HTTP server `run` driver remains a sequential structured driver. |
| cross-thread-ingress | `scatto_rt_reactor_post`, `scatto_rt_http_complete`, `scatto_rt_http_server_complete` | Callable from any thread without claiming the managed worker; never touches the task table; bounded inbox with full (1) and invalid-target (2) return codes. `http_complete` and `http_server_complete` copy adapter data before posting. |

## Implementation gates

1. Add a machine-readable adapter classification derived from the same source
   as `ALL_RUNTIME_SYMBOLS`; unknown or missing entries are unsupported.
2. Bind each `bounded-managed` symbol to the worker registry and epoch gate
   before enabling N > 1.
3. Move each `native-quiescent` operation behind a copied-data/ID boundary and
   prove the file/entropy table lock is not held across blocking work.
4. Route each `affinity-required` operation through one owner queue with
   generation-checked handles and cancellation acknowledgement.
5. Keep each `unsupported-under-n>1` operation unreachable from managed child
   tasks until its owning ADR and tests pass.
6. Emit the same classification in `scatto doctor`; unsupported means
   unavailable, not a fabricated zero counter.

## Required evidence

- T-P11: blocking, cancellation, stale handle and shutdown behavior for every
  `native-quiescent` and `affinity-required` entry point.
- T-P12: worker tasks receive exactly the root process sandbox policy for
  filesystem, environment, entropy, output and native handles.
- O-01-O-06: effective CPU limits, saturation, watchdog, schema privacy,
  profiling overhead and policy non-escalation.
- P-B4, P-B6 and P-B9 once the corresponding adapter or profiling path exists.
- ABI inventory test plus
  `cargo test -p scatto-runtime --test p_ticket_docs`, which checks that this
  classification covers exactly the symbols in the native inventory and that
  both documents match the compiled ABI version.

## Non-goals

- No adapter is declared worker-safe by this document.
- No HTTP, SQLite, PostgreSQL, Redis or Go bridge availability is implied.
- No hard affinity or pinning claim is made for macOS.
- No unknown entry point receives a default-safe classification.
