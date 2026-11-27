# 26 — References and rationale

Public references consulted for this addendum (2026-11-27). These are design inspiration, not exact dependencies or guarantees. Pin and verify compatible versions during implementation. Do not copy external code without license review.

- Cloudflare CLI documentation: https://developers.cloudflare.com/cf/ and https://developers.cloudflare.com/cf/agents/ — separates natural-language command discovery and documentation search. Source https://github.com/cloudflare/cf. Scatto extends this with installed type/effect and workspace queries; local retrieval first.
- Go command docs: https://pkg.go.dev/cmd/go — documents c-shared and c-archive build modes. This does not make the Go ABI safe to call directly; prefer IPC. Further implementation reference: https://pkg.go.dev/cmd/cgo.
- Temporal Go SDK: https://docs.temporal.io/develop/go — workflows, activities and workers. Go owns orchestration; Scatto called in an activity. Verify SDK version and deterministic workflow restrictions before integration.
- Linux Landlock kernel docs: https://www.kernel.org/doc/html/latest/userspace-api/landlock.html — feature/ABI detection, scope and limitations. Combine with reviewed process/network/syscall/limit enforcement; no universal sandbox claim.
- Hyperfine: https://github.com/sharkdp/hyperfine — repeated command timings and structured result export. Optional benchmark developer dependency only.

Further implementation reading (not independently validated as part of this addendum): SQLite C API https://sqlite.org/c3ref/intro.html ; libclang https://clang.llvm.org/docs/LibClang.html ; Apple Virtualization https://developer.apple.com/documentation/virtualization ; CycloneDX https://cyclonedx.org/ ; MCP https://modelcontextprotocol.io/ . Verify actual pinned interfaces before writing adapters. Base research sources remain in docs/14-research.md.
