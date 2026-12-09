# ADR 0191 · Check native adapter pins during fetch

Status: implemented for X3.10.

## Context

A package archive can match its locked hash while an adapter descriptor or
declared ABI report disagrees with the pin. The build, registry export and
offline audit paths can detect that disagreement. Reporting a successful
`fetch` before the adapter check postpones the error to the next command.

## Decision

Validate a project's pinned adapter when `scatto fetch` installs its
package. Reuse the locked adapter validator with the target from the lock.
Run it on the extracted tree under the package cache's entry lock before
committing the tree. Run the same check on verified cache hits because
another project may have installed the package with different pins.

## Alternatives

Running the validator after cache publication would leave a rejected tree
installed. Moving adapter schema validation into the package crate would
duplicate the validator's build-layer responsibilities. A callback lets
package installation retain ownership of the transaction and cleanup.

## Consequences

An invalid pin fails `fetch` with the existing lock diagnostic. A failed
install discards its temporary tree. The verified compressed archive can
remain in cache, and a verified tree already shared by other projects stays
available. Earlier packages in the same fetch retain their existing
per-package transaction semantics.

## Tests

The CLI replay fixture checks a successful cold fetch, an invalid ABI
report with a matching package hash, and rejection of the same invalid
pin on a warm cache. It inspects the cache and lock before and after the
rejections and verifies that the cold transaction leaves no installed tree.

## Migration and impacted sections

Projects can refresh the registry package or use a reviewed pin that
matches its descriptor and ABI report. The package and lock formats keep
their existing versions. See the [package toolchain](../docs/06-toolchain-packages.md).
