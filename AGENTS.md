# Instructions for implementation agents

## Authority

The owner-approved name is Scatto. The owner asked for a fast, strictly typed agent-friendly native language and a practical rewrite path. All other design choices are proposed baseline decisions; treat **LOCKED** entries in `docs/00-decisions.md` as binding for implementation until an explicit ADR changes them. An unresolved feature is not permission to invent it. `docs/01-language.md`, `02-types-and-checks.md` and `16-grammar.md` together define the language; the grammar is subordinate to semantic rules. If two normative statements conflict, stop implementing that piece, file a specific issue with both passages and a proposed resolution; implement unrelated tickets only. Roadmap determines what is available in each release. Research and examples are not authority over the specification.

`docs/extensions/AGENTS-ADDENDUM.md` and `docs/extensions/` are additive staged contracts.
They remain subordinate to this file and the original normative documents.
Source files use `.sctt` exclusively; `.scatto` sources are unsupported and
must not be reintroduced as a compatibility path. The project metadata
directory `.scatto/` and command/manifest/lock names remain unchanged.
For multicore work, also read `docs/implementation/multicore/AGENTS.md` and
`docs/implementation/multicore/README.md` after this file and the original authority documents.
The revision-1.0 multicore documents are additive; they do not mark N>1
execution available before the P0-P3 gates pass.

## Work method

- Read this file, decision register and the relevant specifications before editing.
- Pick the smallest unblocked ticket. Record ticket ID, files affected, requirements and tests. Do not build several speculative subsystems in one change.
- Inspect actual repository state; do not assume scaffolding, API availability, or dependency version. Verify third-party interfaces against locked local versions. Prefer stable Rust and a pinned toolchain once implementation begins.
- Implement the normative behavior, then run targeted tests, full tests, formatter and clippy. Record the exact commands and their actual outcomes. If tests cannot run, say why; never mark them passed.
- Add positive and negative fixtures for each new rule. A negative fixture must assert diagnostic code and span, not merely nonzero exit. Add regression tests before fixing a compiler bug.
- No fake implementations, hardcoded results, empty handlers, panics for user input, hidden `Any`, unchecked casts, default success on failure, or silent compatibility shims. Explicit unsupported diagnostics are required.
- Do not use an LLM as the compiler, type checker, verifier, package resolver, or mandatory build dependency. Model-assisted rewriting is optional and clearly segregated.
- No automatic remote downloads during `check` or `build --offline`; no arbitrary install scripts. No secrets in logs, examples, snapshots or prompts.
- Every unsafe Rust block in runtime/FFI needs a `SAFETY:` rationale, invariant and tests. Compiler frontend remains safe Rust. Never treat a GC handle as a stable raw pointer across allocation without rooting/pinning.
- Do not claim memory safety, race freedom, sandbox strength, compatibility, security, or compilation speed beyond supported features and measured tests.

- Run Scatto builds and keep their caches on the Mac SSD. When a task needs the home server, transfer only the files needed for that task. Save results worth keeping on the SSD, remove temporary checkouts, archives, build outputs and caches from the server at the end, and verify the cleanup.

## Documentation and change control

Create `adr/NNNN-title.md` with status, context, decision, alternatives, consequences, tests, migration and impacted spec sections. Update the decisions register, grammar, examples and diagnostic registry together for a language change. A spec clarification can be accepted by the owner; an agent must not silently approve an architectural change. Record implementation evidence in `STATUS.md` (ticket, commit, test output, known gaps). A completed ticket requires a reviewable diff and no known unmet acceptance criterion. Do not edit the initial design baseline to conceal missing behavior.

## Repository checks once scaffolded

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo test -p scatto-conformance --locked
```

Add benchmark commands only when real benchmark harnesses exist. Initial implementation uses macOS arm64, then Linux x86_64; never claim other targets before CI. Release builds must have no dependence on the Rust toolchain for ordinary Scatto consumers.

## Release procedure

- A normal branch push does not publish. `.github/workflows/release.yml` builds on `vMAJOR.MINOR.PATCH` tags; `workflow_dispatch` packages and uploads workflow artifacts but does not create a GitHub Release.
- Before a tag, confirm the package version matches the tag. Both Linux x86_64 and macOS arm64 package jobs must pass tests and extracted smoke; the release job checks both manifests and hashes before attaching archives, target kits, checksums, SPDX SBOMs, notices and manifests.
- Under D169/ADR 0131, releases are unsigned and may retain `NOASSERTION` and `notices.complete=false`. Keep those values and unresolved reasons intact; release notes must disclose them and make no license-completeness claim. Release visibility follows the repository.
- Create or push a release tag only when the owner explicitly requests publication. A version-tag push runs the release workflow and creates a GitHub Release; never change repository visibility or add signing implicitly.

## Definition of done

Tests pass; artifacts reproduced from clean checkout; user-visible diagnostics actionable; no unsupported syntax is accepted accidentally; no unsound native boundary; docs match real behavior; known limits documented. Performance measurements include compiler version, hardware, flags, cache state, sample count and raw results. Do not implement future syntax solely to satisfy examples marked DESIGN.
