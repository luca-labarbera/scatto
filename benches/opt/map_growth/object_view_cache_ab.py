#!/usr/bin/env python3
"""Alternating runtime comparisons for Map workloads."""

import argparse
import hashlib
import json
import platform
import statistics
import subprocess
import time
from pathlib import Path


WORKLOADS = [
    ("n4000-r1", 4000, 1, "map-object-cache-4k"),
    ("n16000-r1", 16000, 1, "map-object-cache-16k"),
    ("n4000-r8", 4000, 8, "map-object-cache-4k-r8"),
]
MODES = ["baseline", "prior", "candidate", "rust", "go"]


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def file_hash(path: Path) -> str:
    return sha256(path.read_bytes())


def rotate(values: list[str], amount: int) -> list[str]:
    amount %= len(values)
    return values[amount:] + values[:amount]


def run_once(path: Path, arguments: list[str], expected: bytes) -> tuple[int, bytes]:
    started = time.perf_counter_ns()
    result = subprocess.run([str(path), *arguments], capture_output=True, check=False)
    elapsed = time.perf_counter_ns() - started
    if result.returncode != 0:
        raise RuntimeError(
            f"{path} exited {result.returncode}: {result.stderr.decode(errors='replace')}"
        )
    if result.stderr:
        raise RuntimeError(f"{path} wrote stderr: {result.stderr.decode(errors='replace')}")
    if result.stdout != expected:
        raise RuntimeError(f"{path} output mismatch: {result.stdout!r} != {expected!r}")
    return elapsed, result.stdout


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--baseline-root", type=Path, required=True)
    parser.add_argument("--prior-root", type=Path, required=True)
    parser.add_argument("--candidate-root", type=Path, required=True)
    parser.add_argument("--prior-compiler", type=Path, required=True)
    parser.add_argument("--prior-runtime", type=Path, required=True)
    parser.add_argument("--candidate-compiler", type=Path, required=True)
    parser.add_argument("--candidate-runtime", type=Path, required=True)
    parser.add_argument("--rust", type=Path, required=True)
    parser.add_argument("--go", type=Path, required=True)
    parser.add_argument("--baseline-commit", required=True)
    parser.add_argument("--prior-commit", required=True)
    parser.add_argument("--candidate-commit", required=True)
    parser.add_argument("--optimization", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--samples", type=int, default=10)
    parser.add_argument("--warmup-rounds", type=int, default=3)
    args = parser.parse_args()

    rust = args.rust.resolve()
    go = args.go.resolve()
    runtimes = {}
    source_hashes = {}
    binary_hashes = {"rust": file_hash(rust), "go": file_hash(go)}
    warmups = []
    samples = []

    for name, cardinality, repetitions, candidate_directory in WORKLOADS:
        programs = {
            "baseline": (args.baseline_root / name / "dist/program").resolve(),
            "prior": (args.prior_root / name / "dist/program").resolve(),
            "candidate": (args.candidate_root / candidate_directory / "dist/program").resolve(),
            "rust": rust,
            "go": go,
        }
        for mode, program in programs.items():
            if not program.is_file():
                raise FileNotFoundError(program)
        arguments = {
            mode: ([str(cardinality), str(repetitions)] if mode in ("rust", "go") else [])
            for mode in MODES
        }
        expected = f"{sum(index % 11 for index in range(cardinality)) * repetitions}\n".encode()
        runtimes[name] = {
            "cardinality": cardinality,
            "repetitions": repetitions,
            "expected_stdout": expected.decode(),
            "expected_stdout_sha256": sha256(expected),
        }
        for mode, program in programs.items():
            binary_hashes.setdefault(mode, {})
            if isinstance(binary_hashes[mode], dict):
                binary_hashes[mode][name] = file_hash(program)
            if mode in ("baseline", "prior", "candidate"):
                source = program.parents[1] / "src/main.sctt"
                source_hashes[f"{mode}_{name}"] = file_hash(source)

        for index in range(args.warmup_rounds):
            order = rotate(MODES, index)
            for mode in order:
                run_once(programs[mode], arguments[mode], expected)
            warmups.append({"workload": name, "round": index + 1, "order": order})

        for index in range(args.samples):
            order = rotate(MODES, index)
            timings = {}
            outputs = {}
            for mode in order:
                timings[mode], outputs[mode] = run_once(
                    programs[mode], arguments[mode], expected
                )
            samples.append(
                {
                    "workload": name,
                    "round": index + 1,
                    "order": order,
                    "wall_ns": timings,
                    "output_sha256": {mode: sha256(value) for mode, value in outputs.items()},
                }
            )

    try:
        rust_version = subprocess.check_output(["rustc", "--version"], text=True).strip()
    except (OSError, subprocess.CalledProcessError):
        rust_version = "unknown"
    try:
        cargo_version = subprocess.check_output(["cargo", "--version"], text=True).strip()
    except (OSError, subprocess.CalledProcessError):
        cargo_version = "unknown"
    try:
        go_version = subprocess.check_output(["go", "version"], text=True).strip()
    except (OSError, subprocess.CalledProcessError):
        go_version = "unknown"

    result = {
        "schema": "scatto.map-growth.runtime-ab.v1",
        "comparison": {
            "optimization": args.optimization,
            "baseline_commit": args.baseline_commit,
            "prior_commit": args.prior_commit,
            "candidate_commit": args.candidate_commit,
            "samples_per_workload": args.samples,
            "warmup_rounds_per_workload": args.warmup_rounds,
            "timing": "process wall time via perf_counter_ns; includes process startup",
            "scatto_build": "cargo build --release -p scatto-cli -p scatto-runtime",
            "scatto_release_profile": True,
            "scatto_unique_map_enabled": True,
            "scatto_cargo_version": cargo_version,
            "scatto_rustc_version": rust_version,
            "scatto_candidate_compiler_sha256": file_hash(args.candidate_compiler.resolve()),
            "scatto_candidate_runtime_sha256": file_hash(args.candidate_runtime.resolve()),
            "scatto_prior_compiler_sha256": file_hash(args.prior_compiler.resolve()),
            "scatto_prior_runtime_sha256": file_hash(args.prior_runtime.resolve()),
            "rust_toolchain": rust_version,
            "go_toolchain": go_version,
        },
        "host": {
            "system": platform.platform(),
            "machine": platform.machine(),
            "cpu": subprocess.check_output(
                ["sysctl", "-n", "machdep.cpu.brand_string"], text=True
            ).strip(),
        },
        "binary_sha256": binary_hashes,
        "source_sha256": source_hashes,
        "workloads": runtimes,
        "warmups": warmups,
        "samples_raw": samples,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, indent=2) + "\n")
    for name, *_ in WORKLOADS:
        rows = [sample["wall_ns"] for sample in samples if sample["workload"] == name]
        medians = {
            mode: round(statistics.median(row[mode] for row in rows) / 1e6, 3)
            for mode in MODES
        }
        gains = [100 * (row["prior"] - row["candidate"]) / row["prior"] for row in rows]
        print(
            f"{name}: median_ms={medians}; "
            f"candidate_wins={sum(gain > 0 for gain in gains)}/{len(gains)}; "
            f"paired_gain={statistics.median(gains):.2f}%"
        )
    print(f"wrote {args.output}")


if __name__ == "__main__":
    main()
