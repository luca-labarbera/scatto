# ADR 0141: JSON object length

- Status: LOCKED; owner-authorized 2026-12-04 as the next bounded JSON
  accessor in the open standard-library gaps.
- Decision: D179.
- Scope: one pure length query over an opaque parsed JSON `Value`.
- Runtime ABI: `0.40.0`, after D178's `0.39.0` object-presence entry.

## Context

Scatto exposes `std.json.array_len`, but callers cannot ask how many members an
object contains without requesting named fields. The parsed document already
stores each object as a bounded contiguous member table. Exposing its length
does not require object iteration, key enumeration or subtree materialization.

## Decision

Add the pure builtin:

```text
std.json.object_len(value: Value) -> Result<Int, JsonError>
```

- For an object, return its member count as `Int`; an empty object returns
  `Ok(0)`.
- For a non-object, return `Err(JsonError.WrongType(path))` using the selected
  node's existing RFC 6901 path.
- Read the existing immutable document. Do not copy or construct JSON nodes or
  expose object keys.
- Successful calls allocate no managed JSON object. The wrong-type result may
  allocate its managed path in the same way as other `JsonError` results.
- The operation is pure and has no external effects.
- Runtime ABI `0.40.0` adds `scatto_rt_json_object_len(Value*, output)`;
  document layout and adapter ABIs do not change.

## Alternatives

- Add object iteration or return keys alongside length: rejected because this
  slice only needs a count and object iteration is a separate staged contract.
- Return a bare `Int` or use zero for non-objects: rejected because it would
  erase the established typed, path-aware JSON error behavior.
- Materialize an intermediate collection: rejected because the document has a
  validated member table already and the API returns only a scalar.

## Verification

- Checker tests cover the `Value` argument, `Result<Int, JsonError>` return,
  wrong receiver diagnostic and exact arity diagnostic span.
- Runtime tests cover empty/non-empty objects, nested objects, a non-object
  node's exact path, and GC stress with the source `Value` rooted.
- CLI `.sctt` coverage runs under GC stress and checks the public behavior.
- ABI inventory, CLI metadata, conformance metadata and P7 classification
  match ABI `0.40.0` and include the new runtime symbol.
- Run focused tests, workspace tests, Clippy, formatting and Markdown-link
  checks on the SSD.

## Migration and impacted specifications

This is an additive API and needs no source migration. Update
`docs/00-decisions.md`, `docs/04-runtime-abi.md`, `docs/09-stdlib.md`,
`docs/12-roadmap.md`, `docs/17-library-api.md`, `docs/22-native-adapter-inventory.md`,
the P7 classification and `STATUS.md` together.

## Boundaries

D179 adds only object length. It does not expose object keys or values, enable
Map/JSON iteration, add `Value` construction, introduce typed record decoding,
or change the flat document layout.
