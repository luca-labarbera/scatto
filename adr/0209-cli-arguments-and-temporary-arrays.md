# ADR 0209 · CLI arguments and temporary string arrays

Status: accepted under D245.

## Context

The HTTP recipe exposed a code generation error when `array.get` consumed
`env.args()` directly. The checker accepted the expression, but the
native backend needed an array layout to generate a managed root descriptor.
The layout collector could miss this type when it occurred only as an
instruction result.

## Decision

Collect the `Array<String>` layout for the MIR instructions that read command
line arguments, response header values and stream header values. Preserve
the stream resource layout. This lets users compose the calls without a
local variable whose only purpose is to make the array type visible.

Bundle [cli/arguments](../examples/extensions/cli-arguments/src/main.sctt)
under the existing [recipe contract](0183-mcp-verified-recipes.md).
The example requests arguments in its manifest and uses the existing
`env` grant. It prints the first argument and defaults to `world` only
when the argument is absent.

Each recipe has a curated Italian search alias. Its terms receive the
same weight as title terms under ADR 0204. This lets a query such as
`come leggo gli argomenti da riga di comando?` find the recipe before
generic command metadata. The published titles remain in English.

## Alternatives and consequences

Adding a local binding to each example would leave the same expression
broken in user programs. Collecting the result layout at the instruction
keeps the existing language, permission and runtime ABI contracts.
Existing projects need no migration.

## Verification

The MIR regression uses the bundled source. The catalog replay checks
Unicode, omitted and explicitly empty arguments. The native HTTP tests
consume both header arrays directly and check the returned values.
