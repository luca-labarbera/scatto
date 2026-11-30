# HTTP server adapter ABI v1

Status: implementation contract for M4.4 under accepted ADR 0082 (D119). This
document fixes the adapter layout and wire values; the source API and runtime
entry points are added by the M4.4 source slice.

## Function table

All fields use the LP64 little-endian targets supported by M4.5. Integer
handles are nonzero `u64`; operation and status tags are fixed-width integers.
No Rust ABI type, pointer to managed memory or native allocator crosses the
boundary.

```c
typedef void (*CompletionFn)(uint64_t op_id, uint32_t generation,
                             uint32_t status, const uint8_t *data,
                             uint64_t length);

typedef uint32_t (*SubmitFn)(uint64_t op_id, uint32_t generation,
                             uint32_t kind, uint64_t server_id,
                             uint64_t exchange_id, const uint8_t *data,
                             uint64_t length, CompletionFn completion);

typedef void (*CancelFn)(uint64_t op_id, uint32_t generation);

typedef struct {
    uint64_t abi_version;
    SubmitFn submit;
    CancelFn cancel;
} ServerAdapterV1;
```

`ServerAdapterV1` is 24 bytes, alignment 8: `abi_version` at 0, `submit` at 8,
`cancel` at 16. Both function pointers must be non-null. The adapter copies
`data` synchronously; the runtime owns no adapter allocation after submission.

Adapter symbols, excluded from the base-runtime inventory:

```text
scatto_http_server_adapter_abi() -> u64                 (must return 1)
scatto_http_server_adapter_submit(...)
scatto_http_server_adapter_cancel(op_id, generation)
```

Archive basename: `libscatto_http_server_adapter.a`.

## Operation and status tags

| Operation | Value |
|---|---:|
| bind | 1 |
| next | 2 |
| reply | 3 |
| stop | 4 |

| Submit outcome | Value |
|---|---:|
| accepted | 0 |
| limit | 1 |
| invalid | 2 |
| closed | 3 |

Rejected submissions never complete. Each accepted operation has exactly one
terminal completion.

| Completion status | Value |
|---|---:|
| success | 0 |
| denied | 1 |
| bind | 2 |
| limit | 3 |
| timeout | 4 |
| cancelled | 5 |
| io | 6 |
| protocol | 7 |

Methods use `Get=0`, `Post=1`, `Put=2`, `Patch=3`, `Delete=4`, `Head=5`,
`Options=6`.

## Wire envelope

Every non-empty submission and success payload begins with this 16-byte header,
encoded little-endian:

| Offset | Width | Field |
|---:|---:|---|
| 0 | 4 | magic `0x31534853` (`SHS1` on disk: `53 48 53 31`) |
| 4 | 2 | version `1` |
| 6 | 2 | operation kind |
| 8 | 8 | payload length, excluding this header |

Golden header for `kind=2`, `payload_len=0x0102030405060708`:

```text
53 48 53 31 01 00 02 00 08 07 06 05 04 03 02 01
```

The total submitted length must equal `16 + payload_len`; overflow, an unknown
tag, a truncated record or trailing bytes fail closed as `protocol`.

### Bind

The bind payload is at least 72 bytes:

| Offset | Width | Field |
|---:|---:|---|
| 0 | 4 | port |
| 4 | 4 | max connections |
| 8 | 8 | max header bytes |
| 16 | 8 | max body bytes |
| 24 | 8 | max response bytes |
| 32 | 8 | request timeout ms |
| 40 | 8 | write timeout ms |
| 48 | 8 | handler timeout ms |
| 56 | 8 | shutdown timeout ms |
| 64 | 4 | route count |
| 68 | 4 | reserved, zero |
| 72 | ... | route records |

Each route record is a 16-byte header followed immediately by its path:
method `u32` at +0, path length `u32` at +4, route id `u64` at +8. Paths are raw
origin-form ASCII and their declared bytes follow the record without padding.
Bind success data is 8 bytes: bound port `u32`, reserved zero `u32`. The result
must repeat the requested port; an ephemeral or different port is rejected.

### Next

