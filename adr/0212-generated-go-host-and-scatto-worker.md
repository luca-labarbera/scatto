# ADR 0212 · Generate a Go host and a native Scatto worker

Status — implemented local file profile of X3.3 under D248.

## Context and decision

The Go host needs to call prebuilt Scatto application logic without an
embedded runtime, shell, compiler or Go/Scatto ABI coupling. Scatto's native
runtime already has bounded filesystem reads, scoped arguments, console
output and strict ServiceContract JSON codecs. Use those capabilities for
a one-shot worker on macOS arm64 and Linux x86_64.

`scatto bind bridge generate` and `check` accept `--lang go-host` for
`bridge.go` and `--lang scatto-worker` for `bridge.sctt`. The bindings use
the same v1 IDL and exact-byte digest as ADR 0210. The worker module offers
`method()`, `read_<method>()` and `write_<method>(reply)`. The program's
`main` selects the operation and calls its typed implementation. The Go
SDK exposes a typed method per operation, with a context and a timeout.
Error results stay separate from transport failures via `*BridgeError`.
Request and response values use the same I32, I64, String and Bool rules
as the framed bindings. Both records have closed keys in this profile.

The host takes an absolute path and an operator-approved SHA-256. It opens a
regular executable without following a final-component symlink, verifies
its bytes while copying to a private per-call directory and executes that
copy. The executable cap is 256 MiB. The profile admits thin Mach-O on
macOS and ELF on Linux. Only use trusted Scatto binaries and their trusted
system dependencies. A digest identifies bytes. OS isolation is a separate
deployment concern. The host manages the direct child and the worker
contract requires it to run without descendants.

For each call the host writes at most 1 MiB of UTF-8 JSON to `request.json`
with mode `0600`. The worker receives the exact IDL digest and method in two
arguments. Its working directory is private, stdin is closed, and its
only runtime grants are process arguments and read access to that file.
The worker checks the digest and selected method before decoding. A reply is
one JSON line, either `{"tag":"Ok","value":reply}` or
`{"tag":"Err","value":{"code":code,"message":message,"retryable":bool}}`.
For a malformed request the example emits no reply, which the host detects
as a protocol failure. A nonzero exit is a process error. The host rejects
extra stdout, invalid UTF-8, duplicate or unknown keys and oversized output.
The payload cap is 1 MiB plus a newline on stdout, and stderr is discarded
with a 64 KiB cap. The timeout covers staging through exit, subject to local
filesystem calls and OS process cleanup. At most eight calls per client may
be active. Cancellation terminates and reaps the direct child. The host
removes the private directory after the call. Retries are caller-owned.

## Alternatives and consequences

A framed stdin entry point would need new language/runtime I/O and an ABI
review. The private file profile reuses code already available to native
Scatto projects. It adds a staged executable and a short-lived request file
per call. Use a private temporary filesystem appropriate for the request
data. This profile serves one request per process and is separate from the
framed stdio exchange in ADR 0205. The same IDL can generate both pairs of
bindings. Existing framed endpoints use their original target flags.

## Verification and migration

The [offline example](../examples/extensions/scatto-worker/README.md) shares
the IDL with the Scatto-to-Go fixture. The
[process tests](../crates/scatto-cli/tests/process_bridge.rs) exercise both
paths and verify strict fields, exact I32 and I64, Unicode, remote errors,
pin and IDL mismatch, path checks, malformed replies, output limits, crash,
deadline and cancellation. The launch uses standard Go packages and a native
Scatto binary. The affected specification is
[Go interoperability](../docs/extensions/22-go-orchestration.md).
