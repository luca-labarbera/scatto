# ADR 0009: M1 formatter, test runner and project template

Status: PROVISIONAL. Required to unblock M1.6; owner review is required before
the 0.1 release.

## Context

M1.5 exposes a real native `check`/`build`/`run` loop but intentionally has no
manifest, formatter, test command or project generator. The normative documents
state the intended command names and high-level behavior, but leave these M1.6
details unspecified:

1. the minimum `scatto.toml` subset and whether it is required;
2. canonical whitespace, comment and indentation rules for the M1 formatter;
3. how `tests/` files map into the module graph;
4. the exact `std.test` signatures, failure behavior, output format and
   timeout configuration;
5. `scatto new` name validation and generated files.

This ADR resolves only those bootstrap details. It does not introduce package
resolution, dependency declarations, scripts, attributes, test discovery from
production source, or formatter reflow.

## Decision

### Minimal project manifest

- `scatto.toml` is required in the current project directory for `check`,
  `build`, `run`, `fmt` and `test`. Project-root ancestor search remains future
  work.
- The file is bounded to 64 KiB before parsing and is decoded with the pinned
  `toml` library. Unknown fields and unknown tables are rejected.
- The accepted M1.6 schema is:

```toml
[package]
name = "hello"
version = "0.1.0"
edition = "2026"
kind = "bin"

[test]
timeout_ms = 10000
```

- `package.name` is lowercase ASCII, starts with a letter, and otherwise
  contains only lowercase ASCII letters, digits or `_`. It is a local package
  identity, not a registry ID.
- `package.version` must parse as a semantic version with the pinned `semver`
  library. `package.edition` must be exactly `2026`. `package.kind` must be
  exactly `bin`.
- The `[test]` table is optional. `timeout_ms` defaults to 10,000 and must be
  in `100..=600_000`.
- There are no dependencies, permissions, scripts, build hooks, Git options or
  arbitrary metadata in M1.6.
- Invalid syntax, duplicate fields, unknown fields, oversized files and
  invalid values are project configuration errors with exit 2.

### M1 formatter

- The formatter accepts only source with zero syntax diagnostics. Any malformed
  file aborts the entire invocation before a write.
- Project formatter inputs are all regular `.scatto` files below `src/` and,
  when present, `tests/`. Paths are processed in bytewise sorted relative-path
  order and symlinks remain rejected.
- Output uses LF, UTF-8, four-space indentation, no tabs, no trailing
  horizontal whitespace and exactly one final newline.
- The formatter preserves explicit structural line breaks instead of rewrapping
  lines. It canonicalizes horizontal spacing and line indentation. Runs of more
  than two consecutive newline tokens collapse to one blank line. Empty files
  remain empty.
- Indentation increases for `{`, `(`, and `[` when a following line begins
  inside them. A line beginning with `}`, `)` or `]` is outdented one level.
- No space is emitted immediately inside delimiters, before `,`, `;`, `:`, `?`
  or `.`, or after `.`. One space follows `,`, `;` and `:` when another token
  remains on the same line. Binary operators, `=`, `->` and `=>` have one space
  on each side. Unary `-` and `!` have no following space. Keywords and adjacent
  identifiers/literals are separated by one space. Calls and parameter lists
  attach `(` to the preceding name; control keywords keep one space before a
  parenthesized condition.
- `//`, `///` and block comments are preserved byte-for-byte. A trailing line
  comment has one space before it and ends its line. A standalone comment is
  indented at the current structural level. Comment contents are not reflowed
  or rewrapped.
- `scatto fmt` writes only after every input parses and every formatted result
  is available. Each changed file is replaced through a same-directory
  temporary file and rename. `scatto fmt --check` never writes and prints one
  relative path per line to stdout for files that differ, exiting 1 when any
  difference exists.
- Formatter parse or I/O failures exit 1 and 70 respectively. Invalid CLI or
  project configuration exits 2.

### Test modules and built-ins

- `tests/<relative>.scatto` maps to module path `tests.<relative>`. For
  example, `tests/math/scalars.scatto` is `tests.math.scalars`.
- The `tests` first path segment is reserved for this mapping. Production
  sources under `src/tests/` are rejected so test and production module
  identities cannot collide.
- Test analysis includes `src/` and `tests/`. Test modules may import public
  source modules. Production `check`/`build`/`run` continue to load only
  `src/`, so production code cannot rely on test modules.
- A discovered test is a function whose name begins with `test_`, declared in
  `tests/`, with no parameters and return type `Unit`. Its effects are checked
  normally. A `test_*` function with parameters or a non-Unit return is E6004.
- `std.test` is a built-in module in test analysis:

```scatto
import std.test

fn test_answer() -> Unit {
    test.assert_eq_int(42, 42)
    test.assert_bool(true)
}
```

- `assert_eq_int(expected: Int, actual: Int) -> Unit` and
  `assert_bool(condition: Bool) -> Unit` have no language-visible effects.
  Failure terminates only that test process with exit 1 and deterministic
  stderr:

```text
scatto test assertion failed: expected 42, found 7
scatto test assertion failed: condition is false
```

- The compiler lowers assertions to explicit MIR operations and stable runtime
  symbols. They are not implemented as user library functions or source-level
  special cases hidden in the test runner.

### Test execution contract

- Tests are ordered by `tests/` source path and then declaration order.
  Discovery and compilation finish before the first test process is started.
- Each test is linked as a separate native executable under the compiler-owned
  `.scatto/test/` directory and executed as a separate process. The project
  build lock is held for discovery, compilation and the complete test run.
