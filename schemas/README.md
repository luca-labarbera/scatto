# Machine schemas

Draft JSON Schema 2020-12 contracts. Diagnostics v1 and v2 describe checked
project reports; `context`, `inspect`, `references`, `impact` and
`inspect-hole` describe bounded read-only semantic queries; the extension
schemas cover doctor/audit/search/docs/benchmarks/diagnostic explanations;
`rewrite-report` defines
migration evidence. The semantic and diagnostics schemas are validated by CLI
integration tests, and package/release builds validate the packaged schema
files. Runtime constraints beyond JSON Schema remain: span start <= end, paths
must stay in the workspace, success is false if any error exists, revisions and
cursors bind results, and migration evidence must be current. A schema change
requires fixtures and a compatibility decision.
