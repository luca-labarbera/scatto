# ADR 0002: Bootstrap native ABI and linker boundary

Status: PROVISIONAL. Required to unblock M0.2; owner review is required before
the 0.1 release.

## Context

M0.2 must prove that Cranelift can emit a real Mach-O object, call a Rust
runtime function and produce an executable through the platform linker. The
specification defines the long-term constraints but does not yet assign the
bootstrap entry point, runtime symbol spelling or linker invocation contract.
Implementing those details in code without a record would make backend imports
ambiguous.

## Decision

### Target

The M0.2 spike supports exactly the host triple `aarch64-apple-darwin`. Any
other target is rejected before code generation with an explicit unsupported
target error. No cross-target or Linux claim is made.

### Entry point

- The generated translated entry symbol is `main`.
- `main` uses the target ISA's default C-compatible calling convention exposed
  by Cranelift.
- It has no parameters and returns `i32`, matching the C process entry result.
- Scatto's public `main` language semantics are not implemented in M0.2.

### Runtime boundary

- `scatto-abi` owns `ABI_VERSION`, the entry-point name and every runtime
  symbol the backend may import.
- The only bootstrap runtime symbol is
  `scatto_rt_console_print_i64(value: i64) -> void`.
- It uses the platform C ABI. Rust `String`, `Vec`, `Result`, trait objects and
  Rust ABI types never cross the boundary.
- `scatto-runtime` is a Rust staticlib. A panic must not unwind into generated
  code: the helper catches panics or aborts when unwinding is disabled.
- Console write failure is a runtime trap, consistent with the staged M1
  print-intrinsic rule.
- The spike program calls `scatto_rt_console_print_i64(42)` and exits 42. This
  proves symbol resolution, an i64 argument and an external side effect.

### Object generation

- `scatto-cranelift` owns object emission and imports runtime symbols only from
  `scatto-abi`.
- Position-independent code is mandatory on Mach-O; external runtime symbols
  are referenced through the GOT so the linker never has to accept text
  relocations.
- The object name, symbol names, function order and target flags are fixed for
  the spike.
- Emitting the same spike twice must produce identical bytes.
- M0.2 emits one object; per-function objects and full MIR lowering remain
  later work.

### Linking

- `scatto-link` accepts explicit object, runtime-archive and output paths.
- It invokes the linker executable directly with an argument vector, never a
  shell string.
- The default proof uses the installed system `cc`.
- The provisional macOS link uses `-Wl,-dead_strip`; Linux linker flags remain
  unclaimed until M4.5.
- A missing linker produces an actionable error naming the executable and
  suggesting Xcode Command Line Tools.
- Linking writes a temporary file in the destination directory and renames only
  after success, so a failed link does not replace the requested output.
- Runtime archive discovery and installed toolchain layout are deferred; M0.2
  tests pass the archive explicitly.

## Alternatives

- Use the Cranelift JIT: rejected because M0.2 must prove object and system
  linker integration, not in-process execution.
- Call libc `puts` and label it a runtime call: rejected because it would not
  validate the Scatto runtime ABI.
- Use a C stub runtime: rejected because the specified first runtime is a Rust
  staticlib.
- Link with a shell command string: rejected because paths and arguments must
  not be reinterpreted by a shell.
- Implement MIR, aggregate layout or GC during this spike: rejected because
  those are later tickets and would duplicate unverified semantics.

## Consequences

- The native proof has one deliberately narrow entry contract.
- Runtime helper names become provisional ABI surface and later changes require
  an ABI version bump.
- Development tests require the Rust compiler to build the runtime staticlib;
  distributed compiler releases will use a prebuilt archive.
- The system linker and SDK remain explicit host dependencies.
- No claim is made about overflow behavior, aggregates, GC, calls from Scatto
  source or general native code generation.

## Tests

- Cranelift emits a nonempty Mach-O object twice with identical bytes.
- The Rust runtime staticlib exports `scatto_rt_console_print_i64`.
- The linker produces an executable from the object and archive.
- The executable exits 42 and writes exactly `42\n` to stdout.
- A nonexistent linker path returns an actionable error.
- A failed link leaves an existing output file unchanged.
- Unit tests cover runtime integer formatting and ABI constants.

## Migration

This is an internal pre-1.0 ABI. Any change increments `ABI_VERSION`, updates
the runtime symbol manifest, regenerates the runtime archive and reruns all
native tests. No external binary compatibility is promised.

## Impacted specification sections

- `01-language.md`: none; M0.2 does not parse Scatto source.
- `02-types-and-checks.md`: none.
- `03-compiler.md`: object backend and linker spike.
- `04-runtime-abi.md`: bootstrap entry/helper and panic boundary.
- `06-toolchain-packages.md`: explicit linker dependency.
- `16-grammar.md`: none.
