# ADR 0173 — ServiceContract v1 typed JSON codecs

Status: BE-08 ServiceContract wire profile under D209. Runtime ABI 0.54.0.

## Context

The compiled Scatto codecs and the generated TypeScript SDK use typed JSON.
ServiceContract v1 has its own wire rules, including decimal strings for I64
and additive fields in responses. Applications need to select those rules
when they exchange a matching DTO with a ServiceContract client or server.

## Decision

```text
std.json.encode_service<T>(value: T) -> Result<String, JsonError>
std.json.decode_service_request<T>(text: String) -> Result<T, JsonError>
std.json.decode_service_response<T>(text: String) -> Result<T, JsonError>
```

All three calls are pure. Encoding can infer `T` from its value. Decoding
requires one explicit `T`. They use the typed codec graph from ADR 0167 and
ADR 0170. Ordinary `encode`, `decode` and the dynamic JSON APIs keep their
existing behavior.

| Scatto type | ServiceContract v1 JSON |
|---|---|
| `Int`, `I64` | Canonical signed decimal string. Zero is `"0"`; signs on zero and leading zeroes are rejected. |
| `I32` | Exact signed 32-bit JSON number. Decimal or exponent forms are accepted when mathematically integral. |
| `Float`, `F64` | Finite binary64 JSON number. |
| `Bool`, `String`, `Bytes` | JSON boolean, Unicode string or canonical padded standard Base64 string. |
| `Array<T>`, `Map<String, T>` | JSON array or object. Scatto emits maps in insertion order. The interoperable value is independent of object member order. |
| `Option<T>` | `null` or the direct payload. Nested options are ambiguous. |
| Public record | JSON object with every field present, including nullable fields. Fields are public. |
| Public enum | `{"tag":"Case"}` for a nullary case or `{"tag":"Case","value":payload}` for one direct payload. |
| Distinct and refined scalars | `String`, `I32` or `I64` representation for distinct types. Supported signed integer refinements are enforced. |

The checker rejects non-profile primitives, opaque and affine types, tasks,
dynamic `Value`, tuples, `Result`, private types and cyclic shapes. It
validates concrete generic instances, the public names and the descriptor
limits. A schema with string length constraints can be consumed by the SDK.
Native nominal string length refinements stay staged under ADR 0088.

Request decoding rejects unknown record and enum properties. Response
decoding ignores unknown properties at any nesting level and validates
all known fields. Both reject unknown enum tags, a `value` on a nullary
case, duplicate decoded keys and invalid JSON even inside ignored fields.
`JsonError` uses RFC 6901 paths and the existing error variants. The shared
parser preserves number tokens for the I32 exactness check.

The native profile budgets 4 MiB of UTF-8 input or output, matching the SDK
default. Depth is measured from root zero through depth 32. The native JSON
document limit of one million nodes and the existing managed allocation
bounds also apply. The SDK's configurable larger transport budget does not
raise the native cap.

## Alternatives and scope

Separate call names express the three directions. The same concrete type
can use ordinary JSON and ServiceContract within one compiled program. Two
new runtime entries carry the service operation and reuse the same data
descriptor, ABI layouts and GC root protocol.

The profile implements the ServiceContract wire rules for the given Scatto
type. The application supplies a type that matches its ServiceContract
file. Compiler extraction of the contract, matching DTOs to an operation
and schema-hash binding belong to BE-09.

## Verification and migration

Rebuild compiler and runtime together. The
[cross-language harness](../scripts/check-service-codecs) generates the
SDK from a v1 contract, type-checks it and exchanges JSON through the
generated client's Fetch interface and a native Scatto executable. It
covers numeric extrema, refinements, arrays/maps, canonical Base64, enums,
nullable fields, request/response field policy and exact error paths.
The [API guide](../docs/17-library-api.md#servicecontract-v1-json) states
the public signatures. The [implementation ledger](../STATUS.md) records
the platform and toolchain evidence.
