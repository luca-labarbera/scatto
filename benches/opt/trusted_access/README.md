# Trusted container read A/B

Release enables trusted Array reads by default. Set
SCATTO_OPT_TRUSTED_ACCESS=0 to disable trusted Array and Map reads; set
SCATTO_OPT_TRUSTED_MAP_ACCESS=1 to opt scalar Map reads in. The Map opt-in
requires the master switch and keeps String/Bytes keys on the checked helper.
Both switches are included in the executable cache identity. Runtime samples
execute copied binaries after all variants are built; process startup is
included.

Build the current compiler/runtime on SSD, then run the paired benchmark:

    ./scripts/cargo build --locked --offline --release -p scatto-cli -p scatto-runtime
    python3 benches/opt/trusted_access/run.py --rounds 21 --executions 3 --warmups 3

The paired variants are `off`, `array-only` (the default), and `array+map`.
Each trusted variant is compared against `off`; variant order rotates each
round to reduce ordering effects.

The harness uses the existing map_events and sort_workload programs plus
read-dominated scalar-map workloads for one repeatedly-read map and a rotating
set of sixteen maps. It checks expected output before and during timing,
alternates variant order, and records raw per-round samples plus five
RSS/instruction samples per case. Executable hashes are recorded for
provenance; Cranelift tests verify the exact trusted-import selection because
macOS assigns linked executables fresh UUIDs. These workloads are evidence for
this helper only, not a general language-speed claim.

The output defaults to
benches/raw/trusted-access-three-way-paired-ab-2026-12-02.json.
