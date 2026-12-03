#!/usr/bin/env python3
"""Build and run alternating, correctness-checked SQLite benchmark samples."""

from __future__ import annotations

import argparse
import datetime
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
CACHED_SCALAR_LANGS = (
    "python", "python_cached", "rust", "rust_cached", "go", "go_prepared",
)
SCALAR_WORKLOADS = {"cached-scalar-v1", "statement-scalar-v1", "statement-int2-v1"}


def native_language(language: str) -> str:
    if language.startswith("python"):
        return "python"
    if language.startswith("rust"):
        return "rust"
    if language.startswith("go"):
        return "go"
    return language

SQLITE_3541_FLAGS = (
    "-DSQLITE_CORE", "-DSQLITE_DEFAULT_FOREIGN_KEYS=1", "-DSQLITE_ENABLE_API_ARMOR",
    "-DSQLITE_ENABLE_COLUMN_METADATA", "-DSQLITE_ENABLE_DBSTAT_VTAB", "-DSQLITE_ENABLE_FTS3",
    "-DSQLITE_ENABLE_FTS3_PARENTHESIS", "-DSQLITE_ENABLE_FTS5", "-DSQLITE_ENABLE_JSON1",
    "-DSQLITE_ENABLE_LOAD_EXTENSION=1", "-DSQLITE_ENABLE_RTREE", "-DSQLITE_ENABLE_STAT4",
    "-DSQLITE_SOUNDEX", "-DSQLITE_THREADSAFE=1", "-DSQLITE_USE_URI", "-DHAVE_USLEEP=1",
    "-DHAVE_ISNAN", "-D_POSIX_THREAD_SAFE_FUNCTIONS",
)


def command(*args, cwd=None):
    subprocess.run(args, cwd=cwd, check=True, stdout=subprocess.DEVNULL)


def build_private_sqlite(directory: Path) -> dict:
    crates = sorted(Path.home().glob(".cargo/registry/src/*/libsqlite3-sys-0.40.0/sqlite3"))
    if not crates:
        raise RuntimeError("rusqlite's pinned SQLite 3.54.1 amalgamation is not available in the local Cargo cache")
    source_dir = crates[0]
    source = source_dir / "sqlite3.c"
    header = source_dir / "sqlite3.h"
    version = next((line.split('"')[1] for line in header.read_text(encoding="utf-8").splitlines() if line.startswith("#define SQLITE_VERSION ")), None)
    if version != "3.54.1":
        raise RuntimeError(f"expected bundled SQLite 3.54.1, found {version}")
    include_dir = directory / "include"
    library_dir = directory / "lib"
    include_dir.mkdir(parents=True)
    library_dir.mkdir(parents=True)
    shutil.copyfile(header, include_dir / "sqlite3.h")
    object_file = directory / "sqlite3.o"
    if sys.platform == "darwin":
        library = library_dir / "libsqlite3.dylib"
        compile_source = ("clang", "-O2", "-fPIC", *SQLITE_3541_FLAGS, "-c", str(source), "-o", str(object_file))
        link_library = ("clang", "-dynamiclib", "-Wl,-install_name,@rpath/libsqlite3.dylib", "-Wl,-current_version,3.54.1", "-Wl,-compatibility_version,9.0.0", str(object_file), "-o", str(library))
    elif sys.platform.startswith("linux"):
        library = library_dir / "libsqlite3.so.0"
        compile_source = ("cc", "-O2", "-fPIC", *SQLITE_3541_FLAGS, "-c", str(source), "-o", str(object_file))
        link_library = ("cc", "-shared", "-Wl,-soname,libsqlite3.so.0", str(object_file), "-o", str(library))
    else:
        raise RuntimeError("the SQLite 3.54.1 private shared-library build supports macOS and Linux")
    subprocess.run(compile_source, check=True, stdout=subprocess.DEVNULL)
    subprocess.run(link_library, check=True, stdout=subprocess.DEVNULL)
    if sys.platform.startswith("linux"):
        (library_dir / "libsqlite3.so").symlink_to(library.name)
    return {
        "version": version,
        "source_dir": str(source_dir),
        "source_sha256": hashlib.sha256(source.read_bytes()).hexdigest(),
        "header_sha256": hashlib.sha256(header.read_bytes()).hexdigest(),
        "compile_flags": list(SQLITE_3541_FLAGS),
        "library_dir": str(library_dir),
        "include_dir": str(include_dir),
        "library_path": str(library),
        "library_sha256": hashlib.sha256(library.read_bytes()).hexdigest(),
    }


