# ADR 0068: affine resource liveness at async checkpoints

Status: ACCEPTED by the owner on 2026-11-29: Option 1, static rejection of any
affine resource value live at an eligible checkpoint. Implemented and verified
in commit `96f7d9a`; checker-only, no MIR, lowering or runtime ABI change.
Option 2 remains the documented alternative if a future use case requires
holding an undischarged acquisition across suspension.

Date: 2026-11-29

Runtime ABI: unchanged (`0.20.0`).

## Context

An async function observes cooperative cancellation and internal deadlines at
eligible checkpoints (ADR 0043-0045, 0051-0052). ADR 0054 gives those
checkpoints an ordered cleanup list so a cancellation can close the direct
`using` resources that are live at the checkpoint, in reverse lexical creation
order. A budget `Yield` deliberately does not run cleanup.

Two independent restrictions make the current model sound for `using`
bindings:

- the checker rejects a live `using` resource across `await` with `E4002`
  (`crates/scatto-types/src/checker.rs`, `reject_using_resources_across_await`);
- the MIR lowerer builds the checkpoint cleanup list from
  `active_using_locals()`, which iterates only the `using` scopes
  (`crates/scatto-mir/src/lower.rs`, `lower_while` and
  `active_using_locals`).

ADR 0019 additionally allows *ordinary* resource locals and one resource-bearing
composite at function/local boundaries: `Result<ReadFile, FsError>`. Neither is
tracked by the two mechanisms above. `lower_while` creates a checkpoint for
every `while` header in an async function regardless of whether the body
contains `await`, and cancellation can be observed there.

## Reachable gap

A live ordinary resource value - either the direct `ReadFile` handle or the
acquisition `Result<ReadFile, FsError>` - can be held across an async `while`
header and across `await` in the same function. The checker accepts the
program, the checkpoint cleanup list does not contain the local, and on
cancellation or deadline the frame becomes terminal without closing the
handle.

The runtime releases a `ReadFile` slot only through
`scatto_rt_fs_close_read`; `ReadFileTable` has no other release path
(`crates/scatto-runtime/src/lib.rs`). A cancelled task therefore leaks one
handle slot until process exit, and repeated cancellations can exhaust
`FS_MAX_HANDLES = 4_096`.

Probes run on 2026-11-29 with the workspace `target/debug/scatto` against a
project containing only the function below under `src/main.sctt`. The checker
reports no ownership diagnostic in probes A and B; probe C is the intended
ADR 0054 behavior used as the control.

| Probe | Source under `async fn main` | Checker | Checkpoint cleanup |
|---|---|---|---|
| A | `let file = fs.open("data.txt")?` live across `while` + `await`, closed after the loop | accepted | excludes `file` |
| B | `let pending = fs.open("data.txt")` live across `while` + `await`, matched after the loop | accepted | excludes `pending` |
| C | `using file = fs.open("data.txt")?` live across `while`, borrowed in the body | accepted | contains `file` (closed once) |

Probe A:

```text
async fn main() -> Result<Unit, FsError> effects [FileRead, Task] {
    let file = fs.open("data.txt")?
    let stop = 0
    while stop > 100 {
        let sample = await tick()
        let _ignored = sample
    }
    fs.close_read(file)
    return Ok(())
}
```

Probe B replaces the first statement with `let pending = fs.open("data.txt")`
and the close with an exhaustive `match` that closes the `Ok(file)` payload
after the loop.

## Options

### Option 1 (recommended): reject any live affine resource at an eligible checkpoint

Extend the suspension rule from `using` bindings to every affine resource
value, direct or resource-bearing composite:

- reject at every `await` in an async function, as today for `using`;
- reject at every `while` header inside an async function, because
  `lower_while` creates an eligible checkpoint there even without `await`.

