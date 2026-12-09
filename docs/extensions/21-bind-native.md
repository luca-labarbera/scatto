# 21 — Bind: native libraries, databases and stable boundaries

## Architecture

Goal: reuse mature C/Rust/Go and database libraries without making Scatto consumers compile foreign projects or weakening the type system. D022/D025 remain locked: no public raw pointers, no direct Rust or Go ABI, no arbitrary native loading by untrusted projects. Use audited native adapters with explicit C-compatible ABI where appropriate, typed Scatto wrapper modules, ABI descriptor and build/link manifest. Generated wrappers are reviewable source proposals, not automatic trust. Use approved prebuilt adapter artifacts from trusted release channel; developers building adapters may need Cargo/C compiler/Go, ordinary consumers do not. Distinguish internal runtime ABI (versioned, unstable pre-1.0) from external bridge protocol. Do not promise stable foreign binary ABI until D024 approved. Never link an unknown binary discovered from source tree automatically.

## CLI

`scatto bind doctor [--require-probe] [--json]` checks the project's pins
against the compiler target and verified local cache. The report includes
archive and artifact hashes, bridge ABI or process protocol, the checked ABI
report path when declared, and diagnostics for missing or invalid pins.
`scatto adapter validate --json` reports the standalone manifest and artifact
check as structured data. Adding `--require-probe` makes the report mandatory
for a C ABI adapter. Both commands read local files and leave the lock and
cache intact. See [ADR 0192](../../adr/0192-native-bind-doctor.md).

`scatto bind inspect --from c --header FILE [--target TRIPLE] [--json]`
inventories scalar C prototypes. Unsupported declarations carry a reason and
byte span. `scatto bind plan --from c --header FILE --policy FILE
[--target TRIPLE]` emits a versioned JSON draft for explicitly selected
symbols. The policy supplies effects, permissions and threading metadata.
These developer commands use the local Clang syntax frontend.
See [ADR 0193](../../adr/0193-inspect-and-plan-scalar-c-bindings.md) for the
accepted header and policy shape.

`scatto bind generate --plan JSON --header FILE --policy TOML --output NEW_DIR`
rebuilds the saved scalar C plan from its inputs and writes a reviewable
C facade, a header, a manifest draft, an upstream header snapshot and a
syntax-only signature check. `scatto bind verify --plan JSON --header FILE
--policy TOML --generated DIR` checks these generated files byte for byte.
Both commands accept `--json`. See [ADR 0194](../../adr/0194-generate-scalar-c-facades.md)
for the generated symbol names and how to check the original C declarations.

`bind verify` also accepts `--manifest FILE --probe EXECUTABLE
--approve-execution` for a reviewed native ABI probe linked to the adapter
archive. The default probe digest comes from a validated publisher report.
Use `--probe-sha256` for a first run with a manifest that has no report.
Scatto compiles the saved signature checks before executing the approved
probe for layout and call checks. See [ADR 0195](../../adr/0195-run-approved-native-abi-probes.md).

### Planned commands

Scatto source wrappers, Rust adapter generation and richer C declarations
are later stages. Go integration uses RPC in 22 or a reviewed C ABI adapter.
OpenAPI and Protobuf binding generation each require their own protocol
schema ADR.

## C/Rust boundary

Use libclang or mature parser in optional developer kit after evaluating toolchain size and licensing. Preprocess only declared include roots, no executing external build scripts; bound input and reject unsupported compiler extensions/macros. Initially support fixed-width integers, floats with explicit ABI, validated bool representation, opaque handles, byte buffers (pointer+length internal only), explicit tagged result/status, selected repr(C) POD structs with verified alignment/offsets. Reject variadics, function pointers/callbacks, unions, flexible arrays, arbitrary pointer graphs, longjmp, ownership-ambiguous strings, C++ templates/classes, target-dependent long/size_t without mapping and unchecked narrowing. Rust library wraps `extern "C"` + `repr(C)` boundary; no Rust references/Vec/String/trait objects across ABI. Catch Rust panic only where safe within adapter, never unwind across ABI; native crash may terminate host. No assumption that C library preserves memory safety. Generated metadata includes target triple, ABI version, descriptor hash, exact header/source hash, library artifact hash, dependencies, symbol names, signature, effects, threading, ownership, nullable/error convention, allocation/free pair, maximum sizes and tests. Verify each target with actual compiler ABI probe; reject mismatches at load/link. Explicit library approval and allowlist.

