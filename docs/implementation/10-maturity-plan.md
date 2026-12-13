# Scatto maturity plan

These are delivery steps on top of the [roadmap](../12-roadmap.md). Each
step requires a reproducible application on the supported release targets.
The [status ledger](../../STATUS.md) records the current evidence.

## 1. Library reuse and ecosystem

Deliver two documented integration paths. Link a reviewed C ABI, including
Rust shims and C++ facades, through a pinned adapter with a typed Scatto
wrapper. Use the [local framed process bridge](../../adr/0205-local-framed-process-bridge.md)
for trusted tools with a separate process lifecycle. Grow the first-party
catalog around the existing SQLite, HTTP, JSON, HTML, regex and compression
APIs, then add a small set of reviewed third-party packages through X3.20
and X3.21. Give each package an owner, license, target matrix and update
procedure. Use X3.9–X3.11 for adapter validation and binding work.

The [Scatto-to-Go example](../../examples/extensions/go-worker/README.md)
generates the client and worker from one IDL. Its tests exercise the
permission boundary, schema mismatch and exact signed integers. The
[Go-to-Scatto example](../../examples/extensions/scatto-worker/README.md)
uses the same IDL to call a native Scatto binary by its approved digest,
with bounded requests, deadlines and cancellation. The shared IDL covers
nullable fields and nested enum payloads in both directions. The
[composite fixture](../../crates/scatto-cli/tests/fixtures/bridge-compound/bridge.idl.json)
also covers arrays, String-keyed maps and nested records.

**Acceptance.** A reference application builds from locked inputs and runs
offline against one pinned C ABI package and one framed native tool. The
checks cover typed round trips, ABI/IDL mismatch, unauthorized calls,
resource limits and cancellation. The package record includes the artifact
digest, license notices and measured download/link size for each published
target.

## 2. Projects and registry

Provide runnable project templates with manifests, a local test fixture and
documented `check`, `test`, `build` and `run` workflows. Make the local
registry export/fetch path the reference for consuming pinned source packages
and native artifacts in a fresh cache. Define who publishes, how versions and
target artifacts are authenticated, and how yanks, upgrades and advisories
reach operators before opening a hosted catalog. Use the existing
[package and distribution contracts](../06-toolchain-packages.md) and
X3.9–X3.11.

**Acceptance.** On macOS arm64 and Linux x86_64, a fresh machine installs an
extracted toolchain, fetches a reference project's locked source and native
dependencies, and builds and tests with networking disabled. Repeating the
build preserves the lock and yields the same resolved inputs and application
output. A corrupt archive, incompatible target or unresolved version fails
with a diagnostic before execution.

## 3. Operations and multicore

Ship a reference service with explicit permissions, CPU and queue bounds,
structured deadlines, restart and rollback procedures, and observable
latency, memory, queue depth and cancellation. Advance the managed worker
pool through P3–P8, including worker-safe roots, `Transfer`/`Share`,
bounded admission and the adapter audit. Apply the
[operations contract](../extensions/38-operations-backpressure.md) and
[multicore release gates](../extensions/39-final-gates.md).

**Acceptance.** On each published target, a stress run compares the same
verified workload at N=1 and N>1. Record effective worker count, throughput,
tail latency, memory, and raw reproducible samples. Saturation, forced GC,
timeout and shutdown tests show that admitted work can terminate and that
cleanup releases its owned resources before restart. The runbook gives
operators commands to inspect the effective configuration, reproduce the
failure and roll back the release.
