# Implementation status

Last updated: 2026-11-27.

Current phase: M0.1 verified. M0.2 is the next dependency.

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

## Known gaps

- ADR 0001 is provisional and requires owner review before the 0.1 release.
- The `std` value in version metadata is a contract identifier; no std module
  is implemented.
- The conformance crate currently provides CLI contract tests. It becomes the
  fixture runner in M0.3.
- No source file is parsed, checked, compiled or executed.
- M0.2 needs the internal entry-point/runtime-helper ABI decision (G005) before
  implementation can claim a native call boundary.

## Next ticket

M0.2: Cranelift native/link spike on macOS arm64, including a real executable,
a runtime call, deterministic symbols, missing-linker behavior and measured
raw timings.
