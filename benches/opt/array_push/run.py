#!/usr/bin/env python3
"""Alternating, isolated-binary A/B timing for scalar Array.push."""

from __future__ import annotations

import argparse
import hashlib
import json
import platform
import random
import statistics
import subprocess
import time
from pathlib import Path


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def file_hash(path: Path) -> str:
    return sha256(path.read_bytes())


def run_once(path: Path, expected: bytes) -> tuple[int, bytes]:
    started = time.perf_counter_ns()
    result = subprocess.run([str(path)], capture_output=True, check=False, timeout=30)
    elapsed = time.perf_counter_ns() - started
    if result.returncode != 0 or result.stderr:
        raise RuntimeError(
            f"{path} exited {result.returncode}: {result.stderr.decode(errors='replace')}"
        )
    if result.stdout != expected:
        raise RuntimeError(
            f"{path} returned {result.stdout!r}; expected {expected!r}"
        )
    return elapsed, result.stdout


def resource_once(path: Path, expected: bytes) -> dict[str, int | None]:
    if platform.system() == "Darwin":
        command = ["/usr/bin/time", "-l", str(path)]
        rss_marker = "maximum resident set size"
        rss_scale = 1
    elif platform.system() == "Linux":
        command = ["/usr/bin/time", "-v", str(path)]
        rss_marker = "Maximum resident set size (kbytes):"
        rss_scale = 1024
    else:
        raise RuntimeError(f"unsupported host platform: {platform.system()}")
    result = subprocess.run(command, capture_output=True, check=False, timeout=30)
    if result.returncode != 0:
        raise RuntimeError(
            f"{path} exited {result.returncode}: {result.stderr.decode(errors='replace')}"
        )
    if result.stdout != expected:
        raise RuntimeError(
            f"{path} returned {result.stdout!r}; expected {expected!r}"
        )
    stderr = result.stderr.decode(errors="replace")
    peak_rss = None
    instructions = None
    for line in stderr.splitlines():
        if rss_marker in line:
            peak_rss = int(line.split(":", 1)[-1].strip().split()[0]) * rss_scale
        if "instructions retired" in line:
            instructions = int(line.split()[0].replace(",", ""))
    if peak_rss is None:
        raise RuntimeError(f"missing peak RSS measurement from {path}: {stderr}")
    return {"peak_rss_bytes": peak_rss, "instructions_retired": instructions}


def bootstrap_interval(values: list[float], seed: int) -> list[float]:
    rng = random.Random(seed)
    medians = sorted(
        statistics.median(rng.choices(values, k=len(values))) for _ in range(10_000)
    )
    return [medians[249], medians[9_749]]


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--off", type=Path, required=True)
    parser.add_argument("--on", type=Path, required=True)
    parser.add_argument("--compiler", type=Path, required=True)
    parser.add_argument("--off-commit", required=True)
    parser.add_argument("--on-commit", required=True)
    parser.add_argument("--off-switch", required=True)
    parser.add_argument("--on-switch", required=True)
    parser.add_argument("--source", type=Path, default=Path(__file__).with_name("src") / "main.sctt")
    parser.add_argument("--workload-name", default="scalar_push_loop_4096")
    parser.add_argument("--pushes", type=int, default=4096)
    parser.add_argument("--expected-stdout", default="4096\n21\n")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--warmup-pairs", type=int, default=3)
    parser.add_argument("--samples", type=int, default=21)
    parser.add_argument("--resource-samples", type=int, default=5)
    args = parser.parse_args()
    if args.samples < 1 or args.resource_samples < 1 or args.warmup_pairs < 0:
        parser.error("samples/resource-samples must be positive; warmup-pairs non-negative")

    off = args.off.resolve()
    on = args.on.resolve()
    compiler = args.compiler.resolve()
    expected = args.expected_stdout.encode()
    warmups = []
    samples = []
    for pair in range(args.warmup_pairs + args.samples):
        order = ["off", "on"] if pair % 2 == 0 else ["on", "off"]
        times = {}
        outputs = {}
        for mode in order:
            times[mode], outputs[mode] = run_once(
                off if mode == "off" else on,
                expected,
            )
        record = {
            "pair": pair + 1,
            "order": order,
            "off_wall_ns": times["off"],
            "on_wall_ns": times["on"],
            "off_output_sha256": sha256(outputs["off"]),
            "on_output_sha256": sha256(outputs["on"]),
        }
        if pair < args.warmup_pairs:
            warmups.append(record)
        else:
            samples.append(record)

    resources = {"off": [], "on": []}
    for sample_index in range(args.resource_samples):
        order = ["off", "on"] if sample_index % 2 == 0 else ["on", "off"]
        for mode in order:
            resources[mode].append(
                resource_once(off if mode == "off" else on, expected)
            )

    off_ms = [sample["off_wall_ns"] / 1_000_000 for sample in samples]
    on_ms = [sample["on_wall_ns"] / 1_000_000 for sample in samples]
    paired_speedups = [
        sample["off_wall_ns"] / sample["on_wall_ns"] for sample in samples
    ]
    summary = {
        "off_median_ms": statistics.median(off_ms),
        "on_median_ms": statistics.median(on_ms),
        "paired_speedup_median": statistics.median(paired_speedups),
        "paired_speedup_bootstrap_95_percent_interval": bootstrap_interval(
            paired_speedups,
            seed=20_261_202 + args.pushes + len(args.workload_name),
        ),
        "resource_samples": {
            mode: {
                "median_peak_rss_bytes": int(
                    statistics.median(
                        sample["peak_rss_bytes"] for sample in samples_for_mode
                    )
                ),
                "instructions_retired": samples_for_mode[0]["instructions_retired"],
                "samples": samples_for_mode,
            }
            for mode, samples_for_mode in resources.items()
        },
    }

    result = {
        "schema": "scatto.array-push.paired-ab.v2",
        "workload": {
            "name": args.workload_name,
            "pushes": args.pushes,
            "expected_stdout": expected.decode(),
            "source_sha256": sha256(args.source.read_bytes()),
        },
        "comparison": {
            "off_commit": args.off_commit,
            "on_commit": args.on_commit,
            "compiler": str(compiler),
            "compiler_sha256": file_hash(compiler),
            "off_switch": args.off_switch,
            "on_switch": args.on_switch,
            "off_executable_sha256": file_hash(off),
            "on_executable_sha256": file_hash(on),
            "off_executable": str(off),
            "on_executable": str(on),
            "warmup_pairs": args.warmup_pairs,
            "samples": args.samples,
            "resource_samples": args.resource_samples,
            "timing": "process wall time via perf_counter_ns; includes process startup",
            "order": "alternating",
        },
        "host": {"system": platform.platform(), "machine": platform.machine()},
        "warmups": warmups,
        "samples_raw": samples,
        "summary": summary,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, indent=2) + "\n")
    print(
        f"off={summary['off_median_ms']:.3f} ms; "
        f"on={summary['on_median_ms']:.3f} ms; "
        f"speedup={summary['paired_speedup_median']:.3f}x; "
        f"95% CI={summary['paired_speedup_bootstrap_95_percent_interval']}"
    )
    print(f"wrote {args.output} ({len(samples)} paired samples)")


if __name__ == "__main__":
    main()
