#!/usr/bin/env python3
"""Run the supported scale, payload, keep-alive, and fault benchmark matrix."""

from __future__ import annotations

import datetime as dt
import json
import os
import subprocess
import sys
import time
from pathlib import Path


BASE = Path(__file__).resolve().parent
ROOT = BASE.parents[1]
RUNNER = BASE / "run.py"
SCATTO = Path(os.environ.get("SCATTO_BIN", ROOT / "target/d166-workspace/release/scatto"))
RAW = ROOT / "benches/raw"


def main() -> int:
    date = dt.datetime.now(dt.timezone.utc).date().isoformat()
    tag = f"{date}-batch16-matrix-{dt.datetime.now(dt.timezone.utc).strftime('%H%M%S')}"
    build_dir = BASE / f".build-matrix-{date}-{os.getpid()}"
    if build_dir.exists():
        raise SystemExit(f"refusing to reuse existing build directory: {build_dir}")

    cases: list[tuple[str, list[str]]] = [
        ("scale-128-close", ["--pages", "128", "--warmups", "2", "--rounds", "9", "--http-profile", "close"]),
        ("scale-128-keep-alive", ["--pages", "128", "--warmups", "2", "--rounds", "9", "--http-profile", "keep-alive"]),
        ("scale-1000-close", ["--pages", "1000", "--warmups", "1", "--rounds", "3", "--http-profile", "close"]),
        ("scale-10000-close", ["--pages", "10000", "--warmups", "0", "--rounds", "1", "--http-profile", "close"]),
        ("payload-64-close", ["--pages", "128", "--padding-bytes", "64", "--warmups", "1", "--rounds", "3", "--http-profile", "close"]),
        ("payload-4096-close", ["--pages", "128", "--padding-bytes", "4096", "--warmups", "1", "--rounds", "3", "--http-profile", "close"]),
        ("payload-1048000-close", ["--pages", "128", "--padding-bytes", "1048000", "--warmups", "0", "--rounds", "1", "--http-profile", "close"]),
        ("failure-http-429", ["--pages", "8", "--warmups", "0", "--rounds", "1", "--failure-mode", "http-429"]),
        ("failure-http-503", ["--pages", "8", "--warmups", "0", "--rounds", "1", "--failure-mode", "http-503"]),
        ("failure-malformed-json", ["--pages", "8", "--warmups", "0", "--rounds", "1", "--failure-mode", "malformed-json"]),
        ("failure-request-timeout", ["--pages", "8", "--warmups", "0", "--rounds", "1", "--failure-mode", "timeout"]),
    ]

    unsupported = {
        "branching-crawl": {
            "status": "unsupported",
            "reason": "std.json exposes object fields and scalar conversion but no Value array traversal; implementing multiple next links would require a language or stdlib feature first.",
        },
        "concurrent-frontier-2-4-8": {
            "status": "unsupported",
            "reason": "Scatto production tasks remain N=1 and the crawler's link chain is sequential. The current checked workload has no dynamic bounded frontier API, so cross-language concurrency scaling cannot be matched faithfully.",
        },
        "explicit-task-cancellation": {
            "status": "unsupported",
            "reason": "The failure suite tests request timeouts and verifies SQLite checkpoints; it does not claim that a socket timeout is equivalent to cancelling the parent Scatto task.",
        },
    }

    summary: dict[str, object] = {
        "schema": "scatto.crawl-sqlite-matrix.v1",
        "created_at": dt.datetime.now(dt.timezone.utc).isoformat(),
        "host": {"platform": sys.platform, "machine": os.uname().machine},
        "build_dir": str(build_dir.relative_to(ROOT)),
        "cases": [],
        "unsupported": unsupported,
        "notes": [
            "Scale-128-close is also the zero-padding payload case.",
            "Failure modes are expected failures at the midpoint page; each runner verifies the exact committed prefix by row count and ID checksum.",
            "Request timeout is not reported as explicit parent-task cancellation.",
            "The keep-alive report includes observed TCP connection counts; if Scatto opens one connection per stream, that case is not an equivalent pooling result.",
        ],
    }
    RAW.mkdir(parents=True, exist_ok=True)
    try:
        for index, (name, options) in enumerate(cases, start=1):
            output = RAW / f"crawl-sqlite-{tag}-{name}.json"
            command = [
                sys.executable,
                RUNNER,
                "--scatto",
                SCATTO,
                "--build-dir",
                build_dir,
                "--keep-build",
                "--output",
                output,
                *options,
            ]
            print(f"[{index}/{len(cases)}] {name}", flush=True)
            started = time.monotonic()
            result = subprocess.run(command, cwd=ROOT, text=True, capture_output=True, check=False)
            entry = {
                "name": name,
                "command": [str(value) for value in command],
                "output": str(output.relative_to(ROOT)),
                "exit_code": result.returncode,
                "elapsed_seconds": round(time.monotonic() - started, 3),
                "stdout": result.stdout.strip(),
                "stderr_tail": result.stderr[-3000:],
                "status": "ok" if result.returncode == 0 else "failed",
            }
            summary["cases"].append(entry)  # type: ignore[union-attr]
            summary_path = RAW / f"crawl-sqlite-{tag}-summary.json"
            summary_path.write_text(json.dumps(summary, indent=2, sort_keys=True) + "\n")
            if result.returncode:
                print(result.stderr[-3000:], file=sys.stderr, flush=True)
                print(f"Stopped at failed case {name}; summary saved to {summary_path}", flush=True)
                return result.returncode
            print(result.stdout.strip(), flush=True)

        summary_path = RAW / f"crawl-sqlite-{tag}-summary.json"
        summary_path.write_text(json.dumps(summary, indent=2, sort_keys=True) + "\n")
        print(f"Matrix summary: {summary_path}", flush=True)
        return 0
    finally:
        import shutil

        shutil.rmtree(build_dir, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
