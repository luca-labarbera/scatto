#!/usr/bin/env python3
"""Measure SQLite adapter handle-lookup cache on/off with identical Scatto code."""

from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import os
import random
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from run import expected_scalar, host_details, run_child


ROOT = Path(__file__).resolve().parent
FIXTURE = ROOT / "scatto"


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def execute_sample(
    binary: Path,
    project: Path,
    policy_env: dict[str, str],
    mode: str,
    seed_hash: str,
    expected: dict,
    sample_index: int,
) -> dict:
    database = project / "data" / "bench.db"
    shutil.copyfile(project / "data" / "seed.db", database)
    before_hash = sha256(database)
    result = run_child(
        [str(binary), "./data/bench.db", "--timed", "--scalar-read"],
        database,
        project / f"stdout-{sample_index}-{mode}.txt",
        project / f"stderr-{sample_index}-{mode}.txt",
        language="scatto_scalar",
        append_db_path=False,
        cwd=project,
        extra_env={**policy_env, "SCATTO_SQLITE_HANDLE_CACHE": mode},
        clear_env=True,
    )
    actual = result["result"]
    if result["exit_code"] != 0 or result["parse_error"] or actual is None:
        raise RuntimeError(
            f"Scatto registry-cache={mode} sample {sample_index}: "
            f"exit={result['exit_code']} stderr={result['stderr']!r} "
            f"parse={result['parse_error']!r}"
        )
    if {key: actual.get(key) for key in expected} != expected:
        raise RuntimeError(
            f"checksum mismatch for registry-cache={mode}: "
            f"expected={expected!r}, actual={actual!r}"
        )
    after_hash = sha256(database)
    if before_hash != seed_hash or after_hash != seed_hash:
        raise RuntimeError(f"read-only benchmark database changed in mode {mode}")
    return {
        "mode": mode,
        "wall_seconds": result["wall_seconds"],
        "cpu_seconds": result["cpu_seconds"],
        "peak_rss_bytes": result["peak_rss_bytes"],
        "sqlite_version": actual["sqlite_version"],
        "sqlite_source_id": actual["sqlite_source_id"],
        "read_checksum": actual["read_checksum"],
        "database_sha256_before": before_hash,
        "database_sha256_after": after_hash,
    }


def bootstrap_interval(values: list[float], seed: int) -> list[float]:
    rng = random.Random(seed)
    medians = sorted(
        statistics.median(rng.choices(values, k=len(values))) for _ in range(10_000)
    )
    return [medians[249], medians[9_749]]


