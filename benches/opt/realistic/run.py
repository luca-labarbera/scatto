#!/usr/bin/env python3
"""Compare realistic Scatto, Rust and Go programs with identical output."""

import argparse
import json
import os
import platform
import statistics
import subprocess
import time
from pathlib import Path


BASE = Path(__file__).resolve().parent
ROOT = BASE.parents[2]
BUILD = BASE / ".build"
CASES = (
    "json_report",
    "text_report",
    "map_events",
    "sort_workload",
    "stats_workload",
)
CONFIGS = ("Scatto", "Rust", "Go")
EXPECTED = {
    "json_report": "checkout-api\n8443\n16640\n",
    "text_report": "66560\n8192\n",
    "map_events": "124988\n",
    "sort_workload": "902881211\n0\n255\n",
    "stats_workload": "124866028\n83788\n24993\n",
}


def invoke(argv, cwd, env=None):
    return subprocess.run(
        [str(value) for value in argv],
        cwd=cwd,
        env=env,
        check=True,
        capture_output=True,
        text=True,
        timeout=120,
    )


def build(scatto):
    BUILD.mkdir(parents=True, exist_ok=True)
    (BUILD / "go").mkdir(exist_ok=True)
    for case in CASES:
        invoke([scatto, "build", "--release"], cwd=BASE / "scatto" / case)
    rust_env = os.environ.copy()
    rust_env["CARGO_TARGET_DIR"] = str(BUILD / "rust")
    invoke(
        [
            "cargo",
            "build",
            "--release",
            "--offline",
            "--manifest-path",
            BASE / "rust/Cargo.toml",
        ],
        cwd=ROOT,
        env=rust_env,
    )
    for case in CASES:
        invoke(
            ["go", "build", "-trimpath", "-o", BUILD / "go" / case, f"./{case}"],
            cwd=BASE / "go",
        )


def executable(config, case):
    if config == "Scatto":
        return BASE / "scatto" / case / "dist/program"
    if config == "Rust":
        return BUILD / "rust/release" / case
    return BUILD / "go" / case


def input_path(case):
    if case in ("map_events", "sort_workload", "stats_workload"):
        return None
    name = "input.txt" if case == "text_report" else "input.json"
    return BASE / "scatto" / case / "data" / name


def runtime_env(case):
    path = input_path(case)
    if path is not None:
        path = path.resolve()
        return os.environ | {
            "REALISTIC_INPUT": str(path),
            "SCATTO_FS_READ_ROOT_0": str(path),
            "SCATTO_FS_READ_ROOT_COUNT": "1",
        }
    return os.environ.copy()


def validate():
    for case in CASES:
        for config in CONFIGS:
            path = executable(config, case)
            if not path.is_file():
                raise SystemExit(f"missing {config}/{case}: {path}")
            completed = invoke([path], cwd=BASE / "scatto" / case, env=runtime_env(case))
            if completed.stdout != EXPECTED[case]:
                raise SystemExit(
                    f"{config}/{case}: unexpected stdout {completed.stdout!r}"
                )


def time_once(path, case):
    started = time.perf_counter_ns()
    completed = invoke([path], cwd=BASE / "scatto" / case, env=runtime_env(case))
    elapsed_ms = (time.perf_counter_ns() - started) / 1_000_000
    if completed.stdout != EXPECTED[case]:
        raise SystemExit(f"{path}: unexpected stdout during timing {completed.stdout!r}")
    return elapsed_ms


def resource_once(path, case):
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
        raise SystemExit(
            f"RSS measurement is supported on macOS and Linux; "
            f"unsupported host platform: {system or 'unknown'}"
        )
    if not Path("/usr/bin/time").is_file():
        raise SystemExit(
            f"RSS measurement on {system} requires /usr/bin/time; "
            "install the platform's time utility and retry"
        )

    completed = invoke(
        [*time_args, path],
        cwd=BASE / "scatto" / case,
        env=runtime_env(case),
    )
    rss = None
    instructions = None
    for line in completed.stderr.splitlines():
        if rss_marker in line:
            value = line.split(":", 1)[-1].strip().split()[0]
            rss = int(value) * rss_multiplier
        if "instructions retired" in line:
            instructions = int(line.split()[0].replace(",", ""))
    if rss is None:
        raise SystemExit(f"missing RSS for {path}: {completed.stderr}")
    return {"peak_rss_bytes": rss, "instructions_retired": instructions}


