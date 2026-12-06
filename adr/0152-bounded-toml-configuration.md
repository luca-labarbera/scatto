# ADR 0152: Bounded TOML configuration

Status: first X3.17 implementation under D190. Runtime ABI 0.45.0.

## Scope

Applications can parse TOML from a String they already own and read exact
String, Int and Bool fields. File reading, default selection and handling of
secrets stay explicit at the call site.

## Contract

- `std.toml.parse(String) -> Result<TomlDocument, TomlError>` uses the pinned
  TOML parser, including its duplicate-key and value validation. Syntax
  errors contain a zero-based UTF-8 byte offset. The returned document is an
  opaque immutable managed value.
- `get_string`, `get_int` and `get_bool` accept a document and a String path.
  They return the exact type with no coercion. Empty path selects the root.
  Each slash-prefixed segment is an exact key. Decode `~0` as tilde and
  `~1` as slash. An empty segment selects an empty key. Lookup traverses
  tables. Arrays, floats and date/time values parse and return `WrongType`
  when selected by a scalar getter. A missing entry or attempted descent
  through a non-table returns `Missing`.
- `TomlError` has the closed variants `Syntax(Int)`, `Limit`, `InvalidPath`,
  `Missing` and `WrongType`. Full path syntax is validated before lookup.
- Limits are 2 MiB input, 8 MiB immutable snapshot, 4,096 bytes per path,
  32,768 table-addressable entries and 32 table levels including the root. Lookup reads the
  checked snapshot without parsing the original source again.

## Alternatives and consequences

Untyped values would move type checks into every caller. Implicit environment
substitution or configuration-file lookup would add effects to a pure API.
Applications choose explicit defaults in the first release. Declarative
schemas, array extraction and unknown-field validation have separate designs.

## Migration and verification

Existing programs need no source migration. The ABI inventory adds
`scatto_rt_toml_parse` and `scatto_rt_toml_get`. The public library and
decision registers carry the implementable surface. Verify parser limits,
exact key paths, typed errors, compiler diagnostic spans and native managed
liveness. Record observed commands and results in STATUS.
