# O4 report: bounded direct-call inlining

Status: integrated in `main` for the reviewed scalar subset on 2026-12-01.
The broader MIR optimizer work in OPT-12 remains open.

## Change

New pass `crates/scatto-mir/src/inline.rs` (`inline_program`) removes eligible
`Inst::Call` sites before Cranelift lowering. It runs only for
`CodegenProfile::Release`, inside
`crates/scatto-cranelift/src/backend.rs::emit_program_object_with_profile`,
after MIR verification of the baseline and before verification of the
optimized program.

The pass is a MIR-to-MIR transform; it does not change the MIR schema,
verifier, public ABI, root descriptors, async frames or cache schema.

### Eligible callees

- same module, synchronous, no async frame;
- parameters, locals and return type all scalar (`Unit`, `Bool`, integer,
  float);
- body limited to `Const`, `LoadLocal`, `StoreLocal`, `Unary`, `Binary`
  (checked arithmetic is preserved by the existing lowering);
- at least one `Return` and at most 32 instructions;
- no `Call`, `TaskCreate`/`TaskAwait`, aggregate, string, array, map, I/O,
  JSON, random or test operations;
- no `using` local.

Callees with a call are therefore excluded by construction, which makes
inlining non-recursive and depth-1 without a call-graph fixed point.

### Call-site mechanics

MIR values are block-local (no phi nodes), so a call that is not the last
instruction of its block splits the block:

- arguments (already evaluated values) are stored into fresh scalar locals for
  the callee parameters;
- values defined before the call and used by the copied tail are stored into
  fresh scalar locals and reloaded in the continuation block;
- each callee block is cloned with fresh block, value and local ids;
  parameters map to the argument locals, other locals are cloned;
- `Return` becomes a store into a fresh result local (when the result is used)
  plus `Goto(continuation)`;
- the caller tail and terminator are remapped onto continuation values;
- `Trap` terminators and all checked arithmetic are cloned verbatim, so trap
  codes and their order relative to the tail are preserved.

Only the last call in a block is considered per step, so the copied tail never
contains another call; earlier calls in the same block are handled by repeating
the pass on the same block.

### Why this preserves runtime contracts

- Scalars never participate in GC rooting.
- A value live across the cut is inlined only if it is scalar; a managed or
  aggregate spill would add a GC root slot, which is M/P-owned, so those call
  sites are skipped (`skipped_shape`).
- The backend emits no poll at a plain `Inst::Call`, so removing the call
  removes no cancellation opportunity.
- Left-to-right argument evaluation already happened at MIR level; the pass
  copies values, it does not reorder or duplicate effects.
- The Debug profile never runs the pass, so a checked reference binary is
  always available for differential tests.

### Budgets and deterministic order

- `DEFAULT_MAX_CALLEE_INSTRUCTIONS = 32`;
- `DEFAULT_MAX_ADDED_PER_CALLER = 128`;
- at most 64 inlined sites per caller;
- callers in function-id order, blocks in cycle-first then id order, callee
  blocks in body order; no hash-map iteration order or wall-clock input.
- work is bounded to call blocks: functions with no eligible call return after
  one linear scan, and cycle detection starts only from blocks that contain one.
- The cycle-first heuristic runs only when a caller has at most 64 candidate
  call blocks and at most 2,048 CFG blocks. Larger callers retain deterministic
  block order, avoiding repeated reachability traversals over large graphs.

## Machine and method

- Apple M4 Pro, macOS 27.3, arm64;
- rustc 1.97.1 (Homebrew);
- Cranelift 0.138.0 (locked);
- base commit `6c065a6` plus this patch.

A/B binaries were built once per configuration with separate `SCATTO_HOME`
cache roots and `SCATTO_OPT_INLINE=0` (off) / unset (on), then executed
interleaved: 31 rounds, alternating off/on, 3 process executions per sample,
median reported in ms per run. Raw samples: `benches/raw/o4-ab.tsv`.

macOS `ld` assigns a random `LC_UUID` per link, so binary hashes differ between
identical builds; size comparisons use `stat -f%z`, not hashes.

## Runtime result

Current-main integration check on the temporary `o4_scalar_bench` project
(`transform(Int) = Int * 3 + 1`, called 30 million times) used separate
`SCATTO_HOME` cache roots, 31 alternating single-process pairs and the same
expected stdout. All 31 pairs matched `1350000075000000`. Median process time
was 45.303 ms with inlining disabled and 40.634 ms enabled (1.115x). The
release object contained both local Scatto functions with the switch off and
only the caller with it on, confirming the test exercised the pass. A 30
million-call GCD variant was slightly slower with inlining enabled (median
0.683 ms vs 0.670 ms), so that result is recorded as a workload-specific
neutral/regression and no general speedup is claimed. These temporary A/B
source files were outside the repository and are not part of the raw report.

