# ADR 0193 · Inspect and plan scalar C bindings

Status: implemented stage of X3.11.

## Context

The adapter contract can validate published manifests, archives and probe
reports. Developers also need a declaration inventory and a reproducible
draft before building a reviewed adapter.

## Decision

`scatto bind inspect --from c --header FILE [--target TRIPLE] [--json]`
uses the local `/usr/bin/clang` syntax frontend. It reports ordinary
external prototypes with fixed-width signed and unsigned integers,
`float`, `double` and `void` results. Each declaration carries an
original-header byte span and either a signature or a diagnostic.

The header profile accepts a standalone declaration file with optional
`#pragma once` and `#include <stdint.h>`. Scatto supplies target-defined
scalar typedefs in the inspection unit. The selected file is read once,
then sent to Clang over stdin with an explicit target, cleared environment
and disabled compiler configuration and include search paths. Scatto
rejects other directives and line splices before launching Clang. It
bounds each input to 64 KiB, Clang execution to five seconds, retained AST
output to 2 MiB and the inventory to 512 declarations.

`scatto bind plan --from c --header FILE --policy bridge.toml [--target TRIPLE]`
emits the inventory, exact input hashes and a draft manifest on stdout.
The [report schema](../schemas/extensions/c-binding-report.schema.json)
covers both commands. The policy explicitly chooses the symbols and
records their effects, permissions and threading contract.

```toml
schema = 1
id = "reviewed-library"
version = "1.2.3"
license = "MIT"
bridge_abi = 1
effects = ["Native"]
permissions = ["native.library"]

[symbols.transform]
threading = "caller-thread"
may_block = false
```

In the scalar draft, parameters and results pass by value, a void result
uses unit ownership, and numeric returns stay ordinary values. A policy
that selects a missing or unsupported symbol fails as a whole. Repeated
compatible prototypes produce one draft symbol. The user supplies the
published artifact identity and ABI evidence after review and verification.

## Alternatives

A handwritten declaration parser would have to reproduce C declarator
and type rules. Loading libclang into Scatto would add an FFI dependency
to the toolchain. Running the local syntax frontend keeps developer
inspection separate from consumer builds.

## Consequences

These read-only commands parse source through Clang and leave the inputs
intact. They create draft metadata for review. Pointers, callbacks,
variadics, aggregate layouts, include search and wrapper generation
remain separate stages, along with executing ABI verification probes.

## Tests and migration

The CLI tests exercise both supported target triples through Clang,
stable byte spans, rejected preprocessing and declaration shapes,
deterministic output, and a policy with successful, missing and unsupported
symbol selections. The runtime ABI and consumer build requirements keep
their existing versions.

See the [binding CLI](../docs/extensions/21-bind-native.md#cli) and
[package toolchain](../docs/06-toolchain-packages.md).
