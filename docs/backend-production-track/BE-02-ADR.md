# Proposed ADR for BE-02 — Directional compatibility reports

Status: proposed. The integrator assigns the ADR number and approves the CLI integration.

## Context

The portable contract model supports a wire compatibility check for an old client making requests to a new server. A document hash alone cannot distinguish compatible extensions from changes that invalidate an old client.

## Decision

Compare operations by ID. Requests check that the new server accepts old wire values. Responses check that the old client accepts new wire values. This is a wire-level check. The report cannot establish behavioral compatibility.

Analysis follows each operation's referenced types. Cache named-type pairs per direction in the acyclic type graph. Report type changes at the affected parameter, request body or response body. Pointers address canonical declaration order, using the original contract for removals and the new contract for additions or changes. Unreferenced type changes and version-only updates can change the contract hash without producing an operation change. The report is independent of declaration order.

An added status is breaking because an old SDK returns `UnexpectedStatus`. Removal is breaking under the proposed track contract. Request record fields use exact membership. Added response record fields are compatible with the tolerant client decoder. Review newly added routes that can outrank existing templates and moved routes that gain precedence over an unchanged template for some requests. Removing an input parameter also requires review when server handling is unspecified, as does a change from bearer to public access. Compare the wire domains of scalar refinements and optional values in the corresponding direction.

Expose the deterministic [report schema](contracts/diff-v1.schema.json). The planned strict command returns 1 for either breaking or review-required changes, and the report-only command returns 0 on valid input.

## Alternatives

A text comparison reports reorderings and cannot model input/output variance. An OpenAPI-only comparison loses constraints and client behavior specific to the portable format. The same model used by the SDK generator supplies the comparison.

## Consequences and verification

The library performs no I/O. Rust tests verify report schema, golden categories, canonical order, range variance and route precedence. The generated old TypeScript client's loopback tests exercise additive fields, unexpected statuses and unknown enum tags.

## Migration and impacted specifications

Old contract files need no migration. This proposal adds the BE-02 report under the [portable contract specification](04-CONTRATTI-E-SDK.md). CLI registration requires the shared toolchain integration lease.