| Workload | off | on | speedup |
|---|---:|---:|---:|
| Collatz | 195 ms | 196 ms | 0.995x |
| Fibonacci | 46 ms | 46 ms | 1.000x |
| Modpow | 32 ms | 32 ms | 1.000x |
| Digit squares | 51 ms | 47 ms | 1.085x |
| GCD sum | 19 ms | 18 ms | 1.056x |
| Mandelbrot | 9 ms | 9 ms | 1.000x |
| Startup | 2 ms | 2 ms | 1.000x |

Geometric mean over the six compute cases: **about 1.02x**.

Inlined call sites in the release binaries (`nm`, `otool`):

| Workload | inlined | note |
|---|---|---|
| Collatz | `collatz_steps` | call removed, runtime neutral |
| Digit squares | `digit_square_sum` into `reaches_89` | nested caller stays out of line |
| GCD sum | `gcd` | largest win |
| Fibonacci | none | recursive, correctly rejected |
| Modpow | none | `pow_mod` is about 40 MIR operations |
| Mandelbrot | none | `is_inside` is about 48 MIR operations |

The gain is concentrated where a tiny scalar body is called from a hot loop
(`gcd`, `digit_square_sum`). Inlining a callee whose body dominates its own
call overhead (`collatz_steps`) is neutral, as expected.

## Compile time and size

Cold build, fresh `SCATTO_HOME`, median of 5:

| Workload | off | on |
|---|---:|---:|
| Digit squares | 57 ms | 60 ms |
| GCD sum | 59 ms | 58 ms |

Executable size is unchanged within 32 bytes: the linker dead-strips the
callee once the only call is gone (`gcd_sum` 431584 to 431552 bytes;
`collatz` 431584 to 431552 bytes; all other cases identical).

## Rejected experiment: callee budget 48

Raising `DEFAULT_MAX_CALLEE_INSTRUCTIONS` to 48 additionally inlined `pow_mod`
(about 40 operations). Interleaved A/B (15 samples, 5 executions each) was
31 ms vs 31 ms: no measurable runtime gain. It also pulls a body past the
32-operation budget proposed in `docs/extensions/43` without evidence, so the
default stays at 32. `is_inside` (about 48 operations) still stayed out of line
even at 48.

## Tests

New differential conformance test
`crates/scatto-conformance/tests/native_inline.rs` compiles each case through
the Debug (reference) and Release (inlining) profiles, links both against the
same runtime and compares exit code, stderr and stdout:

- loop call with values spilled across the cut;
- multiple returns and a call result used by a branch;
- callee with its own loop and remainder;
- callee division-by-zero trap;
- callee integer-overflow trap;
- recursive callee stays out of line;
- callee containing a call stays out of line;
- float callee;
- bool callee plus console output;
- two calls in one basic block.

New `scatto-mir` unit fixtures:

- small scalar callee is inlined and the result verifies;
- two runs of the pass produce identical MIR;
- callee over budget is rejected;
- callee that calls is rejected;
- managed value live across the cut is rejected (no new GC root slot);
- large call-block sets skip the reachability heuristic.

The original 2026-11-28 checkpoint recorded these workspace commands:

```sh
SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache \
  ./scripts/cargo fmt --all -- --check
SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache \
  ./scripts/cargo clippy --workspace --all-targets -- -D warnings
SCATTO_CACHE_ROOT=/Volumes/SSD/Codex/scatto/scatto-spec/.cache \
  ./scripts/cargo test --workspace --locked
```

The integration candidate passed format, workspace Clippy, MIR unit tests,
the native differential test and the Release cache separation regression on
macOS arm64 with Rust 1.97.1.

## Known limits and follow-ups

- Only direct, same-module, call-free, scalar callees are inlined; nested and
  medium-sized bodies stay out of line.
- No whole-module instruction-growth cap is enforced, only per-caller budget
  and per-callee size. On these microbenchmarks any module-level 15% threshold
  would reject the profitable `gcd` case, so the accepted gate is callee size
  plus per-caller growth; this is recorded as a deviation from the proposed
  experiment budget.
- `SCATTO_OPT_INLINE` and `SCATTO_OPT_MAP_UNIQUE` are internal experiment
  switches. Their effective Release values are now part of the build cache
  key, so toggling either switch cannot reuse an executable built with the
  opposite setting.
- Unreferenced callees are left in the object; the system linker currently
  dead-strips them here, but a compiler-side unused-function sweep is future
  work and would need external-export review.
- O3 (Scatto-level constant propagation/DCE) was not implemented: Cranelift's
  `opt_level=speed` pipeline already folds constants, simplifies branches and
  removes dead pure operations for the same IR. A Scatto-level copy would add
  compile time without evidence of a downstream gap. O3 remains open pending a
  specific opportunity Cranelift cannot express.
