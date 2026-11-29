# Compiler architecture

## Implementation repository (future scaffold)

```text
Cargo.toml                 # workspace, pinned toolchain and lock
crates/
  scatto-cli/              # command dispatch; no semantic rules
  scatto-source/           # VFS, file IDs, line/byte maps, hashes
  scatto-syntax/           # lexer, immutable lossless CST, parser
  scatto-fmt/              # canonical M1 source formatter
  scatto-diagnostics/      # stable codes, spans, rendering, schema
  scatto-hir/              # declarations, symbols, type syntax, lowering
  scatto-types/            # unification, nominal types, match, CFG checks
  scatto-effects/          # effect and affine dataflow (M3)
  scatto-db/               # query database, dependency tracking
  scatto-mir/              # typed CFG, explicit operations, verifier
  scatto-codegen/          # backend-neutral contract
  scatto-cranelift/        # native object generation
  scatto-link/             # target driver and linker integration
  scatto-runtime/          # Rust staticlib, GC, roots, traps
  scatto-abi/              # shared versioned layout/bridge contract
  scatto-package/          # manifest, resolution, archive verification
  scatto-build/            # manifest, project DAG, artifacts, tests, generator
  scatto-cache/            # verified content-addressed rebuildable artifacts
  scatto-interface/        # public, layout and private/generic code identities
  scatto-lsp/              # editor adapter to same db
  scatto-agent/            # semantic index, MCP adapter
  scatto-rewrite/          # importers, migration IR, mapping, verification
  scatto-conformance/      # fixtures, runner
stdlib/                   # Scatto modules + audited native bridges
packages/                 # independently versioned official packages
fixtures/{parse,type,run,fail,rewrite,ffi}/
benches/                   # reproducible workload generator + runner
adr/                       # decisions
```

Dependencies flow downward: CLI -> build/IDE/rewrite -> DB/HIR -> syntax/source/diagnostics. Codegen reads validated MIR, never AST. Runtime must not depend on compiler. ABI crate no semantic dependencies. Shared types/IDs belong in their owning crate; avoid mega `common` crate. Start with small workspace crates, not all empty directories on day one. Rust compiler itself builds using Cargo but distributed binary and std artifacts are prebuilt. Pin Rust, Cranelift and selected dependencies after spike, retain lock; no unverified version numbers in spec.

## Pipeline

1. VFS normalizes paths, hashes bytes, maps byte spans to editor UTF-16 separately. Validate root containment and symlinks.

The bootstrap lexical path, symlink, source-limit, CRLF and revision rules are
concretized in ADR 0003. The VFS is not yet claimed as a race-free filesystem
sandbox.
2. Lexer linear scan with trivia. Parser recursive descent + Pratt; green CST with stable structural sharing (Rowan candidate). Store error nodes. CST -> AST wrappers preserve source ranges. Formatter reads CST, preserves comments and string contents; format idempotent and semantic equivalence check.

   M1.1 concretizes this step with Rowan 0.16.1, a Scatto-specific `SyntaxKind`,
   exact LF-byte spans, bounded lexer/parser work and pass/fail CST fixtures.
   The parser's public result always retains all source text but is not
   compile-ready when any diagnostic exists. ADR 0004 is the provisional stage
   surface; AST wrappers and HIR begin in M1.2.

   M1.6 implements the formatter in `scatto-fmt` over the lossless token
   stream. It rejects source with syntax diagnostics, preserves explicit line
   breaks and comment text, and canonicalizes indentation and horizontal
   spacing. Project-wide formatting validates every `src/` and `tests/` input
   before replacing any file, using a same-directory temporary and rename.
3. Module graph from imports only. Resolve dependencies using manifest/lock; topological order; independent modules analyzed in parallel within resource budget. Emit full cycle trace.

   M1.6 test analysis maps `tests/**/*.sctt` to the reserved `tests.*`
   namespace while production analysis remains limited to `src/`.
4. HIR names resolved to stable logical IDs, local scope table, public/private metadata, expressions lowered without losing source provenance. Separate declaration signatures from body queries. Type check and CFG analysis as 02; effect/affine analysis as 05. Diagnostics from pure queries; do not mutate global diagnostic vector from parallel workers.

   M1.2 concretizes declaration/name resolution in `scatto-hir` (ADR 0005).
   M1.3 emits a separate fully typed scalar AST from clean HIR in
   `scatto-types`; no recovery type escapes to later phases (ADR 0006).
   M3.3 places the closed effect vocabulary in `scatto-effects`; the parser
   validates names, HIR canonicalizes declarations and `scatto-types` checks
   reachable upper-bound propagation under provisional ADR 0018.
   M1.4 concretizes the scalar MIR boundary in `scatto-mir`: deterministic
   function/block/value IDs, typed stack locals, explicit CFG terminators,
   mandatory verification and block-local values. CFG-producing operands or
   arguments spill earlier values through typed temporaries before reloading
   them in the join block.
