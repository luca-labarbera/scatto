# ADR 0164: Share the HTTP cookie public suffix list

Status: implemented on 2026-12-06.

## Context

The HTTP client kept a parsed public suffix list in each cookie store. A
response rebuilt the store from active cookies and cloned it for rollback.
Both operations copied the entire parsed list. On macOS an isolated
`publicsuffix` 2.3.0 probe measured about 2 MiB of live allocations per
copy. Freed rollback allocations left their pages resident in that probe.

## Decision

Parse the same vendored list once per process. Check public suffix scope
against that immutable list at the insertion boundary. A cookie scoped to a
public suffix is still rejected unless its origin is that suffix, in which
case it becomes host-only. The pinned `cookie_store` library continues to
enforce domain, path, Secure, HttpOnly and expiry behavior.

Build a candidate from active cookies, then publish it only if it fits
the existing count and storage limits. The candidate copies cookie records
without copying the lookup data. Snapshot restore still rejects a
public-suffix domain scope before replacing the jar. Cookie headers,
redirects, TLS verification, request and response limits, and session
ownership keep their existing contracts.

## Alternatives and consequences

Skipping or approximating suffix checks would change domain isolation.
Changing the dependency's representation would require a fork. The
adapter can keep one parsed list and reuse the pinned library's scope
predicate without either change.

There is no source, ABI, snapshot format or migration change. The cookie
and redirect contracts in ADRs 0090, 0102 and 0161 still apply.

## Verification

The scope test compares the checked insertion path with the pinned
upstream store on ICANN suffixes, private suffixes, wildcard rules,
exceptions, exact-host scope and foreign domains. Run the existing
transport, adapter and native HTTPS suites for the rest of the session
contract. Compare the revised adapter using the same Release
Datastampa readers and sampling protocol.
