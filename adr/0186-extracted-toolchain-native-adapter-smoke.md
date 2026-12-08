# ADR 0186 · Verify pinned C ABI packages with the extracted toolchain

Status: implemented release check for X3.10.

## Context

The CLI integration test verifies a pinned adapter with a compiler and
runtime built by Cargo. The release gate must also exercise an application
that uses the compiler and runtime from the distributable archive.

## Decision

Run one pinned C ABI replay in `scatto-release smoke`, which both host
release jobs already invoke. Build a controlled C fixture with the system
C compiler and archiver. Execute its native caller before generating the
ABI report that binds the probe to the fixture manifest and archive.

Use the extracted compiler to add and fetch the fixture, pin it and export
a local registry. Start the replay with a separate empty `SCATTO_HOME`.
Require the locked offline build to report the missing package. Fetch
from the exported registry, build with the registry path absent and run
the program. Check its output and compare the lockfile byte for byte.
The compiler and fixture commands run with the smoke's cleared environment
and system tool path.

## Alternatives

A separate release CI script would duplicate archive extraction and
consumer setup. Bundling the fixture would add files to every toolchain
archive. Preparing it inside the smoke keeps it in the test workspace.

## Consequences

Release smoke now exercises registry export and a locked build with
adapter and report validation on the distributed compiler. The C caller
checks the fixture symbol, and the Scatto program checks the installed
package's Scatto module. Application policy enforcement and catalog
integration remain under X3.10.

## Tests

Run `scatto-release package` with the host compiler and runtime, then run
`scatto-release smoke --archive PATH --work-dir DIRECTORY`. Both release
jobs use this smoke. The first locked build exercises the missing-cache
diagnostic and the second exercises the successful offline build.

## Migration and impacted sections

The release smoke host needs its system `cc` and `ar`. The fixture lives
only in the smoke workspace. See [distribution](../docs/06-toolchain-packages.md#distribution)
and [X3.10](../docs/implementation/09-native-ecosystem-ticket-plan.md#x310-pinned-adapter-registry-replay).