5. MIR: typed control-flow graph with basic blocks; parameters and temporaries; explicit terminators `Goto`, `Branch`, `SwitchTag`, `Return`, `Trap`; instructions `Const`, `Move`, `Call`, `ConsolePrintInt`, checked arithmetic, `MakeRecord`, `MakeVariant`, `GetField`, root operations, allocation, resource cleanup. Convert locals to SSA via block parameters or explicit stack locals then promote. Lower `?` to tag switch and error edge; `match` to tag/literal branches. Preserve evaluation order. No runtime generic reflection in M2. Verifier checks SSA dominance, operand type, terminator presence, valid tag, layout, root liveness, cleanup obligations; reject invalid MIR even in release.
   M4.1 adds verified `TaskCreate` and `TaskAwait` instructions plus
   compiler-generated Ready poll wrappers. Async source results remain `T` in
   the body MIR, while call sites produce `Task<T>`; an async process entry is
   rooted through the runtime task path. This is the sequential boundary of
   ADR 0035: the compiler does not yet lower a resumable state machine, so a
   Pending source suspension is not emitted. M4.2 adds the resumable frame.

   M2.1 implements fixed-width scalars and stack aggregates under ADR 0010.
   The current instructions are `Const`, `LoadLocal`, `StoreLocal`, scalar
   `Unary`/`Binary`, `Aggregate`, `Extract`, `ExtractVariant`, `Call`,
   `ConsolePrintInt` and test assertions. `SwitchTag` handles variants and `?`;
   aggregate values are block-local pointers to frame storage. Root operations,
   heap allocation and resource cleanup remain staged for M3.

   M2.2 adds session-local monomorphization under ADR 0011. The checker walks
   concrete roots, canonicalizes `(template, type arguments)` keys, allocates
   dense synthetic function IDs and checks each instance with substituted
   signatures, locals, constructors, patterns and layouts. Generic templates
   are not lowered to MIR. Instance requests from generic bodies are deferred
   and become concrete when their caller is specialized. Depth, per-definition
   and package-total budgets produce `E2020`; no runtime descriptor or dynamic
   generic dispatch is introduced.
6. Cranelift lowering: target ISA, calling convention, object module, local/imported/exported symbols and data, checked arithmetic trap branches, stack alignment, relocations, function/data definitions; deterministic emission order. M1 only scalar functions then structured values; no dynamic JIT of user code. Runtime helper names/version from `scatto-abi`; never invent imports per backend. Cranelift is a code generator, not a linker/GC/runtime. Debug info and source trap mapping incrementally introduced. Initially no whole-program optimization, aggressive inlining, or LTO. Optional LLVM backend remains experiment after equivalence test suite and measured need; bytecode optional after native semantics stable.

   M1.4 implements this boundary in `scatto-cranelift` (ADR 0007). Every
   `emit_program_object` call verifies MIR before creating object bytes. Unit
   has no machine payload, Bool uses normalized I8, Int uses I64, arithmetic
   calls the checked runtime helpers and all internal functions have local
   symbols. An optional parameterless export is the only exported wrapper.
   M1.5 adds the explicit Console print operation and process-entry wrapper
   from ADR 0008.
7. Link target objects and exact runtime/stdlib archives; macOS native linker via documented system tool (requires installed Apple CLI tools in dev until bundled approach evaluated), Linux target linker via system or validated LLD. Link driver discovers SDK/sysroot; explicit E-link when missing. Do not promise universal cross-compile without target sysroots. Use separate debug symbols when supported. Atomic output to `dist/`; preserve old executable on failed link but mark it stale in machine result; `run` must not execute it.

   M1.5 concretizes the bootstrap build pipeline in `scatto-build` and
   `scatto-cli` (ADR 0008). The project root is the current directory, sources
   are loaded through the bounded VFS, checked semantics and entry validation
   precede MIR/object generation, and the system linker replaces
   `dist/program` only after success. `.scatto/build.lock` serializes builds;
   `run` holds that lock through child termination so a failed rebuild cannot
   execute an old artifact. The generation and linker profiles, runtime
   sidecar discovery and exit mapping are recorded in ADR 0008.

   M1.6 adds the bounded `scatto.toml` subset, project-wide formatting,
   isolated per-test native executables under `.scatto/test/`, bounded captured
   output and `scatto new`. The test runner holds the same build lock, removes
   artifacts after the attempt and reports linker, codegen and process
   infrastructure failures with exit 70.

   Source discovery accepts only regular `.sctt` files. The binary entry is
   `src/main.sctt`; `.scatto` files are not parsed or compiled. The `.scatto/`
   directory remains reserved for project metadata such as `build.lock` and
   temporary test artifacts.

   M2.3 adds `scatto-interface` identities and the `scatto-cache` executable
   store under ADR 0012. Public surface, layout, private body and generic body
   digests are computed from resolved HIR. The build key additionally commits
   to source revision, compiler executable, ABI, target, profile, runtime,
   linker and deterministic SDK environment. A verified cross-project hit
   skips MIR/codegen/link and atomically installs the cached executable;
   malformed entries are deleted and rebuilt. M2.4 adds a session Salsa
   database for editor overlays and revision-bound semantic queries.

   M3.6 adds `scatto-package` for dependency metadata, a local immutable
   registry snapshot, bounded resolver, canonical lock and verified archive
   cache. `scatto-build` consumes only the lock and installed package trees;
   dependency sources enter the existing semantic pipeline as virtual
   `src/<alias>/...` modules. No compiler or runtime semantics depend on a
   registry at build time.