def sqlite_loader_env(sqlite: dict) -> dict[str, str]:
    variable = "DYLD_LIBRARY_PATH" if sys.platform == "darwin" else "LD_LIBRARY_PATH"
    inherited = os.environ.get(variable, "")
    value = sqlite["library_dir"] + (os.pathsep + inherited if inherited else "")
    return {variable: value}


def build(sqlite: dict, languages: tuple[str, ...]) -> dict[str, list[str]]:
    command("cargo", "generate-lockfile", "--offline", cwd=ROOT / "rust")
    rust_env = os.environ.copy()
    rust_env["SQLITE3_LIB_DIR"] = sqlite["library_dir"]
    rust_env["SQLITE3_INCLUDE_DIR"] = sqlite["include_dir"]
    rust_env["LIBSQLITE3_SYS_USE_PKG_CONFIG"] = "0"
    rust_env.update(sqlite_loader_env(sqlite))
    subprocess.run(("cargo", "build", "--release", "--locked", "--offline"), cwd=ROOT / "rust", check=True, stdout=subprocess.DEVNULL, env=rust_env)
    go_env = os.environ.copy()
    # Keep benchmark builds reproducible and local: the checked-in go.mod and
    # go.sum are the dependency lock, and missing modules fail instead of
    # being fetched or rewriting those files through `go mod tidy`.
    go_env["GOPROXY"] = "off"
    go_env["GOSUMDB"] = "off"
    subprocess.run(
        (
            "go",
            "build",
            "-mod=readonly",
            "-tags",
            "libsqlite3",
            "-trimpath",
            "-o",
            str(ROOT / "go" / "sqlite-bench"),
            ".",
        ),
        cwd=ROOT / "go",
        check=True,
        stdout=subprocess.DEVNULL,
        env=go_env,
    )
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
        commands["scatto"] = []  # populated with the prebuilt release artifact in main()
    if "rust_cached" in languages:
        commands["rust_cached"] = commands["rust"]
    if "go_prepared" in languages:
        commands["go_prepared"] = commands["go"]
    if "python_cached" in languages:
        commands["python_cached"] = commands["python"]
    return commands


