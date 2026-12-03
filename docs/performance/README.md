# Performance evidence

Numbers in this directory and `benches/raw/` are workload- and host-specific.
Read the benchmark guide and the method beside each raw report before drawing
comparisons. Historical reports are not current performance guarantees.

- [Benchmark guide](../11-testing-benchmarks.md).
- [SQLite crawler benchmark](../../benches/crawl-sqlite/README.md) with the 2026-12-03 batch-16 captures.
- [Performance engineering track](engineering-track.md) — historical decisions and gates.
- [Optimization reports](#optimization-reports).

## Optimization reports

- [Mimalloc](OPTIMIZATION-REPORT-MIMALLOC.md)
- [O4 bounded inlining](OPTIMIZATION-REPORT-O4.md)
- [O9 JSON escaping](OPTIMIZATION-REPORT-O9-JSON-ESCAPING.md)
