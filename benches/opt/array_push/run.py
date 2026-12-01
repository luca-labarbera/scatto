#!/usr/bin/env python3
"""Alternating, isolated-binary A/B timing for scalar Array.push."""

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
    if result.returncode != 0 or result.stderr:
        raise RuntimeError(
            f"{path} exited {result.returncode}: {result.stderr.decode(errors='replace')}"
        )
    return elapsed, result.stdout


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--off", type=Path, required=True)
    parser.add_argument("--on", type=Path, required=True)
    parser.add_argument("--off-commit", required=True)
    parser.add_argument("--on-commit", required=True)
    parser.add_argument("--source", type=Path, default=Path(__file__).with_name("src") / "main.sctt")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--warmup-pairs", type=int, default=3)
    parser.add_argument("--samples", type=int, default=21)
    args = parser.parse_args()

    off = args.off.resolve()
    on = args.on.resolve()
    expected = b"4096\n21\n"
    warmups = []
    samples = []
    for pair in range(args.warmup_pairs + args.samples):
        order = ["off", "on"] if pair % 2 == 0 else ["on", "off"]
        times = {}
        outputs = {}
        for mode in order:
            times[mode], outputs[mode] = run_once(off if mode == "off" else on)
        if outputs["off"] != expected or outputs["on"] != expected:
            raise RuntimeError(f"output mismatch in pair {pair + 1}: {outputs!r}")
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

    result = {
        "schema": "scatto.array-push.paired-ab.v1",
        "workload": {
            "name": "scalar_push_loop_4096",
            "pushes": 4096,
            "expected_stdout": expected.decode(),
            "source_sha256": sha256(args.source.read_bytes()),
        },
        "comparison": {
            "off_commit": args.off_commit,
            "on_commit": args.on_commit,
            "off_executable_sha256": file_hash(off),
            "on_executable_sha256": file_hash(on),
            "off_executable": str(off),
            "on_executable": str(on),
            "warmup_pairs": args.warmup_pairs,
            "samples": args.samples,
            "timing": "process wall time via perf_counter_ns; includes process startup",
            "order": "alternating",
        },
        "host": {"system": platform.platform(), "machine": platform.machine()},
        "warmups": warmups,
        "samples_raw": samples,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, indent=2) + "\n")
    print(f"wrote {args.output} ({len(samples)} paired samples)")


if __name__ == "__main__":
    main()
