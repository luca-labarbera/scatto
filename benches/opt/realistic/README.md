# Realistic cross-language workloads

This suite runs five small workloads in Scatto, Rust, and Go: JSON reporting,
text reporting, map events, sorting, and statistics. The runner first checks
each executable against the same exact stdout oracle; a mismatch stops the
measurement.

From the repository root, run:

```sh
python3 benches/opt/realistic/run.py
```

By default the runner builds release executables, performs 3 warmups, then
collects 21 rounds with 3 executions per sample. It rotates workload and
language order between rounds and reports medians. Five separate resource
samples collect peak RSS; macOS also reports retired instructions. Linux RSS
is converted from KiB to bytes, so `peak_rss_bytes` and
`median_peak_rss_bytes` have the same meaning on both hosts. Use `--skip-build`
to measure existing executables, or `--help` to see sampling and output options.

The default raw JSON report is written to
`benches/raw/realistic-cross-language.json`. Keep the raw report with any
published comparison. Results describe these workloads on the recorded host,
toolchain, and build state; they are not general language rankings.
