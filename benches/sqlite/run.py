#!/usr/bin/env python3
"""Build and run alternating, correctness-checked SQLite benchmark samples."""

import argparse
import datetime
import importlib.util
import hashlib
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent
NATIVE_LANGS = ("python", "rust", "go")
LANGS = (*NATIVE_LANGS, "scatto")


def command(*args, cwd=None):
    subprocess.run(args, cwd=cwd, check=True, stdout=subprocess.DEVNULL)


def sqlite_system_paths() -> tuple[Path, Path]:
    if sys.platform == "darwin":
        prefix = Path(subprocess.check_output(("brew", "--prefix", "sqlite"), text=True).strip())
        return prefix / "lib", prefix / "include"
    lib_dir = Path(subprocess.check_output(("pkg-config", "--variable=libdir", "sqlite3"), text=True).strip())
    include_dir = Path(subprocess.check_output(("pkg-config", "--variable=includedir", "sqlite3"), text=True).strip())
    return lib_dir, include_dir


def build(sqlite_lib_dir: Path, sqlite_include_dir: Path, languages: tuple[str, ...]) -> dict[str, list[str]]:
    command("cargo", "generate-lockfile", "--offline", cwd=ROOT / "rust")
    rust_env = os.environ.copy()
    rust_env["SQLITE3_LIB_DIR"] = str(sqlite_lib_dir)
    rust_env["SQLITE3_INCLUDE_DIR"] = str(sqlite_include_dir)
    rust_env["LIBSQLITE3_SYS_USE_PKG_CONFIG"] = "0"
    subprocess.run(("cargo", "build", "--release", "--locked", "--offline"), cwd=ROOT / "rust", check=True, stdout=subprocess.DEVNULL, env=rust_env)
    command("go", "mod", "tidy", cwd=ROOT / "go")
    command("go", "build", "-tags", "libsqlite3", "-trimpath", "-o", str(ROOT / "go" / "sqlite-bench"), ".", cwd=ROOT / "go")
    commands = {
        "python": [sys.executable, str(ROOT / "python" / "main.py")],
        "rust": [str(ROOT / "rust" / "target" / "release" / "scatto-sqlite-bench-rust")],
        "go": [str(ROOT / "go" / "sqlite-bench")],
    }
    if "scatto" in languages:
        required = ("SCATTO_BIN", "SCATTO_RUNTIME_ARCHIVE", "SCATTO_SQLITE_ADAPTER_ARCHIVE")
        missing = [key for key in required if not os.environ.get(key)]
        if missing:
            raise RuntimeError(f"Scatto run requires environment variables: {', '.join(missing)}")
        commands["scatto"] = [
            os.environ["SCATTO_BIN"], "run", "--restricted",
            "--allow", "filesystem_read", "--allow", "filesystem_write", "--allow", "env",
            "--", "./data/bench.db",
        ]
    return commands


def run_child(argv: list[str], db_path: Path, output_path: Path, error_path: Path, *, language: str, append_db_path: bool = True, cwd: Path | None = None, extra_env: dict[str, str] | None = None) -> dict:
    started = time.monotonic_ns()
    pid = os.fork()
    if pid == 0:
        out_fd = os.open(output_path, os.O_CREAT | os.O_WRONLY | os.O_TRUNC, 0o600)
        err_fd = os.open(error_path, os.O_CREAT | os.O_WRONLY | os.O_TRUNC, 0o600)
        os.dup2(out_fd, 1)
        os.dup2(err_fd, 2)
        os.close(out_fd)
        os.close(err_fd)
        env = os.environ.copy()
        env.update({"LC_ALL": "C", "TZ": "UTC"})
        env.update(extra_env or {})
        if cwd is not None:
            os.chdir(cwd)
        exec_argv = [*argv, str(db_path)] if append_db_path else argv
        os.execvpe(exec_argv[0], exec_argv, env)
    _, status, usage = os.wait4(pid, 0)
    elapsed = (time.monotonic_ns() - started) / 1e9
    stdout = output_path.read_text(encoding="utf-8", errors="replace").strip() if output_path.exists() else ""
    stderr = error_path.read_text(encoding="utf-8", errors="replace").strip() if error_path.exists() else ""
    if os.WIFEXITED(status):
        exit_code = os.WEXITSTATUS(status)
    else:
        exit_code = 128 + os.WTERMSIG(status)
    rss = usage.ru_maxrss if sys.platform == "darwin" else usage.ru_maxrss * 1024
    result = None
    parse_error = None
    if language == "scatto" and stdout:
        lines = [line for line in stdout.splitlines() if line]
        try:
            if len(lines) != 6:
                raise ValueError(f"expected 6 output lines, got {len(lines)}")
            result = {
                "sqlite_version": lines[0],
                "read_checksum": int(lines[1]),
                "row_count": int(lines[2]),
                "sum": int(lines[3]),
                "probe_amount": int(lines[4]),
                "probe_note": lines[5],
            }
        except ValueError as exc:
            parse_error = f"invalid Scatto output: {exc}"
    elif stdout:
        try:
            result = json.loads(stdout)
        except json.JSONDecodeError as exc:
            parse_error = f"invalid JSON output: {exc}"
    return {
        "exit_code": exit_code,
        "wall_seconds": elapsed,
        "cpu_seconds": usage.ru_utime + usage.ru_stime,
        "peak_rss_bytes": rss,
        "result": result,
        "stderr": stderr,
        "parse_error": parse_error,
    }