## Incremental database

Use Salsa for in-process memoized queries once M2. Prototype simple explicit hashes in M0/M1 rather than depend on advanced Salsa features before pin. Query graph: `file_text -> parse -> declaration_index -> public_interface`, `resolve_body -> check_body -> effects -> mir -> object`; `interface_of_dependency` input only where needed. Session VFS overlays editor buffers; build uses disk snapshot, checks reject mixed revisions. Query keys use stable symbol IDs across edits when possible; no persistent pointer IDs. A function body change invalidates only its own body, dependent semantic summaries if changed, and codegen; unchanged public signature keeps downstream type queries valid. Generic public body hash is separate. Changing public type layout invalidates downstream layout/codegen even if source signatures look same. ABI hash includes target layout; doc-only changes should not change semantic hash. Cancellation checks between worklist iterations. Parallel query scheduling deterministic diagnostic sort and resource limits; no parallel native runtime semantics implied.

Persistent cache separate from Salsa: normalized typed-interface serialization
with schema version, public surface hash, private code hash, target, compiler
version, ABI, std version and relevant flags. Interface contains canonical type
definitions, layout recipes, public symbol signatures, effects, doc strings in
a separate digest, and generic bodies when needed. Never load arbitrary object
bytes from untrusted cache without an integrity policy (13).

M2.3 implements the first executable slice under ADR 0012: deterministic module
public/layout/private/generic hashes and a verified content-addressed cache of
the final native executable. The cache key includes compiler, ABI, target,
profile, runtime and linker identity. A valid hit is copied atomically into
`dist/program`; corruption is removed and rebuilt. There is no per-module
interface consumer, MIR/object cache or partial checking yet, so the M2 phase
go/no-go on avoiding downstream checks remains open for M2.4. Reuse package
artifacts across workspaces by content address. In development use one object
per module initially (function-granular object emission only after linker
profiling). Incremental compile target refers to measured whole command
including link, not just codegen. `check` has no link/codegen. Keep fast and
optimized cache namespaces separate.

M2.4 implements the first in-process query graph under ADR 0013. `scatto-db`
owns sorted source inputs, a BLAKE3 workspace revision, per-file immutable
syntax snapshots, whole-package HIR, checked AST and M2.3 interface hashes. ADR
0056 stores Rowan's green tree rather than a thread-affine cursor node; HIR
reconstructs the cursor tree from the memoized snapshot without reparsing the
source. Snapshot memos remain valid when an unrelated file changes. HIR
resolution and type checking still cover the complete package because imports,
visibility, layouts and generic instances cross module boundaries; the compiler
does not claim function-level invalidation or downstream-check avoidance yet.
The one-shot project check constructs the same query graph from its sorted VFS
snapshot, so build/check and LSP share the parse boundary; no state survives
process exit.

`WorkspaceState` binds analysis and checking to a revision. `snapshot_at`
rejects stale requests, and the Salsa cancellation token is tested before a new
query executes. The initial stdio LSP server uses those queries directly,
accepts bounded UTF-16 incremental overlays under `src/`, publishes the standard
diagnostic envelope, and serves hover and definition without a second parser or
symbol index. Active-query preemption and multi-root workspaces remain future
work.

## Backend acceptance spike

M0 emits and links a native function `main -> 42` via Cranelift on arm64 macOS and demonstrates external runtime call, symbol resolution, deterministic output flags and meaningful missing-linker error. Then test scalar i64 overflow, calling conventions, aggregate representation and stack alignment. Validate object with platform tooling, execute subprocess and assert exit/output. Use target-specific tests, not byte-for-byte comparison across OS. Measure compiler executable size, memory, process startup, cold/warm check/codegen/link separately. Cranelift stack map support exists but does not automatically track language roots; use explicit shadow roots first. Document any target restriction in STATUS.

Concrete M0.2 bootstrap decisions are recorded in ADR 0002: aarch64 macOS
only, Mach-O PIC with GOT-based runtime imports, the `main` C entry contract,
the `scatto_rt_console_print_i64` helper and atomic system-linker output.
