# ADR 0093 — BE-03 Array iteration

Status: accepted by owner on 2026-12-01. Implementation status is a tested
first tranche of BE-03. It does not complete the entire BE-03 ticket.

## Context

Scatto has immutable persistent `Array<T>` values and native `len`/`get`
operations, but no source-level iteration. The BE-03 track proposes Array,
Map and integer-range iteration as one ticket, while `std.map` has no public
entry enumeration API. The owner authorized landing a bounded Array-only
tranche under D131.

## Decision

Enable `for name in expression { statements }` when `expression` has type
`Array<T>`. Evaluate the expression exactly once and keep its Array value alive
through the loop. Iterate indices from zero up to the captured length in
increasing order. Bind each element immutably in a scope local to the loop
body. A rebind of another `let mut` that held the original Array does not
change the active snapshot. `break`, `continue`, `return`, async checkpoints
and affine cleanup follow the existing loop CFG and cleanup rules.

Reject non-Array values with `E2001` at the iterable. Reject arrays whose
element contains a resource with `E4003`, or a Task with `E5002`, because the
loop copies each yielded value into its binding. The compiler lowers the loop
using `std.array.len` and `std.array.get`, with a rooted `Option<T>` temporary.
No runtime ABI or public collection function is added.

Map iteration, integer ranges and the proposed `array.is_empty`, `slice`,
`concat`, `reverse`, `contains` and Map enumeration/mutation functions remain
staged for later BE-03 tranches.

## Alternatives

- Materialize a second array of elements: rejected because it adds allocation
  and is unnecessary for immutable containers.
- Add runtime iterator state: rejected because the existing indexed API fully
  expresses this contract.
- Accept Map or ranges now: rejected because Map iteration lacks a public
  ordered entries contract and integer-range overflow rules require additional
  decisions.

## Consequences

The loop performs one `len`, one `get` per visited item and no collection
buffer duplication. Managed elements retain normal precise roots. Async loops
use the existing cooperative checkpoint. Integer index increment occurs only
after a body path that can continue, so `break`/`return`-only bodies do not
create unreachable MIR blocks.

## Tests

Parser, HIR, type and native tests cover syntax acceptance, Array element
binding, immutable binding, rejected non-Array input, array order, empty
arrays, rebind snapshot behavior, `break`, `continue`, async `await` plus
`continue`, and verified native execution.

## Migration and impacted specifications

No source migration is required. `docs/01-language.md`, `02-types-and-checks.md`,
`09-stdlib.md`, `16-grammar.md`, and `17-library-api.md` describe the enabled
subset. Map/range iteration remains staged and BE-03 stays open until its
remaining acceptance criteria pass.
