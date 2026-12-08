# Compare Scatto check reports

`run` compares two schema-v1 reports from `scatto check --json`. Capture both
reports from the same project with the compiler versions under comparison.
A check that finds diagnostics exits 1 but still writes a report.

```sh
# Run from this tool's directory.
mkdir -p .scatto/reports
(cd /path/to/project && /path/to/baseline/scatto check --json) > .scatto/reports/baseline.json
(cd /path/to/project && /path/to/candidate/scatto check --json) > .scatto/reports/candidate.json
./run .scatto/reports/baseline.json .scatto/reports/candidate.json
```

The tool reads reports from `.scatto/reports/`. Use Scatto 0.3.0 or later
to run it. Set `SCATTO_BIN` to an absolute compiler path to override `scatto`
on your PATH.

The JSON result contains `before_success`, `after_success`, `added` and
`removed`. Entries group identical diagnostics by code, severity, message
and primary span (path and byte offsets). Each entry includes the difference
in its occurrence count. Comparison ignores revision, diagnostic order,
and optional diagnostic details such as suggested fixes. The exit code is
`0` for equivalent reports, `1` for a difference, `2` for invalid input, or
`70` for a tool failure.

Run `python3 test_cli.py` from this directory to verify the utility with
compiler-generated reports and malformed inputs.
