# ADR 0040: `.sctt` is the only source extension

Status: accepted by owner direction.

Date: 2026-11-28

Implementation commit: `cf95ca6` (`refactor: migrate source extension to .sctt`).

## Context

The pre-release repository used `.scatto` for source files. The owner has fixed
the official extension as `.sctt` and asked for a complete migration without
semantic changes or a compatibility layer. Source paths are visible at the
project-discovery, HIR, package, formatter, test-runner, benchmark, LSP,
template and fixture boundaries, so updating only the lexer would leave
inconsistent behavior.

The same string also appears in paths that are not source files: the hidden
project metadata directory `.scatto/` and the default `$HOME/.scatto` toolchain
data directory. Those paths are part of the Scatto product identity and are not
file extensions.

## Decision

- A Scatto source file has the lowercase suffix `.sctt`.
- Project binaries require the entry module `src/main.sctt`.
- Project discovery only reads regular `.sctt` files below `src/` and `tests/`.
- HIR module-path mapping accepts `.sctt` and rejects `.scatto`.
- Package archives require at least one `.sctt` source below `src/`; package
  installation and dependency loading only treat `.sctt` files as sources.
- The formatter, test runner, benchmark generator, project generator and LSP
  document path validation use `.sctt`.
- Source files, fixtures, examples, standard-library inputs, documentation,
  scripts and editor integration references use `.sctt`.
- `.scatto` source files are unsupported. There is no alias, rewrite or silent
  fallback. A project containing only `src/main.scatto` fails entry discovery;
  additional `.scatto` files are not collected as modules or tests.
- The project metadata directory `.scatto/`, the default user data directory
  `$HOME/.scatto`, `scatto.toml`, `scatto.lock`, the `scatto` command and the
  Scatto brand are unchanged.
- The LSP `language_id` remains `scatto`, the language name, independently of
  the source-file suffix.
- Historical benchmark reports and audit evidence keep their original recorded
  paths. They are historical data, not source inputs.

## Alternatives

- Accept both extensions during a transition: rejected because this is a
  pre-release repository and the owner explicitly excluded compatibility.
- Rename `.scatto/` metadata and `$HOME/.scatto`: rejected because the request
  changes the source-file extension, not the product-name-based metadata path.
- Change only documentation and fixtures: rejected because module discovery,
  package loading and LSP validation would remain inconsistent.

## Consequences

Existing pre-release projects must rename source files from `.scatto` to
`.sctt`. Import declarations and `scatto.toml` do not contain the source
extension and require no semantic change. The language grammar, type system,
ABI and runtime behavior are unaffected.

The old extension remains visible only in intentional negative tests, metadata
paths, historical evidence and the benchmark executable field named `scatto`.
Those uses are not source-file discovery.

## Verification

- `legacy_source_extension_is_neither_an_entry_nor_a_module`
- `legacy_source_extension_is_not_a_cli_entry_point`
- `legacy_extension_is_not_a_package_source`
- `legacy_source_extension_is_rejected` in the LSP crate
- Parser, HIR and type fixture collectors assert their `.sctt` inputs are found.
- `./scripts/cargo fmt --all -- --check`
- `./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings`
- `./scripts/cargo test --workspace --locked`
- `./scripts/cargo test -p scatto-conformance --tests --locked`

## Migration

1. Rename every source file from `.scatto` to `.sctt`.
2. Rename test sources below `tests/` in the same way.
3. Regenerate projects with `scatto new` or rename generated files.
4. Leave `scatto.toml`, `scatto.lock` and `.scatto/` metadata unchanged.

## Impacted specifications

- `README.md`
- `AGENTS.md`
- `STATUS.md`
- `docs/00-decisions.md`
- `docs/01-language.md`
- `docs/02-types-and-checks.md`
- `docs/03-compiler.md`
- `docs/04-runtime-abi.md`
- `docs/06-toolchain-packages.md`
- `docs/11-testing-benchmarks.md`
- `docs/12-roadmap.md`
- `docs/15-examples-guide.md`
- `docs/19-implementation-plan.md`
