# ADR 0159: Bounded crawler pagination and durable checkpoints

Status: X3.19 pagination under D197.

## Context

ADR 0158 supplies bounded HTTPS GET, retry and per-host pacing. An application
also needs to resume after a failed page or a restarted process. Keeping a
page body and a cursor in separate files would leave a crash window between
those two updates.

## Decision

Add the opt-in source package `scatto_crawler_store`, which depends on
`scatto_crawler`. The caller authorizes the network and SQLite operations
through the existing Scatto effects and filesystem grants. No new builtin,
runtime symbol, adapter ABI, or background task is required.

`crawl` accepts an application-owned SQLite path, a named job, a starting
URL, a `RateState` and explicit options. Job keys are case-sensitive tokens
of 1 to 128 ASCII letters, digits, dots, underscores or hyphens. Binding a
job to a different starting URL returns `Conflict`.

A successful HTTPS page is a UTF-8 JSON object containing a required `next`
field. `null` completes the job. A string is a canonical, absolute HTTPS URL
with the starting host and effective port. An omitted port is equivalent to
`:443`. Existing GET redirects remain disabled. A missing or wrongly typed
`next`, invalid JSON, a cross-origin URL or a repeated page link leaves the
last committed checkpoint unchanged. Within an origin, loop detection compares
request targets, treating an omitted path as `/` and comparing the remaining
path and query bytes exactly.

Defaults allow 16 pages per invocation and 100 total pages per job. The
configurable bounds are `1 <= pages_per_run <= max_pages <= 256` and
`1 <= max_body_bytes <= 1,048,576`. The per-run limit pauses successfully
and a remaining URL at the total limit yields `PageLimit`. The cursor is
retained so a caller can resume with a higher bound. A final page that fits
exactly inside the total limit completes. A completed job can be called
again without another request. Stored page indices are zero-based.

Each accepted page body and its validated successor commit in the same short
SQLite transaction. The update compares the previously read cursor and page
count. Two callers can issue a GET for the same cursor, but only one can
advance it. `Conflict` requires reading the current checkpoint before trying
again. The connection and transaction belong to the synchronous storage call.
No transaction or SQLite handle spans a network request or timer wait. Rate
state remains process-local and the caller receives its updated value even
when fetching or storing a page fails.

`read_checkpoint` and `read_page` inspect persisted rows without writing.
The store owns the versioned `scatto_crawl_checkpoints_v1` and
`scatto_crawl_pages_v1` tables. Use an application-owned database. Editing
these tables outside the package is outside its contract.

## Alternatives

A file checkpoint is suitable for a standalone cursor. It cannot atomically
pair the cursor update with the durable page row. An application callback
would need a checked function-value or effect-ownership model and a separate
contract for the callback's transaction. Store the raw page so the caller
can process it using the existing package and standard library APIs.

## Migration and verification

The existing HTTPS package has no new adapter dependency. Install the store
only for durable pagination. Verify restart/resume, malformed and cross-origin
links, cycles, page limits, and unchanged cursor after a failed commit with
real loopback TLS and SQLite. Update the roadmap, library API documentation,
package guide and verification ledger.
