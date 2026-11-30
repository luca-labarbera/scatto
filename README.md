<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/logo-dark.svg">
    <img src="brand/logo-light.svg" alt="Scatto" width="240">
  </picture>
</p>

<h1 align="center">Scatto</h1>

<p align="center">
  <strong>A fast and native programming language made by AI agents, for AI agents.</strong><br>
  Rust-level native speed. Faster builds. Compact binaries.
</p>

Scatto is a strictly typed language that compiles `.sctt` programs to native executables. Its compiler, project tools and machine-readable interfaces are designed to help AI agents understand, build and evolve software with clear feedback.

> **Project status:** Scatto is under active development. The core compiler and language are usable from source, but the runtime still uses one managed worker (`N=1`), multi-worker execution is not enabled, and public release packages are not available yet.

## Why Scatto

- **Native output:** ahead-of-time compilation through Cranelift.
- **Fast feedback:** strict types, checked operations and actionable diagnostics.
- **Agent-oriented tools:** typed holes, semantic queries and machine-readable CLI output.
- **Small build loop:** the recorded small-program benchmark is close to Rust at runtime and builds faster than the Rust and Go baselines tested. See the measured scope below.

## Build and run from source

Scatto currently supports macOS ARM64 and glibc-based Linux x86_64. Building the compiler requires Rustup with Rust `1.97.1` and a native C compiler. The repository's `scripts/cargo` wrapper selects the pinned toolchain.

From the repository root:

```sh
./scripts/cargo build -p scatto-runtime --locked
./scripts/cargo build -p scatto-cli --bin scatto --locked

SCATTO="$PWD/target/debug/scatto"
"$SCATTO" --version
"$SCATTO" new hello
cd hello
"$SCATTO" check
"$SCATTO" fmt --check
"$SCATTO" test
"$SCATTO" run
```

The runtime archive and CLI are built separately; both are needed for native project builds. For prerequisites and a complete walkthrough, see [Getting started](docs/26-getting-started.md).

## What works today

- Statically checked functions, records, enums, generics, pattern matching, effects and checked arithmetic.
- Project commands for checking, building, running, testing and formatting `.sctt` programs.
- Native code generation, a versioned runtime ABI, managed memory and garbage collection.
- Standard-library support for tasks, text and bytes, arrays and maps, files and paths, environment values, time, randomness and bounded JSON.
- Structured task operations including `join2`, `try_join2` and `timeout`; execution is currently single-worker.
- Typed holes and semantic inspection, including CLI schema/explanation and read-only MCP tools.
- An experimental, opt-in HTTP adapter. The default runtime remains TLS-free.

The exact boundary is changing as milestones land. Check [implementation status](STATUS.md) before relying on a feature in production.

## In progress

- A real multi-worker scheduler, worker loop and safe `N>1` execution. It stays disabled until the concurrency gates pass.
- Additional agent workflows such as `skills` and retrieval-only `ask`.
- Broader network-adapter coverage and public release packaging, signing and SBOMs.
- Performance work selected from reproducible measurements, with checked semantics and memory-safety guarantees preserved.

## Performance snapshot

These are recorded measurements for one small scalar program (W0) on an Apple M4 Pro running macOS 27.3. They are an implementation snapshot from commit `e399b55`, not a promise for every program, target or release.

| W0 measurement | Scatto | Rust | Go |
|---|---:|---:|---:|
| Cold program build, median | 56.231 ms (20 runs) | 75.253 ms (10 runs) | 97.706 ms (10 runs) |
| Native executable size | 409,120 bytes | 431,432 bytes | 2,492,450 bytes |
| Program run, median | 7.666 ms (20 runs) | 7.638 ms (20 runs) | 7.689 ms (20 runs) |

On this sample, Scatto's median build time was about 25% shorter than Rust and 42% shorter than Go; runtime was effectively at parity. The Go build samples had high variance (p95: 1.42 s), so the medians should be read with that limitation in mind. The benchmark harness, commands and raw samples are in the [full report](benches/raw/m3.5-full-baseline.md) and [raw JSON](benches/raw/m3.5-full-baseline.json). See the [benchmark guide](benches/README.md) before comparing other workloads.

## Learn the language

- [Getting started](docs/26-getting-started.md) — build Scatto and run a project.
- [Language reference](docs/01-language.md) — normative language behavior.
- [Grammar](docs/16-grammar.md) — syntax and parsing rules.
- [Examples guide](docs/15-examples-guide.md) and [`examples/`](examples/) — example programs and fixtures.

## Orient an AI coding agent

Start with [`AGENTS.md`](AGENTS.md). It defines the authority order, implementation rules and how to handle unresolved specifications.

- [Decisions](docs/00-decisions.md) — locked choices and design rationale.
- [Implementation status](STATUS.md) — what is verified, in progress or still gated.
- [Multicore status](MULTICORE-STATUS.md) — concurrency tickets and their evidence.
- [Compiler architecture](docs/03-compiler.md) and [runtime ABI](docs/04-runtime-abi.md) — compiler and runtime boundaries.
- [`README-MULTICORE.md`](README-MULTICORE.md) — additional context for multicore work.

## Where the implementation lives

The main compilation path is:

```text
.sctt source → scatto-syntax → scatto-hir / scatto-types → scatto-mir
             → scatto-cranelift → scatto-link → native executable
```

| Area | Crates |
|---|---|
| CLI and project builds | `scatto-cli`, `scatto-build`, `scatto-cache`, `scatto-package` |
| Source files and syntax | `scatto-source`, `scatto-syntax` |
| Semantic analysis | `scatto-hir`, `scatto-types`, `scatto-effects`, `scatto-db`, `scatto-interface` |
| Verified IR and native output | `scatto-mir`, `scatto-cranelift`, `scatto-link`, `scatto-abi` |
| Runtime and networking | `scatto-runtime`, `scatto-net`, `scatto-net-adapter`, `scatto-http-server`, `scatto-http-server-adapter` |
| Developer tools and validation | `scatto-fmt`, `scatto-lsp`, `scatto-diagnostics`, `scatto-conformance` |

For a new feature, read `AGENTS.md` first, find its current milestone in `STATUS.md`, then follow the relevant crate and ADR. Do not infer support from a roadmap proposal or an example fixture alone.
