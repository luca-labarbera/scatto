# Implementation status

Last updated: 2026-11-27.

Current phase: M1.1 verified. M1.2 is the next dependency.

## M0.1 Bootstrap

Status: verified.

- Implementation commit: `089b2e6` (`chore: bootstrap Scatto M0.1`).
- Toolchain: Rust 1.97.1 (`8bab26f4f`, 2026-07-14).
- Host target: `aarch64-apple-darwin`.
- Reference host: macOS 27.3, Apple M4 Pro.
- Storage: workspace, `target/`, Cargo registry and pinned Rust toolchain are
  under `/Volumes/SSD/Codex/scatto/`. The checked-in `scripts/cargo` wrapper
  keeps routine build caches out of the home directory.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Pinned toolchain and lock | `rust-toolchain.toml`, `Cargo.lock`, wrapper version check | pass |
| CLI help | `--help` emits usage and exits 0 | pass |
| Plain version | `scatto 0.1.0` on stdout, empty stderr | pass |
| Version JSON | Six-key ADR 0001 object, empty stderr, exit 0 | pass |
| Invalid CLI | unknown command and missing required flags exit 2 | pass |
| Workspace tests | 9 tests passed, 0 failed | pass |
| Conformance tests | 3 tests passed, 0 failed | pass |
| Release binary | 914,544 bytes, `aarch64-apple-darwin` | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
9 passed, 0 failed

./scripts/cargo test -p scatto-conformance --locked
3 passed, 0 failed

./scripts/cargo build --release --locked
exit 0; first build after cargo clean: 2.43 s (not a benchmark)

