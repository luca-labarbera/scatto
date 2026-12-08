# ADR 0185: Validate pinned native adapters during registry export

Status: implemented for X3.10.

## Context

`scatto adapter export-registry` copies the exact package archives selected
by `scatto.lock`. An archive can match its locked digest while carrying an
ABI probe report for older manifest bytes. Pinning and locked builds already
check the manifest and report.

## Decision

During export, the package layer extracts each pinned native adapter from
the copied archive into a temporary tree. The build layer applies the same
manifest, artifact, probe-report and lock-entry checks used by locked
builds. It uses the target in the lock, so the exporter can inspect an
archive for another supported target. The check reads package data offline.

The export removes each temporary tree and writes the index after all
checks pass. A failed check discards the new destination. The input
lockfile and installed-package cache are read-only for this operation.

## Alternatives and consequences

Validating the installed cache would require a fetch on the export machine.
Validating the exported copy lets the command use the local registry and
lock as inputs. Each pinned package uses one bounded extraction during
the export. The shape and identity checks apply to static data. The
publisher's ABI report retains the trust model from
[ADR 0184](0184-native-adapter-abi-probe-reports.md).

## Verification

The CLI test pins a C archive with a report, exports it from a project
with an empty cache, fetches it into a second empty cache and builds
with the exported registry removed from the build environment. A C
consumer calls the fixture archive fetched by the receiver. The
negative case supplies an archive with a matching package digest and a
stale report. It checks the report diagnostic, lock bytes and failed
destination cleanup.

## Migration and specifications

Existing lockfiles and registry indexes retain their schemas. A
package with a declared ABI report follows
[the publication workflow](../docs/06-toolchain-packages.md) before export.
This advances the [X3.10 offline linker gate](../docs/implementation/09-native-ecosystem-ticket-plan.md#x310-pinned-adapter-registry-replay).