| Offset | Width | Field |
|---:|---:|---|
| 0 | 4 | method |
| 4 | 4 | reserved, zero |
| 8 | 8 | route id |
| 16 | 8 | exchange id |
| 24 | 4 | path length |
| 28 | 4 | query length |
| 32 | 4 | header count |
| 36 | 4 | reserved, zero |
| 40 | 8 | body length |
| 48 | ... | path, query, headers, body |

Path bytes, query bytes, header records and body follow in that order. Each
header record is 8 bytes: name length `u32`, value length `u32`, then that many
name bytes and value bytes. Lengths are checked against the run limits before
allocation and the final cursor must land exactly at the declared payload end.

### Reply

| Offset | Width | Field |
|---:|---:|---|
| 0 | 8 | exchange id |
| 8 | 2 | status |
| 10 | 2 | reserved, zero |
| 12 | 4 | header count |
| 16 | 8 | body length |
| 24 | ... | header records, body |

Header records and body use the same encoding as `next`; no implicit framing
header is accepted. `stop` has a zero-length payload and success data.

## Limits and malformed input

The adapter validates the envelope before allocating. The documented port
range is 1024..=65535; routes are at most 128 and paths at most 2048 bytes;
request headers are at most 64 with names/value caps 128/4096 bytes; response
headers total at most 16 KiB; bodies are at most 1 MiB. Duplicate route
method/path pairs and duplicate route ids are rejected. Invalid UTF-8 or an
invalid path/method produces `protocol`; capacity exhaustion produces `limit`.
Cancellation releases each accepted operation's reserved completion exactly
once. The adapter queue accepts at most 64 pending operations and keeps at most
one live listener per process.

## Listen policy

The manifest key is separate from outbound `network`:

```toml
[permissions]
network_listen = ["127.0.0.1:8080"]
```

Only canonical `127.0.0.1:PORT` values in 1024..=65535 are accepted. The runner
forwards an exact indexed policy only when both the manifest requests it and
`scatto run --allow network_listen` grants it:

```text
SCATTO_NETWORK_LISTEN_COUNT=<n>
SCATTO_NETWORK_LISTEN_ENDPOINT_<i>=127.0.0.1:<port>
```

The runtime must validate the exact tuple before bind. Missing, malformed or
direct-process policy is denied. This key does not authorize outbound requests,
wildcard interfaces, IPv6, ephemeral ports or arbitrary filesystem access.

## Current implementation boundary

This slice adds the capability schema, manifest/CLI parsing, runner handoff,
ABI/layout fixtures and the optional
`scatto-http-server-adapter` static library. The adapter has a real fixed-port
IPv4 loopback bind/stop path, a bounded operation queue, generation-checked
stop, cancellation of queued work, copied completion buffers and deterministic
limit/bind/protocol outcomes. Its tests connect to the bound listener and
rebind after stop.

The current integration implements `next` and `reply` as well as bind/stop. The
adapter keeps the listener on one native reactor thread, accepts idle
connections with a cooperative cancellation check, copies each completion
payload and reports cancellation/log/protocol failures with the documented
statuses. Request-level malformed input, header/body caps and request deadlines
are answered with bounded 400/408/413/431 responses while the listener keeps
serving; the operation queue rejects saturation with `SUBMIT_LIMIT` without a
completion. `scatto-build` resolves and validates the optional server archive
beside the compiler, independently from `libscatto_net_adapter.a`.

Runtime ABI `0.23.0` exposes the compiler-recognised `std.http_server` value and
task entry points, including the structured `run` driver. Source handlers are
normal async Scatto functions with static named dispatch; the managed driver
maintains the single active child, roots request/response values across
allocation, arms the configured handler deadline, propagates reply/stop/timeout
errors and releases the listener through the adapter's terminal completion.
`scatto-release` can embed both optional adapters beside the compiler and in the
target kit, and its extracted smoke runs a real local server. Native conformance
covers the handler-deadline timeout on macOS arm64 and Linux x86_64. A
disconnect during an active handler and idle poll/wake-count evidence remain
before VERIFIED.
