#!/usr/bin/env python3
"""Paired A/B for one internal Scatto codegen/lowering switch."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import random
import shutil
import statistics
import subprocess
import time
from pathlib import Path


BASE = Path(__file__).resolve().parent
ROOT = BASE.parents[2]
DEFAULT_SCATTO = ROOT / "target/release/scatto"
FIXED_SWITCHES = {
    "SCATTO_OPT_INLINE": "1",
    "SCATTO_OPT_MAP_UNIQUE": "1",
    "SCATTO_OPT_ARRAY_UNIQUE": "1",
    "SCATTO_OPT_RANGE": "1",
    "SCATTO_OPT_TRUSTED_ACCESS": "1",
    "SCATTO_OPT_TRUSTED_MAP_ACCESS": "0",
    "SCATTO_OPT_LOCAL_SSA": "1",
    "SCATTO_OPT_CONDITION": "1",
}


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def invoke(command: list[str | Path], cwd: Path, env: dict[str, str], timeout: int = 120):
    return subprocess.run(
        [str(item) for item in command],
        cwd=cwd,
        env=env,
        capture_output=True,
        text=True,
        check=True,
        timeout=timeout,
    )


def build_variants(
    scatto: Path,
    project: Path,
    switch: str,
    off_value: str,
    on_value: str,
) -> dict[str, Path]:
    if not scatto.is_file():
        raise SystemExit(f"missing compiler: {scatto}")
    build_root = BASE / ".build" / project.name / switch.lower()
    binaries = {}
    for mode, value in (("off", off_value), ("on", on_value)):
        home = build_root / f"home-{mode}"
        output = build_root / mode / "program"
        output.parent.mkdir(parents=True, exist_ok=True)
        env = os.environ.copy()
        env.update(FIXED_SWITCHES)
        env["SCATTO_HOME"] = str(home)
        env[switch] = value
        invoke([scatto, "build", "--release"], project, env)
        produced = project / "dist/program"
        if not produced.is_file():
            raise SystemExit(f"build did not produce {produced}")
        shutil.copy2(produced, output)
        binaries[mode] = output
    return binaries


def run_once(binary: Path, project: Path, expected: bytes) -> float:
    started = time.perf_counter_ns()
    completed = subprocess.run(
        [str(binary)],
        cwd=project,
        capture_output=True,
        check=False,
        timeout=120,
    )
    elapsed = (time.perf_counter_ns() - started) / 1_000_000
    if completed.returncode != 0 or completed.stderr:
        raise RuntimeError(
            f"{binary} exited {completed.returncode}: "
            f"{completed.stderr.decode(errors='replace')}"
        )
    if completed.stdout != expected:
        raise RuntimeError(
            f"{binary} returned {completed.stdout!r}; expected {expected!r}"
        )
    return elapsed


def resource_once(binary: Path, project: Path, expected: bytes) -> dict[str, int | None]:
    if platform.system() == "Darwin":
        command = ["/usr/bin/time", "-l", str(binary)]
        marker = "maximum resident set size"
        scale = 1
    elif platform.system() == "Linux":
        command = ["/usr/bin/time", "-v", str(binary)]
        marker = "Maximum resident set size (kbytes):"
        scale = 1024
    else:
        raise SystemExit(f"unsupported host platform: {platform.system()}")
    completed = subprocess.run(
        command,
        cwd=project,
        capture_output=True,
        check=False,
        timeout=120,
    )
    if completed.returncode != 0 or completed.stdout != expected:
        raise RuntimeError(f"resource sample failed for {binary}: {completed.stderr!r}")
    stderr = completed.stderr.decode(errors="replace")
    peak_rss = None
    instructions = None
    for line in stderr.splitlines():
        if marker in line:
            peak_rss = int(line.split(":", 1)[-1].strip().split()[0]) * scale
        if "instructions retired" in line:
            instructions = int(line.split()[0].replace(",", ""))
    if peak_rss is None:
        raise RuntimeError(f"missing RSS measurement for {binary}: {stderr}")
    return {"peak_rss_bytes": peak_rss, "instructions_retired": instructions}


def bootstrap_interval(values: list[float], seed: int) -> list[float]:
    rng = random.Random(seed)
    medians = sorted(
        statistics.median(rng.choices(values, k=len(values))) for _ in range(10_000)
    )
    return [medians[249], medians[9_749]]


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--scatto", type=Path, default=DEFAULT_SCATTO)
    parser.add_argument("--project", type=Path, required=True)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--name", required=True)
    parser.add_argument("--switch", required=True)
    parser.add_argument("--off-value", default="0")
    parser.add_argument("--on-value", default="1")
    parser.add_argument("--expected-stdout", required=True)
    parser.add_argument("--off-commit", required=True)
    parser.add_argument("--on-commit", required=True)
    parser.add_argument("--rounds", type=int, default=21)
    parser.add_argument("--executions", type=int, default=3)
    parser.add_argument("--warmups", type=int, default=3)
    parser.add_argument("--resource-samples", type=int, default=5)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.switch not in FIXED_SWITCHES:
        parser.error(f"unsupported switch: {args.switch}")
    if min(args.rounds, args.executions, args.resource_samples) < 1 or args.warmups < 0:
        parser.error("rounds/executions/resource-samples must be positive; warmups non-negative")

    scatto = args.scatto.resolve()
    project = args.project.resolve()
    source = args.source.resolve()
    expected = args.expected_stdout.encode()
    binaries = build_variants(
        scatto,
        project,
        args.switch,
        args.off_value,
        args.on_value,
    )

    samples = []
    warmups = []
    for round_index in range(args.warmups + args.rounds):
        order = ["off", "on"] if round_index % 2 == 0 else ["on", "off"]
        durations = {}
        for mode in order:
            executions = [
                run_once(binaries[mode], project, expected) for _ in range(args.executions)
            ]
            durations[mode] = statistics.median(executions)
        record = {
            "round": round_index + 1,
            "order": order,
            "off_median_ms": durations["off"],
            "on_median_ms": durations["on"],
            "paired_speedup": durations["off"] / durations["on"],
        }
        (warmups if round_index < args.warmups else samples).append(record)

    resources = {mode: [] for mode in ("off", "on")}
    for sample_index in range(args.resource_samples):
        order = ["off", "on"] if sample_index % 2 == 0 else ["on", "off"]
        for mode in order:
            resources[mode].append(resource_once(binaries[mode], project, expected))

    paired = [sample["paired_speedup"] for sample in samples]
    report = {
        "schema": "scatto.codegen-switch.paired-ab.v1",
        "compiler": {
            "path": str(scatto),
            "sha256": sha256(scatto),
        },
        "workload": {
            "name": args.name,
            "project": str(project),
            "source": str(source),
            "source_sha256": sha256(source),
            "expected_stdout": expected.decode(),
        },
        "comparison": {
            "switch": args.switch,
            "off_value": args.off_value,
            "on_value": args.on_value,
            "off_commit": args.off_commit,
            "on_commit": args.on_commit,
            "off_executable_sha256": sha256(binaries["off"]),
            "on_executable_sha256": sha256(binaries["on"]),
            "fixed_switches": FIXED_SWITCHES,
            "rounds": args.rounds,
            "executions_per_round": args.executions,
            "warmups": args.warmups,
            "resource_samples": args.resource_samples,
            "timing": "process wall time includes startup; paired order alternates",
        },
        "host": {"platform": platform.platform(), "machine": platform.machine()},
        "warmups": warmups,
        "samples_raw": samples,
        "summary": {
            "off_median_ms": statistics.median(sample["off_median_ms"] for sample in samples),
            "on_median_ms": statistics.median(sample["on_median_ms"] for sample in samples),
            "paired_speedup_median": statistics.median(paired),
            "paired_speedup_bootstrap_95_percent_interval": bootstrap_interval(
                paired,
                20_261_202 + len(args.name) + len(args.switch),
            ),
            "resource_samples": {
                mode: {
                    "median_peak_rss_bytes": int(
                        statistics.median(sample["peak_rss_bytes"] for sample in values)
                    ),
                    "instructions_retired": values[0]["instructions_retired"],
                    "samples": values,
                }
                for mode, values in resources.items()
            },
        },
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    summary = report["summary"]
    print(
        f"{args.name}: off={summary['off_median_ms']:.3f} ms, "
        f"on={summary['on_median_ms']:.3f} ms, "
        f"speedup={summary['paired_speedup_median']:.3f}x, "
        f"95% CI={summary['paired_speedup_bootstrap_95_percent_interval']}"
    )
    print(f"raw report: {args.output}")


if __name__ == "__main__":
    main()
