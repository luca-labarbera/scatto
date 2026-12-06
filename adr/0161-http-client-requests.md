# ADR 0161: Bounded HTTP client requests

Status: accepted by the owner on 2026-12-06. Extends ADR 0067, ADR 0090 and
ADR 0102 with application methods, request bodies and session snapshots.

## Context

The Datastampa Rust client submits authentication and SAML forms, follows
redirects, and issues form-encoded searches and article requests through the
same cookie jar. A GET-only Scatto client cannot run that sequence. A live
reference run sent a 4,267-byte Cookie header after the SAML exchange.

## Decision

- Add a closed `HttpMethod` with Get, Head, Post, Put, Patch, Delete and Options.
  Tags match the local server's seven methods. Source uses `request`,
  `session_request` and `session_request_stream` for the general case. Existing GET
  calls and the POST conveniences use the same path.
- Request bodies are UTF-8 or binary `Bytes` with a 1 MiB cap. GET and HEAD reject
  nonempty bodies. The adapter owns framing. Both the runtime and adapter check
  the cap before copying, with independent 16 MiB limits on retained uploads.
- A request dispatches on first poll. The adapter checks whether a queued
  request is still live before sending and before redirect hops. Its timeout
  includes queue time. An in-flight buffered operation can be abandoned by its
  waiter and still reach its transport deadline. An explicit session close can
  interrupt its transport. There is no automatic retry after a request fails.
- Automatic 301 and 302 turn POST into GET. A 303 turns any method except HEAD
  into GET. A 307 or 308 preserves the method. A rewrite removes the body and its
  metadata headers. A redirect across HTTPS origins must be allowed explicitly
  and may only send GET, HEAD or OPTIONS with an empty body. Caller headers and
  cookies keep the rules in ADR 0090. A caller that handles a redirect manually
  can inspect status, Location and the URL.
- Buffered responses and streams expose the final URL and status without
  consuming the handle. Gzip decoding counts decoded bytes against the existing
  response limits. The client uses verified TLS and HTTP/1.1.
- Pure form and query helpers accept ordered String pairs, retain duplicates
  and encode UTF-8 as HTML form data. Relative references resolve against an
  absolute HTTPS base. Credentials in URLs, plaintext and invalid URLs fail
  validation. Fragments are removed from the request URL.
- A cookie-enabled session may explicitly snapshot or atomically restore its
  jar. The versioned snapshot is limited to 512 KiB and includes active session
  cookies. Restoration preserves expiry, path, host and suffix scope. A jar
  still holds at most 300 cookies and uses the 256 KiB storage budget. The
  generated Cookie header cap is 8 KiB, subject to the 16 KiB aggregate header
  cap. The application owns credentials, file permissions and snapshot
  storage. Snapshots contain authentication data.

HTTP transport stays in the optional adapter. Cookies, DNS, HTTP/1.1 framing
and TLS use the existing bounded transport. HTTP/2, HTTP/3, protocol upgrades
and tunnel methods require separate contracts.

## Alternatives and consequences

A POST-only intrinsic would duplicate the client pipeline for further
methods. A method string would move validation of ordinary methods from
source checking to runtime. The closed method and shared submission retain
the current affine resource model and give the adapter one ABI to validate.

Runtime ABI 0.48.0 and adapter ABI 6 require a rebuilt runtime and adapter.
The adapter exposes one request submission with separately bounded URL,
header and body buffers. Completion copies metadata before the body or stream
handle becomes ready. Programs that use only form or URL helpers can link the
base runtime. The local HTTP server ABI remains at 1.

## Tests and migration

Keep the old GET signatures. A local TLS matrix checks every application
method, explicit and generated cookie limits, redirects, framing and gzip.
Native fixtures cover SAML-shaped forms and a restored cookie session under
GC stress. Cancellation before polling must leave the adapter untouched.
The Datastampa example uses the production Rust client's endpoints and verifies
the search and detail response without printing credentials or wire text.

See the [source API](../docs/17-library-api.md),
[runtime ABI](../docs/04-runtime-abi.md), [roadmap](../docs/12-roadmap.md)
and [Datastampa example](../examples/extensions/datastampa-http/README.md).
