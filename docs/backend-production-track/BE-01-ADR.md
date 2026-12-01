# Proposed ADR for BE-01 — Portable service contracts

Status: proposed. The integrator assigns the ADR number and approves the CLI and workspace integration.

## Context

Existing services can supply explicit interface contracts before Scatto has HTTP route registration or DTO codecs. The contract document is local input to a deterministic Rust library. Existing feature and ABI decisions retain their current authority.

## Decision

Compile the embedded Draft 2020-12 schema using the existing pinned, offline-configured `jsonschema` workspace dependency. Reject duplicate JSON members during deserialization, then validate cross-reference, constraints, route and graph rules against a typed model. Check integer token spellings before accepting rounded values as integers. Canonical JSON sorts object keys and unordered declarations. SHA-256 identifies its UTF-8 bytes.

Emit OpenAPI 3.1.0 as JSON. Equivalent templates for different methods share one Path Item. The first canonical operation supplies the placeholder names, and a renamed parameter carries its original name as `x-scatto-parameter-name`. Scatto's route precedence remains part of the contract semantics.

Generate a single TypeScript module with no package dependencies. DTO aliases, operation methods and nominal constructors use the injective prefixes `Type_`, `op_` and `parse_`. Field names stay on the wire. A declared request body is required. An optional wire type permits JSON null. The SDK rejects undeclared input properties and parameter names. Generated path arguments reject empty and dot segments, since the URL API normalizes them before transmission. Generated decoders enforce UTF-8, JSON structure, numeric ranges and declared response bodies. All transport and bearer credentials are supplied by the caller. The SDK uses manual redirects and omits ambient browser credentials.

The roadmap allows any status between 200 and 599 and explicitly forbids bodies for 204 and 304. A conforming Fetch transport also suppresses bodies for 205 and can hide redirects behind an opaque response. The current implementation keeps the roadmap grammar and reports a typed decode error when a declared body or status is unavailable. For final contract ratification, resolve whether the portable profile should forbid a 205 body and distinguish redirect support by target transport. See the [Fetch Standard](https://fetch.spec.whatwg.org/#statuses).

## Alternatives

Embedding service metadata in source and exporting through the semantic engine belongs to BE-09 once the compiler can verify route registration. Generating clients indirectly from OpenAPI would require transporting Scatto's canonical Int64, UTF-8 bounds and response policy through extensions and adding a client generation dependency. Both generators use the same validated portable model directly.

## Consequences and verification

The SDK needs ES2022 and a Fetch-compatible platform with streaming responses, web text encoders and AbortSignal. It performs bounded tree processing within the documented 32-level depth and 1,048,576-node caps. A browser with opaque redirects can report the information loss as a typed error. The external SDK toolchain is for verification only. The [validation report](contracts/validation-v1.schema.json) and [TypeScript artifact manifest](contracts/typescript-manifest-v1.schema.json) both have versioned schemas.

The filesystem adapter stages artifacts beside the requested destination. It publishes a complete OpenAPI file through a hard link and a complete TypeScript bundle through a directory rename. An output with identical bytes can be published again. The TypeScript publication requires a new or empty output directory. Existing stale and edited bundles are preserved, and the freshness check reports their state. Changed OpenAPI output needs a new destination file. The caller supplies an existing parent directory. The atomicity guarantee covers visibility on the local filesystem.

Run the Rust tests, the official OpenAPI schema check and the strict TypeScript HTTP loopback test. Filesystem tests cover simultaneous identical publishers, stale and edited output, unowned files, and symbolic links at the destination. The `sprint/backend-main` integration branch includes workspace registration, `contract` dispatch, direct file-path acceptance commands and packaged-binary coverage for validation, canonical hashing, SDK idempotency and stale/edited artifact handling. Project-manifest discovery remains future work; the command takes explicit contract paths. The ADR number, contract-profile details and full workspace/release regression gates still require primary-agent review before merge.

## Migration and impacted specifications

No existing source files or binaries require migration. The portable contract grammar and generator rules live in [the backend track](04-CONTRATTI-E-SDK.md). After ratification, register the complete command and output protocol in [the toolchain specification](../06-toolchain-packages.md). No language, build semantics or runtime ABI change is involved.