def measure(rounds, executions, warmups):
    for _ in range(warmups):
        for case in CASES:
            for config in CONFIGS:
                time_once(executable(config, case), case)

    walls = {case: {config: [] for config in CONFIGS} for case in CASES}
    for round_index in range(rounds):
        cases = CASES[round_index % len(CASES):] + CASES[:round_index % len(CASES)]
        configs = CONFIGS[round_index % len(CONFIGS):] + CONFIGS[:round_index % len(CONFIGS)]
        for case in cases:
            for config in configs:
                values = [time_once(executable(config, case), case) for _ in range(executions)]
                walls[case][config].append(statistics.median(values))

    resources = {case: {config: [] for config in CONFIGS} for case in CASES}
    for round_index in range(5):
        order = CONFIGS if round_index % 2 == 0 else tuple(reversed(CONFIGS))
        for case in CASES:
            for config in order:
                resources[case][config].append(resource_once(executable(config, case), case))
    return walls, resources


def summarize(walls, resources):
    summary = {}
    for case in CASES:
        summary[case] = {}
        for config in CONFIGS:
            values = walls[case][config]
            samples = resources[case][config]
            summary[case][config] = {
                "median_ms": statistics.median(values),
                "min_ms": min(values),
                "max_ms": max(values),
                "samples_ms": values,
                "median_peak_rss_bytes": int(
                    statistics.median(item["peak_rss_bytes"] for item in samples)
                ),
                "instructions_retired": samples[0]["instructions_retired"],
                "binary_bytes": executable(config, case).stat().st_size,
            }
    return summary


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--scatto", type=Path, default=ROOT / "target/release/scatto")
    parser.add_argument("--rounds", type=int, default=21)
    parser.add_argument("--executions", type=int, default=3)
    parser.add_argument("--warmups", type=int, default=3)
    parser.add_argument("--skip-build", action="store_true")
    parser.add_argument(
        "--output",
        type=Path,
        default=ROOT / "benches/raw/realistic-cross-language.json",
    )
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("--rounds must be at least 1")
    if args.executions < 1:
        parser.error("--executions must be at least 1")
    if args.warmups < 0:
        parser.error("--warmups must be non-negative")
    args.scatto = args.scatto.resolve()
    if not args.skip_build:
        build(args.scatto)
    validate()
    walls, resources = measure(args.rounds, args.executions, args.warmups)
    summary = summarize(walls, resources)
    report = {
        "schema": "scatto-realistic-cross-language-v1",
        "commit": invoke(["git", "rev-parse", "HEAD"], cwd=ROOT).stdout.strip(),
        "host": {"platform": platform.platform(), "machine": platform.machine()},
        "method": {
            "rounds": args.rounds,
            "executions_per_sample": args.executions,
            "warmups": args.warmups,
            "order": "alternating",
            "resource_samples": 5,
            "rss": {
                "Darwin": "/usr/bin/time -l maximum resident set size (bytes)",
                "Linux": (
                    "/usr/bin/time -v Maximum resident set size (kbytes), "
                    "converted to bytes"
                ),
            }[platform.system()],
        },
        "expected_stdout": EXPECTED,
        "summary": summary,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print("case\tScatto ms\tRust ms\tGo ms\tScatto RSS\tRust RSS\tGo RSS")
    for case in CASES:
        row = summary[case]
        print(
            f"{case}\t{row['Scatto']['median_ms']:.3f}\t"
            f"{row['Rust']['median_ms']:.3f}\t{row['Go']['median_ms']:.3f}\t"
            f"{row['Scatto']['median_peak_rss_bytes'] / 1048576:.2f} MiB\t"
            f"{row['Rust']['median_peak_rss_bytes'] / 1048576:.2f} MiB\t"
            f"{row['Go']['median_peak_rss_bytes'] / 1048576:.2f} MiB"
        )
    print(f"raw: {args.output}")


if __name__ == "__main__":
    main()
