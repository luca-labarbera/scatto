# ADR 0014: benchmark harness and extension integration gates

Status: PROVISIONAL. Owner review is required before benchmark regression
gates or extension commands become stable.

## Context

The owner added the additive extension specification under
`docs/extensions/AGENTS-ADDENDUM.md`, `docs/extensions/README-ADDENDUM.md` and `docs/extensions/`. It requires
an immediate, honest M2.5 baseline before later compiler milestones. The base
repository already owns `benches/`, uses `scatto-build` as the production build
pipeline, and exposes no benchmark command. Creating a parallel `bench/`
directory, private compiler path or claim of sandbox/release support would
conflict with the existing architecture and the addendum's own rules.

W0-W3 exercise features already implemented through M2.4. B0/B1 therefore do
not justify new language syntax or runtime dependencies. Full W2 incremental
numbers remain unavailable because HIR and checking are package-wide.

## Decision

### Integration boundary

- Additive extension documents remain alongside the original specifications.
  They do not override `AGENTS.md`, the grammar or the decision register.
- B0/B1 are part of M2.5. Extension tickets X0.1 and X0.2 remain the next
  small extension slices; later X tickets retain the dependency gates in
  `docs/extensions/25-roadmap-integration.md`.
- No `scatto bench` user command is created in this slice. The stable
  `scatto check`, `build` and `run` commands remain the end-to-end interface.

### Harness location and boundary

The development harness is a separate workspace crate at
`benches/scatto-bench`. It is not linked into the installed compiler and adds
no runtime dependency to generated programs. It generates deterministic
temporary projects and invokes:

- the release `scatto` executable for process-level wall time, output,
  exit-code and RSS measurements;
- `scatto-build` for phase timings from the same check, cache, MIR, codegen,
  link and publication stages used by the CLI.

`BuildOutput` gains a `BuildTimings` value containing monotonic durations and
cache-hit state. This is diagnostic data from the existing pipeline, not an
alternate compiler or a benchmark-only success path. Instrumentation always
measures real work and never changes generated artifacts.

All benchmark projects use an isolated `SCATTO_HOME`, temporary project root
and cleared ambient environment. Cold samples remove project artifacts and the
executable cache before each run. Warm samples retain the relevant state.
Unsupported cases are reported with a reason; missing metrics are `null`.

### Initial B0/B1 workloads

- W0: scalar Console hello, native build and execution.
- W1: generated dependency-free modules at 1k, 10k and 100k source lines.
- W2: 100-module DAG, warm no-op and leaf edit; interface rewrites are labelled
  full-package rebuilds rather than partial checking.
- W3: 50 generic declarations with controlled Int instantiations, plus an
  adversarial generic budget case expected to report `E2020`.
- B1 phase records: startup, check including interfaces, cache lookup, MIR,
  codegen, object write, link, cache publication, total build, executable size
  and cache bytes. RSS is process-tree peak when the platform tool reports it;
  otherwise it is `null`.
- W0 compares equivalent Go and Rust hello programs when their toolchains are
  installed. Compiler workloads do not invent cross-language equivalence where
  source checks or runtime features differ.

The report follows
`schemas/extensions/benchmark-report.schema.json`. Raw report data is written
to `benches/raw/`; reviewed baselines live under
`benches/baselines/<target>/<profile>/`. The harness supports quick iteration
and full sampling, deterministic nearest-rank percentiles and baseline
comparison. Regression gates remain advisory until a stable dedicated runner
and a subsequent ADR define thresholds.

### Extension sequencing

| Slice | Dependency | Decision |
|---|---|---|
| B0/B1 | M2.4 | Implement now with real W0-W3 evidence. |
| M2.5 numeric helpers | B0/B1 harness | Follow the documented `std.num` signatures and ADR-covered lowering. |
| X0.1 doctor | M2.5-M3 | Read-only checks from actual local state. |
| X0.2 command schema/search | M2.5-M3 | Command registry source, no model and no execution. |
| X1-X5 | Named base milestones | Deferred until their documented dependencies exist. |

## Alternatives

- Create the addendum's proposed `bench/` tree: rejected because `benches/`
  already exists and splitting the harness would duplicate ownership.
- Add a public `scatto bench` command immediately: rejected because command
  schemas, sandbox policy and regression thresholds are not stable.
- Time only compiler library calls: rejected because startup, process launch
  and RSS are central product claims and must include the real executable.
- Fill missing RSS or unsupported cases with zero: rejected because it would
  fabricate evidence.

## Consequences

The compiler gains small timing instrumentation in `scatto-build`; normal
compilation behavior is unchanged. Benchmark reports can distinguish cold,
warm-cache and edit conditions and expose the current whole-package
invalidation limit. The result is a baseline, not a claim that the proposed
performance budgets pass.

Extension documentation is visible in the repository without being advertised
as implemented. Later extension tickets must still add their own ADRs where
they introduce protocol, sandbox, bridge or package contracts.

## Tests and migration

- Unit tests cover deterministic source generation, percentile arithmetic,
  cache isolation, report serialization and comparison direction.
- Integration tests prove a generated project checks, builds and runs, and
  that a missing tool records `null`/`unsupported` rather than a fabricated
  value.
- Existing M0-M2.4 tests, formatter and Clippy must remain green.
- No source migration is required.

## Impacted specifications

- `docs/11-testing-benchmarks.md`: concrete M2.5 harness and report boundary.
- `docs/12-roadmap.md`: B0/B1 and X-ticket ledger.
- `docs/19-implementation-plan.md`: M2.5 execution order and dependencies.
- `docs/00-decisions.md`: provisional D046.
- `README.md`, `AGENTS.md`: additive document pointers.
- `STATUS.md`: measured evidence and remaining gaps.
