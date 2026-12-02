# Backend & Web Production Track

Baseline `607209c`, matching GitHub `main` on 2026-11-29. Backend branch `backend/production-track`. See the [track documents](docs/backend-production-track/00-LEGGIMI.md) and [ticket graph](docs/backend-production-track/tickets.json).

## BE-01 — Active

Backend & Web owns `crates/scatto-contracts`, `docs/backend-production-track` and this file. M3.6 and M4.5 are present in the repository ledger and accepted ADRs. The primary checkout is working on the internal M4.3 TLS transport. The baseline has no public `std.http` API.

The portable Rust model, validation, SHA-256 identity, OpenAPI emitter and Fetch SDK generator are implemented in the crate. The filesystem adapter publishes complete artifacts atomically and checks freshness on disk. It supports idempotent generation and preserves existing stale, edited and unrelated outputs. Changed artifacts require a new destination. The [ADR proposal](docs/backend-production-track/BE-01-ADR.md) records the publication policy and HTTP status semantics; the primary agent still needs to assign its ADR number and ratify the contract details.

Isolated verification on Apple M4 Pro arm64, macOS 27.3, Rust 1.97.1, Node 26.7.0 and TypeScript 5.9.3 passed eight BE-01 tests, including golden generation, strict SDK typechecking, HTTP loopback and validation against the [official OpenAPI schema](https://spec.openapis.org/oas/3.1/schema/2022-10-07), SHA-256 `da01ba28852cac0de53893797cb8d1942bc3b05084f526dcc216717dec314ed0`. The isolated workspace uses the dependency versions already pinned by the repository.

The [release-mode microbenchmark](docs/backend-production-track/evidence/be01-macos-arm64.json) records 200 warm samples of parsing, validation, hashing and generation at `65232d6`. The measured p50/p95/p99 were 165/248/282 µs with a process peak RSS of 7,176,192 bytes. The measurement uses the example contract and excludes the compiler, HTTP and other languages. Run the release test executable under `/usr/bin/time -l` with `--exact portable_contract_benchmark --ignored --nocapture`.

## BE-02 — Active

The directional wire compatibility comparison and versioned report schema are implemented. Four isolated Rust tests verify the report, including its golden changes, response variance and route overlap. A moved route now requires review if it can take priority over an unchanged route for requests where the old route did not take priority. See the [proposed ADR](docs/backend-production-track/BE-02-ADR.md). CLI completion depends on BE-01 integration.

## Baseline regression

Before adding workspace membership, the existing workspace passed `cargo test --offline --workspace --all-targets --locked` (699 passed, 25 ignored), `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets --locked --offline -- -D warnings`. Separate runs passed 24 conformance tests with one ignored benchmark and 113 runtime library tests with 19 ignored when using `cargo test -p scatto-runtime --lib --locked --offline -- --test-threads=1 --nocapture`. [GitHub CI for the baseline](https://github.com/luca-labarbera/scatto/actions/runs/46265546245) completed successfully.

The new crate was checked separately with `cargo test --offline --locked -- --include-ignored --skip portable_contract_benchmark` and `cargo clippy --all-targets --offline --locked -- -D warnings`. Both commands passed in a clean archive replay at `0d1f026`. `SCATTO_TSC` points to `tsc` from `npm ci --ignore-scripts --prefix crates/scatto-contracts/tests/toolchain`. `SCATTO_OAS_SCHEMA` points to the pinned OpenAPI schema file. The workspace and isolated crate counts are separate.

The SDK loopback regression also rejects noncanonical Base64 and Int64, missing record fields and invalid enum payloads. The isolated test suite passed all 11 tests after adding these cases.

After adding the BE-02 route regression, the same isolated test command passed 12 tests and Clippy passed with warnings denied.

An additional BE-02 regression checks that narrowing an already higher-priority route does not introduce a spurious shadowing warning. All five compatibility tests and isolated Clippy passed.

The route precedence algorithm was also checked against all triples of two-segment templates built from two literals and a parameter, using all combinations of three distinct request segments as a reference. The targeted unit test and isolated Clippy passed.

The BE-01 SDK now joins decoded response fragments in batches and skips empty chunks. The isolated suite and Clippy passed again after a streaming regression split a UTF-8 response into single-byte chunks interleaved with empty chunks.

BE-01 request validation also rejects undeclared top-level input fields and path or query parameter names. The isolated suite passed 13 tests including strict TypeScript compilation and HTTP loopback. Isolated Clippy passed with warnings denied.

An additional targeted BE-01 test rejects mutually recursive named records and expanded type graphs deeper than 32, asserting diagnostic BE0109. The targeted test and isolated Clippy passed.

With local artifact publication enabled in the isolated crate, `cargo test --offline --locked -- --include-ignored --skip portable_contract_benchmark` passed 17 tests including TypeScript and OpenAPI. Isolated `cargo clippy --offline --locked --all-targets -- -D warnings` and repository `cargo fmt --all -- --check` passed.

## Integration branch `sprint/backend-main`

The backend portable-contract commits were replayed on current `main` (`350503f`, 2026-12-01) without importing unrelated branch history. `scatto-contracts` is now a workspace member and `scatto-cli` dispatches `contract validate`, `hash`, `diff [--strict]`, `openapi --out`, `sdk --out` and `check-sdk --dir`. SDK generation is idempotent for identical output; the freshness command reports missing, fresh, stale and modified/unowned output without writing. CLI inputs are explicit contract file paths: discovery from a Scatto project manifest is not implemented. The branch tests crate behavior and packaged CLI behavior; the full workspace/release gates and external TypeScript/OpenAPI jobs still need to run before acceptance.

## Downstream tickets

BE-16 requires BE-01 and BE-02. BE-03 and BE-06 require core ownership, with BE-06 also depending on the P1 frame and GC contracts. BE-19 requires a linker/release/CI lease and a D032 target-expansion ADR. BE-04 also needs coordination with the performance track on collection value semantics, lifetime and ABI. All other tickets inherit BE or external prerequisites listed in the graph.

## Acceptance evidence on macOS arm64

`scripts/check-contracts` runs the pinned OpenAPI 3.1 schema test (SHA-256
`da01ba28852cac0de53893797cb8d1942bc3b05084f526dcc216717dec314ed0`), strict
TypeScript 5.9.3 SDK compilation and loopback tests, the portable-contract CLI
regression, formatter and Clippy. `SCATTO_BIN` optionally runs the same
contract operations against an extracted CLI release. The script runs offline
and accepts an externally supplied schema, TypeScript compiler and package
binary.

At `d482ec7` the contract suite passed 11 tests, including the previous
generated client accepting an added response field and rejecting an added
error variant in the loopback service. The targeted CLI test passed. The
workspace run passed 1,125 tests with 34 ignored, and workspace formatting
and Clippy passed.

The extracted `0.1.0-aarch64-apple-darwin` package with ABI `0.31.0` passed
normal toolchain smoke and exposed all six contract commands. Its contract
smoke passed validation, hashing, identical strict diff, artifact generation
and freshness checking. The additional breaking-change smoke exposed
`SIGBUS` in the Release CLI. The Debug CLI reports the breaking change and
exits 1 for the same valid inputs. The Release compatibility test also
fails in the contract library alone for an additive fixture.

On the pinned macOS arm64 toolchain, the Release compatibility test passes
all five cases when only `scatto-contracts` is compiled with
`profile.release.package.scatto-contracts.opt-level=1`; levels 2 and 3 fail
the additive case. The workspace pins this package-only Release setting as a
workaround; the underlying cause remains undiagnosed. With the repository's
default Release profile, the compatibility test passed 5/5 and the CLI strict
breaking diff emitted schema version 1 with a breaking change at
`/operations/1` and exited 1.

Commit `4c47944bb5b11952ed16c7eb2f29dd506f8b2499` was packaged on macOS arm64
with ABI `0.31.0`; its toolchain archive SHA-256 is
`7c4c69856ecb3bad6df718d3b859029f7e49b9fa7d4b657dbfd704b0552442af`. The
official extracted package smoke passed. `scripts/check-contracts` passed
against the extracted CLI: 11 contract tests, including the pinned OpenAPI
schema, strict TypeScript compilation and HTTP loopback; the targeted CLI
test; formatting and Clippy; and packaged breaking strict diff validation.

BE-01 and BE-02 remain active. The Release diff failure and ratification
of the proposed ADRs are open.
