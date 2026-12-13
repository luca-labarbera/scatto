# ADR 0210 · Generate a typed Scatto client and Go worker from one IDL

Status: implemented first direction of X3.3 under D246.

The reverse profile is specified in [ADR 0212](0212-generated-go-host-and-scatto-worker.md).

## Context

The X3.12 process bridge uses an exact interface digest and typed application
codecs. Duplicating the digest and record shapes in two codebases invites
drift. Both sides need to reject a mismatched interface before dispatch.

## Decision

`scatto bind bridge plan --idl FILE` validates the [v1 interface](../schemas/extensions/bridge-idl.schema.json)
and type-checks the generated Scatto module in memory. All commands use the
same strict JSON parser as the service-contract tools. The input bound is
1 MiB and the nesting limit is 32. The digest covers the exact bytes under
[ADR 0205](0205-local-framed-process-bridge.md). Method and field names are
lowercase ASCII identifiers. A repeated record name must have one definition.
The profile permits up to 64 methods and 64 fields per record.

`generate` and `check` also take `--lang scatto|go --output DIR`. The output is
one file per language. Publication uses a complete staged file and an
exclusive link. An identical file is accepted. A changed or unrelated file
is preserved. The check compares exact bytes without writing. Each command
prints a [schema-v1 report](../schemas/extensions/bridge-bind-report.schema.json).
A rejected interface or stale file exits 1. CLI usage and unreadable input
exit 2.

- `bridge.sctt` exposes the public records and one async `call_<method>`
  function per method. Its arguments are the approved worker path, typed
  request and timeout in milliseconds. Encoding and decoding use
  [ServiceContract v1](0173-service-contract-json-codecs.md). The return type
  carries a typed reply or the existing process error tuple. Invalid local
  input and malformed remote output map to `InvalidRequest` and `Protocol`.
- `bridge.go` defines Go records, a typed `BridgeHandler` interface and
  `ServeBridge` in package `main`. Application code supplies the implementation.
  The generated worker checks the exact handshake, request ID, method,
  closed request keys, timeout and frame size before invoking the handler
  with a deadline context. It handles one call per process. A nonempty
  `errors` list restricts the remote codes a handler can return.
  `idempotent` describes the method for callers. Retry decisions stay
  with the application.

The scalar profile supports `Bool`, `String` with optional UTF-8 byte limit,
and `I64` as canonical signed decimal strings. The runtime keeps responsibility
for spawn authorization, frame limits, cancellation and reaping.

## Alternatives and consequences

A dynamic map-based dispatch API would leave application code responsible for
type assertions and integer fidelity. Generating explicit typed functions
lets the Go and Scatto compilers check handler and call signatures. The
generator runs offline without invoking a compiler subprocess. Go is
required when building the worker. The reverse direction and richer IDL
types remain later X3.3 work.

## Verification and migration

The [example](../examples/extensions/go-worker/README.md) exercises two methods
and a typed round trip. CLI tests cover stale or modified generated files,
malformed interfaces, denied execution, UTF-8 limits and application errors.
Go tests cover strict fields, duplicate keys, mismatched digests, invalid
Unicode and both signed 64-bit extrema. Existing X3.12 callers and workers
can use the same protocol and runtime ABI.
