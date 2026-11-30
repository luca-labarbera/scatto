#!/usr/bin/env python3
"""Paired runtime measurement for proof-gated Map growth."""

import argparse
import hashlib
import json
import platform
import subprocess
import time
from pathlib import Path


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def file_hash(path: Path) -> str:
    return sha256(path.read_bytes())


def cpu_brand() -> str:
    try:
        return subprocess.check_output(
            ["sysctl", "-n", "machdep.cpu.brand_string"], text=True
        ).strip()
    except (OSError, subprocess.CalledProcessError):
        return platform.processor() or "unknown"


def run_once(path: Path) -> tuple[int, bytes]:
    started = time.perf_counter_ns()
    result = subprocess.run([str(path)], capture_output=True, check=False)
    elapsed = time.perf_counter_ns() - started
    if result.returncode != 0:
        raise RuntimeError(
            f"{path} exited {result.returncode}: {result.stderr.decode(errors='replace')}"
        )
    if result.stderr:
        raise RuntimeError(f"{path} wrote stderr: {result.stderr.decode(errors='replace')}")
    return elapsed, result.stdout


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--baseline-commit", required=True)
    parser.add_argument("--candidate-commit", required=True)
    parser.add_argument("--baseline-home", type=Path, required=True)
    parser.add_argument("--candidate-home", type=Path, required=True)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--warmup-pairs", type=int, default=3)
    parser.add_argument("--samples", type=int, default=10)
    args = parser.parse_args()

    baseline = args.baseline.resolve()
    candidate = args.candidate.resolve()
    source = args.source.read_bytes()
    expected_stdout = b"19986\n"
    warmups = []
    for pair in range(args.warmup_pairs):
        order = ["baseline", "candidate"] if pair % 2 == 0 else ["candidate", "baseline"]
        outputs = {}
        for mode in order:
            _, outputs[mode] = run_once(baseline if mode == "baseline" else candidate)
        if outputs["baseline"] != expected_stdout or outputs["candidate"] != expected_stdout:
            raise RuntimeError(f"warmup output mismatch: {outputs!r}")
        warmups.append({"pair": pair + 1, "order": order})

    samples = []
    for pair in range(args.samples):
        order = ["baseline", "candidate"] if pair % 2 == 0 else ["candidate", "baseline"]
        timings = {}
        outputs = {}
        for mode in order:
            executable = baseline if mode == "baseline" else candidate
            timings[mode], outputs[mode] = run_once(executable)
        if outputs["baseline"] != outputs["candidate"]:
            raise RuntimeError(f"paired output mismatch in sample {pair + 1}")
        if outputs["baseline"] != expected_stdout:
            raise RuntimeError(f"unexpected output in sample {pair + 1}: {outputs!r}")
        samples.append(
            {
                "pair": pair + 1,
                "order": order,
                "baseline_wall_ns": timings["baseline"],
                "candidate_wall_ns": timings["candidate"],
                "baseline_output_sha256": sha256(outputs["baseline"]),
                "candidate_output_sha256": sha256(outputs["candidate"]),
            }
        )

    result = {
        "schema": "scatto.map-growth.paired.v1",
        "workload": {
            "name": "insert_distinct_4000",
            "description": "4000 distinct Map inserts, then 4000 lookups summed to stdout",
            "source_sha256": sha256(source),
            "expected_stdout": expected_stdout.decode(),
            "expected_stdout_sha256": sha256(expected_stdout),
            "iterations": 4000,
            "profile": "release",
        },
        "comparison": {
            "baseline_commit": args.baseline_commit,
            "candidate_commit": args.candidate_commit,
            "baseline_executable_sha256": file_hash(baseline),
            "candidate_executable_sha256": file_hash(candidate),
            "baseline_scato_home": str(args.baseline_home.resolve()),
            "candidate_scato_home": str(args.candidate_home.resolve()),
            "baseline_map_unique": "disabled or unavailable",
            "candidate_map_unique": "enabled (SCATTO_OPT_MAP_UNIQUE=1)",
            "samples": args.samples,
            "warmup_pairs": args.warmup_pairs,
            "timing": "process wall time via perf_counter_ns; includes process startup",
        },
        "host": {
            "system": platform.platform(),
            "machine": platform.machine(),
            "cpu": cpu_brand(),
        },
        "warmups": warmups,
        "samples_raw": samples,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, indent=2) + "\n")
    print(f"wrote {args.output} ({len(samples)} paired samples)")


if __name__ == "__main__":
    main()
