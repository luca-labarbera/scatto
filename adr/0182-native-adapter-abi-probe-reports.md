# ADR 0182: Bind native ABI probe reports to adapter packages

Status: implemented for the optional X3.9 report in schema v1.

## Context

An object archive provides a target and exported symbol names, while the
adapter manifest also declares signatures. The native fixtures test
signatures and layouts against a linked consumer. A publisher needs to
associate a probe run with the exact manifest and archive that it tested.

## Decision

A C ABI manifest may declare an `abi_probe` path relative to the package
root. The report follows the [v1 probe report schema](../schemas/extensions/native-adapter-abi-probe.schema.json).
It is a regular JSON file up to 4,096 bytes. It records the target, bridge ABI,
SHA-256 of the exact manifest file, SHA-256 of the exact static archive and
SHA-256 of the linked probe executable. The publisher prepares the manifest
with its report path before hashing it. The publisher records the report
after running the linked probe successfully.

The offline validator checks package containment, rejects symlink components,
and matches the target, bridge ABI and hashes to the manifest and validated
archive. It checks the spelling of the probe hash. The existing validator
is used by adapter validation, pinning and locked builds.

## Alternatives and consequences

Putting the report's digest in the manifest would make it circular to hash the
complete manifest in the report. The package archive digest covers both files.
A build can consume a declared report using only file reads, hashing and the
usual offline artifact checks. Probe execution belongs to the publisher's
test environment. The report associates bytes with the publisher's evidence.
It supplies no independent proof of a probe run or trust in the publisher.
Toolchain release integration and distribution tests remain separate gates.

## Verification

The native suite compiles and runs the C, Rust and C++ fixtures before
writing each report. It checks stale signature metadata, a mismatched archive
hash, an invalid probe hash, a mismatched target or bridge ABI, unsupported
schema and fields, and missing, oversized or symlinked reports.

## Migration and specifications

Existing manifest v1 files can omit the field. Producers using the optional
field need a validator that supports it. The lockfile and runtime ABI retain
their existing layouts. This extends [ADR 0134](0134-native-and-process-library-bridges.md)
and the [X3.9 native adapter ticket](../docs/implementation/09-native-ecosystem-ticket-plan.md#x39-native-c-abi-probes).