def fixture_policy_env(project: Path) -> dict[str, str]:
    manifest = (project / "scatto.toml").read_text(encoding="utf-8")
    if 'args = true' not in manifest or 'filesystem_read = ["./data"]' not in manifest:
        raise RuntimeError("benchmark fixture manifest no longer matches the restricted policy")
    if 'filesystem_write = ["./data"]' not in manifest or "env = [" in manifest:
        raise RuntimeError("benchmark fixture must keep write root local and request no ambient env")
    data_root = (project / "data").resolve(strict=True)
    return {
        "SCATTO_FS_READ_ROOT_0": str(data_root),
        "SCATTO_FS_READ_ROOT_COUNT": "1",
        "SCATTO_FS_WRITE_ROOT_0": str(data_root),
        "SCATTO_FS_WRITE_ROOT_COUNT": "1",
        "SCATTO_ENV_ACCESS_COUNT": "0",
        "SCATTO_ENV_ARGS_ALLOWED": "1",
    }


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--profile", choices=("quick", "full"), default="quick")
    parser.add_argument("--samples", type=int)
    parser.add_argument("--warmups", type=int)
    parser.add_argument(
        "--scatto-bin",
        type=Path,
        default=Path(os.environ.get("SCATTO_BIN", ROOT.parent.parent / "target/release/scatto")),
    )
    parser.add_argument(
        "--runtime-archive",
        type=Path,
        default=Path(os.environ.get("SCATTO_RUNTIME_ARCHIVE", ROOT.parent.parent / "target/release/libscatto_runtime.a")),
    )
    parser.add_argument(
        "--adapter-archive",
        type=Path,
        default=Path(os.environ.get("SCATTO_SQLITE_ADAPTER_ARCHIVE", "")),
        required=os.environ.get("SCATTO_SQLITE_ADAPTER_ARCHIVE") is None,
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=Path("benches/raw/sqlite-handle-cache-ab-2026-12-02.json"),
    )
    args = parser.parse_args()
    sample_count = args.samples or (5 if args.profile == "quick" else 20)
    warmups = args.warmups if args.warmups is not None else (3 if args.profile == "quick" else 20)
    if sample_count < 1 or warmups < 0:
        parser.error("samples must be positive and warmups non-negative")

    compiler = args.scatto_bin.resolve()
    runtime = args.runtime_archive.resolve()
    adapter = args.adapter_archive.resolve()
    for path in (compiler, runtime, adapter):
        if not path.is_file():
            parser.error(f"missing release artifact: {path}")

    with tempfile.TemporaryDirectory(prefix="scatto-sqlite-handle-cache-") as temp_name:
        temp = Path(temp_name)
        project = temp / "scatto-project"
        shutil.copytree(
            FIXTURE,
            project,
            ignore=shutil.ignore_patterns("data", "dist", ".scatto"),
        )
        data_dir = project / "data"
        data_dir.mkdir()
        seed = temp / "seed.db"
        subprocess.run(
            [sys.executable, str(ROOT / "seed.py"), "--output", str(seed)],
            check=True,
            stdout=subprocess.DEVNULL,
        )
        seed_hash = sha256(seed)
        shutil.copyfile(seed, data_dir / "seed.db")

        scatto_home = temp / "scatto-home"
        build_env = os.environ.copy()
        build_env.update(
            {
                "SCATTO_HOME": str(scatto_home),
                "SCATTO_RUNTIME_ARCHIVE": str(runtime),
                "SCATTO_SQLITE_ADAPTER_ARCHIVE": str(adapter),
            }
        )
        build_started = time.perf_counter_ns()
        subprocess.run(
            [str(compiler), "build", "--release", "--offline"],
            cwd=project,
            env=build_env,
            check=True,
            stdout=subprocess.DEVNULL,
        )
        build_seconds = (time.perf_counter_ns() - build_started) / 1e9
        binary = project / "dist/program"
        policy_env = fixture_policy_env(project)
        expected = expected_scalar(seed)

        # Probe both modes before timing, including engine identity and read-only safety.
        probe = {}
        for index, mode in enumerate(("0", "1")):
            probe[mode] = execute_sample(
                binary, project, policy_env, mode, seed_hash, expected, f"probe-{index}"
            )
        for field in ("sqlite_version", "sqlite_source_id", "read_checksum"):
            if probe["0"][field] != probe["1"][field]:
                raise RuntimeError(f"registry-cache modes disagree on {field}")

        warmup_rows = []
        samples = []
        paired_speedups = []
        for index in range(warmups + sample_count):
            order = ["0", "1"] if index % 2 == 0 else ["1", "0"]
            results = {
                mode: execute_sample(
                    binary, project, policy_env, mode, seed_hash, expected, index
                )
                for mode in order
            }
            row = {
                "round": index + 1,
                "order": order,
                "off": results["0"],
                "on": results["1"],
                "paired_speedup": results["0"]["wall_seconds"]
                / results["1"]["wall_seconds"],
            }
            if index < warmups:
                warmup_rows.append(row)
            else:
                samples.append(row)
                paired_speedups.append(row["paired_speedup"])

        report = {
            "schema": "scatto-sqlite-threadlocal-registry-cache-ab-v1",
            "recorded_at_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
            "host": host_details(),
            "runtime_abi": "0.33.0",
            "sqlite_adapter_abi": 3,
            "seed_database_sha256": seed_hash,
            "database_bytes": seed.stat().st_size,
            "scatto": {
                "compiler": str(compiler),
                "compiler_sha256": sha256(compiler),
                "compiler_build_seconds": build_seconds,
                "runtime_archive_sha256": sha256(runtime),
                "sqlite_adapter_archive_sha256": sha256(adapter),
                "program_sha256": sha256(binary),
            },
            "engine": {
                "sqlite_version": probe["1"]["sqlite_version"],
                "sqlite_source_id": probe["1"]["sqlite_source_id"],
            },
            "workload": {
                "profile": "cached-scalar-v1",
                "operations_per_process": 2000,
                "read_checksum": expected["read_checksum"],
                "process_startup_included": True,
                "database_copy_and_compiler_build_excluded": True,
                "database_read_only_hash_checked_every_sample": True,
            },
            "switch": {
                "name": "SCATTO_SQLITE_HANDLE_CACHE",
                "off": "0",
                "on": "1",
                "cache_read_once_per_process": True,
                "remaining_per_connection_mutex": True,
                "stale_handles_checked_against_live_database_option": True,
            },
            "sample_policy": {
                "warmups": warmups,
                "measured_samples": sample_count,
                "order": "alternating",
                "timing": "per-child wait4; startup/open/version probe/query loop/close included",
            },
            "warmups_raw": warmup_rows,
            "samples_raw": samples,
            "summary": {
                "off_median_wall_seconds": statistics.median(
                    row["off"]["wall_seconds"] for row in samples
                ),
                "on_median_wall_seconds": statistics.median(
                    row["on"]["wall_seconds"] for row in samples
                ),
                "paired_speedup_median": statistics.median(paired_speedups),
                "paired_speedup_bootstrap_95_interval": bootstrap_interval(
                    paired_speedups, 20_261_202 + sample_count + warmups
                ),
                "off_median_cpu_seconds": statistics.median(
                    row["off"]["cpu_seconds"] for row in samples
                ),
                "on_median_cpu_seconds": statistics.median(
                    row["on"]["cpu_seconds"] for row in samples
                ),
                "off_median_peak_rss_bytes": int(
                    statistics.median(row["off"]["peak_rss_bytes"] for row in samples)
                ),
                "on_median_peak_rss_bytes": int(
                    statistics.median(row["on"]["peak_rss_bytes"] for row in samples)
                ),
            },
        }
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
        print(json.dumps(report["summary"], sort_keys=True))
        print(f"raw report: {args.output}")


if __name__ == "__main__":
    main()
