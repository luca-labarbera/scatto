#!/usr/bin/env python3
"""Build and compare proof-gated Map workloads across cardinalities."""

import argparse
import hashlib
import json
import platform
import statistics
import subprocess
import time
from pathlib import Path


MODES = ["baseline", "prior", "candidate", "rust", "go"]


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def file_hash(path: Path) -> str:
    return sha256(path.read_bytes())


def run(command: list[str], cwd: Path | None = None, env: dict | None = None) -> None:
    subprocess.run(command, cwd=cwd, env=env, check=True)


def run_once(path: Path, args: list[str]) -> tuple[int, bytes]:
    started = time.perf_counter_ns()
    result = subprocess.run([str(path), *args], capture_output=True, check=False)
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


def expected_checksum(cardinality: int, repetitions: int) -> int:
    return sum(index % 11 for index in range(cardinality)) * repetitions


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--baseline-compiler", type=Path, required=True)
    parser.add_argument("--baseline-runtime", type=Path, required=True)
    parser.add_argument("--prior-compiler", type=Path, required=True)
    parser.add_argument("--prior-runtime", type=Path, required=True)
    parser.add_argument("--candidate-compiler", type=Path, required=True)
    parser.add_argument("--candidate-runtime", type=Path, required=True)
    parser.add_argument("--baseline-commit", required=True)
    parser.add_argument("--prior-commit", required=True)
    parser.add_argument("--candidate-commit", required=True)
    parser.add_argument("--build-root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--samples", type=int, default=10)
    parser.add_argument("--warmup-rounds", type=int, default=3)
    args = parser.parse_args()

    root = args.build_root.resolve()
    root.mkdir(parents=True, exist_ok=True)
    template = Path("benches/opt/map_growth/scatto/template.sctt").read_text()
    rust_source = Path("benches/opt/map_growth/rust/sweep.rs")
    go_source = Path("benches/opt/map_growth/go/sweep.go")
    rust_bin = root / "map-growth-rust-sweep"
    go_bin = root / "map-growth-go-sweep"
    run(["rustc", "-C", "opt-level=3", "-C", "target-cpu=native", str(rust_source), "-o", str(rust_bin)])
    go_env = dict(__import__("os").environ)
    go_env["GOCACHE"] = str(root / "go-cache")
    run(["go", "build", "-trimpath", "-ldflags=-s -w", "-o", str(go_bin), str(go_source)], env=go_env)

    builds = {}
    source_hashes = {"scatto_template": sha256(template.encode())}
    specifications = [(32, 1), (256, 1), (4000, 1), (16000, 1), (4000, 8)]
    toolchains = {
        "baseline": (args.baseline_compiler, args.baseline_runtime),
        "prior": (args.prior_compiler, args.prior_runtime),
        "candidate": (args.candidate_compiler, args.candidate_runtime),
    }
    for mode, (compiler, runtime) in toolchains.items():
        mode_builds = {}
        for cardinality, repetitions in specifications:
            name = f"n{cardinality}-r{repetitions}"
            project = root / mode / name
            (project / "src").mkdir(parents=True, exist_ok=True)
            source = template.replace("@CARDINALITY@", str(cardinality)).replace(
                "@REPETITIONS@", str(repetitions)
            )
            source_path = project / "src" / "main.sctt"
            source_path.write_text(source)
            (project / "scatto.toml").write_text(
                "[package]\nname = \"map_growth_sweep\"\nversion = \"0.1.0\"\n"
                "edition = \"2026\"\nkind = \"bin\"\n"
            )
            source_hashes[f"{mode}_{name}"] = sha256(source.encode())
            scatto_home = root / "scatto-home" / mode
            env = dict(__import__("os").environ)
            env["SCATTO_HOME"] = str(scatto_home)
            env["SCATTO_RUNTIME_ARCHIVE"] = str(runtime.resolve())
            env["SCATTO_OPT_MAP_UNIQUE"] = "0" if mode == "baseline" else "1"
            run([str(compiler.resolve()), "build", "--release"], cwd=project, env=env)
            mode_builds[name] = {
                "executable": project / "dist" / "program",
                "scatto_home": scatto_home,
                "cardinality": cardinality,
                "repetitions": repetitions,
            }
        builds[mode] = mode_builds

    run_specs = []
    for cardinality, repetitions in specifications:
        name = f"n{cardinality}-r{repetitions}"
        binaries = {
            "baseline": builds["baseline"][name]["executable"].resolve(),
            "prior": builds["prior"][name]["executable"].resolve(),
            "candidate": builds["candidate"][name]["executable"].resolve(),
            "rust": rust_bin.resolve(),
            "go": go_bin.resolve(),
        }
        reference_arguments = [str(cardinality), str(repetitions)]
        expected = f"{expected_checksum(cardinality, repetitions)}\n".encode()
        run_specs.append(
            {
                "name": name,
                "cardinality": cardinality,
                "repetitions": repetitions,
                "arguments": {
                    "baseline": [],
                    "prior": [],
                    "candidate": [],
                    "rust": reference_arguments,
                    "go": reference_arguments,
                },
                "expected": expected,
                "binaries": binaries,
            }
        )

    warmups = []
    samples = []
    for spec in run_specs:
        order = MODES
        for index in range(args.warmup_rounds):
            round_order = rotate(order, index)
            outputs = {}
            for mode in round_order:
                _, outputs[mode] = run_once(
                    spec["binaries"][mode], spec["arguments"][mode]
                )
            if any(output != spec["expected"] for output in outputs.values()):
                raise RuntimeError(f"warmup mismatch {spec['name']}: {outputs!r}")
            warmups.append({"workload": spec["name"], "round": index + 1, "order": round_order})
        for index in range(args.samples):
            round_order = rotate(order, index)
            timings = {}
            outputs = {}
            for mode in round_order:
                timings[mode], outputs[mode] = run_once(
                    spec["binaries"][mode], spec["arguments"][mode]
                )
            if any(output != spec["expected"] for output in outputs.values()):
                raise RuntimeError(f"output mismatch {spec['name']}: {outputs!r}")
            samples.append(
                {
                    "workload": spec["name"],
                    "round": index + 1,
                    "order": round_order,
                    "wall_ns": timings,
                    "output_sha256": {mode: sha256(value) for mode, value in outputs.items()},
                }
            )

    try:
        go_version = subprocess.check_output(["go", "version"], text=True).strip()
    except (OSError, subprocess.CalledProcessError):
        go_version = "unknown"
    result = {
        "schema": "scatto.map-growth.cardinality-sweep.v1",
        "comparison": {
            "baseline_commit": args.baseline_commit,
            "prior_commit": args.prior_commit,
            "candidate_commit": args.candidate_commit,
            "scatto_compiler_sha256": {
                mode: file_hash(compiler.resolve()) for mode, (compiler, _) in toolchains.items()
            },
            "scatto_runtime_sha256": {
                mode: file_hash(runtime.resolve()) for mode, (_, runtime) in toolchains.items()
            },
            "rust_executable_sha256": file_hash(rust_bin),
            "go_executable_sha256": file_hash(go_bin),
            "rust_toolchain": subprocess.check_output(["rustc", "--version"], text=True).strip(),
            "go_toolchain": go_version,
            "samples_per_workload": args.samples,
            "warmup_rounds_per_workload": args.warmup_rounds,
            "timing": "process wall time; includes process startup",
            "scatto_workload_repetitions": "one except n4000-r8 amortized workload",
        },
        "host": {
            "system": platform.platform(),
            "machine": platform.machine(),
            "cpu": subprocess.check_output(
                ["sysctl", "-n", "machdep.cpu.brand_string"], text=True
            ).strip(),
        },
        "source_sha256": source_hashes,
        "binary_sha256": {
            mode: {name: file_hash(data["executable"]) for name, data in values.items()}
            for mode, values in builds.items()
        },
        "scatto_home": {
            mode: str(next(iter(values.values()))["scatto_home"])
            for mode, values in builds.items()
        },
        "workloads": [
            {
                "name": spec["name"],
                "cardinality": spec["cardinality"],
                "repetitions": spec["repetitions"],
                "operations_per_round": spec["cardinality"] * 2 * spec["repetitions"],
                "expected_stdout": spec["expected"].decode(),
                "expected_stdout_sha256": sha256(spec["expected"]),
            }
            for spec in run_specs
        ],
        "warmups": warmups,
        "samples_raw": samples,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, indent=2) + "\n")
    for spec in run_specs:
        timings = [sample["wall_ns"] for sample in samples if sample["workload"] == spec["name"]]
        medians = {
            mode: statistics.median(sample[mode] for sample in timings) / 1e6
            for mode in MODES
        }
        print(f"{spec['name']}: median_ms={medians}")
    print(f"wrote {args.output}")


if __name__ == "__main__":
    main()