- Tests run sequentially in M1.6 for deterministic diagnostics and bounded
  resource use. Test artifacts are removed after the attempt.
- The per-test timeout comes from `[test].timeout_ms`. On expiry the test
  process group is killed and the test fails. Missing numeric exit status is
  also a test failure.
- A passing test produces one stdout line:

```text
test tests.smoke::test_answer ... ok
```

- A failing or timed-out test produces one status line followed by bounded,
  escaped captured output:

```text
test tests.smoke::test_answer ... FAILED (exit 1)
  stdout: ""
  stderr: "scatto test assertion failed: expected 42, found 7\n"
```

- Captured stdout and stderr are retained only on failure, each bounded to
  8 KiB from the start of the stream while the rest is drained. Status lines
  go to stdout; `FAILED` status and captured-output lines go to stderr.
  Successful test stdout/stderr are suppressed.
- All discovered tests run even after a failure. The final summary is
  `N tests passed` on success or `P passed; F failed` on failure. No tests is a
  successful `no tests found` result.
- Compilation diagnostics exit 1. Project, manifest and CLI errors exit 2.
  Spawn, capture, linker, codegen or other infrastructure failures exit 70.
  One or more test failures exit 1.

### `scatto new`

- `scatto new NAME` creates `./NAME`; NAME uses the same local-name grammar as
  `package.name`. Absolute paths, separators, `.`/`..`, uppercase letters and
  other punctuation are usage errors.
- A missing target directory is created. An existing empty directory is
  accepted. A file, symlink or nonempty directory is rejected without changing
  it.
- Generated files are:

```text
scatto.toml
src/main.scatto
tests/smoke.scatto
README.md
```

- The manifest uses version `0.1.0`, edition `2026`, kind `bin` and
  `timeout_ms = 10000`.
- `src/main.scatto` prints `42` with the declared Console effect.
- `tests/smoke.scatto` imports `std.test` and contains one passing,
  parameterless Unit test.
- README contains only commands supported by M1.6: `check`, `run`, `test` and
  `fmt`. It does not imply packages, flags or syntax that are not implemented.
- Generation validates all templates and writes with create-new semantics.
  If generation fails after creating the directory, only paths created by that
  attempt are removed. Existing nonempty data is never removed.

## Alternatives

- Keep the manifest optional: rejected because project identity, edition and
  test timeout would otherwise have environment-dependent defaults with no
  declared source of truth.
- Reflow declarations and expressions to a fixed width: rejected for M1.6
  because comment attachment and stable error recovery across all staged syntax
  are not specified. Horizontal canonicalization plus preserved structural
  breaks is smaller and reviewable.
- Format malformed files best-effort: rejected because it could hide syntax
  recovery and surprise users.
- Use source attributes for tests: rejected by the normative `std.test` M1
  statement, which specifies `test_*` discovery without attributes.
- Run every test inside one process: rejected because the normatively requested
  isolation would be lost and one assertion would stop later tests.
- Add test JSON output in M1.6: deferred until the agent-facing schema covers
  test status, captured output, duration and timeouts.
- Create a full package workspace or fetch dependencies: out of scope and
  contrary to the M1.6 dependency order.

## Consequences

- Existing M1.5 ad-hoc project directories must add `scatto.toml`; this is an
  intentional M1.6 migration.
- Formatter output is stable and conservative but does not choose new line
  breaks. Later formatter versions may reflow under an edition/format-version
  policy.
- Test binaries are rebuilt individually without caching. M1.6 favors exact
  isolation and a small verified implementation over test-build speed.
- Test modules and `std.test` assertions are available only through
  `scatto test`, not production builds.

## Tests

- Manifest positive/negative fixtures cover syntax, unknown keys, name, SemVer,
  edition, kind, timeout bounds and size.
- Formatter goldens cover every M1 accepted construct, comments, CRLF input,
  blank lines, indentation and unary/binary spacing; formatting is idempotent
  and output reparses with zero diagnostics.
- `fmt --check` distinguishes clean and changed files, writes nothing, and
  `fmt` replaces files only after all inputs validate.
- Test discovery covers sorting, public source imports, private test functions,
  invalid signatures (E6004), no tests, assertion failure, output capture,
  timeout, process-group cleanup and artifact cleanup.
- `scatto new` tests cover invalid names, existing nonempty targets, generated
  manifest/template bytes, and a generated project that passes `check`, `fmt
  --check`, `test` and `run`.
- CLI tests assert exact stdout/stderr and exit codes for formatter, test
  runner, generator and manifest failures.

## Migration

M1.5 projects add the minimal `[package]` table and choose a `[test]`
`timeout_ms` or accept the 10-second default. `scatto new` generates the
complete M1.6 layout directly. No automatic migration command is introduced in
this milestone.

## Impacted specification sections

- `01-language.md`: test modules and entry implications.
- `03-compiler.md`: formatter boundary, test build orchestration and generated
  test executables.
- `04-runtime-abi.md`: `std.test` assertion symbols and exit behavior.
- `06-toolchain-packages.md`: minimal manifest, `fmt`, `test` and `new`
  bootstrap behavior.
- `09-stdlib.md`: exact `std.test` M1 signatures and failure contract.
- `11-testing-benchmarks.md`: formatter/test/generator acceptance coverage.
- `12-roadmap.md`: M1.6 evidence and M2 handoff.
- `19-implementation-plan.md`: resolved gaps and milestone acceptance.
