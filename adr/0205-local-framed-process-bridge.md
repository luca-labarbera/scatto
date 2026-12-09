# ADR 0205 · Local framed process bridge

Status — accepted under D241.

## Scope

X3.12 implements one Scatto-to-worker exchange over local stdio. The worker
implements the protocol as a native executable for the host. A Scatto caller
encodes its application input and decodes the response with typed codecs such
as [ServiceContract v1](0173-service-contract-json-codecs.md). The runtime
validates the transport and compares a supplied SHA-256 IDL digest during the
handshake. Both endpoints agree separately on the IDL bytes and payload schema.

## Source and launch

```text
import std.process
await process.call(executable: String, idl_sha256: String, method: String,
                   request: String, timeout_ms: Int)
    -> Result<String, (ProcessError, Int, String)> effects [Process, Task]
```

In the manifest, `[permissions] process = ["./worker"]` requests the executable.
`scatto run --allow process` grants the capability for the invocation. Pass
the same project-relative identifier from the manifest, such as `./worker`.
Missing request or grant is a run preflight error. An identifier outside
the effective allowlist returns `Denied`.

The launcher checks the authorized path for a regular executable of the host
target, disallows symlinks, and snapshots its SHA-256 digest. Executable
files have a 256 MiB cap. The runtime checks the selected file against
that digest and launches the verified bytes from a private copy. The
worker starts in the staging directory with an empty environment, stdio
descriptors and the executable's own `argv[0]`.
Scatto invokes the native binary directly. The worker runs with the operator's
OS privileges. Separate OS isolation is required for untrusted binaries.

The native profiles are macOS arm64 and Linux x86_64 with glibc 2.34 or newer.
The runtime terminates the owned process group and reaps its child on
completion, timeout and cancellation. The worker and its descendants must
stay in that group. Successful calls consume one reply and require stdout
EOF and a clean exit. There is a single monotonic deadline from staging
and spawn through the handshake, response and exit. It accepts 1–60,000 ms.
At most eight calls may be live in a runtime. Stderr is drained with a
64 KiB cap. Worker stderr stays outside the result. If a shorter
`task.timeout` cancels a call, the outer task reports `TaskError.Timeout`.
Callers handle retry policy and application idempotency.

## Stdio protocol v1

Each frame is a four-byte unsigned big-endian byte count followed by that
many UTF-8 bytes containing one JSON object. The initial cap is 1 MiB, and
zero lengths, duplicate keys and invalid JSON are rejected. The envelope
fields are closed. Field order is immaterial.

1. Scatto sends `{"kind":"hello","version":1,"idl_sha256":hash,"methods":[method],"max_frame":1048576}`.
   The hash is 64 lowercase hexadecimal characters. The method is 1–64 ASCII
   bytes, starts with a letter, and continues with letters, digits, `.`, `_`
   or `-`.
2. The worker replies with `hello_ack` in the same shape. It echoes the
   version, digest and one-element method list. Its `max_frame` selects a
   positive integer up to 1 MiB and becomes the cap for the remaining frames.
3. Scatto sends `{"kind":"call","id":"1","method":method,"params":value,"timeout_ms":ms}`.
   Here `params` is the input JSON value itself. The caller supplies one
   strict JSON value in the `request` argument.
4. The worker replies with either
   `{"kind":"result","id":"1","ok":true,"value":value}` or
   `{"kind":"result","id":"1","ok":false,"error":{"code":code,"message":message,"retryable":boolean}}`.
   The error code is a 1–64-byte ASCII token of letters, digits, `.`, `_`
   or `-`. Its message has a 1024-byte UTF-8 limit. The worker writes only
   protocol frames to stdout.

On success Scatto receives the JSON serialization of `value`. On failure the
tuple carries a `ProcessError`, an integer status and a string detail. The
status and detail default to zero and the empty string.

| Variant | Meaning |
|---|---|
| `Denied` | Executable missing from the effective allowlist or bytes no longer match. |
| `InvalidRequest` | Invalid digest, method, timeout or request JSON. |
| `Limit` | Executable size, frame, stderr or live-call limit exceeded. |
| `Timeout` | Call deadline expired. |
| `Cancelled` | Owning task cancelled the call. |
| `Protocol` | Handshake, framing, reply envelope or stdout completion violated the protocol. |
| `Spawn` | Native staging or launch failed. |
| `Exit` | Worker failed to exit cleanly. The status is the exit code or negative signal number. |
| `Remote` | Worker returned an application error and exited cleanly. The detail is the strict JSON error object. |

This bridge uses runtime ABI `0.63.0`. The [Go interoperability plan](../docs/extensions/22-go-orchestration.md)
owns generated SDKs and the reverse direction. Registry resolution of worker
packages and streaming protocols have their own acceptance gates.

## Verification

The [source example](../examples/extensions/process-bridge/README.md) compiles
a C worker offline and checks a typed 64-bit reply. The
[CLI integration tests](../crates/scatto-cli/tests/process_bridge.rs) also
exercise the permission handshake, malformed and oversized replies, worker
exit, deadline and cancellation. The lifecycle worker records its PID and
its descendant holds a kernel lock; a new call checks both after cancellation
before the Scatto host exits.

```sh
./scripts/cargo test --locked --offline -p scatto-cli --test process_bridge
```
