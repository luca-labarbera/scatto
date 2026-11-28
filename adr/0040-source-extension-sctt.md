# ADR 0040: source extension is `.sctt`

Status: ACCEPTED. Amends D001 in `docs/00-decisions.md` under owner direction
recorded on 2026-11-28. D001 stays LOCKED; this ADR is the change record that
the register requires for a LOCKED decision.

Date: 2026-11-28

Implementation commit: `cf95ca6` (`refactor: migrate source extension to
.sctt`). The file renames landed earlier in `f0bd772` by accident; `cf95ca6`
carries the code, collectors and snapshots that make them consistent.

## Context

D001 recorded the source extension as `.scatto`, and `scatto-build` hardcoded
`ENTRY_SOURCE_PATH = "src/main.scatto"`. The repository did not match that
record:

- every tracked source example and fixture was `.sctt`, and no tracked file
  used `.scatto` as a source extension;
- `scatto build` on a project whose entry is `src/main.sctt` would fail with
  "entry module src/main.scatto is missing";
- the fixture collectors filtered `extension == "scatto"`, so after any file
  rename they produced empty output against snapshots that still named
  `.scatto`.

The documented layout and the shipped sources disagreed, and the disagreement
was user-visible: `scatto new` generated `main.scatto`, while every example in
the repository used `main.sctt`.

## Decision

- The canonical Scatto source extension is `.sctt`.
- `ENTRY_SOURCE_PATH` is `src/main.sctt` and `scatto new` generates
  `src/main.sctt`.
- Diagnostics, fixture collectors and expected snapshots use `.sctt`.
- `.scatto` remains only as the artifact and metadata directory name
  (`.scatto/tmp`, `.scatto/test`, and the package cache home). It is no longer
  a source extension.

## Consequences

- `scatto build` accepts the entry layout that the documented examples and
  fixtures actually use.
- The fixture collectors and expected snapshots describe what the loader
  reads, so the conformance suite can no longer pass vacuously against an
  empty source set.
- The project layout contract changed. Any external project created by an
  older `scatto new` has `src/main.scatto` and must rename that file.

## Verification

At `cf95ca6`, on the reference host:

- `./scripts/cargo fmt --all -- --check` exits 0;
- `./scripts/cargo clippy --workspace --all-targets --locked --offline -- -D
  warnings` exits 0;
- `./scripts/cargo test --workspace --all-targets --locked --offline` reports
  no failures; `scatto-cli` runs 53 tests, including the case that the old
  `.scatto` source extension is no longer compiled;
- `scatto-conformance --test hir_fixtures` passes both snapshot tests, which
  were red between `f0bd772` and `cf95ca6` because the collector still filtered
  `.scatto`.