Diagnostic: reuse the existing `E4002` family with the current message shape
(`resource-bearing value \`x\` cannot remain live across \`await\``), and extend
it with a loop-header variant. `E8003` ("non-migratable value is live across a
suspension point", ADR 0034) stays reserved for the future capability-based
rule so the diagnostic set does not fork before `Transfer`/`Share` exists.

Cost: checker-only. No MIR, lowering, ABI or runtime change. The rule tightens
acceptance, so it is a language change and needs this ratification. The
implementation is the smallest of the three options and matches the existing
fail-closed pattern that already rejects aggregates carrying resources
(`E4003`) and resource-bearing task payloads (`E5002`).

### Option 2: implicit close of non-`using` resources at checkpoints

Keep the programs of probes A and B accepted and teach the checkpoint to close
every live affine resource:

- track ordinary resource locals and resource-bearing composites per scope in
  creation order, not only `using` bindings;
- extend `Terminator::Checkpoint` and the MIR verifier with a cleanup entry
  that closes a `Result<ReadFile, FsError>` only when its tag is `Ok`;
- keep exactly-once and `Yield`-preserves-resources semantics;
- amend ADR 0019, which currently states that ordinary resource locals are
  never closed implicitly.

The close can reuse `scatto_rt_fs_close_read`, so no ABI change is strictly
required, but the blast radius covers lowering, verified MIR, codegen, the
descriptor contract and the ownership model. This option is only worth taking
if the owner wants to hold an undischarged acquisition across suspension.

### Option 3: general destructors or resource aggregates

User-defined resource aggregates, destructors or `defer` are rejected for this
round: they need grammar, ordering, native-unwind and cancellation contracts
that do not exist, and no documented program requires them.

## Invariants required by any accepted option

- exactly one close per acquired handle; no path closes twice;
- `Yield` preserves every resource and closes nothing;
- cancellation/deadline cleanup keeps reverse lexical creation order: inner
  scopes before outer scopes, later bindings before earlier bindings;
- `ReadFile` stays a non-managed scalar handle; no GC, root or descriptor
  semantics change;
- a terminal frame is never resumed for ordinary progress;
- the `E5002` ban on resource-bearing async parameters and results stays in
  force. Tasks cannot produce a resource payload today, so no task-result
  cleanup is required; lifting that ban re-opens this ADR.

## Required tests

If Option 1 is ratified (all in `scatto-types`):

- negative: ordinary direct resource live across `await` -> `E4002`;
- negative: `Result<ReadFile, FsError>` live across `await` -> `E4002`;
- negative: ordinary direct resource live at an async `while` header -> `E4002`;
- negative: `Result<ReadFile, FsError>` live at an async `while` header ->
  `E4002`, with the declaration as the related span;
- positive regression: `using` live at an async `while` header stays accepted
  and keeps its ADR 0054 cleanup, including one close on forced cancellation;
- positive regression: a direct resource in a loop inside a non-async function
  stays accepted;
- positive regression: `using` across `await` keeps exactly its current
  diagnostic.

### Implemented slice (Option 1, commit `96f7d9a`)

All touchpoints already exist; no new type, MIR or ABI machinery is needed:

- `ScopeFrame` already separates `ordinary_resources` and `using_resources`,
  and `register_scope_resource(local, using)` keeps them disjoint
  (`crates/scatto-types/src/checker.rs`). Resource-bearing `let`/`match`
  bindings, including `Result<ReadFile, FsError>`, are already registered as
  ordinary resources; `Ty::contains_resource` classifies them
  (`crates/scatto-hir/src/types.rs`).
- Generalize `reject_using_resources_across_await` to iterate
  `using_resources` and `ordinary_resources`. Keep the current message for
  `using`; use the same `E4002` code and "cannot remain live across `await`"
  wording with the declaration as the related span for ordinary resources and
  composites. Call sites stay where the checker already evaluates `await`.
- Add the header rule inside `check_while`: when the enclosing function is
  async, reject live *ordinary* resource locals before checking the body.
  `using` bindings at that point stay accepted because the ADR 0054 cleanup
  closes them; that is probe C. The check sees only enclosing scopes by
  construction, so locals declared inside the body cannot false-positive.
- Updated `adr/0019` (restriction list), `adr/0054` (record extension),
  `docs/05-effects-concurrency.md`, `docs/25-p1-resumable-frame-contract.md`,
  `docs/00-decisions.md` and `docs/implementation/multicore/STATUS.md`.
- Coordination: the lease on `crates/scatto-types/src/checker.rs` was announced
  to the S1/std.http owner before editing; the change is additive and does not
  add types.

If Option 2 is ratified, additionally:

- tag-guarded close of a live `Result` local on cancellation, exactly once;
- reverse-order interleaving of `using` and composite cleanup in one scope;
- verifier rejection of duplicates, uninitialized entries and wrong types;
- `Yield` preserves both direct and composite resources;
- no double close across return-path cleanup and checkpoint cleanup.

## Alternatives rejected

- Keep the status quo: rejected because the gap is reachable on the current
  tree; the ledger note "resolved for the current resource model" only holds
  for `using` bindings.
- Fail-closed codegen trap instead of a typed diagnostic: rejected because a
  previously accepted source would fail at build time with an internal error
  instead of a source-level diagnostic.
- Runtime auto-close at task termination: rejected because the runtime has no
  frame-to-resource map and the explicit-ownership model requires generated
  close sites.

## Consequences of the recommendation

- Programs that hold an undischarged direct resource or acquisition `Result`
  across `await` or across an async loop header are rejected with a clear
  diagnostic; the natural rewrite is `using f = fs.open(...)?` or an earlier
  match/close.
- No existing repository test relies on the rejected pattern: current
  `fs.open` uses in tests either propagate with `?` or match immediately.
- P4 capability derivation (`ReadFile` is neither `Transfer` nor `Share`)
  becomes sound at suspension points instead of relying on a restriction that
  only covers `using` bindings.
- The P1 ledger item "composite resource cleanup" is superseded by this
  narrower and complete statement: resource liveness at checkpoints, direct
  and composite.

## Verification

Implementation commit `96f7d9a`:

- `crates/scatto-types` suite green, including the six new tests: ordinary and
  composite resources rejected across `await` and at an async `while` header;
  `using` at an async `while` header and ordinary resources in a non-async
  loop stay accepted.
- `scatto-mir`, `scatto-conformance` (including the `native_mir` C ABI probes)
  and `scatto-cli` integration suites green.
- `cargo fmt --all -- --check` clean; `clippy -p scatto-types --all-targets`
  with `-D warnings` clean.
- End-to-end probes with the rebuilt CLI: the two programs that showed the gap
  (direct and composite resource across an async `while` + `await`) are now
  rejected with `E4002` at both the loop header and the `await`; the `using`
  control program still checks clean.
- One full-workspace `--all-targets` attempt hit a transient `E0460` artifact
  mismatch caused by a concurrent cargo build in the shared target directory;
  the affected `native_mir` suite passed on isolated re-run.

## Impacted specifications

- `docs/00-decisions.md` (new row or amendment of D011/D051/D085-D088)
- `adr/0019-m3.4-affine-resources-and-cleanup.md` (restriction amendment)
- `adr/0054-p1-cancellation-affine-cleanup.md` (record extension)
- `docs/05-effects-concurrency.md`, `docs/25-p1-resumable-frame-contract.md`
- `docs/19-implementation-plan.md`, `docs/implementation/multicore/STATUS.md`

## Evidence commands

```sh
./target/debug/scatto new probe
./target/debug/scatto check        # one probe source at a time
```

Code references used above:

```sh
rg -n "fn lower_while|fn active_using_locals" crates/scatto-mir/src/lower.rs
rg -n "fn reject_resources_across_await|fn reject_ordinary_resources_at_async_loop_header" crates/scatto-types/src/checker.rs
rg -n "struct ReadFileTable|fn close" crates/scatto-runtime/src/lib.rs
```
