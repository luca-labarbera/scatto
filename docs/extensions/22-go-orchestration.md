# 22 — Go interoperability, workers and orchestration

## Local stdio bridge

X3.12 lets a Scatto program invoke a trusted local native worker that
implements [framed stdio v1](../../adr/0205-local-framed-process-bridge.md).
The protocol works with a compiled Go worker that implements the same
handshake and payload contract. The [C example](../../examples/extensions/process-bridge/README.md)
is the repository's runnable reference for this direction. The transport
uses the `Process` and `Task` effects, explicit executable permission, a
single deadline and one call per process.

## Generated Scatto client and Go worker

[ADR 0210](../../adr/0210-typed-local-bridge-bindings.md) implements
`scatto bind bridge plan`, `generate` and `check` for one-shot local calls.
The [example](../../examples/extensions/go-worker/README.md) includes the
interface, the handwritten Go handlers, the caller and the offline build.
The Scatto client uses the ServiceContract profile for public request and
response records. The Go worker receives a context with a deadline and
validates method names, record fields and value representations before
dispatch. A mismatch fails before application code receives the request.

## Generated Go host and Scatto worker

[ADR 0212](../../adr/0212-generated-go-host-and-scatto-worker.md) adds the
reverse direction using a private request file and a bounded JSON reply.
The [example](../../examples/extensions/scatto-worker/README.md) shares the
IDL with the framed example. A Go host owns the deadline, approved native
executable and child process. The Scatto entry point selects the method and
calls a typed implementation. Only the request file and method arguments
are granted through the Scatto runtime.

## Planned interoperability

A remote extension using authenticated Unix sockets or TCP/TLS
needs its own protocol and lifecycle decision. gRPC/Protobuf bindings
also require a compatibility gate. Any native cgo integration requires
separate ABI, thread and lifecycle review.

## Nullable fields and nested enums

[ADR 0218](../../adr/0218-bridge-options-and-nested-enums.md) adds
`{"option": T}` and `{"enum": {"name": "Status", "variants": [...]}}`
to both profiles. Each variant has a name and may declare one `payload`,
including another enum. Options map to Scatto `Option<T>` and Go `*T`.
Encode absence as `null` while keeping the record key present. An enum
encodes a `tag` and includes `value` only for a payload case. The
[shared example IDL](../../examples/extensions/go-worker/bridge.idl.json)
uses a nested enum, optional text with a UTF-8 byte limit and optional I64.
The values follow the [ServiceContract JSON profile](../../adr/0173-service-contract-json-codecs.md).

## Composite fields

[ADR 0213](../../adr/0213-composite-local-bridge-fields.md) extends the
same IDL in both directions. Each field's `type` can be a scalar name or
a single-key object. Use `array`, `map` or `record` for collections and
nested records. For example,
`{"name": "scores", "type": {"map": {"array": "I32"}}}` generates
`Map<String, Array<I32>>` in Scatto and `map[string][]int32` in Go.

A field with `{"option": T}` is still required in the JSON record.
Scatto `None` and a nil Go pointer are represented by `null`. Nil Go
slices and maps encode as empty collections. Each named record has one
consistent definition within an IDL. See the [complete nested IDL](../../crates/scatto-cli/tests/fixtures/bridge-compound/bridge.idl.json)
used by the bidirectional offline test.

## Orchestrator recipes

- **Temporal.** Keep Workflow code deterministic. A Go Activity owns the
  child or calls a long-lived service, passes an explicit deadline and
  idempotency key, and maps application errors to its retry policy.
  Treat a transport timeout as an unknown application outcome. Use durable
  deduplication at the business boundary for retries with external effects.
  Go Activity cancellation owns termination when it owns the process.
- **Kubernetes and custom schedulers.** Run the Scatto executable as a job
  with structured input and output, explicit resource limits, cancellation
  signals, idempotency and separate secrets.
- **Queue workers.** Assume at-least-once delivery. Acknowledge after
  verifying the result and set a dead-letter policy and concurrency bound.

## Acceptance for X3.3 and X3.4

Run both local profiles on the supported release targets with a common
typed fixture. Cover interface mismatches, bad lengths, malformed payloads,
worker crash, timeouts,
cancellation and cleanup, stdout pollution, stderr limits, unauthorized
executables and descriptor/environment isolation. Record startup,
round-trip and serialization costs with the
[local bridge harness](../../benches/opt/local_bridge/README.md). Test
the Temporal recipe with the pinned Go SDK and demonstrate retries and
deduplication with an observed external-effect counter.
