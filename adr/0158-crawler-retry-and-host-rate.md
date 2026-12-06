# ADR 0158: GET retry policy and per-host pacing for crawlers

Status: X3.19 initial slice under D196. Runtime ABI 0.48.0.

## Context

Crawler programs need to distinguish transient failures, delay retries without
blocking the managed worker, and limit how often they start requests to a host.
The existing buffered HTTP client, monotonic clock and task timer provide the
underlying operations. The buffered response already captures its status.

## Decision

Add `std.http.response_status(Response) -> Int effects []` as a read-only
borrow. The runtime validates the response handle generation and leaves the
handle available for body consumption or close. This adds one runtime ABI
symbol and leaves the HTTP adapter ABI and response layout unchanged.

Provide `packages/scatto-crawler`, a source library. It issues only bounded
HTTPS GET requests with redirects disabled, and needs `Clock`, `Network` and `Task`. Each attempt records a
monotonic start, including attempts that fail at the transport. A normal return
carries the latest rate state, attempt count and a typed reply or error.
Use one state in a sequential request loop. The canonical hostname or IPv4
address identifies the host across different ports. The state admits up to
128 distinct keys, keeps existing entries when full and rejects additional
keys. Separate states and different names for the same endpoint are
independent. The library uses the existing runtime at N=1.

Retry eligible HTTP statuses are 408, 429, 500, 502, 503 and 504. The eligible
transport errors are `HttpError.Connect` and `HttpError.Timeout`. The default
is three total attempts, an initial 100 ms delay doubled after each failure,
up to 25 ms deterministic seeded jitter and a 2 s delay cap. Options allow up
to six total attempts and cap both delay and minimum interval at 60 s. Caller
seeds can vary across clients. There is no process-global retry state.

An eligible HTTP retry respects exactly one `Retry-After` header containing
one to six decimal digits in seconds. Use the greater of this delay and the
local delay. A date, duplicate header, invalid value or value above the cap
returns `Deferred(status)` when a retry would otherwise be made. Exhausted
attempts return the last terminal error. Release each response before any retry
wait. The same-host interval applies independently to the next start. Both
waits use the cancellable task timer from ADR 0153.

Use the supported subset of canonical ASCII HTTPS URLs described in the
[package guide](../packages/scatto-crawler/README.md). `scatto run` still requires a manifest network request and an operator
grant. This package does not enforce a network destination allowlist. Pagination, durable checkpoints and
mutation idempotency remain follow-ups under X3.19.

## Alternatives

A process-wide limiter would require a shared clock, concurrency policy and
lifecycle for limiter state. Caller-owned immutable state lets the package
support bounded sequential crawls immediately and makes admission predictable.
Blocking sleeps would stall the managed worker. The existing timer already
supports task ownership and cancellation.

## Migration and verification

Existing applications need no source migration. Rebuild compiler and runtime
as an ABI-matched pair. Test the pure policies, response borrowing and stale
input rules. Exercise real loopback TLS requests, pacing across ports,
Retry-After, local backoff, terminal status and redirects on macOS arm64 and
OrbStack Linux/amd64. Record verification in [STATUS.md](../STATUS.md).
