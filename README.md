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

## Build and run from source

### Install Scatto 0.2.0

On macOS ARM64 or glibc-based Linux x86_64, install the published toolchain
without Rust or Cargo:

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://raw.githubusercontent.com/luca-labarbera/scatto/main/scripts/install.sh | sh
```

The installer verifies the release archive's SHA-256 sidecar and installs under
`~/.local` without `sudo`. It prints a `PATH` command if `~/.local/bin` is not
already available. Other operating systems and architectures are unsupported.

### Build a project from source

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

### HTML extraction and regex

On 2026-12-06, a macOS ARM64 benchmark parsed a saved 669,775-byte HTML page,
selected eight links and extracted their text. The median parse, select and
extract time per page was **5.85 ms for Scatto, 5.59 ms for Rust and 62.01 ms
for Python**, over nine samples of 20 iterations. This capture used a Scatto
0.1.0 development build with runtime ABI 0.44.0. Scatto and Rust share the
same HTML parser and snapshot API; Python uses Beautiful Soup with a different
parser. See the [benchmark details and raw samples](benches/html-extract/README.md).

A separate regex benchmark on the same platform measured redaction of variable-
width session IDs. Across two series of 15 samples, the median for 24,000
iterations was **124 ms for Scatto, 166.5–167.5 ms for Rust and 324.2–326.3 ms
for Python**. This capture used a Scatto 0.2.0 development runtime with ABI
0.46.0. Scatto and Rust share the regex engine, while Python uses its own.
This is a specific workload, not a general language-speed ranking. See the
[benchmark details and raw samples](benches/regex/README.md#variable-width-substitutions-on-2026-12-06).

### Build disk space

An HTTPS, JSON and SQLite import of 128 records used **112.3 MiB with Scatto
0.2.0 versus 1,180.8 MiB with Rust 1.97.1** on macOS ARM64. This includes each
toolchain, dependencies, caches, project files and both debug and release
builds, measured from empty project caches. Scatto's toolchain included its
precompiled HTTP and SQLite adapters; the Rust program used the same `scatto-net`
HTTP transport and bundled SQLite. The programs made one HTTPS request and
produced identical database rows. SDK and linker files already present on the
system were excluded from both totals. This is one comparison, not a disk-space
guarantee for every project.

### HTTP crawl and SQLite

An end-to-end benchmark was captured on 2026-12-03 on macOS ARM64.
It crawls the same 128-page local HTTPS fixture and SQLite database with exact
output checks, batch-16 inserts, 18 combined samples from two source-identical
captures, and four implementations. Results vary with host load; the close
profile has especially wide tails, so these medians are workload evidence, not
a general speed claim.

| Profile | Scatto | Rust | Go | Python | TCP connections |
|---|---:|---:|---:|---:|---:|
| Close | 98.6 ms | 132.8 ms | 122.0 ms | 210.4 ms | 128 |
| Keep-alive | 117.9 ms | 125.2 ms | 101.1 ms | 200.5 ms | 1 |

P95 is wide in the close run (Scatto 906.4 ms; Python 3,061.5 ms). At 1,000
pages, combined N=6 close captures put Scatto at 1,286 ms versus Rust at
1,200 ms and Go at 960 ms. The 10,000-page results have only two samples and
remain exploratory. The benchmark report explains the workload, insert-phase
measurements and limitations; the [close raw capture](benches/raw/crawl-sqlite-2026-12-03-batch16-matrix-195420-scale-128-close.json)
and [keep-alive raw capture](benches/raw/crawl-sqlite-2026-12-03-batch16-matrix-195420-scale-128-keep-alive.json)
are available for inspection.

A separate small scalar W0 snapshot from commit `e399b55` measured a 56.231 ms
median cold Scatto build and a 7.666 ms median run, versus 75.253/7.638 ms for
Rust and 97.706/7.689 ms for Go. That older workload is not directly comparable
to the crawler. See the [W0 raw report](benches/raw/m3.5-full-baseline.md) and
[benchmark guide](benches/README.md).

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