target/release/scatto --version --json
{"abi":"0.1.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}

target/release/scatto unknown
exit 2
```

The 2.43 s value is build evidence, not a performance claim: it includes a
clean local target and an already populated SSD-local registry cache.

## M0.2 Native backend spike

Status: verified for the supported `aarch64-apple-darwin` host.

- Implementation commit: `2904cb1` (`feat: prove native Cranelift runtime spike`).
- Backend: Cranelift 0.138.0.
- Linker: Apple clang 21.0.0 through system `cc`.
- Runtime: Rust 1.97.1 staticlib with the C ABI symbol
  `scatto_rt_console_print_i64`.
- All Cranelift crates are pinned at `0.138.0`; the lockfile is checked in.
- Dependency license metadata is present for every package. Cranelift is
  Apache-2.0 WITH LLVM-exception; the remaining dependencies use declared
  permissive licenses.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Real deterministic object | 440-byte Mach-O, identical bytes across two emissions | pass |
| Runtime call | Generated `main` calls the Rust staticlib helper with `i64` `42` | pass |
| Real executable | Native executable exits 42 and writes exactly `42\n` | pass |
| Dead-code reduction | Linked executable is 409,104 bytes | pass |
| Missing linker | Actionable error names the path and Command Line Tools | pass |
| Failed link safety | Existing output remains unchanged | pass |
| Native library export | `nm` finds `_scatto_rt_console_print_i64` in the archive | pass |
| Workspace checks | fmt and Clippy with `-D warnings` pass | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
16 passed, 0 failed

./scripts/cargo test -p scatto-conformance --locked
4 passed, 0 failed

./scripts/cargo build --release --workspace --locked
exit 0; cold local build: 49.45 s (not a benchmark)
```

Ten sequential spike samples are recorded in
`benches/raw/m0.2-native-spike.csv`. Medians were 0.758 ms for object
generation, 35.718 ms for link and 163.507 ms for process execution. These are
test-harness measurements, not release compiler claims. The methodology,
hardware, flags and cold/warm CLI startup samples are in `benches/README.md`.

## M0.3 Source and diagnostics

Status: verified.

- Implementation commit: `b706fe2` (`feat: add bounded source and diagnostic
  foundations`).
- VFS policy: ADR 0003, UTF-8 without BOM, 16 MiB default limit, relative
  normalized paths, rejected symlink components and canonical root containment.
- CRLF source is LF-normalized for parsing and retains an original-range map.
- Source snapshots are cached, sorted by path and identified by BLAKE3 revision.
- Diagnostics match schema version 1 and are validated with the `jsonschema`
  development dependency against the checked-in schema.
- Conformance now provides isolated test workspaces, cleared inherited
  environment, output capture and process-group timeout termination.
- Added dependencies declare permissive license alternatives; no package has
  missing license metadata.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| UTF-8 and CRLF spans | Invalid UTF-8 offset, BOM rejection, CRLF range expansion | pass |
| Path containment | Absolute, `..`, backslash, empty segment and symlink tests | pass |
| Bounded resources | Oversized file and bounded-read path | pass |
| Deterministic VFS | Sorted path iteration, cached snapshots and stable revision | pass |
| Diagnostic ordering | Global-first then path/start/end/code order | pass |
| JSON contract | Positive schema validation and negative extra-property check | pass |
| Subprocess isolation | SCATTO_HOME, TMPDIR, cleared env, stdout/stderr capture | pass |
| Timeout | Process group terminated and partial output retained | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
31 passed, 0 failed

./scripts/cargo test -p scatto-conformance --locked
9 passed, 0 failed

./scripts/cargo build --release --workspace --locked
exit 0; warm local rebuild: 3.45 s (not a benchmark)
```

The M0.3 release CLI remains 914,576 bytes. It still does not link the parser
or Cranelift backend.

## M1.1 Lexer, CST and parser

Status: verified against the provisional ADR 0004 surface.

- Implementation commit: `71e87ea` (`feat: implement M1.1 lexer CST and
  parser`).
- CST: Rowan 0.16.1 with a Scatto-specific `SyntaxKind` and lossless source
  coverage, including whitespace, comments and newlines.
- Lexer: complete core token vocabulary, nested comments, string escapes,
  numeric classification, bounded diagnostic/token/comment counts.
- Parser: imports, M1 function declarations, parameter/return types, Console
  effect sets, statements, direct path calls, Pratt precedence and recovery.
- Stage gates: E0003 fixtures cover every staged syntax class tabulated in
  `docs/20-m1-feature-gates.md`.
- Conformance fixtures: golden CST at `fixtures/parse/pass/m1_core.tree` and
  exact E0003 code/spans at `fixtures/parse/fail/staged_e0003.diagnostics`.

Acceptance evidence:

| Requirement | Evidence | Result |
|---|---|---|
| Lossless CST | Every parser fixture and deterministic smoke source round-trips byte-for-byte | pass |
| Token vocabulary | Every keyword, punctuation token and longest-match operator has an exact lexer assertion | pass |
| Pratt precedence | Arithmetic, comparison, equality and logical tree relations are asserted | pass |
| Newline rules | Newline after an operator continues; newline before an operator terminates | pass |
| Stage matrix | E0003 code and exact span asserted for each documented staged class | pass |
| Recovery | Malformed source retains all bytes and emits E0002/E0004 without panic | pass |
| Limits | Parser depth, token count, comment depth and diagnostic count are bounded | pass |
| Conformance | Pass snapshot, fail snapshot and design-example parse gate pass | pass |
| Workspace | fmt and Clippy with `-D warnings` pass; 61 tests pass | pass |

Commands and actual outcomes:

```text
./scripts/cargo fmt --all -- --check
exit 0

./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
exit 0

./scripts/cargo test --workspace --locked
61 passed, 0 failed

./scripts/cargo test -p scatto-conformance --locked
12 passed, 0 failed

./scripts/cargo build --release --workspace --locked
exit 0; warm build 1.22 s (not a benchmark)

target/release/scatto --version --json
{"abi":"0.1.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}
```

The parser is a library boundary. The public CLI still exposes only the M0.1
identity/help contract and does not parse source files.

## Known gaps

- ADR 0001 is provisional and requires owner review before the 0.1 release.
- ADR 0002 is provisional and requires owner review before the 0.1 release.
- ADR 0003 is provisional and requires owner review before the 0.1 release.
- ADR 0004 is provisional and requires owner review before the 0.1 release.
- The `std` value in version metadata is a contract identifier; no std module
  is implemented.
- M1.1 syntax trees are not yet lowered to HIR and no name resolution, type
  checking, effects analysis, formatting or code generation exists.
- `a.b` remains a `PATH_EXPR` until M1.2 name resolution decides whether it is
  a qualified symbol or field access.
- The parser is not exposed through the public CLI.
- The native backend spike is not connected to the public CLI; M1.4 owns MIR
  and general scalar lowering.
- M0.2 timings use an unoptimized test harness and do not measure a release
  compiler.
- VFS symlink rejection prevents traversal in a stable tree but is not claimed
  as race-free OS sandboxing.
- Human diagnostics currently show byte ranges, not source excerpts or
  line/column labels.

## Next ticket

M1.2: lower the M1 syntax tree to HIR, collect declarations, resolve names,
validate function signatures, scopes and imports, and reject cycles/private
access with exact diagnostics.
