# ADR 0167: Size HTTPS output buffers for bounded requests

Status: implemented on 2026-12-06.

## Context

The pinned ureq 3.5.2 transport initializes a 128 KiB write buffer at
both the TCP and Rustls layers. An HTTPS session can keep connections
to several origins in its pool, including those visited during login.

## Decision

Use a 16 KiB output buffer at each layer. The pinned ureq-proto 0.7.1
encoder writes the request prelude one line at a time. The 8 KiB URL,
the 8 KiB joined Cookie value and the other 4 KiB header values each
fit on a line with their wire overhead. A request body can span many
writes and keeps its existing 1 MiB upload cap.

TLS verification, redirects, cookie scoping, pooling, timeouts and
validation of upload and response sizes keep the existing contracts.

## Alternatives and consequences

Keep the input buffer at the transport default so the response parser
has the same space for headers and chunk framing. The output change
saves up to 224 KiB of buffer capacity per direct HTTPS connection.
Large requests use smaller writes.

## Verification

The local TLS fixture verifies a request with an 8 KiB URL, an 8 KiB
joined Cookie value, a 4 KiB custom header value and a 1 MiB upload.
The existing network and adapter tests exercise certificate and host
verification, cookie and redirect policies, response limits, streaming
and reuse. The RSS check runs the two Scatto Release builds and the
same Rust reference concurrently against Datastampa.

## Migration and specifications

The Scatto source API and runtime and adapter ABIs are unchanged.
This is an implementation detail of the bounded HTTPS transport in
[ADR 0066](0066-m4.3-http-transport-foundation.md).
