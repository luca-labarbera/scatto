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

On macOS arm64, a paired 21-sample run from compiler commit `f375179` measured
6.564 ms for immutable push and 2.515 ms with the proof-gated path, a paired
median speedup of 2.684x. The timing includes process startup and covers this
4096-append scalar loop only; it is not a general Array performance claim.
Raw samples are in
[`benches/raw/array-push-paired-ab-2026-12-01.json`](../../raw/array-push-paired-ab-2026-12-01.json).
