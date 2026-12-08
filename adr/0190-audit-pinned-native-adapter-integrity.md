# ADR 0190 · Audit pinned native adapter integrity

Status: implemented offline check for X1.1 and X3.10.

## Context

An adapter can have a cache tree and package archive that match the lock
while its descriptor differs from the pin or its ABI report refers to an
earlier manifest. The offline build and registry exporter already validate
those bindings. A local audit needs to surface the same mismatch before
the user relies on the adapter.

## Decision

Reuse the build and export validator for each pinned adapter whose installed
package passes the read-only cache checks. Use the target recorded in the
lock so the audit can inspect packages prepared for another supported host.
The validator checks the manifest, artifact, locked metadata and any
declared ABI report. It reads package files without fetching, extracting,
compiling or executing them.

Report a failed validation as high-severity `native_adapter.invalid` with
source `package_cache` and the locked package identity and version as its
subject. Mark `pinned_adapter_integrity` as performed after validating every
pin, including pins that produce a finding. If a necessary lock or verified
cache entry is unavailable, list the area under `coverage.not_performed`.
Projects with a known empty pin set omit the area. The broader
`native_adapters` coverage gap describes approval, publisher trust and
revocation.

The shared CLI and MCP report uses rule version 2 and schema version 1.
The existing exit rules apply.

## Alternatives

Reading only the descriptor would miss disagreement with the lock.
Inspecting the archive from the registry would require extraction to check
the package-relative files. The verified cache already supplies those files
and lets the audit reuse its existing read-only integrity pass.

## Consequences

An invalid pin fails a normal local audit. Unavailable cache entries keep
the existing cache findings and expose the skipped part of adapter coverage.
Approval and runtime permission enforcement remain separate X3.10 work.

## Verification

The pinned adapter replay fixture covers a valid report, an empty cache,
a stale report in a package whose archive hash matches the lock, and
permissions in the lock that differ from a valid cached manifest. It verifies
the rule ID, package identity, evidence and coverage, then compares the
cached files and lock contents after the failing audit. The MCP fixture
checks the same report contract as the CLI.

## Migration and impacted sections

Consumers selecting findings by rule version can recognize
`native_adapter.invalid` in version 2. See the [package toolchain](../docs/06-toolchain-packages.md)
and [audit contract](../docs/extensions/20-doctor-audit-doc.md).
