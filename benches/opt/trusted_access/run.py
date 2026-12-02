#!/usr/bin/env python3
"""Paired runtime A/B for trusted Array/Map reads."""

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
WORKLOADS = {
    "map_events": {"stdout": "124988\n"},
    "map_reads": {"stdout": "76565520\n"},
    "map_many_reads": {"stdout": "247283712\n"},
    "sort_workload": {"stdout": "902881211\n0\n255\n"},
}
VARIANTS = ("off", "array-only", "array+map")


def invoke(argv: list[str | Path], cwd: Path, env: dict[str, str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [str(argument) for argument in argv],
        cwd=cwd,
        env=env,
        check=True,
        capture_output=True,
        text=True,
        timeout=120,
    )


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def build_variants(scatto: Path) -> dict[str, dict[str, object]]:
    build_dir = BASE / ".build"
    build_dir.mkdir(parents=True, exist_ok=True)
    binaries: dict[str, dict[str, object]] = {}
    for variant in VARIANTS:
        variant_dir = build_dir / variant
        variant_dir.mkdir(parents=True, exist_ok=True)
        build_env = os.environ.copy()
        # Keep every other Release experiment fixed at its documented default.
        for switch in (
            "SCATTO_OPT_INLINE",
            "SCATTO_OPT_MAP_UNIQUE",
            "SCATTO_OPT_ARRAY_UNIQUE",
        ):
            build_env.pop(switch, None)
        build_env["SCATTO_OPT_TRUSTED_ACCESS"] = "0" if variant == "off" else "1"
        if variant == "array+map":
            build_env["SCATTO_OPT_TRUSTED_MAP_ACCESS"] = "1"
        else:
            build_env.pop("SCATTO_OPT_TRUSTED_MAP_ACCESS", None)
        for workload in WORKLOADS:
            project = workload_project(workload)
            invoke([scatto, "build", "--release"], project, build_env)
            produced = project / "dist/program"
            if not produced.is_file():
                raise SystemExit(f"Scatto build did not produce {produced}")
            binary = variant_dir / workload
            shutil.copy2(produced, binary)
            binaries.setdefault(workload, {})[variant] = binary

    for workload, variants in binaries.items():
        off = variants["off"]
        if not isinstance(off, Path):
            raise SystemExit(f"{workload}: invalid benchmark executable")
        variants["sha256"] = {name: sha256(path) for name, path in variants.items() if isinstance(path, Path)}
        variants["bytes"] = {name: path.stat().st_size for name, path in variants.items() if isinstance(path, Path)}
        hashes = variants["sha256"]
        if workload == "sort_workload":
            if hashes["off"] == hashes["array-only"]:
                raise SystemExit(f"{workload}: array-only executable matches off; verify Array trusted reads")
            if hashes["array-only"] != hashes["array+map"]:
                raise SystemExit(f"{workload}: Map opt-in changed an Array-only workload executable")
        else:
            if hashes["off"] != hashes["array-only"]:
                raise SystemExit(f"{workload}: Array-only switch changed a workload with no Array reads")
            if hashes["array-only"] == hashes["array+map"]:
                raise SystemExit(f"{workload}: Map opt-in executable matches array-only; verify the Map switch")
    return binaries


def run_once(binary: Path, workload: str) -> float:
    env = os.environ.copy()
    env.pop("SCATTO_OPT_TRUSTED_ACCESS", None)
    env.pop("SCATTO_OPT_TRUSTED_MAP_ACCESS", None)
    project = workload_project(workload)
    started = time.perf_counter_ns()
    output = invoke([binary], project, env)
    elapsed_ms = (time.perf_counter_ns() - started) / 1_000_000
    expected = WORKLOADS[workload]["stdout"]
    if output.stdout != expected:
        raise SystemExit(
            f"{workload}: {binary} returned {output.stdout!r}; expected {expected!r}"
        )
    return elapsed_ms


def resource_once(binary: Path, workload: str) -> dict[str, int | None]:
    system = platform.system()
    if system == "Darwin":
        time_args = ["/usr/bin/time", "-l"]
        rss_marker = "maximum resident set size"
        rss_multiplier = 1
    elif system == "Linux":
        time_args = ["/usr/bin/time", "-v"]
        rss_marker = "Maximum resident set size (kbytes):"
        rss_multiplier = 1024
    else:
        raise SystemExit(f"unsupported host platform: {system or 'unknown'}")

    env = os.environ.copy()
    env.pop("SCATTO_OPT_TRUSTED_ACCESS", None)
    env.pop("SCATTO_OPT_TRUSTED_MAP_ACCESS", None)
    project = workload_project(workload)
    output = invoke([*time_args, binary], project, env)
    if output.stdout != WORKLOADS[workload]["stdout"]:
        raise SystemExit(f"{workload}: wrong output during resource sample")

    peak_rss = None
    instructions = None
    for line in output.stderr.splitlines():
        if rss_marker in line:
            raw = line.split(":", 1)[-1].strip().split()[0]
            peak_rss = int(raw) * rss_multiplier
        if "instructions retired" in line:
            instructions = int(line.split()[0].replace(",", ""))
    if peak_rss is None:
        raise SystemExit(f"missing RSS measurement for {binary}")
    return {"peak_rss_bytes": peak_rss, "instructions_retired": instructions}


def bootstrap_interval(values: list[float], *, seed: int) -> list[float]:
    rng = random.Random(seed)
    medians = sorted(
        statistics.median(rng.choices(values, k=len(values))) for _ in range(10_000)
    )
    return [medians[249], medians[9_749]]


def workload_project(workload: str) -> Path:
    if workload in {"map_reads", "map_many_reads"}:
        return BASE / "scatto" / workload
    return ROOT / "benches/opt/realistic/scatto" / workload


def sample(
    binaries: dict[str, dict[str, object]], rounds: int, executions: int, warmups: int
) -> dict[str, dict[str, object]]:
    workloads = tuple(WORKLOADS)
    for warmup in range(warmups):
        shift = warmup % len(VARIANTS)
        order = VARIANTS[shift:] + VARIANTS[:shift]
        for workload in workloads:
            for variant in order:
                binary = binaries[workload][variant]
                if not isinstance(binary, Path):
                    raise SystemExit(f"{workload}/{variant}: invalid executable")
                run_once(binary, workload)

    samples = {
        workload: {variant: [] for variant in VARIANTS} for workload in workloads
    }
    for round_index in range(rounds):
        workload_order = workloads if round_index % 2 == 0 else tuple(reversed(workloads))
        shift = round_index % len(VARIANTS)
        variant_order = VARIANTS[shift:] + VARIANTS[:shift]
        for workload in workload_order:
            for variant in variant_order:
                binary = binaries[workload][variant]
                if not isinstance(binary, Path):
                    raise SystemExit(f"{workload}/{variant}: invalid executable")
                durations = [
                    run_once(binary, workload) for _ in range(executions)
                ]
                samples[workload][variant].append(statistics.median(durations))

    resources = {workload: {variant: [] for variant in VARIANTS} for workload in workloads}
    for sample_index in range(5):
        shift = sample_index % len(VARIANTS)
        variant_order = VARIANTS[shift:] + VARIANTS[:shift]
        for workload in workloads:
            for variant in variant_order:
                binary = binaries[workload][variant]
                if not isinstance(binary, Path):
                    raise SystemExit(f"{workload}/{variant}: invalid executable")
                resources[workload][variant].append(resource_once(binary, workload))

    report: dict[str, dict[str, object]] = {}
    for workload in workloads:
        report[workload] = {}
        for variant in VARIANTS:
            report[workload][variant] = {
                "median_ms": statistics.median(samples[workload][variant]),
                "samples_ms": samples[workload][variant],
                "median_peak_rss_bytes": int(
                    statistics.median(
                        entry["peak_rss_bytes"] for entry in resources[workload][variant]
                    )
                ),
                "instructions_retired": resources[workload][variant][0][
                    "instructions_retired"
                ],
            }
        for variant in VARIANTS[1:]:
            paired_speedups = [
                baseline / candidate
                for baseline, candidate in zip(samples[workload]["off"], samples[workload][variant])
            ]
            report[workload][f"paired_speedup_{variant.replace('+', '_')}_vs_off"] = {
                "median": statistics.median(paired_speedups),
                "bootstrap_95_percent_interval": bootstrap_interval(
                    paired_speedups, seed=20_261_202 + len(workload) + len(variant)
                ),
                "samples": paired_speedups,
            }
    return report


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--scatto", type=Path, default=ROOT / "target/release/scatto")
    parser.add_argument("--rounds", type=int, default=21)
    parser.add_argument("--executions", type=int, default=3)
    parser.add_argument("--warmups", type=int, default=3)
    parser.add_argument(
        "--output",
        type=Path,
        default=ROOT / "benches/raw/trusted-access-three-way-paired-ab-2026-12-02.json",
    )
    args = parser.parse_args()
    if args.rounds < 1 or args.executions < 1 or args.warmups < 0:
        parser.error("rounds/executions must be positive and warmups non-negative")
    scatto = args.scatto.resolve()
    if not scatto.is_file():
        raise SystemExit(f"missing Scatto compiler: {scatto}")

    binaries = build_variants(scatto)
    summary = sample(binaries, args.rounds, args.executions, args.warmups)
    report = {
        "schema": "scatto-trusted-container-read-three-way-paired-ab-v1",
        "commit": subprocess.run(
            ["git", "rev-parse", "HEAD"],
            cwd=ROOT,
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip(),
        "host": {"platform": platform.platform(), "machine": platform.machine()},
        "compiler": {
            "path": str(scatto),
            "sha256": sha256(scatto),
            "abi": "0.32.0",
        },
        "method": {
            "switches": {
                "SCATTO_OPT_TRUSTED_ACCESS": "master switch; 0 disables all trusted reads",
                "SCATTO_OPT_TRUSTED_MAP_ACCESS": "1 opts scalar Map reads in; requires master switch",
            },
            "variants": {
                "off": {"SCATTO_OPT_TRUSTED_ACCESS": "0"},
                "array-only": {"SCATTO_OPT_TRUSTED_ACCESS": "1", "SCATTO_OPT_TRUSTED_MAP_ACCESS": "unset"},
                "array+map": {"SCATTO_OPT_TRUSTED_ACCESS": "1", "SCATTO_OPT_TRUSTED_MAP_ACCESS": "1"},
            },
            "profile": "Release",
            "rounds": args.rounds,
            "executions_per_sample": args.executions,
            "warmups": args.warmups,
            "order": "paired rotation of all three variants by round and workload",
            "resource_samples": 5,
            "process_startup_included": True,
            "baseline": "same compiler/runtime/workloads with all trusted codegen disabled",
        },
        "workloads": {
            workload: {
                "source": str(workload_project(workload) / "src/main.sctt"),
                "source_sha256": sha256(workload_project(workload) / "src/main.sctt"),
                "expected_stdout": WORKLOADS[workload]["stdout"],
                "executables_sha256": binaries[workload]["sha256"],
                "binary_bytes": binaries[workload]["bytes"],
            }
            for workload in WORKLOADS
        },
        "summary": summary,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print("workload\tvariant\tmedian ms\tpaired speedup vs off\t95% CI")
    for workload, result in summary.items():
        for variant in VARIANTS:
            if variant == "off":
                print(f"{workload}\t{variant}\t{result[variant]['median_ms']:.3f}\t—\t—")
                continue
            comparison = result[f"paired_speedup_{variant.replace('+', '_')}_vs_off"]
            interval = comparison["bootstrap_95_percent_interval"]
            print(
                f"{workload}\t{variant}\t{result[variant]['median_ms']:.3f}\t"
                f"{comparison['median']:.3f}x\t[{interval[0]:.3f}, {interval[1]:.3f}]"
            )
    print(f"raw report: {args.output}")


if __name__ == "__main__":
    main()
