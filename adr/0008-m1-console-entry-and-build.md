# ADR 0008: M1 Console, process entry and build/run pipeline

Status: PROVISIONAL. Required to unblock M1.5; owner review is required before
the 0.1 release.

## Context

M1.4 verifies and lowers scalar MIR, but `std.io.print_int` stops at an
explicit unsupported error. The compiler still exposes only the M0.1 identity
commands. M1.5 must provide a real executable path without weakening the
verified MIR boundary or executing stale objects.

The specification does not assign four bootstrap details:

1. the native wrapper for language `main`;
2. project-root discovery while manifests and packages belong to M1.6+;
3. where the development executable finds the runtime archive;
4. the exact stale-artifact and concurrent-build policy.

## Decision

### Console operation

- MIR adds `Inst::ConsolePrintInt { result, argument }`. The verifier requires
  an `Int` argument and a `Unit` result.
- Only the resolved `std.io.print_int` builtin lowers to this instruction.
  Effects were already checked by M1.3; MIR does not reinterpret the call.
- Cranelift calls `scatto_rt_console_print_i64(i64) -> void`. The instruction
  has no machine result and defines a Unit MIR value.

### Language main and process entry

- In the entry module `src/main.scatto`, `main` must be a local function with no
  parameters and return type `Unit`. Its declared effects remain an upper bound
  checked by M1.3.
- Missing or invalid `main` is diagnostic E6003. A wrong signature is reported
  at the function name; a missing function uses a zero-length span at the start
  of `src/main.scatto`.
- `NativeExport` gains an explicit process-entry mode. Its wrapper has C
  signature `int32_t main(void)`, calls the parameterless Unit MIR function and
  returns 0. A runtime trap still terminates with exit code 70.
- The existing value-export mode remains for embedding and ABI tests. It is not
  a public process contract.

### Bootstrap project root

- Until M1.6 defines a manifest subset, `check`, `build` and `run` operate only
  on the process current directory. They do not search parent directories.
- The current directory must contain `src/main.scatto`. All regular files
  ending in `.scatto` below `src/` are loaded recursively in sorted relative
  path order. Symlink directories/files are rejected by the source VFS policy.
- No manifest, package resolution, lockfile, cache, network or build script is
  introduced in M1.5. An empty source set or missing entry source is a project
  configuration error.

### Commands

- M1.5 exposes `scatto check [--json]`, `scatto build [--release]` and
  `scatto run`.
- `check` performs parsing, resolution and checked scalar semantics. It writes
  no artifact and does not require executable entry validation.
- `build` performs `check`, validates `main`, lowers verified MIR, emits an
  object and links `dist/program`. It never executes user code.
- `run` holds the build lock, builds `dist/program`, and only after successful
  build executes that artifact while the lock remains held. It propagates the
  application exit code. A failed build therefore cannot run the previous
  artifact.
- `--release` selects Cranelift speed optimization; the default selects no
  optimization. Both profiles retain checked arithmetic and trap semantics.
- Other package, cache, target, restricted-mode and argument-forwarding flags
  remain future work. Unknown flags are usage errors rather than silent no-ops.

### Diagnostics and exits

- Human check/build diagnostics go to stderr. `check --json` writes only the
  schema-v1 diagnostic report to stdout.
- Diagnostic failures exit 1; invalid project/CLI configuration exits 2;
  explicit unsupported target/feature exits 4; compiler/backend internal
  failures exit 70. A successful `run` returns the child's code.
- Add reserved diagnostic code E6003: missing or invalid executable entry.

### Runtime archive and linker discovery

- A development build finds the runtime archive from
  `SCATTO_RUNTIME_ARCHIVE` when set, otherwise from
  `libscatto_runtime.a` in the directory containing the running `scatto`
  executable.
- The runtime archive is a trusted host-distribution sidecar. M1.5 does not
  invoke Cargo or Rust while building a Scatto project, and the compiler does
  not search the current project for executable support files.
- The linker is `CC` when set, otherwise the host `cc`. Missing runtime or
  linker support is actionable configuration/unsupported-environment failure,
  never a fake successful artifact.

### Artifact and locking

- The stable executable is `dist/program`; intermediate objects are written
  under `.scatto/tmp/` and removed after the attempt.
- `.scatto/build.lock` is exclusively locked for the complete build. `run`
  keeps that lock through child termination so another build cannot replace the
  artifact between validation and execution.
- The system linker still writes a temporary executable and atomically renames
  it only after success. A failed build preserves an existing artifact for
  diagnostics but `run` never executes it.

## Alternatives

- Run the previous `dist/program` after a failed rebuild: rejected because that
  violates revision safety and misrepresents source state.
- Search ancestors for a manifest in M1.5: rejected because manifest semantics
  and name/identity rules are not defined until M1.6.
- Invoke Cargo or `rustc` from `scatto build`: rejected for the user-facing
  compiler; ordinary Scatto builds must not require a Rust installation.
- Embed the runtime archive in the compiler binary: deferred. A same-directory
  sidecar matches the documented distribution shape and avoids an unmeasured
  compiler-size increase.
- Expose unrestricted CLI options as no-ops: rejected; unsupported options must
  fail explicitly.

## Consequences

- A real `hello` program now runs from source through checked MIR and native
  code with declared Console effects.
- M1.5 remains a single-package, uncached, development build. Packaging,
  manifests, cache keys and concurrency beyond the project lock are later
  tickets.
- Holding the lock through `run` serializes builds while a produced program is
  executing. This is conservative and can be relaxed only with artifact IDs and
  an explicit lifecycle design.

## Tests

- `std.io.print_int` lowers to the documented MIR instruction and runtime
  symbol; effect omission remains E3001.
- End-to-end hello source builds to `dist/program`, prints exact stdout and
  exits 0.
- Missing/parameterized/non-Unit `main` and missing entry source are rejected
  with the documented diagnostic/exit behavior.
- A failed rebuild after a successful build leaves stdout empty and does not
  execute the old artifact.
- `check --json`, release build, runtime archive override and multi-object
  linker regressions are covered.
- Symlink source discovery, missing runtime archive and concurrent lock
  behavior have focused tests.

## Impacted specification sections

- `01-language.md`: M1 entry and Console execution.
- `03-compiler.md`: Console MIR operation, process wrapper and build orchestration.
- `04-runtime-abi.md`: process entry and console helper.
- `06-toolchain-packages.md`: provisional M1.5 command/project subset.
- `11-testing-benchmarks.md`: end-to-end and stale-artifact tests.
- `12-roadmap.md`: M1.5 evidence and M1.6 handoff.
- `19-implementation-plan.md`: gaps and acceptance evidence.
