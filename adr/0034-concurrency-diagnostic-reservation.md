# ADR 0034: Concurrency diagnostic reservation

Status: PROVISIONAL. The codes are reserved in the diagnostic registry but the
corresponding source checks are not yet enabled.

Date: 2026-11-28

## Context

The revision-1.0 multicore specification requires distinct diagnostics for
Transfer/Share failures, suspension-ineligible values, parallel callbacks and
unsupported function/closure forms. The existing `E5003` means only "`await`
outside async function"; reusing it for another condition would break the
stable diagnostic contract. `E2021` remains the generic unsatisfied-capability
code and must not acquire several unrelated meanings.

The diagnostic JSON schema is already versioned at schema 1. The existing
`expected` and `actual` fields are sufficient to identify a type or operation;
adding ad-hoc fields before the feature contracts exist would create an
unstable machine interface.

## Decision

Reserve the following codes in the `E8xxx` range:

| Code | Stable condition | Expected repair |
|---|---|---|
| E8001 | value is not transferable to another managed worker | use a transferable value or keep it on the current worker |
| E8002 | value cannot be shared across managed workers | remove the shared capture or use an approved shared value |
| E8003 | non-migratable value is live across a suspension point | shorten the lifetime or use a reviewed suspension-safe adapter |
| E8004 | parallel callback has an invalid effect or shape | use a noncapturing pure callback with the required arity |
| E8005 | function-value or closure form is unsupported at this stage | use a named function or the documented replacement |

Rules:

- `E5003` remains exactly "`await` outside async function".
- `E2021` remains exactly "unsatisfied capability"; Transfer/Share failures
  receive the specific `E8001`/`E8002` code once enabled.
- No code is emitted merely because it is reserved. While the corresponding
  feature is staged off, the parser/checker continues to report `E0003` for the
  unsupported syntax or feature.
- Once a feature is enabled, every reachable failure must use the reserved code
  above rather than a generic fallback.
- The primary span identifies the offending type, capture or callback. Related
  spans may identify the declaration, suspension point or worker boundary.
  `expected` and `actual` may contain canonical type or effect names, but no
  new diagnostic JSON field is introduced by this ADR.

## Alternatives rejected

- Reusing `E2021` for all concurrency failures: loses the repair distinction
  required by agents and automated editors.
- Reusing `E5003`: collides with a shipped semantic contract.
- Adding free-form diagnostic metadata immediately: requires a schema-version
  decision before the feature's actual fields are known.
- Emitting the codes now from staged syntax: falsely advertises unavailable
  behavior and prevents the planned feature gate from remaining honest.

## Consequences

- The diagnostic enum contains stable reserved variants, but the active checker
  does not claim the related features are implemented.
- A future Transfer/Share, suspension, callback or closure ticket must add a
  positive counterpart fixture, a negative fixture with the exact code and
  span, and an interface-hash/diagnostic-ownership test.
- Existing diagnostics, snapshots and schema version 1 remain unchanged.

## Verification

- A registry unit test checks the reserved strings and verifies that `E5003`
  and `E8001` are distinct.
- The current conformance suite must continue to report `E0003` for staged
  syntax while these checks are disabled.
- When a feature is enabled, its fixtures must replace the staged expectation
  with the reserved diagnostic code only after the executable behavior exists.
