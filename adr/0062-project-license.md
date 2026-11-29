# ADR 0062: Project license

Status: ACCEPTED by the owner on 2026-11-29.

Date: 2026-11-29.

## Context

D023 combined registry operation, trademark/domain clearance and the project
license. The release packaging work needs an explicit license for original
Scatto code and documentation. The owner approved the recommendation to use
the Rust ecosystem's dual permissive license.

## Decision

Original Scatto source code and documentation are licensed under
`MIT OR Apache-2.0`.

The repository contains:

- `LICENSE-MIT`;
- `LICENSE-APACHE`;
- `THIRD_PARTY_NOTICES.md`.

Workspace crates inherit `license = "MIT OR Apache-2.0"`.

Third-party crates, fonts, brand material and externally sourced files remain
under their own licenses. The Scatto license does not relicense them.

This ADR closes only the project-license part of D023. Registry operator,
trademark/domain clearance, package namespace and public release publication
remain separate open decisions.

## Consequences

- Source contributors and users have a standard dual-license choice.
- Internal release archives include both project license texts.
- A public release still requires an exact locked dependency notice/license
  bundle and owner publication authorization.

## Migration

No code or ABI migration.
