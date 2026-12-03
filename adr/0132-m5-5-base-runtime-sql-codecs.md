# ADR 0132: M5.5 pure SQL codecs in the base runtime

- Status: IMPLEMENTED as D170 on 2026-12-03.
- Decision: D170.
- Follows: ADR 0002, ADR 0105 (D143), ADR 0106 (D144), ADR 0107 (D145), ADR 0128 (D166).

## Context

`std.sql` codec constructors, decoders, `SqlKind` descriptors and
`validate_row` are pure source operations. The compiler already permits them
without a `std.sqlite` import, but the shared native dispatcher checks the
optional SQLite adapter ABI before executing any operation. Consequently a
pure codec program still needs the SQLite adapter archive at link time.
ADR 0105 names removal of this hidden dependency as a follow-up; D166 also
explicitly leaves its own runtime ABI unchanged.

## Decision

1. Add `scatto_rt_sql_value_call` as a base-runtime entry for only pure
   `SqlValue`, optional decoder, `SqlKind`, and `validate_row` operation tags.
   It has no reference to `scatto_sqlite_adapter_*` symbols and rejects
   database-operation tags.
2. Cranelift routes only those pure builtins through the new entry. SQLite
   open/query/execute/close, statement, transaction, and implicit resource
   cleanup calls continue through `scatto_rt_sqlite_call`.
3. The build selects `libscatto_sqlite_adapter.a` only when checked source
   invokes a `std.sqlite` database operation. Pure `std.sql` operations,
   including their compatibility exports under `std.sqlite`, use the base
   runtime alone.
4. Bump the runtime/compiler ABI from `0.32.0` to `0.33.0` under ADR 0002.
   Keep SQLite adapter ABI v6, source signatures, `SqlValue` wire encoding,
   error tags, and codec semantics unchanged.
5. Continue compiling the compiler and runtime as the same Scatto toolchain.
   This is not a promise of compatibility between independently versioned
   compiler/runtime binaries.

## FFI contract

The call retains the existing six-argument dispatcher shape. The generated
caller roots managed inputs for the duration of the call and passes static
array descriptors only for `validate_row`; all other codec calls pass null
descriptor pointers. Ordinary results occupy two words and optional codec
results occupy three words. Invalid operation tags fail with a nonzero status;
no database call falls back to a default success path.

## Alternatives considered

- Keep requiring the adapter for pure codecs: rejected because the source
  operations have no database effect and do not call SQLite.
- Move the source API or duplicate `SqlValue`: rejected because it would break
  the D143 single type identity and add no benefit to runtime dispatch.
- Remove the old dispatcher: rejected because database operations still use
  it and its symbol remains part of the current native call path.

## Tests and migration

The CLI codec fixture builds and runs with `SCATTO_SQLITE_ADAPTER_ARCHIVE`
removed and checks exact output. The database fixture continues to require the
optional archive, and SQLite codec/database conformance remains covered with
adapter ABI v6. ABI inventory, version metadata, formatter, workspace tests and
Clippy are updated together.

## Consequences

Pure `std.sql` programs no longer need to distribute or locate the SQLite
archive. Programs using database operations remain unchanged and still select
the optional adapter. M5.5 remains in progress for generic drivers and a
declarative schema contract; no reflection, generated row mapping or generic
query API is introduced.

## Impacted sections

`docs/00-decisions.md`, `docs/04-runtime-abi.md`, `docs/09-stdlib.md`,
`docs/12-roadmap.md`, `docs/17-library-api.md`,
`docs/22-native-adapter-inventory.md`, `STATUS.md`, ABI tests and release
metadata tests.
