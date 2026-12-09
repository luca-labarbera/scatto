# ADR 0195 · Run approved native ABI probes

Status: implemented stage of X3.11.

## Context

ADR 0194 generates a C facade and signature assertions from a reviewed
header and policy. ADR 0187 records a publisher's ABI probe evidence.
Developers need a way to run their linked probe as part of the same
verification workflow and see whether the native checks passed.

## Decision

Keep the ordinary `bind verify --generated` file comparison. Opt in to a
native run with `--manifest FILE --probe EXECUTABLE --approve-execution`.
The manifest is under the generated package directory. The developer
supplies a reviewed standalone host executable, linked to the reviewed
static archive, with exit zero for successful layout and call checks.

```sh
scatto bind verify --plan plan.json --header api.h --policy bridge.toml \
  --generated bundle --manifest adapter.json --probe ./probe \
  --probe-sha256 "$PROBE_SHA256" --approve-execution --json
```

Rebuild and compare the bundle before native verification. Require the
planned host target and validate the adapter manifest, its archive and
any declared ABI report. Match the manifest's planned fields and symbols
against the regenerated draft. With a valid ABI report, use its executable
digest. When the manifest has no report, require `--probe-sha256` to pin
the first run. If both pins are given, require agreement.

Read the executable once as a bounded regular file, check its SHA-256
and native executable format, and stage those bytes in a private scratch
directory. Linux position-independent executables must carry the ELF PIE
flag and an entry point in a file-backed executable segment. Compile the
regenerated C signature assertions in syntax-only
mode, then run the staged executable directly. The process uses an empty
environment, a private working directory and null standard streams.
Both steps have a five-second deadline. A nonzero probe exit fails
verification and is reported as a diagnostic.

On success, `--json` adds a `native_probe` object with the v1 ABI report
fields for the exact manifest, archive and executable. File-only output
keeps its existing shape. The command removes its scratch directory and
leaves the package and report files untouched.

## Alternatives

Running a path from the saved plan would let edits to metadata select an
executable. The operator instead supplies the probe and approves that
execution separately. The artifact and executable digests let the operator
review the precise inputs before starting the process.

## Consequences

Clang checks the selected C signatures. The approved executable performs
the library-specific native layout and call checks with the caller's OS
permissions. Only one host executable is approved per invocation.

## Tests and migration

The CLI fixture builds a C facade and probe, checks size, alignment and
field offsets, and exercises the scalar calls. It checks refusal without
approval or a digest, a changed signature in the manifest, a digest
mismatch, a non-native executable, and a probe that reports a reordered
layout. It also checks replay with a publisher report and scratch cleanup.
The existing C, C++ and Rust ABI fixtures exercise native signatures and
aggregate layouts independently.
The Linux executable fixture distinguishes a compiler-linked PIE from a
shared library with an explicit entry point.

See the [binding CLI](../docs/extensions/21-bind-native.md#cli) and
[ABI report schema](../schemas/extensions/native-adapter-abi-probe.schema.json).
