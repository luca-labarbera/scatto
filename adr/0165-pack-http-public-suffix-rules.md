# ADR 0165: Pack HTTP public suffix rules at build time

Status: implemented on 2026-12-06.

## Context

The shared public suffix list eliminated copies in cookie updates. The first
scoped cookie still built a heap trie during login. In the Datastampa phase
trace, the first response that initialized the list increased RSS by about
3 MiB. An isolated probe attributed about 2 MiB of live allocations to
one parsed list.

## Decision

Compile the same vendored rules and their IDNA spellings into sorted
child ranges and label bytes. Lookup tests whether the complete domain is
a known suffix. It follows exact edges before wildcard edges and stops on
an exception, as the pinned public suffix implementation does. Unknown
top-level domains do not count as known suffixes. The output is read-only
and does not construct an index at runtime.

Use the same predicate at cookie insertion and snapshot restore. Public
suffix rejection, the exact-origin host-only exception, TLS verification,
redirect scoping, cookie limits and atomic updates remain in force. There
is no runtime API, adapter ABI or snapshot format change from this lookup.

## Alternatives and consequences

Parsing once per process still faults heap pages during the first login.
Using a different precompiled list could change cookie scope. Packing the
vendored list retains its exact rules and moves normalization and indexing
to the trusted Cargo build.

## Verification

Compare the packed predicate with the pinned `publicsuffix` implementation
for every vendored rule, its IDNA spelling, all ancestor names, trailing
dots and names below each state. The transport tests additionally cover
public and private suffix cookie scope, wildcard and exception behavior,
snapshot restore, TLS and redirect checks.

Repeat the Datastampa Release RSS benchmark using the same two readers,
four-minute window and fifteen-second cadence.
