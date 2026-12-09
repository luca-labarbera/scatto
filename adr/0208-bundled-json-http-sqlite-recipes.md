# ADR 0208 · Bundled JSON, HTTPS and SQLite recipes

Status: accepted under D244.

## Context and decision

Extend the catalog from ADR 0183 and ADR 0204 with three complete projects.
`json/typed-round-trip` decodes and re-encodes a public record, maps
`null` to an empty option and verifies the error path for a wrongly typed field.
`http/get-timeout` reads a URL argument, limits the request to one second and
the buffered body to 8192 bytes, and handles `HttpError.Timeout`.
`sqlite/parameterized-query` binds SQL parameters, stores and reads a scalar,
and closes the connection using `using`.

The existing Recipe v1 `dependencies` and `run_arguments` fields now carry
native adapter requirements and explicit operator grants when needed.
`run_arguments` remains a bounded array starting with `run`.
Verification identifies the fixture for each recipe. The HTTP output in the
catalog describes an HTTP 200 response with a valid text body. The separate
timeout branch prints `http-timeout`.

## Alternatives and consequences

A public HTTPS endpoint is useful for trying the recipe interactively.
The verification uses local TLS with a test certificate and controls when
the peer sends its response. The test certificate is limited to the existing
test adapter. SQLite verification uses two runs in the same temporary
directory. It exercises both creation and reuse of the database.
The CLI and MCP lookups continue to return source and metadata as read-only
operations. No runtime ABI or production dependency changes are required.

## Verification

The catalog replay checks all embedded projects and runs the local examples
with their catalog arguments. The HTTPS conformance test builds the same
bundled source and observes two actual HTTPS GET requests, one successful
and one timed out without a test timeout override. Search and ask tests
check each new recipe and its fixture metadata.
