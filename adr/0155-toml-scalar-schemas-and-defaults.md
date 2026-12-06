# ADR 0155: TOML scalar schemas and defaults

Status: second X3.17 implementation under D193. Runtime ABI 0.47.0.

## Scope

Programs may validate a parsed configuration document against an explicit
schema and materialize defaults in a new immutable document. The schema is a
TOML String supplied by the program.

```text
std.toml.apply_schema(document: TomlDocument, schema: String)
    -> Result<TomlDocument, TomlSchemaError>
```

A schema uses an optional root property `unknown` with values `"reject"`
(default) or `"allow"`, and a required `fields` array of tables.
Each field declares a `path` and `kind` (`"string"`, `"int"` or `"bool"`).
It can declare `required` (defaults to true) and a `default` of the exact
kind. An empty set of rules uses `fields = []`.

## Contract

- Field paths are nonempty table-only RFC 6901 pointers. Slash and tilde
  escapes have the same meaning as in the getters. A scalar rule cannot
  overlap another rule or be its ancestor. Unknown schema properties are
  rejected.
- An existing value must have the declared exact type. A default fills a
  missing field even when `required = false`. Missing tables are created
  only when applying a default. A scalar encountered where a parent table
  is required gives `WrongType` at that parent path. An optional field with
  no default remains absent.
- Validate rules in declaration order. With `unknown = "reject"`, every
  key must be declared or be a table prefix of a declared key. Report the
  first unknown path in deterministic key order. With `"allow"`, extra
  keys keep their existing observable values.
- Errors are `Syntax(Int)`, `InvalidSchema(String)`, `Missing(String)`,
  `WrongType(String)`, `UnknownField(String)` and `Limit`.
  Syntax carries a zero-based schema byte offset. InvalidSchema points
  within the schema, and the other String payloads point into the config.
- The schema is limited to 2 MiB and 1,024 rules. Pointers are limited to
  4,096 bytes and 32 segments including the scalar leaf. The resulting
  document follows the snapshot, table depth and entry limits in ADR 0152.
  Application is atomic. Files, environment and secrets are explicit inputs.

## Alternatives and consequences

Using ordinary TOML for the schema keeps the configuration feature usable
with the current parser and typed getter APIs. Record declarations or an
additional schema language would require additional compiler semantics.
Scalar validation and immutable default application work with existing
config documents. Getters remain available with their existing signatures.

## Migration and verification

ABI 0.47.0 adds `scatto_rt_toml_apply_schema`. Existing sources need no
migration. Verify typed errors, surviving managed values and paths, limits,
scalar/parent conflicts, defaults, and retention of explicit false, zero
and empty strings. Record actual verification in STATUS.
