# Security, release and governance

## Trust model

Untrusted: source text, package archives/index responses, migration repos, model output, remote HTTP/JSON, editor/MCP requests, cache files from other principals. Trusted computing base: compiler, runtime, native adapters, OS/linker, approved distribution keys. A malicious native library or compiler compromises language guarantees; no claim of sandboxing arbitrary native code. Separate build (read source, write cache/dist; no execute scripts) from run permissions (program effects). Model assistance optional and treated as untrusted patch proposal. No automatic upload of source or secrets, no arbitrary shell through semantic tools. For untrusted program execution use explicit OS/container/VM isolation; tests run subprocess with resource limits where supported, not a substitute for isolation.

## Mitigations

- Compiler: bound token/input/recursion/instantiation/diagnostic counts, fuzz, cancellation; robust errors instead of panic; never execute compile-time project code.
- Runtime: precise roots, checked sizes/tags, validated UTF-8, no user unsafe or pointer casts, affine resource state, native adapters audited. Address sanitizer and stress tests; triage unsoundness as critical.
- Supply chain: exact lock archive hashes, signed registry snapshots/releases, immutable version artifacts, verify before extraction, safe paths and quotas, dependency SBOM and license notices, pinned CI toolchain. Trust keys distributed separately; rotation/revocation documented. No package install scripts. Cache local ownership, integrity, atomic write; shared remote cache disabled by default.

M2.3 local executable cache entries are content-addressed, locked per key,
published by atomic rename and rehashed before reuse. A digest failure removes
the entry. The manifest is not authenticated, so a principal that can rewrite
both bytes and manifest is outside this integrity boundary; remote or shared
cache remains disabled pending signed policy.

M3.6 package archives are verified against the lock's SHA-256 before extraction
and extracted trees are rehashed on cache reuse. The local registry snapshot is
unsigned and the package tree manifest is not authenticated, so this detects
corruption, not a principal that can rewrite the registry, archive and cache
together. Remote registries, signatures, key rotation and advisories remain
unimplemented. Archive extraction accepts only regular files/directories with
non-executable modes and applies path, collision, count and decompression
bounds. No package hook or install script is executed.

M3.3 adds a deny-by-default class-level preflight for reachable external
effects. A repository manifest only requests; an invocation must also carry an
explicit operator grant. Run and test children inherit no ambient environment
except the documented GC stress hook. This still does not verify resource
strings, syscalls, paths or network peers: those checks belong at trusted M3.5
adapters, and OS isolation remains a separate X4 capability.

- Permissions: explicit operator grant, deny unspecified restricted capabilities; verify every redirect/path operation, no shell concatenation or implicit secret env. Network and filesystem path policies reviewed per OS. Do not advertise strong isolation without actual OS enforcement.
- Logging: redact Authorization/Cookie/keys, bounded error excerpts, no full input body by default. Model prompts and migration fixtures sanitize confidential values, telemetry opt-in only. Do not store credentials in manifest/lock/cache.
- Release: `scatto --version --json` identifies compiler/ABI/edition. Under D169/ADR 0131, an initial version-tag release may publish after both target package jobs pass, even when the third-party notice inventory reports `complete=false`. Preserve the SPDX SBOM, raw declarations, `NOASSERTION` values and unresolved reasons; release notes disclose the incomplete inventory and make no legal-completeness claim. Signing and Sigstore attestation are optional. No fake platform builds or invented keys. CVE/dependency update process and security contact before public packages.

ADR 0061 fixes the host-only release layout. A toolchain archive keeps the
compiler and `libscatto_runtime.a` sidecar in `bin/`, while a separate target
kit carries `lib/libscatto_runtime.a`, ABI/target requirements and component
hashes. Archives are deterministic, safely extracted and smoke-tested without
Cargo, Rust or runtime overrides. The release workflow packages on version
tags and manual dispatch. A pushed tag creates a GitHub Release only after
both target jobs pass; manual dispatch uploads workflow artifacts only.

ADR 0089 adds a deterministic SPDX 2.3 SBOM and generated third-party
license/notice inventory. Missing or unsupported Cargo license expressions
remain `NOASSERTION` with raw values listed. D169/ADR 0131 permits the initial
unsigned tag release with unresolved notice entries and `complete=false`,
provided those values remain visible in the assets and release notes. This is
not a legal-compliance claim. Sigstore is optional and no signature or
provenance attestation is made; release visibility follows repository
visibility.

## Compatibility

Pre-1.0 semantics/ABI may change with explicit changelog and edition migration. Post-1.0 proposal: versioned editions for breaking syntax, stable documented language semantics, semver std/package APIs, separate internal binary ABI policy. Compiler can diagnose old edition rather than silently reinterpret; `rewrite` migration recipe for breaking changes. Registry package yanks preserve locked archive availability with advisory warning. No claim of stable third-party ABI until owner approves policy. Deprecations with diagnostics and documented replacements.

## Governance

Owner approves name/brand, license, breaking changes and release. Maintainers review ADRs; security fixes can be prioritized but not conceal semantic changes. Contributor checklist includes tests, provenance, dependency license review, generated code disclosure where required, no secrets. Original Scatto code is dual-licensed `MIT OR Apache-2.0` under ADR 0062; fonts have separate terms and external code retains its own. Domain, trademark and package namespace availability require actual clearance; do not register or publish without authorization. Brand files are design assets, not a trademark registration. Publish roadmap honestly with status `planned/implemented/verified` backed by commit/test evidence.
