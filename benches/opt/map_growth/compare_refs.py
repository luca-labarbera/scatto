#!/usr/bin/env python3
"""Alternating process-wall-time comparison for Scatto, Rust, and Go Map loops."""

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


def rotate(order: list[str], amount: int) -> list[str]:
    amount %= len(order)
    return order[amount:] + order[:amount]


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--scatto", type=Path, required=True)
    parser.add_argument("--rust", type=Path, required=True)
    parser.add_argument("--go", type=Path, required=True)
    parser.add_argument("--scatto-commit", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--warmup-rounds", type=int, default=3)
    parser.add_argument("--samples", type=int, default=10)
    args = parser.parse_args()

    executables = {
        "scatto": args.scatto.resolve(),
        "rust": args.rust.resolve(),
        "go": args.go.resolve(),
    }
    expected_stdout = b"19986\n"
    source_paths = {
        "scatto": Path("benches/opt/map_growth/scatto/insert_distinct/src/main.sctt"),
        "rust": Path("benches/opt/map_growth/rust/main.rs"),
        "go": Path("benches/opt/map_growth/go/main.go"),
    }
    order = ["scatto", "rust", "go"]

    warmups = []
    for round_index in range(args.warmup_rounds):
        round_order = rotate(order, round_index)
        outputs = {}
        for mode in round_order:
            _, outputs[mode] = run_once(executables[mode])
        if any(output != expected_stdout for output in outputs.values()):
            raise RuntimeError(f"warmup output mismatch: {outputs!r}")
        warmups.append({"round": round_index + 1, "order": round_order})

    samples = []
    for round_index in range(args.samples):
        round_order = rotate(order, round_index)
        timings = {}
        outputs = {}
        for mode in round_order:
            timings[mode], outputs[mode] = run_once(executables[mode])
        if any(output != expected_stdout for output in outputs.values()):
            raise RuntimeError(f"output mismatch in round {round_index + 1}: {outputs!r}")
        samples.append(
            {
                "round": round_index + 1,
                "order": round_order,
                "wall_ns": timings,
                "output_sha256": {mode: sha256(output) for mode, output in outputs.items()},
            }
        )

    try:
        rust_version = subprocess.check_output(["rustc", "--version"], text=True).strip()
    except (OSError, subprocess.CalledProcessError):
        rust_version = "unknown"
    try:
        go_version = subprocess.check_output(["go", "version"], text=True).strip()
    except (OSError, subprocess.CalledProcessError):
        go_version = "unknown"

    result = {
        "schema": "scatto.map-growth.cross-language.v1",
        "workload": {
            "name": "insert_distinct_4000",
            "description": "4000 distinct integer Map inserts, then 4000 lookups summed to stdout",
            "iterations": 4000,
            "expected_stdout": expected_stdout.decode(),
            "expected_stdout_sha256": sha256(expected_stdout),
            "source_sha256": {
                mode: sha256(path.read_bytes()) for mode, path in source_paths.items()
            },
            "source_paths": {mode: str(path) for mode, path in source_paths.items()},
        },
        "comparison": {
            "scatto_commit": args.scatto_commit,
            "scatto_executable_sha256": file_hash(executables["scatto"]),
            "rust_executable_sha256": file_hash(executables["rust"]),
            "go_executable_sha256": file_hash(executables["go"]),
            "warmup_rounds": args.warmup_rounds,
            "samples": args.samples,
            "timing": "process wall time via perf_counter_ns; includes process startup",
            "rust_toolchain": rust_version,
            "go_toolchain": go_version,
            "rust_build": "rustc -C opt-level=3 -C target-cpu=native",
            "go_build": "go build -trimpath -ldflags=-s -w",
            "scatto_profile": "release; unique Map insertion enabled",
        },
        "host": {
            "system": platform.platform(),
            "machine": platform.machine(),
            "cpu": subprocess.check_output(
                ["sysctl", "-n", "machdep.cpu.brand_string"], text=True
            ).strip(),
        },
        "warmups": warmups,
        "samples_raw": samples,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, indent=2) + "\n")
    print(f"wrote {args.output} ({len(samples)} three-way rounds)")


if __name__ == "__main__":
    main()
