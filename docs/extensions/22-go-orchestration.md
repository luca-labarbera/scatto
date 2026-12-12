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
validates method names, record fields and scalar representations before
dispatch. A mismatch fails before application code receives the request.

## Planned interoperability

X3.3 covers generated Go bindings and the reverse direction, Go host to
Scatto worker. Have the Go host own orchestration and the worker own its
typed application logic. Use the same IDL and wire semantics on both
sides. A remote extension using authenticated Unix sockets or TCP/TLS
needs its own protocol and lifecycle decision. gRPC/Protobuf bindings
also require a compatibility gate. Any native cgo integration requires
separate ABI, thread and lifecycle review.

Future conformance cases include optional fields and nested enums.
Shared values use the
[ServiceContract JSON profile](../../adr/0173-service-contract-json-codecs.md).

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

Run both Go host to Scatto worker and Scatto host to Go worker on the
supported release targets with a common typed fixture. Cover handshake
mismatches, bad lengths, malformed payloads, worker crash, timeouts,
cancellation and cleanup, stdout pollution, stderr limits, unauthorized
executables and descriptor/environment isolation. Record startup,
round-trip and serialization costs from offline conformance runs. Test
the Temporal recipe with the pinned Go SDK and demonstrate retries and
deduplication with an observed external-effect counter.
