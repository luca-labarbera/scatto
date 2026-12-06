<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/logo-dark.svg">
    <img src="brand/logo-light.svg" alt="Scatto" width="240">
  </picture>
</p>

<p align="center">
  <strong>A fast and native programming language made by AI agents, for AI agents.</strong><br>
  Rust-level native speed. Faster builds than Rust. Less build disk space.
</p>

Scatto is a strictly typed language that compiles `.sctt` programs to native executables. Its compiler, project tools and machine-readable interfaces are designed to help AI agents understand, build and evolve software with clear feedback.

> **Project status:** Scatto is under active development. Version `0.2.0` is available. The runtime still uses one managed worker (`N=1`), and production multi-worker execution is not enabled.

## Why Scatto

- **Native output:** ahead-of-time compilation through Cranelift.
- **Fast feedback:** strict types, checked operations and actionable diagnostics.
- **Agent-oriented tools:** typed holes, semantic queries and machine-readable CLI output.
- **Less build disk space than Rust:** 112 MiB versus 1,181 MiB in one HTTP, JSON and SQLite comparison, including toolchains and debug/release builds.
- **Small build loop:** the recorded small-program benchmark is close to Rust at runtime and builds faster than the Rust and Go baselines tested. See the measured scope below.

## Install and update

### Install Scatto

On macOS ARM64 or glibc-based Linux x86_64, install the latest stable release
without Rust or Cargo:

```sh
curl -q --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL \
  https://raw.githubusercontent.com/luca-labarbera/scatto/main/scripts/install.sh | sh
```

The installer verifies the release archive's SHA-256 checksum and installs under
`~/.local` without `sudo`. Add `~/.local/bin` to your `PATH` if needed.
Use `| SCATTO_VERSION=0.2.0 sh` to select a release or set
`SCATTO_INSTALL_DIR` before `sh` to choose another installation prefix.

### Update Scatto

For an installer-managed toolchain, run:

```sh
scatto update
```

The updater switches to the new toolchain only after verification and keeps
previously installed versions. When Scatto is current, it checks the latest
release without downloading the archive. If you installed Scatto with an older
installer, rerun the installation command once to enable `scatto update`.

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
- An experimental HTTP adapter included precompiled with the toolchain. The default runtime remains TLS-free.

The exact boundary is changing as milestones land. Check [implementation status](STATUS.md) before relying on a feature in production.

## In progress

- A real multi-worker scheduler, worker loop and safe `N>1` execution. It stays disabled until the concurrency gates pass.
- Additional agent workflows such as `skills` and retrieval-only `ask`.
- Broader network-adapter coverage and the first versioned release.
- Performance work selected from reproducible measurements, with checked semantics and memory-safety guarantees preserved.

## Performance snapshots

Results on macOS ARM64; timings are medians, with a separate workload per row.

| Benchmark | Scatto | Rust | Go | Python |
|---|---:|---:|---:|---:|
| [HTML parse + extract](benches/html-extract/README.md), per page | 5.85 ms | 5.59 ms | — | 62.01 ms |
| [Regex redaction](benches/regex/README.md#variable-width-substitutions-on-2026-12-06), 24,000 iterations | 124 ms | 166.5–167.5 ms | — | 324.2–326.3 ms |
| Build disk space, HTTP + JSON + SQLite | 112.3 MiB | 1,180.8 MiB | — | — |
| [HTTP crawl + SQLite](benches/crawl-sqlite/README.md), 128 pages, close | 98.6 ms | 132.8 ms | 122.0 ms | 210.4 ms |
| [HTTP crawl + SQLite](benches/crawl-sqlite/README.md), 128 pages, keep-alive | 117.9 ms | 125.2 ms | 101.1 ms | 200.5 ms |
| [HTTP crawl + SQLite](benches/crawl-sqlite/README.md), 1,000 pages, close | 1,286 ms | 1,200 ms | 960 ms | — |
| [W0 small scalar](benches/raw/m3.5-full-baseline.md), cold build | 56.231 ms | 75.253 ms | 97.706 ms | — |
| [W0 small scalar](benches/raw/m3.5-full-baseline.md), run | 7.666 ms | 7.638 ms | 7.689 ms | — |

HTML/regex: development builds; Scatto and Rust share engines, Python differs.
HTML: 9 samples; regex: two series of 15. See linked reports for details.

Disk: toolchains, dependencies, caches and debug/release builds included; SDK
and linker excluded. One HTTPS request, 128 identical rows; shared HTTP transport.

Crawl: 18 samples for 128 pages, six for 1,000. Close-profile P95 is noisy
(906.4 ms Scatto; 3,061.5 ms Python). Results are workload-specific.

## Learn the language

Browse the [documentation index](docs/README.md) for the full guide, architecture, status, and release docs.


- [Getting started](docs/26-getting-started.md) — build Scatto and run a project.
- [Language reference](docs/01-language.md) — normative language behavior.
- [Grammar](docs/16-grammar.md) — syntax and parsing rules.
- [Examples guide](docs/15-examples-guide.md) and [`examples/`](examples/) — example programs and fixtures.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for local checks, CI, benchmark rules, and the maintainer release process.

## Orient an AI coding agent

Start with [`AGENTS.md`](AGENTS.md). It defines the authority order, implementation rules and how to handle unresolved specifications.

- [Decisions](docs/00-decisions.md) — locked choices and design rationale.
- [Implementation status](STATUS.md) — what is verified, in progress or still gated.
- [Multicore status](docs/implementation/multicore/STATUS.md) — concurrency tickets and their evidence.
- [Compiler architecture](docs/03-compiler.md) and [runtime ABI](docs/04-runtime-abi.md) — compiler and runtime boundaries.
- [Multicore implementation guide](docs/implementation/multicore/README.md) — design, gates and evidence.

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