Native data: copy inbound/outbound buffers by default, validate lengths against caps and overflow, validate UTF-8 before String, validate discriminants and numeric ranges. Caller/callee allocation contract documented and enforced; free using matching allocator. Do not expose native pointer as integer handle; registry uses typed opaque generation-checked IDs. Affine resource wrapper maps close/dispose once, respects `using` and consuming finish. GC rooting/pinning from base 04; native calls never retain managed pointers after return. Native blocking I/O worker receives owned native bytes, never managed pointer; cancellation semantics documented (may not stop native call, isolate process for hard timeout). Adapter effects cannot be omitted or inferred from symbol name; require policy declarations reviewed. Native library can bypass language effects, so sandbox needs OS isolation. No callback support in first release; later queue typed copied events, not reentrant runtime calls.

## Databases

Do not duplicate base std.sql/M5.5 and official sqlite/postgres/redis packages. Bind extends them with typed schema/query generation. SQLite: first-party reviewed adapter uses mature SQLite C API or Rust wrapper, pinned library/source, report bundled vs system SQLite and runtime version. Prepared statements and parameter binding, never string interpolation for values; identifiers require trusted schema or validated allowlist. Map NULL to Option, INT/FLOAT with explicit range/conversion, text UTF-8 policy, BLOB to Bytes, booleans/date/decimal via explicit codec. SQLite dynamic typing and schema declarations do not prove row type; validate actual result. Handle transaction/statement/connection lifetimes through existing affine resource rules; finalize statement on all paths; rollback on unfinished transaction; commit/finish errors explicit. Busy timeout and cancellation bounded; no extension loading by default, no arbitrary PRAGMA from generated interface. First support local temp DB fixture; file/path permissions and open flags explicit. PostgreSQL: reuse official typed driver/adapter, TLS and credentials via env allowlist or secret injection, no secrets in generated files; server metadata schema version, transactions and explicit codecs. Redis uses key/value codecs, not pretend SQL; connection pooling, reconnect and retry semantics explicit; no retry non-idempotent ops blindly.

`scatto bind db plan --engine sqlite --schema schema.sql` offline schema inventory from supported DDL subset; do not execute migration SQL to parse it. Unsupported expressions/triggers/extensions recorded. `scatto bind db generate --plan ...` generates nominal row/parameter types and wrappers for named parameterized query files. `scatto bind db check --schema ...` compares schema hash and generated interfaces, fails stale. `scatto bind db introspect --engine ...` explicit read-only authorized connection; no DDL/writes, restricted creds, only metadata, never dump data; SQLite read-only local file path; PostgreSQL explicit network permission. `--offline` consumes saved snapshot. Dynamic SQL or ambiguous inferred type requires explicit annotation/runtime codec; reject unsupported shape rather than cast. Query hash, schema snapshot, engine/dialect version and generated package version in manifest. SQL migrations separate tool and explicitly authorized; no auto migration on build.

## Other ecosystem candidates

Prefer official wrappers around mature zlib/zstd, libxml or safe HTML parser, image codecs, SQLite, BLAS (later), OpenSSL/rustls as policy allows, FFmpeg via bounded process or reviewed native wrapper (license and size separate). OpenAPI clients and Protobuf/gRPC generators fit `bind` later. Rust wrappers reuse wreq-style authorized HTTP compatibility features via existing net package; no duplicate implementation or unsafe fingerprint claims. Add each library via ecosystem ADR with supported subset, license, binary impact, effect/resource policy, tests, vulnerabilities/update owner. No dynamic loading by default.

## Acceptance

C fixture round-trips signed/unsigned values, buffers, tagged errors and opaque handles across actual macOS/Linux ABI. Negative malformed lengths, tags, UTF-8, stale handle, double close, mismatched ABI, unapproved library, foreign thread and panic/crash behavior. ASan and fuzz boundary with documented coverage. Verify no Rust/C toolchain required to consume prebuilt example. SQLite real prepared statements, injection-shaped literal remains data, NULL/type mismatch, rollback/commit error, busy/cancel, stale schema and malformed DDL tests. No DB credentials or external service needed for default CI. DB introspection opt-in tests against ephemeral fixtures. Benchmark call/copy cost, artifact size and RSS; publish limitations.
