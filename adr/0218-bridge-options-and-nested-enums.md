# ADR 0218 · Nullable fields and nested enums in the bridge IDL

Status — implemented local bindings under D254, part of X3.3.

## Context and decision

The shared [bridge IDL schema](../schemas/extensions/bridge-idl.schema.json)
accepts `{"option": T}` and named `{"enum": {"name": ..., "variants": [...]}}`
where a scalar field type was previously accepted. Each enum variant has a
`name` and may have one `payload` of type `T`. An enum payload can contain
another enum or an option. A repeated enum name must have the same variants
and payloads in the same order. Records and enums share one type namespace.
Variant names are unique in their enum. An option cannot directly wrap an
option because both layers would encode absence as `null`. The existing IDL
size and depth limits apply. Each enum has at most 64 variants.

Wire values follow the [ServiceContract profile](0173-service-contract-json-codecs.md).
An option is `null` or its value. Record keys are required, including nullable
keys. A nullary variant is `{"tag":"Case"}`. A variant with a payload is
`{"tag":"Case","value":payload}` and the `value` key is required even if its
type permits `null`. Unknown tags, duplicate keys and a `value` member on a
nullary case are protocol failures. The Scatto framed client retains its
existing ServiceContract response rule for additive fields. Go bindings
and the Scatto worker keep the closed key checks for incoming records and
enums. `max_bytes` applies to `String` and `Option<String>` record fields.
The existing wire rules for exact I32 and I64 apply inside the new types.

Scatto generates `Option<T>` and public enums. Go generates `*T` and a
named struct per enum with private storage. Construct a case using
`Status{}.NewCase(payload)`, inspect its tag with `Tag()` and retrieve a
payload with `AsCase()`. A zero-value enum has no valid case. A `nil`
option is valid. Go validates posted enum values and their nested strings
before writing and rejects malformed alternatives before dispatch.

## Alternatives and consequences

Reuse JSON `null` and tagged objects instead of introducing a presence flag
or a separate enum discriminator protocol. This preserves existing wire
representations and permits the runtime to use its compiled codec graph.
Each enum declaration is inline. Named references, recursive definitions,
collections and nested record fields are outside this slice. Native ABI,
framing, permission rules, deadlines and size caps stay the same.

## Verification and migration

Regenerate both sides from the same source IDL when adding a field or a
variant. The digest covers the exact bytes. Existing scalar IDLs still
validate. `check` reports a stale file whenever generated source differs.
The [shared example](../examples/extensions/go-worker/bridge.idl.json)
contains `Inspection`, with a nullable nested enum, a nullable limited
string and a nullable I64. Both [binding examples](../docs/extensions/22-go-orchestration.md)
use the same IDL. The focused integration tests exercise explicit nulls,
nullary and payload cases, nested I32 and I64, strict rejection and UTF-8
limits on both profiles.
