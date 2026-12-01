# Getting started with the current Scatto build

This is the single start page for building and using the implementation in this
repository. It covers the compiler, its required runtime sidecar, two executable
programs and the boundary of the currently implemented language.

The examples below are compiled and run by the CLI integration test
`getting_started_examples_build_and_run_through_the_public_cli`. The same test
runs in the workspace CI job on Linux x86_64.

## Verified snapshot

| Item | Value |
|---|---|
| Compiler/runtime implementation evidence | `71676f1` |
| Documentation slice | A09 |
| Compiler | `0.1.0` |
| Language edition | `2026` |
| Standard library | `0.1.0` |
| Runtime ABI | `0.20.0` |
| Reference host used for A09 | `aarch64-apple-darwin` |

`scatto --version --json` is authoritative for a local build. If its ABI,
edition or standard-library version differs from this table, use that output
and consult `STATUS.md` before relying on the examples.

## Prerequisites

- Rustup with Rust `1.97.1`; `scripts/cargo` pins that toolchain.
- A native C compiler available as `CC` or `cc`.
- One of the supported hosts: macOS ARM64 or glibc-based Linux x86_64.

The repository wrapper keeps Cargo and Rustup state under the main checkout's
`.cache/`, shared by its Git worktrees, unless `SCATTO_CACHE_ROOT` is set.
Build output remains in each worktree's `target/` unless `CARGO_TARGET_DIR` is
set explicitly. The wrapper uses Rustup but downloads nothing by itself.

## Build the CLI and runtime sidecar

From the repository root:

```sh
./scripts/cargo build -p scatto-runtime --locked
./scripts/cargo build -p scatto-cli --bin scatto --locked
ls -l target/debug/scatto target/debug/libscatto_runtime.a
./target/debug/scatto --version --json
```

Both commands are required for development. The first produces the static
runtime archive; the second produces the compiler and CLI without building the
rest of the workspace. Native `build`, `run` and `test` operations resolve
`SCATTO_RUNTIME_ARCHIVE` when it is set, otherwise they require
`libscatto_runtime.a` beside the `scatto` executable. A selective CLI-only
build does not create that archive.

For the current host, the version command reports:

```json
{"abi":"0.20.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}
```

The `target` value changes on Linux. The other values identify this snapshot.

## Example 1: create and run a project

Create a project from the built compiler:

```sh
./target/debug/scatto new hello
cd hello
../target/debug/scatto check
../target/debug/scatto fmt --check
../target/debug/scatto test
../target/debug/scatto run
```

`scatto new` creates:

```text
hello/
  scatto.toml
  src/main.sctt
  tests/smoke.sctt
  README.md
```

The generated `src/main.sctt` is:

```scatto
import std.io

fn main() -> Unit effects [Console] {
    io.print_int(42)
}
```

The test run ends with:

```text
test tests.smoke::test_smoke ... ok
1 tests passed
```

The final command prints:

```text
42
```

## Example 2: checked arithmetic

Replace `src/main.sctt` with the checked-arithmetic program. The repository
source of truth is
[`examples/getting-started/checked-arithmetic.sctt`](../examples/getting-started/checked-arithmetic.sctt).

```scatto
import std.io
import std.num

fn main() -> Unit effects [Console] {
    let sum = match num.checked_add(20, 22) {
        Ok(value) => value,
        Err(_) => 0,
    }
    io.print_int(sum)
}
```

From the same project directory:

```sh
../target/debug/scatto check
../target/debug/scatto fmt --check
../target/debug/scatto test
../target/debug/scatto run
```

The program still prints:

```text
42
```

The example uses a checked standard-library operation and exhaustive
`Result<Int, NumericError>` matching. Numeric failures are values, not implicit
overflow and not an unchecked conversion.

## Current implementation boundary

The repository supports the native developer loop for the implemented subset:

- `new`, `check`, `build`, `run`, `fmt`, `test`, `doc`, `doctor`, `audit`,
  `cli search`, `cache` and the stdio language server are present.
- The current compiler path covers the implemented scalar, aggregate and
  first-order generic language slices, managed text/data workloads, effects,
  affine file handles, local packages and single-worker async execution.
- Projects are discovered from the current directory. Ancestor manifest
  discovery is not implemented.
- Remote package registries, signed registry metadata, cross-compilation,
  musl, Windows and managed execution with more than one worker are not
  currently supported. Deterministic internal host-only toolchain and
  target-kit archives exist, but public signed releases are not supported or
  published.
- Files under the top-level `examples/` remain design fixtures except the
  `examples/getting-started/` files exercised by this guide. `scatto new`
  remains the supported way to generate a buildable project.

Use `STATUS.md` for milestone evidence, `docs/12-roadmap.md` for dependency
order and `docs/00-decisions.md` for locked decisions. A target listed in a
design document is not available merely because it is described there.
