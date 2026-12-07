# ADR 0134: Native and process library bridges

## Status

Accepted by owner direction on 2026-12-03. The adapter descriptor and per-library
APIs remain staged until their tickets pass implementation gates.

## Context

Scatto must work both as a complete application language with a useful native
standard library and as a typed core that can reuse mature libraries and tools
written in Rust, C, C++, and other languages. Existing HTTP and SQLite adapters
prove that optional native components can be separated from the compiler and
base runtime. X3.3 already plans a framed process bridge, but currently scopes
its first generated SDK to Go. The separately maintained Datastampa watcher
provides a reference workload for bounded HTML parsing, character-set
decoding, richer JSON, TOML configuration and timers.

The bridge must preserve Scatto's type/effect checks, explicit permissions,
offline builds and target-specific release artifacts. Directly exposing foreign
language ABIs or arbitrary native loading would bypass those guarantees.

## Decision

Scatto remains the typed application core. Libraries are exposed to Scatto
programs through reviewed, versioned packages with ordinary typed Scatto
wrappers. A package can use either or both of these integration modes:

1. **In-process native adapter.** The boundary uses a versioned C ABI and
   explicit fixed-width values, copied byte buffers, tagged errors and opaque
   generation-checked handles. C APIs can be wrapped directly. Rust libraries
   use a small `extern "C"`/ `repr(C)` shim; C++ libraries use a C facade.
   Rust, C++ and other language-specific ABIs do not cross the boundary.
2. **Process adapter.** A declared external executable communicates through a
   versioned framed protocol with bounded input/output, explicit deadlines,
   cancellation/termination policy and captured exit status. It is the initial
   integration mode for FFmpeg and for libraries whose threading, callbacks,
   licensing or crash behavior make in-process use unsuitable. Large media
   payloads use bounded files or streams, not base64 JSON.

Each adapter is an explicit package dependency. Its lock entry pins the adapter
version, target, bridge ABI/protocol, artifact digest, dependency/license
metadata and required effects/permissions. Check and offline build never fetch
artifacts or run package build scripts. Releases verify target, ABI and hashes
before linking or launching an adapter. No arbitrary dynamic loading, public
raw-pointer FFI, foreign callbacks into managed Scatto frames, or implicit
permissions are introduced. The external adapter ABI remains versioned and
pre-1.0; this decision does not claim a stable ABI before D024 is separately
resolved.

First-party Scatto libraries should hide their implementation choice behind the
same typed APIs. The initial useful set is JSON construction/traversal, safe
HTML parsing and selectors, bounded regular expressions, text/charset decoding,
TOML configuration and cancellable timer waits. Higher-level packages build
from these primitives. The native ecosystem then grows by reviewed adapter
packages for compression, cryptography, image/audio/video and databases.

## Alternatives

- **Raw FFI in Scatto source:** rejected because arbitrary pointers, layouts and
  ownership would bypass type, effect and resource checks.
- **One ABI per implementation language:** rejected because it couples
  consumers to unstable Rust/C++ ABIs and multiplies runtime contracts.
- **Process bridge only:** rejected because it adds serialization and process
  overhead to small, safe, high-volume native APIs.
- **Build foreign sources during every app build:** rejected because it makes
  consumer builds non-reproducible, toolchain-dependent and unsafe to resolve
  offline.

## Consequences

Existing SQLite/HTTP adapters are the compatibility examples, not evidence that
arbitrary third-party packages are already supported. X3.1 gains generic
adapter artifact validation and release packaging; X3.3 grows into a
language-neutral process protocol; X3.9 onward implements the binding contract
and first-party library set. M6.1 and M6.4 gain explicit config, crawl, rate,
retry and scheduling gates.

The first supported binding subset intentionally excludes callbacks,
variadics, arbitrary pointer graphs, C++ templates/classes across the ABI,
unbounded memory, and cancellation claims for non-interruptible native calls.
Individual library packages need their own license, vulnerability/update owner,
target, size, effects, limits and conformance record.

## Tests and migration

The implementation tickets require positive and negative C ABI fixtures in C,
Rust-shim and C++-facade form; malformed descriptor, digest, target and ABI
rejection; ownership/double-close and buffer-bound checks; offline package
replay; and process-protocol timeout, output-limit and termination checks.
Library-level fixtures cover malformed HTML, regex worst-case inputs, charset
errors and exact crawler output. No such result is implied by accepting this
ADR.

The SQLite and HTTP adapter ABIs keep their existing contracts during the
migration. General manifest/link support is added first, then those adapters
move to shared validation one at a time. X3.3's existing Go bridge remains
available while its framing contract is extracted for other runtimes.

## Impacted sections

`docs/00-decisions.md`, `docs/12-roadmap.md`,
`docs/extensions/21-bind-native.md`, `docs/17-library-api.md`,
`docs/22-native-adapter-inventory.md`, package/lock schemas and release
metadata.
