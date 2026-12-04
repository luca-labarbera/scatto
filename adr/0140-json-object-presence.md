# ADR 0140: JSON object field presence

- Status: LOCKED; owner-authorized 2026-12-04 as part of continuing the open
  language gaps.
- Decision: D178.
- Scope: one pure predicate on an opaque parsed JSON `Value`.
- Runtime ABI: `0.39.0`, after D177's planned `0.38.0` Map key extraction.

## Context

`std.json.field(Value, String)` returns the selected immutable `Value`, or
`JsonError.MissingField` with the attempted member path. Callers need a way to
distinguish an optional absent member from a wrong-type receiver without
turning normal absence into an error or duplicating object traversal.

## Decision

Add:

```text
std.json.has_field(value: Value, name: String) -> Result<Bool, JsonError>
```

- For an object, return `Ok(true)` when the exact decoded key exists and
  `Ok(false)` otherwise. Absence is not `MissingField`.
- For a non-object, return `Err(JsonError.WrongType(path))` at the selected
  Value's existing RFC 6901 path.
- Compare the caller's UTF-8 string to the decoded JSON key bytes exactly. Do
  not normalize Unicode or reinterpret escape spellings.
- Read the existing immutable flat document. Do not copy or construct a JSON
  node, expose object iteration, or change `field` behavior.
- The function is pure and adds no language effect. The base runtime ABI
  advances to `0.39.0`; adapter ABI and document layout do not change.

## Alternatives and consequences

- Returning `Bool` for every Value was rejected because it would silently map
  wrong-type input to absence and lose a useful checked failure.
- Reusing `field` and suppressing `MissingField` at source level was rejected
  because it cannot distinguish an absent key from other errors without
  repeating path/type policy in every caller.
- Adding object iteration or `keys` was rejected as broader than presence
  checking and would expose ordering and collection-allocation semantics.
- Presence checking scans object entries linearly, like `field`; it allocates
  no result value and stops at the first exact key match.

## Verification

- Checker tests assert exact E2001 spans for non-Value and non-String
  arguments and E2006 for arity.
- CLI `.sctt` integration under GC stress covers present, absent, escaped-key
  exactness, nested path-aware WrongType and reuse of the source Value.
- Cranelift imports only `scatto_rt_json_has_field`; ABI inventory and docs
  identify the symbol and source signature.
- Run affected tests, formatter and Clippy locally using the SSD target/cache.

## Migration and impacted specifications

This is additive source API; existing programs and JSON document layout need
no migration. Update `docs/00-decisions.md`, `docs/04-runtime-abi.md`,
`docs/09-stdlib.md`, `docs/12-roadmap.md`, `docs/22-native-adapter-inventory.md`
and `STATUS.md` together.

## Boundaries

D178 adds only presence checking. Object length, iteration, key/value
enumeration, JSON construction and typed record decoding remain separate
contracts.
