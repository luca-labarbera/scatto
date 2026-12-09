# ADR 0192 · Inspect native binding health from the CLI

Status: implemented stage of X3.11.

## Context

The standalone adapter validator checks a single package prepared by the
developer. A project may also need to diagnose each adapter in the lock
against the local cache and current compiler target. Automation needs a
stable result for both paths and can require publisher probe reports.

## Decision

`scatto bind doctor [--json] [--require-probe]` reports pinned package
identities, manifest paths, targets, C ABI versions or process protocols,
and artifact and archive hashes. It verifies pins using the read-only
package cache and the existing locked adapter validator. A lock problem
produces a project diagnostic. Target, cache, artifact and report problems
produce per-adapter diagnostics where the lock supplies a pin.

`scatto adapter validate --json` returns the checked artifact metadata or a
diagnostic. On `adapter validate` the `--require-probe` flag requires a
C ABI descriptor with a matching declared report. On `bind doctor` it
applies to each pinned C ABI package. The reports expose a verified report
path when present. Both commands exit 1 for a failed check.

## Alternatives

The project audit retains its broader advisory and policy coverage contract.
The binding doctor focuses on the compiler target and presents the identity
and result for each pin. Both reuse the same artifact validator.

## Consequences

The doctor and validator inspect local files without installing packages,
running tools, or executing native code. A matched report binds publisher
evidence to the artifact. Header inspection, generation and native
execution with reviewed fixtures remain separate X3.11 stages.

## Tests and migration

The CLI fixtures exercise schema-valid success and failure output, a project
with no pins, missing lock and cache states, target mismatch, and missing,
valid and stale probe reports. Existing human validator output remains
available. The commands are registered as read-only in CLI discovery.

Schemas

- [Adapter validation](../schemas/extensions/adapter-validation-report.schema.json)
- [Binding doctor](../schemas/extensions/bind-doctor-report.schema.json)

See the [binding CLI](../docs/extensions/21-bind-native.md#cli) and
[package toolchain](../docs/06-toolchain-packages.md).