def run_child(argv: list[str], db_path: Path, output_path: Path, error_path: Path, *, language: str, append_db_path: bool = True, cwd: Path | None = None, extra_env: dict[str, str] | None = None, clear_env: bool = False) -> dict:
    started = time.monotonic_ns()
    pid = os.fork()
    if pid == 0:
        out_fd = os.open(output_path, os.O_CREAT | os.O_WRONLY | os.O_TRUNC, 0o600)
        err_fd = os.open(error_path, os.O_CREAT | os.O_WRONLY | os.O_TRUNC, 0o600)
        os.dup2(out_fd, 1)
        os.dup2(err_fd, 2)
        os.close(out_fd)
        os.close(err_fd)
        env = {} if clear_env else os.environ.copy()
        if not clear_env:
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
    if language.startswith("scatto") and stdout:
        lines = [line for line in stdout.splitlines() if line]
        try:
            if language == "scatto_scalar":
                if len(lines) < 3:
                    raise ValueError(f"expected at least 3 scalar output lines, got {len(lines)}")
                result = {
                    "sqlite_version": lines[0],
                    "sqlite_source_id": lines[1],
                    "read_checksum": int(lines[2]),
                    "compile_options": sorted(lines[3:]),
                }
            else:
                if len(lines) < 7:
                    raise ValueError(f"expected at least 7 output lines, got {len(lines)}")
                result = {
                    "sqlite_version": lines[0],
                    "sqlite_source_id": lines[1],
                    "read_checksum": int(lines[2]),
                    "row_count": int(lines[3]),
                    "sum": int(lines[4]),
                    "probe_amount": int(lines[5]),
                    "probe_note": lines[6],
                    "compile_options": sorted(lines[7:]),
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
        "stdout": stdout,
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


def expected_scalar(seed: Path) -> dict:
    import sqlite3

    db = sqlite3.connect(f"file:{seed}?mode=ro", uri=True)
    checksum = 0
    for index in range(2_000):
        row_id = (index * 7_919) % 10_000 + 1
        checksum += db.execute(
            "SELECT amount FROM bench_rows WHERE id = ? AND kind = ?",
            (row_id, row_id % 17),
        ).fetchone()[0]
    db.close()
    return {"read_checksum": checksum}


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


def restricted_env_from_fixture(project: Path) -> dict[str, str]:
    import tomllib

    manifest = tomllib.loads((project / "scatto.toml").read_text(encoding="utf-8"))
    permissions = manifest.get("permissions", {})
    if permissions.get("args") is not True:
        raise RuntimeError("benchmark fixture must request [permissions] args = true")
    if permissions.get("env", []):
        raise RuntimeError("benchmark fixture must not request ambient environment variables")
    env: dict[str, str] = {}
    for capability, prefix in (("filesystem_read", "SCATTO_FS_READ_ROOT_"), ("filesystem_write", "SCATTO_FS_WRITE_ROOT_")):
        roots = sorted(set(permissions.get(capability, [])))
        if not roots:
            raise RuntimeError(f"benchmark fixture must request {capability} roots")
        for index, value in enumerate(roots):
            canonical = (project / value).resolve(strict=True)
            if capability == "filesystem_write" and not canonical.is_dir():
                raise RuntimeError("filesystem_write root must resolve to a directory")
            env[f"{prefix}{index}"] = str(canonical)
        count_name = "SCATTO_FS_READ_ROOT_COUNT" if capability == "filesystem_read" else "SCATTO_FS_WRITE_ROOT_COUNT"
        env[count_name] = str(len(roots))
    # restricted_execution_command sends these exact values when Env is granted
    # and the manifest requests process arguments without env variable names.
    env["SCATTO_ENV_ACCESS_COUNT"] = "0"
    env["SCATTO_ENV_ARGS_ALLOWED"] = "1"
    return env


def verify_native_engines(commands: dict[str, list[str]], seed: Path, temp: Path, sqlite: dict) -> dict:
    probe: dict[str, dict] = {}
    for language in NATIVE_LANGS:
        database = temp / f"engine-probe-{language}.db"
        shutil.copyfile(seed, database)
        measured = run_child(
            commands[language], database, temp / f"engine-{language}.stdout", temp / f"engine-{language}.stderr",
            language=language,
            extra_env={**sqlite_loader_env(sqlite), **({"DYLD_PRINT_LIBRARIES": "1"} if sys.platform == "darwin" else {"LD_DEBUG": "libs"})},
        )
        actual = measured["result"]
        if measured["exit_code"] != 0 or actual is None or measured["parse_error"]:
            raise RuntimeError(f"{language} SQLite loader probe failed: {measured['stderr'] or measured['parse_error']}")
        if actual["sqlite_version"] != sqlite["version"]:
            raise RuntimeError(f"{language} loaded SQLite {actual['sqlite_version']}, expected {sqlite['version']}")
        if sys.platform == "darwin":
            loaded = [line.rsplit(" ", 1)[-1].strip() for line in measured["stderr"].splitlines() if "libsqlite3.dylib" in line]
        else:
            loaded = [line.split("calling init: ", 1)[1].strip() for line in measured["stderr"].splitlines() if "calling init: " in line and "libsqlite3.so" in line]
        actual_paths = sorted({str(Path(path).resolve()) for path in loaded if Path(path).exists()})
        expected_path = str(Path(sqlite["library_path"]).resolve())
        if expected_path not in actual_paths:
            raise RuntimeError(f"{language} did not load the private SQLite library {expected_path}: {actual_paths}")
        probe[language] = {
            "sqlite_version": actual["sqlite_version"],
            "sqlite_source_id": actual["sqlite_source_id"],
            "compile_options": actual["compile_options"],
            "loaded_sqlite_paths": actual_paths,
        }
    source_ids = {row["sqlite_source_id"] for row in probe.values()}
    compile_options = {tuple(row["compile_options"]) for row in probe.values()}
    if len(source_ids) != 1:
        raise RuntimeError("native drivers report different SQLite source ids")
    if len(compile_options) != 1:
        raise RuntimeError("native drivers report different SQLite compile options")
    return probe


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--profile", choices=("quick", "full"), default="quick")
    parser.add_argument("--workload", choices=("autocommit-v1", "cached-scalar-v1", "statement-scalar-v1", "statement-int2-v1"), default="autocommit-v1")
    parser.add_argument("--languages")
    parser.add_argument("--seed-db", type=Path)
    parser.add_argument("--output-dir", type=Path, default=ROOT / "results")
    parser.add_argument("--samples", type=int)
    parser.add_argument("--warmups", type=int)
    args = parser.parse_args()
    if args.languages is None:
        default_languages = NATIVE_LANGS if args.workload == "autocommit-v1" else CACHED_SCALAR_LANGS
        languages = (*default_languages, "scatto") if args.workload in SCALAR_WORKLOADS else default_languages
    else:
        languages = tuple(x.strip() for x in args.languages.split(",") if x.strip())
    allowed_languages = LANGS if args.workload == "autocommit-v1" else (*CACHED_SCALAR_LANGS, "scatto")
    if not languages or any(x not in allowed_languages for x in languages):
        parser.error(f"languages must be selected from {','.join(allowed_languages)}")
    sample_count = args.samples or (5 if args.profile == "quick" else 10)
    warmups = args.warmups if args.warmups is not None else (3 if args.profile == "quick" else 20)
    if sample_count < 1 or warmups < 0:
        parser.error("sample count must be positive and warmups non-negative")
    if not sys.platform.startswith(("darwin", "linux")):
        parser.error("wait4 RSS measurement is supported only on macOS and Linux")

    if "scatto" in languages:
        required = ("SCATTO_BIN", "SCATTO_RUNTIME_ARCHIVE", "SCATTO_SQLITE_ADAPTER_ARCHIVE")
        missing = [key for key in required if not os.environ.get(key)]
        if missing:
            parser.error(f"Scatto release build requires environment variables: {', '.join(missing)}")

    args.output_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="scatto-sqlite-bench-") as temp_dir:
        temp = Path(temp_dir)
        seed = args.seed_db or (temp / "seed.db")
        if args.seed_db is None:
            command(sys.executable, str(ROOT / "seed.py"), "--output", str(seed))
        else:
            seed = args.seed_db.resolve()
        seed_hash = hashlib.sha256(seed.read_bytes()).hexdigest()
        sqlite = build_private_sqlite(temp / "sqlite-3.54.1")
        try:
            commands = build(sqlite, languages)
        except (RuntimeError, subprocess.CalledProcessError) as exc:
            parser.error(f"native benchmark build failed: {exc}")

        if "scatto" in languages:
            scatto_project = temp / "scatto-project"
            scatto_fixture_name = {
                "statement-scalar-v1": "scatto_statement",
                "statement-int2-v1": "scatto_statement_int2",
            }.get(args.workload, "scatto")
            scatto_fixture = ROOT / scatto_fixture_name
            shutil.copytree(scatto_fixture, scatto_project, ignore=shutil.ignore_patterns("data", "dist", ".scatto"))
            (scatto_project / "data").mkdir()
            scatto_home = temp / "scatto-home"
            scatto_home.mkdir()
            build_env = os.environ.copy()
            build_env.update({
                "SCATTO_HOME": str(scatto_home),
                "SCATTO_RUNTIME_ARCHIVE": os.environ["SCATTO_RUNTIME_ARCHIVE"],
                "SCATTO_SQLITE_ADAPTER_ARCHIVE": os.environ["SCATTO_SQLITE_ADAPTER_ARCHIVE"],
            })
            subprocess.run(
                [os.environ["SCATTO_BIN"], "build", "--release", "--offline"],
                cwd=scatto_project, env=build_env, check=True,
            )
            commands["scatto"] = [str(scatto_project / "dist" / "program"), "./data/bench.db"]
            scatto_policy_env = restricted_env_from_fixture(scatto_project)
            scatto_policy_env["SCATTO_ENV_ACCESS_COUNT"] = "0"
        else:
            scatto_project = ROOT / "scatto"
            scatto_home = None
            scatto_policy_env = {}

        expected_result = expected(seed)
        expected_scalar_result = expected_scalar(seed)
        engine_probe = verify_native_engines(commands, seed, temp, sqlite) if any(native_language(lang) in NATIVE_LANGS for lang in languages) else {}
        scatto_engine = None
        scatto_scalar_preflight = None
        if "scatto" in languages:
            # Missing Env grant must deny argument access; exact grants must still deny a DB outside data/.
            denied = run_child(
                [commands["scatto"][0], "./data/denied.db"], scatto_project / "data" / "denied.db",
                temp / "denied.stdout", temp / "denied.stderr", language="scatto",
                append_db_path=False, cwd=scatto_project, clear_env=True,
            )
            if denied["exit_code"] == 0:
                raise RuntimeError(f"Scatto no-Env-grant probe unexpectedly succeeded: exit={denied['exit_code']} stdout={denied['stdout']!r} stderr={denied['stderr']!r}")
            outside = temp / "outside.db"
            denied_path = run_child(
                [commands["scatto"][0], str(outside)], outside, temp / "outside.stdout", temp / "outside.stderr",
                language="scatto", append_db_path=False, cwd=scatto_project,
                extra_env=scatto_policy_env, clear_env=True,
            )
            if outside.exists() or denied_path["stdout"] != "sqlite benchmark failed":
                raise RuntimeError(f"Scatto filesystem policy probe failed: exit={denied_path['exit_code']} outside_exists={outside.exists()} stdout={denied_path['stdout']!r} stderr={denied_path['stderr']!r} parse={denied_path['parse_error']!r}")
            positive_db = scatto_project / "data" / "policy-probe.db"
            shutil.copyfile(seed, positive_db)
            positive = run_child(
                [commands["scatto"][0], "./data/policy-probe.db"], positive_db, temp / "scatto-probe.stdout", temp / "scatto-probe.stderr",
                language="scatto", append_db_path=False, cwd=scatto_project,
                extra_env=scatto_policy_env, clear_env=True,
            )
            actual = positive["result"]
            if positive["exit_code"] != 0 or positive["parse_error"] or actual is None:
                raise RuntimeError(f"Scatto permitted-policy probe failed: exit={positive['exit_code']} stdout={positive['stdout']!r} stderr={positive['stderr']!r} parse={positive['parse_error']!r}")
            scatto_engine = {key: actual[key] for key in ("sqlite_version", "sqlite_source_id", "compile_options")}
            if actual["sqlite_version"] != sqlite["version"]:
                raise RuntimeError(f"Scatto loaded SQLite {actual['sqlite_version']}, expected {sqlite['version']}")
            if any(native_language(lang) in NATIVE_LANGS for lang in languages):
                native = next(iter(engine_probe.values()))
                if scatto_engine["sqlite_source_id"] != native["sqlite_source_id"] or scatto_engine["compile_options"] != native["compile_options"]:
                    raise RuntimeError("Scatto SQLite source id or compile options differ from native benchmark engines")
            if {key: actual.get(key) for key in expected_result} != expected_result:
                raise RuntimeError("Scatto permitted-policy preflight failed the correctness oracle")
            if args.workload in SCALAR_WORKLOADS:
                scalar_db = scatto_project / "data" / "scalar-policy-probe.db"
                shutil.copyfile(seed, scalar_db)
                scalar_hash = hashlib.sha256(scalar_db.read_bytes()).hexdigest()
                scalar_positive = run_child(
                    [commands["scatto"][0], "./data/scalar-policy-probe.db", "--timed", "--scalar-read"],
                    scalar_db, temp / "scatto-scalar-probe.stdout", temp / "scatto-scalar-probe.stderr",
                    language="scatto_scalar", append_db_path=False, cwd=scatto_project,
                    extra_env=scatto_policy_env, clear_env=True,
                )
                scalar_actual = scalar_positive["result"]
                if scalar_positive["exit_code"] != 0 or scalar_positive["parse_error"] or scalar_actual is None:
                    raise RuntimeError(f"Scatto read-only scalar-policy probe failed: exit={scalar_positive['exit_code']} stdout={scalar_positive['stdout']!r} stderr={scalar_positive['stderr']!r} parse={scalar_positive['parse_error']!r}")
                if {key: scalar_actual.get(key) for key in expected_scalar_result} != expected_scalar_result:
                    raise RuntimeError("Scatto read-only scalar-policy probe failed the checksum oracle")
                if scalar_actual["sqlite_source_id"] != scatto_engine["sqlite_source_id"]:
                    raise RuntimeError("Scatto scalar preflight SQLite source id differs from engine preflight")
                if hashlib.sha256(scalar_db.read_bytes()).hexdigest() != scalar_hash:
                    raise RuntimeError("Scatto read-only scalar-policy probe modified its database")
                scatto_scalar_preflight = {
                    "permitted_readonly_root_passed": True,
                    "checksum_oracle_passed": True,
                    "database_unchanged": True,
                }

        binaries = {}
        for lang in languages:
            path = Path(commands[lang][0]) if lang != "python" else Path(commands[lang][0])
            if path.is_file():
                binaries[lang] = {"path": str(path), "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}
        manifest = {
            "recorded_at_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
            "profile": args.workload,
            "sample_policy": {"warmups_per_language": warmups, "measured_samples_per_language": sample_count},
            "host": host_details(),
            "python": sys.version.split()[0],
            "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
            "go": subprocess.check_output(["go", "version"], text=True).strip(),
            "sqlite": sqlite,
            "sqlite_seed_sha256": seed_hash,
            "database_bytes": seed.stat().st_size,
            "native_engine_preflight": engine_probe,
            "scatto_engine_preflight": scatto_engine,
            "binary_hashes": binaries,
            "scatto_artifacts": ({key: {"path": os.environ[key], "sha256": hashlib.sha256(Path(os.environ[key]).read_bytes()).hexdigest()} for key in ("SCATTO_RUNTIME_ARCHIVE", "SCATTO_SQLITE_ADAPTER_ARCHIVE")} if "scatto" in languages else None),
            "driver_versions": {"rust": "rusqlite 0.43.0", "go": "github.com/mattn/go-sqlite3 v1.14.32 (libsqlite3 tag)", "python": "stdlib sqlite3", "scatto": "std.sqlite adapter"},
            "language_variants": list(languages),
            "timing_scope": (
                "single executable startup, read-only SQLite open, version/source query, 2000 parameterized point reads, close; database copy and compiler/build excluded"
                if args.workload in SCALAR_WORKLOADS else
                "single executable startup, SQLite open, mixed operations, close; database copy and compiler/build excluded"
            ),
            "cache_profile_semantics": (
                {
                    "cache_capacity": 1,
                    "scatto": "std.sqlite.query_int2 binds two Int values directly and uses adapter's one-entry per-connection LRU; first prepare miss occurs inside timed point-read loop",
                    "rust": "query_row prepares on every call; rust_cached calls prepare_cached inside loop with capacity 1",
                    "go": "db.QueryRow prepares per call; go_prepared calls db.Prepare inside timed process then reuses Stmt.QueryRow",
                    "python": "cached_statements=0 or 1; sqlite3 connection cache lookup occurs on every execute; version query is evicted by first point query in capacity-1 mode",
                    "prepare_cost": "Connection startup and first point-query preparation/cache miss are timed; no statement is warmed across processes or samples",
                    "lookup_differences": "Idiomatic lookup paths differ: Rust per-call prepare_cached, Go persistent Stmt after one Prepare, Python/Scatto per-call cache lookup",
                }
                if args.workload == "cached-scalar-v1" else
                {
                    "cache_capacity": "64-entry rusqlite per-connection statement cache; one affine D162 Statement handle per process",
                    "scatto": "std.sqlite.prepare validates and primes the SQL cache before the loop; each call resolves the generation-checked handle through the registry to its parent/SQL, executes via the 64-entry rusqlite SQL cache, and decodes SqlValue; using closes the handle at scope exit",
                    "rust": "query_row prepares on every call; rust_cached calls prepare_cached inside loop with capacity 1",
                    "go": "db.QueryRow prepares per call; go_prepared calls db.Prepare inside timed process then reuses Stmt.QueryRow",
                    "python": "cached_statements=0 or 1; sqlite3 connection cache lookup occurs on every execute; version query is evicted by first point query in capacity-1 mode",
                    "prepare_cost": "Scatto's handle creation, SQL validation and initial SQL-cache preparation are timed before the point-read loop; each statement_query resolves the handle via the registry, then looks up SQL in the per-connection cache. Rust/Go/Python prepare or resolve the query according to each named idiomatic variant. No statement is warmed across processes or samples",
                    "lookup_differences": "This measures source-level explicit Scatto Statement reuse against the existing native driver variants, whose preparation and cache policies differ",
                }
                if args.workload == "statement-scalar-v1" else
                {
                    "cache_capacity": "64-entry rusqlite per-connection statement cache; one affine Statement handle per process",
                    "scatto": "std.sqlite.prepare validates and primes the SQL cache before the loop; statement_query_int2 resolves the generation-checked handle through the registry to its parent/SQL, binds two Int values directly, then executes via the 64-entry rusqlite SQL cache and returns a scalar without a row or SqlValue array",
                    "rust": "query_row prepares on every call; rust_cached calls prepare_cached inside loop with capacity 1",
                    "go": "db.QueryRow prepares per call; go_prepared calls db.Prepare inside timed process then reuses Stmt.QueryRow",
                    "python": "cached_statements=0 or 1; sqlite3 connection cache lookup occurs on every execute; version query is evicted by first point query in capacity-1 mode",
                    "prepare_cost": "Scatto's handle creation, SQL validation, and initial SQL-cache preparation are timed before the point-read loop; each call resolves the handle via the registry, then looks up SQL in the per-connection cache. Rust/Go/Python prepare or resolve the query according to each named idiomatic variant. No statement is warmed across processes or samples",
                    "lookup_differences": "This measures source-level explicit Scatto Statement reuse with direct integer bindings and scalar output against the existing native driver variants, whose preparation and cache policies differ",
                }
                if args.workload == "statement-int2-v1" else None
            ),
            "scatto_execution": "release dist/program launched directly; env cleared and only manifest filesystem roots, SCATTO_ENV_ACCESS_COUNT=0 and SCATTO_ENV_ARGS_ALLOWED=1 installed (matching restricted scatto run --allow env policy)",
            "scatto_policy_preflight": {"no_env_grant_denied": True, "outside_filesystem_root_denied": True, "permitted_fixture_oracle_passed": True},
            "scatto_scalar_policy_preflight": scatto_scalar_preflight,
            "rss_scope": "per-child wait4 maximum RSS; macOS reports bytes, Linux reports KiB normalized to bytes",
            "cache_state": "OS-managed, repeated local database; warmups run before measurements; not cold-page-cache data",
        }
        raw_path = args.output_dir / "samples.jsonl"
        sample_rows = {lang: [] for lang in languages}
        with raw_path.open("w", encoding="utf-8") as raw:
            order = list(languages)
            for index in range(warmups + sample_count):
                rotated = order[index % len(order):] + order[:index % len(order)]
                for lang in rotated:
                    is_scatto = lang == "scatto"
                    scalar_workload = args.workload in SCALAR_WORKLOADS
                    db_path = scatto_project / "data" / "bench.db" if is_scatto else temp / f"sample-{index}-{lang}.db"
                    shutil.copyfile(seed, db_path)
                    before_hash = hashlib.sha256(db_path.read_bytes()).hexdigest() if scalar_workload else None
                    out_path = temp / "stdout.json"
                    err_path = temp / "stderr.txt"
                    if scalar_workload:
                        mode_flags = ["--timed", "--scalar-read"]
                        if lang in {"python_cached", "rust_cached", "go_prepared"}:
                            mode_flags.append("--cached")
                        timed_argv = (
                            [commands[lang][0], "./data/bench.db", *mode_flags]
                            if is_scatto else [*commands[lang], *mode_flags]
                        )
                    else:
                        timed_argv = (
                            [commands[lang][0], "./data/bench.db", "--timed"]
                            if is_scatto else [*commands[lang], "--timed"]
                        )
                    run_language = "scatto_scalar" if is_scatto and scalar_workload else lang
                    measured = run_child(
                        timed_argv, db_path, out_path, err_path,
                        language=run_language, append_db_path=not is_scatto,
                        cwd=scatto_project if is_scatto else None,
                        extra_env=scatto_policy_env if is_scatto else (sqlite_loader_env(sqlite) if native_language(lang) in NATIVE_LANGS else {}),
                        clear_env=is_scatto,
                    )
                    actual = measured.pop("result")
                    measured.pop("stdout", None)
                    after_hash = hashlib.sha256(db_path.read_bytes()).hexdigest() if scalar_workload else None
                    expected_fields = expected_scalar_result if scalar_workload else expected_result
                    actual_fields = {key: actual.get(key) for key in expected_fields} if actual else None
                    status, reason = "ok", None
                    if measured["exit_code"] != 0:
                        status, reason = "failed", measured["stderr"] or f"exit {measured['exit_code']}"
                    elif measured["parse_error"] or actual is None:
                        status, reason = "failed", measured["parse_error"] or "missing output"
                    elif actual_fields != expected_fields:
                        status, reason = "failed", f"oracle mismatch expected={expected_fields} actual={actual_fields}"
                    elif actual["sqlite_version"] != sqlite["version"]:
                        status, reason = "failed", f"SQLite version {actual['sqlite_version']} != {sqlite['version']}"
                    elif actual["sqlite_source_id"] != (scatto_engine["sqlite_source_id"] if lang == "scatto" else next(iter(engine_probe.values()))["sqlite_source_id"]):
                        status, reason = "failed", "SQLite source id differs from preflight"
                    elif actual.get("compile_options"):
                        status, reason = "failed", "timed run unexpectedly included compile-option metadata"
                    elif scalar_workload and before_hash != after_hash:
                        status, reason = "failed", "read-only scalar run modified its SQLite database"
                    row = {"language": lang, "sample_index": index - warmups, "warmup": index < warmups, "status": status, "reason": reason, **measured, "sqlite_version": actual.get("sqlite_version") if actual else None, "sqlite_source_id": actual.get("sqlite_source_id") if actual else None}
                    if index >= warmups:
                        sample_rows[lang].append(row)
                    raw.write(json.dumps(row, sort_keys=True) + "\n")
                    raw.flush()
            versions = {s["sqlite_version"] for rows in sample_rows.values() for s in rows if s.get("sqlite_version")}
            manifest["sqlite_versions_observed"] = sorted(versions)
            manifest["results"] = {lang: summarize(rows) for lang, rows in sample_rows.items()}
            manifest_path = args.output_dir / "manifest.json"
            manifest_path.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        print(manifest_path)
        for language, summary in manifest["results"].items():
            print(f"{language}: {summary}")
        if any(s["status"] != "ok" for rows in sample_rows.values() for s in rows):
            raise SystemExit("one or more measured samples failed correctness, SQLite identity, or execution")


if __name__ == "__main__":
    main()
