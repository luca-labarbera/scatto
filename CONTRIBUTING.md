# Contributing to Scatto

Scatto is under active development. Check [the repository status](STATUS.md),
[implementation roadmap](docs/12-roadmap.md), and relevant accepted ADRs before
changing a feature. `AGENTS.md` defines the specification and implementation
authority order; roadmap proposals are not implemented contracts.

## Supported development targets

The compiler is currently developed on macOS ARM64 and glibc-based Linux
x86_64. Build prerequisites are Rustup with Rust `1.97.1` and a native C
compiler. Use `./scripts/cargo` from the repository root so local Rust and Cargo
caches stay in the repository's configured development location.

## Local checks

```sh
./scripts/cargo fmt --all -- --check
python3 scripts/check_markdown_links.py
python3 scripts/test_prepare_release_assets.py
./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
./scripts/cargo test --workspace --all-targets --locked
```

The full CI workflow builds the test-support network, HTTP server and standalone
SQLite adapters, then runs the locked workspace suite. For release-sensitive changes, also run
the target package and extracted-archive smoke described in
[the release workflow](.github/workflows/release.yml) and
[release policy](docs/13-security-release.md).

Keep tests for compiler, runtime, CLI and ABI behavior with the owning crate.
Update `STATUS.md` with verifiable evidence when a roadmap ticket changes; use
an ADR for changes to language, runtime, ABI or security contracts.

## Benchmarks

Run the workload-specific scripts documented under `benches/`. Every comparison
must verify identical output and report its source revision, host, sample count
and known limitations. Do not generalize a single workload or noisy shared-host
measurement into a language-wide performance claim.

## Release process

The initial versioned release target is `0.1.0`, matching the workspace version.
The maintainer-only release workflow builds Linux x86_64 and macOS ARM64
packages and publishes a GitHub Release when a `v*` tag is pushed. A tag such as
`v0.1.0` is therefore a publication action, not a local test. Read the release
workflow and verify the exact source, CI results, package contents, notices and
release notes before creating a tag. Current release packages are unsigned and
disclose incomplete notice inventories as documented in the release policy.
