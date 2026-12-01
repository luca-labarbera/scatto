# Scalar `Array.push` A/B benchmark

This fixture repeatedly appends 4,096 integers to a fresh local array through
one loop site. Build two isolated Release binaries from the same commit, with
`SCATTO_OPT_ARRAY_UNIQUE=0` for the immutable baseline and `=1` for the proof-
gated candidate. Give the builds separate `SCATTO_HOME` directories so cached
artifacts cannot cross-contaminate the comparison.

The paired runner alternates order, checks exact stdout (`4096\n21\n`) on every
warmup and sample, and records raw process wall time, source and binary hashes,
commit labels and host information. It includes process startup in timings.
Run it only after building both executables:

```sh
python3 benches/opt/array_push/run.py \
  --off /path/to/off/dist/program \
  --on /path/to/on/dist/program \
  --off-commit <commit> \
  --on-commit <commit> \
  --output benches/raw/array-push-paired-ab.json
```

No measurements are included until the paired run is performed. This synthetic
workload alone does not establish general Array performance.
