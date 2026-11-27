# ADR 0016: managed heap, precise roots and initial text values

Status: PROVISIONAL. Owner review is required before the managed ABI, GC
protocol or text representation becomes stable.

## Context

`docs/04-runtime-abi.md` specifies a non-moving, stop-the-world, precise
mark/sweep heap for the single-threaded M3 runtime. It requires an opaque
managed address, an object header with descriptor identity, an explicit shadow
stack, and strings that are immutable valid UTF-8. The M2 compiler has
stack-only aggregates and no managed references.

M3.1 must introduce the first real heap objects without:

- treating stack pointers as managed addresses;
- scanning native memory conservatively;
- relying on a Rust `String`, `Vec`, `Result` or trait object across the ABI;
- letting an allocation move a live address;
- claiming that a process-only test proves root correctness.

The compiler must also know which stack locals and temporaries contain managed
references, including fields nested inside aggregates and enums.

## Decision

### Heap and object model

- The first heap is one non-moving mark/sweep heap owned by `scatto-runtime`.
  There is no finalizer, weak reference, moving compaction or concurrent
  collector.
- Allocation is single-threaded and goes through one runtime implementation.
  A managed address is the payload address of an object whose header precedes
  it. Generated code never performs pointer arithmetic on managed addresses.
- Every allocation is registered in a runtime address map before the payload
  pointer is returned. The map is used to reject non-object root values without
  dereferencing them.
- The initial trigger is 4 MiB of allocated bytes. Live bytes after a
  collection set the next threshold to at least twice the live set and never
  below 4 MiB. `SCATTO_GC_STRESS=1` and the runtime stress setter force a
  collection on every allocation.
- OOM and allocator failure are fatal runtime errors with deterministic
  stderr. They never return a fabricated managed pointer.
- Object descriptors are validated before publication and during marking.
  String and Bytes objects contain a length and immutable bytes only. They do
  not contain managed fields.

### Shadow roots

- A function with managed locals or temporaries allocates a zero-filled root
  frame of `(address, root-descriptor)` entries on its native stack.
- It pushes that frame before its first instruction that can allocate and pops
  it on every normal return. A trap exits the process and does not unwind.
- A root entry points at stack storage, not at a copied object. This allows a
  local reassignment or aggregate construction to update the rooted storage
  without changing the frame.
- Direct `String`/`Bytes` values use a pointer descriptor. Structs, tuples,
  `Option`, `Result`, enums and aggregates use a compiler-generated descriptor
  that marks only their managed fields.
- Root descriptors use offsets relative to one descriptor blob. This avoids
  runtime-generated relocations and keeps descriptor validation independent of
  object-file relocation policy.
- The compiler roots managed parameters and locals before any allocation,
  roots managed temporaries immediately after their storage is initialized,
  and keeps roots alive until function exit in M3.1. Liveness-based early clearing
  is a later optimization, not part of this correctness baseline.

### Root descriptor format

The ABI owns the descriptor constants and layout:

- a 48-byte header with magic, version, kind, size, alignment, tag offset,
  field/variant counts, relative offsets and blob size;
- 16-byte field records with a relative nested-descriptor offset;
- 16-byte variant records with a relative field-array offset;
- kinds for pointer, struct/tuple and tagged enum/option/result;
- a maximum nesting depth of 128 and strict bounds checks for every offset.

The runtime validates magic, version, kind, size, alignment, tag and all
offsets before reading stack storage. Invalid descriptors are a fatal internal
runtime error, not a source-level recoverable error.

### Initial managed values and text

- `String` is an immutable pointer to a heap object containing a byte length
  and valid UTF-8 bytes. `Bytes` has the same pointer representation with
  arbitrary bytes.
- String literals are decoded by the frontend, validated again at allocation,
  and represented as managed strings. No NUL terminator is implied.
- String/Bytes equality compares length and content, never pointer identity.
- `TextError` is a fixed prelude enum with `InvalidUtf8`, `InvalidBoundary`
  and `OutOfRange`, in that stable order. The fixed result types are
  `Result<String, TextError>`.
- M3.1 implements the documented text subset: `std.io.print(String)`,
  `std.text.char_count`, `std.text.slice_bytes`, `std.text.from_utf8` and
  `std.text.to_utf8`.
- Half-open slicing rejects negative indexes, reversed ranges and indexes past
  the byte length with `OutOfRange`. A range inside the string but not on UTF-8
  boundaries returns `InvalidBoundary`. `from_utf8` returns `InvalidUtf8` for
  malformed input.
- `std.text.char_count` counts Unicode scalar values. Grapheme clusters,
  normalization and direct indexing remain outside this ticket.

### ABI version

The runtime ABI version advances to `0.3.0`. New stable symbols cover root
push/pop, managed allocation, string/bytes creation, text operations, string
printing, collection and stress control. The compiler/runtime identity remains
part of executable cache keys. No Rust type crosses the boundary.

## Alternatives

- Conservative stack scanning: rejected because it is not the specified
  precision baseline and can retain arbitrary integers.
- Moving/compacting collection: rejected for the first runtime because
  non-moving addresses keep the root and native-handle contract simpler.
- Root every aggregate as one opaque pointer: rejected because stack
  aggregates are not heap objects and their nested fields still need marking.
- Encode descriptor pointers with linker relocations: rejected in favor of one
  relative-offset blob that is deterministic, self-contained and easier to
  validate.
- Use Rust `String`/`Vec` in the ABI: rejected because their layout and panic
  behavior are not a stable Scatto contract.
- Defer nested aggregate roots until arrays exist: rejected because M3.1
  acceptance explicitly includes nested aggregate roots.

## Consequences

The compiler gains a new aggregate type family and a GC-aware calling
environment. Every function with managed storage pays one root-frame push/pop
and descriptor registration; M3.1 deliberately does not optimize root
liveness. Heap objects are not moved, so a live address remains valid until
collection proves it unreachable.

The text subset is intentionally small. M3.2 and ADR 0017 later extend the
same heap and descriptor model to Array/Map objects. Closures, resources,
concurrent GC, weak references and native retained handles remain gated.

## Tests and migration

- Runtime unit tests cover allocation limits, threshold growth, stress mode,
  cycles, nested descriptors, malformed descriptors, root push/pop balance and
  zero-sized text.
- Native ABI tests cover roots across nested calls, early returns, recursion,
  aggregate/enum fields, stress allocation, collection and live-byte
  accounting.
- Text tests cover valid/invalid UTF-8, scalar counts, byte slicing boundaries,
  negative/reversed/out-of-range slices, equality and empty values.
- CLI tests build and run a program that prints managed strings, checks scalar
  counts, slices, content equality and a successful UTF-8 round trip under
  normal and GC-stress execution. Because M3.1 has no source-level constructor
  for arbitrary invalid Bytes, the `InvalidUtf8` result is exercised through
  the runtime ABI test until a later bytes API can create malformed input.
- Malformed descriptors and malformed UTF-8 must fail deterministically without
  an unwind into generated code.
- Existing M0-M2.5 tests, formatter and Clippy remain green.
- No source migration is required.

## Impacted specifications

- `docs/04-runtime-abi.md`: concrete M3.1 layout and symbols.
- `docs/09-stdlib.md`, `docs/17-library-api.md`: implemented text subset.
- `docs/12-roadmap.md`, `docs/19-implementation-plan.md`: M3.1 evidence.
- `docs/00-decisions.md`: provisional D048.
- `STATUS.md`: commands, measured evidence and remaining gaps.