def expected(seed: Path) -> dict:
    import sqlite3

    db = sqlite3.connect(f"file:{seed}?mode=ro", uri=True)
    checksum = 0
    for i in range(2_000):
        row_id = (i * 7_919) % 10_000 + 1
        checksum += db.execute(
            "SELECT amount FROM bench_rows WHERE id = ? AND kind = ?",
            (row_id, row_id % 17),
        ).fetchone()[0]
    initial_sum = db.execute("SELECT sum(amount) FROM bench_rows").fetchone()[0]
    inserted_sum = sum(((10_001 + i) * 37 + 11) % 10_007 for i in range(128))
    db.close()
    return {
        "read_checksum": checksum,
        "row_count": 10_128,
        "sum": initial_sum + inserted_sum + 128 * 7,
        "probe_amount": ((1 * 37 + 11) % 10_007) + 7,
        "probe_note": "record-00001-u",
    }


def nearest_rank(values: list[float], percentile: int) -> float:
    values = sorted(values)
    index = max(0, (percentile * len(values) + 99) // 100 - 1)
    return values[index]


def summarize(samples: list[dict]) -> dict:
    ok = [s for s in samples if s["status"] == "ok"]
    walls = [s["wall_seconds"] for s in ok]
    cpu = [s["cpu_seconds"] for s in ok]
    rss = [s["peak_rss_bytes"] for s in ok]
    return {
        "status": "ok" if len(ok) == len(samples) else "failed",
        "samples": len(samples),
        "median_wall_seconds": statistics.median(walls) if walls else None,
        "p95_wall_seconds_nearest_rank": nearest_rank(walls, 95) if walls else None,
        "min_wall_seconds": min(walls) if walls else None,
        "max_wall_seconds": max(walls) if walls else None,
        "median_cpu_seconds": statistics.median(cpu) if cpu else None,
        "median_peak_rss_bytes": statistics.median(rss) if rss else None,
    }


def host_details() -> dict:
    details = {"system": platform.platform(), "machine": platform.machine(), "processor": platform.processor()}
    if sys.platform == "darwin":
        cpu = subprocess.run(("sysctl", "-n", "machdep.cpu.brand_string"), capture_output=True, text=True)
        memory = subprocess.run(("sysctl", "-n", "hw.memsize"), capture_output=True, text=True)
        power = subprocess.run(("pmset", "-g", "batt"), capture_output=True, text=True)
        details["cpu_model"] = cpu.stdout.strip() or None
        details["memory_bytes"] = int(memory.stdout.strip()) if memory.returncode == 0 else None
        details["power_source_observation"] = power.stdout.strip() or "unavailable"
    elif sys.platform.startswith("linux"):
        cpuinfo = Path("/proc/cpuinfo").read_text(encoding="utf-8", errors="replace") if Path("/proc/cpuinfo").exists() else ""
        model = next((line.split(":", 1)[1].strip() for line in cpuinfo.splitlines() if line.startswith(("model name", "Hardware")) and ":" in line), None)
        meminfo = Path("/proc/meminfo").read_text(encoding="utf-8", errors="replace") if Path("/proc/meminfo").exists() else ""
        memory_kib = next((int(line.split()[1]) for line in meminfo.splitlines() if line.startswith("MemTotal:")), None)
        details["cpu_model"] = model
        details["memory_bytes"] = memory_kib * 1024 if memory_kib else None
        details["power_source_observation"] = "not collected"
    return details


def linked_sqlite_path(binary: Path) -> str:
    if sys.platform == "darwin":
        output = subprocess.check_output(("otool", "-L", str(binary)), text=True)
        candidates = [line.strip().split(" (", 1)[0] for line in output.splitlines()[1:] if "libsqlite3" in line]
    else:
        output = subprocess.check_output(("ldd", str(binary)), text=True)
        candidates = [line.split("=>", 1)[1].strip().split(" (", 1)[0] for line in output.splitlines() if "libsqlite3" in line and "=>" in line]
    return str(Path(candidates[0]).resolve()) if candidates else "static-or-unresolved"


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--profile", choices=("quick", "full"), default="quick")
    parser.add_argument("--languages", default=",".join(NATIVE_LANGS))
    parser.add_argument("--seed-db", type=Path)
    parser.add_argument("--output-dir", type=Path, default=ROOT / "results")
    parser.add_argument("--samples", type=int)
    parser.add_argument("--warmups", type=int)
    args = parser.parse_args()
    languages = tuple(x.strip() for x in args.languages.split(",") if x.strip())
    if not languages or any(x not in LANGS for x in languages):
        parser.error(f"languages must be selected from {','.join(LANGS)}")
    sample_count = args.samples or (5 if args.profile == "quick" else 10)
    warmups = args.warmups if args.warmups is not None else (3 if args.profile == "quick" else 20)
    if sample_count < 1 or warmups < 0:
        parser.error("sample count must be positive and warmups non-negative")
    if not sys.platform.startswith(("darwin", "linux")):
        parser.error("wait4 RSS measurement is supported only on macOS and Linux")

    args.output_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="scatto-sqlite-bench-") as temp_dir:
        temp = Path(temp_dir)
        seed = args.seed_db or (temp / "seed.db")
        if args.seed_db is None:
            command(sys.executable, str(ROOT / "seed.py"), "--output", str(seed))
        else:
            seed = args.seed_db.resolve()
        seed_hash = hashlib.sha256(seed.read_bytes()).hexdigest()
        sqlite_lib_dir, sqlite_include_dir = sqlite_system_paths()
        if "scatto" in languages:
            required = ("SCATTO_BIN", "SCATTO_RUNTIME_ARCHIVE", "SCATTO_SQLITE_ADAPTER_ARCHIVE")
            missing = [key for key in required if not os.environ.get(key)]
            if missing:
                parser.error(f"Scatto run requires environment variables: {', '.join(missing)}")
        try:
            commands = build(sqlite_lib_dir, sqlite_include_dir, languages)
        except RuntimeError as exc:
            parser.error(str(exc))
        if "scatto" in languages:
            scatto_project = temp / "scatto-project"
            shutil.copytree(ROOT / "scatto", scatto_project, ignore=shutil.ignore_patterns("data", "dist", ".scatto"))
            (scatto_project / "data").mkdir()
        else:
            scatto_project = ROOT / "scatto"
        scatto_home = temp / "scatto-home"
        scatto_home.mkdir(exist_ok=True)
        python_extension = Path(importlib.util.find_spec("_sqlite3").origin)
        sqlite_library_paths = {
            "python": linked_sqlite_path(python_extension),
            "rust": linked_sqlite_path(Path(commands["rust"][0])),
            "go": linked_sqlite_path(Path(commands["go"][0])),
        }
        expected_result = expected(seed)
        manifest = {
            "recorded_at_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
            "profile": "autocommit-v1",
            "sample_policy": {"warmups_per_language": warmups, "measured_samples_per_language": sample_count},
            "host": host_details(),
            "python": sys.version.split()[0],
            "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
            "go": subprocess.check_output(["go", "version"], text=True).strip(),
            "sqlite_seed_sha256": seed_hash,
            "database_bytes": seed.stat().st_size,
            "sqlite_system_paths": {"library_dir": str(sqlite_lib_dir), "include_dir": str(sqlite_include_dir)},
            "sqlite_library_paths_resolved": sqlite_library_paths,
            "same_sqlite_library_path_across_native_languages": len(set(sqlite_library_paths.values())) == 1,
            "build_commands": {"rust": "SQLITE3_LIB_DIR+SQLITE3_INCLUDE_DIR cargo build --release --locked --offline", "go": "go build -tags libsqlite3 -trimpath; mattn/go-sqlite3 v1.14.32", "python": sys.executable},
            "driver_versions": {"rust": "rusqlite 0.43.0", "go": "github.com/mattn/go-sqlite3 v1.14.32", "python": "stdlib sqlite3"},
            "timing_scope": "single process startup, connect, operations, close; compilation and DB copy excluded",
            "scatto_timing_scope": "restricted scatto run CLI, including cached project build/run overhead",
            "scatto_cache_state": "isolated SCATTO_HOME and temporary project; Scatto warmups prime the project build cache",
            "rss_scope": "per-child wait4 maximum RSS; macOS reports bytes, Linux reports KiB and is normalized to bytes",
            "cache_state": "OS-managed, repeated local database; warmups run before measurements; not cold-page-cache data",
            "scatto": {"status": "pending" if "scatto" in languages else "unsupported", "reason": "requires SCATTO_BIN, SCATTO_RUNTIME_ARCHIVE and SCATTO_SQLITE_ADAPTER_ARCHIVE"},
        }
        raw_path = args.output_dir / "samples.jsonl"
        sample_rows = {lang: [] for lang in languages}
        with raw_path.open("w", encoding="utf-8") as raw:
            order = list(languages)
            for index in range(warmups + sample_count):
                rotated = order[index % len(order):] + order[:index % len(order)]
                for lang in rotated:
                    db_path = scatto_project / "data" / "bench.db" if lang == "scatto" else temp / f"sample-{index}-{lang}.db"
                    shutil.copyfile(seed, db_path)
                    out_path = temp / "stdout.json"
                    err_path = temp / "stderr.txt"
                    measured = run_child(
                        commands[lang], db_path, out_path, err_path,
                        language=lang,
                        append_db_path=lang != "scatto",
                        cwd=scatto_project if lang == "scatto" else None,
                        extra_env={"SCATTO_HOME": str(scatto_home)} if lang == "scatto" else None,
                    )
                    actual = measured.pop("result")
                    expected_fields = expected_result
                    actual_fields = {key: actual.get(key) for key in expected_fields} if actual else None
                    status = "ok"
                    reason = None
                    if measured["exit_code"] != 0:
                        status, reason = "failed", measured["stderr"] or f"exit {measured['exit_code']}"
                    elif measured["parse_error"] or actual is None:
                        status, reason = "failed", measured["parse_error"] or "missing JSON output"
                    elif actual_fields != expected_fields:
                        status, reason = "failed", f"oracle mismatch expected={expected_fields} actual={actual_fields}"
                    elif index >= warmups and sample_rows[lang] and actual["sqlite_version"] != sample_rows[lang][0]["sqlite_version"]:
                        status, reason = "failed", "SQLite version changed within one language"
                    row = {"language": lang, "sample_index": index - warmups, "warmup": index < warmups, "status": status, "reason": reason, **measured, "sqlite_version": actual.get("sqlite_version") if actual else None}
                    if index >= warmups:
                        sample_rows[lang].append(row)
                    raw.write(json.dumps(row, sort_keys=True) + "\n")
                    raw.flush()
            versions = {s["sqlite_version"] for rows in sample_rows.values() for s in rows if s.get("sqlite_version")}
            native_versions = {s["sqlite_version"] for lang, rows in sample_rows.items() if lang in NATIVE_LANGS for s in rows if s.get("sqlite_version")}
            manifest["sqlite_versions_observed"] = sorted(versions)
            manifest["native_sqlite_versions_observed"] = sorted(native_versions)
            native_selected = set(languages).intersection(NATIVE_LANGS)
            manifest["same_sqlite_version_across_native_languages"] = len(native_versions) == 1 if native_selected else None
            manifest["comparison_groups_by_sqlite_version"] = {
                version: sorted({lang for lang, rows in sample_rows.items() if any(s.get("sqlite_version") == version for s in rows)})
                for version in sorted(versions)
            }
            native_engine_equivalent = bool(native_selected) and manifest["same_sqlite_library_path_across_native_languages"] and manifest["same_sqlite_version_across_native_languages"]
            scatto_versions = {s["sqlite_version"] for s in sample_rows.get("scatto", []) if s.get("sqlite_version")}
            manifest["scatto_matches_native_sqlite_version"] = (scatto_versions == native_versions) if scatto_versions else None
            manifest["native_languages_comparable"] = native_engine_equivalent
            manifest["scatto_comparable_by_sqlite_version"] = (scatto_versions == native_versions) if scatto_versions else None
            manifest["comparison_note"] = "Python, Rust and Go use the verified shared library. Scatto's SQLite version and CLI build/run overhead are reported separately; do not make a direct claim unless its engine and timing scope match."
            manifest["results"] = {lang: summarize(rows) for lang, rows in sample_rows.items()}
            if "scatto" not in languages:
                manifest["results"]["scatto"] = {"status": "unsupported", "samples": 0}
            else:
                scatto_versions = {s["sqlite_version"] for s in sample_rows["scatto"] if s.get("sqlite_version")}
                manifest["scatto"].update({
                    "status": manifest["results"]["scatto"]["status"],
                    "reason": None if manifest["results"]["scatto"]["status"] == "ok" else "Inspect the corresponding raw sample for the failure reason.",
                    "sqlite_versions_observed": sorted(scatto_versions),
                    "program_sqlite_library_path": linked_sqlite_path(scatto_project / "dist" / "program") if (scatto_project / "dist" / "program").is_file() else "unavailable",
                })
            manifest_path = args.output_dir / "manifest.json"
            manifest_path.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        print(manifest_path)
        for language, summary in manifest["results"].items():
            print(f"{language}: {summary}")
        if set(languages).intersection(NATIVE_LANGS) and not manifest["native_languages_comparable"]:
            raise SystemExit("Python/Rust/Go SQLite engine differs; see manifest and raw samples")
        if any(s["status"] != "ok" for rows in sample_rows.values() for s in rows):
            raise SystemExit("one or more measured samples failed correctness or execution")


if __name__ == "__main__":
    main()
