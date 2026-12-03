#!/usr/bin/env python3
"""Compare a bounded HTTPS link crawl plus SQLite writes in four languages."""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import math
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
import sqlite3
import http.client
import ssl
from pathlib import Path
from urllib.parse import urlsplit


BASE = Path(__file__).resolve().parent
ROOT = BASE.parents[1]
BUILD = BASE / ".build"
CARGO = ROOT / "scripts/cargo"
LANGUAGES = ("Scatto", "Rust", "Go", "Python")
BATCH_SIZE = 16
SQLITE_FLAGS = (
    "-DSQLITE_CORE", "-DSQLITE_DEFAULT_FOREIGN_KEYS=1", "-DSQLITE_ENABLE_API_ARMOR",
    "-DSQLITE_ENABLE_COLUMN_METADATA", "-DSQLITE_ENABLE_DBSTAT_VTAB", "-DSQLITE_ENABLE_FTS3",
    "-DSQLITE_ENABLE_FTS3_PARENTHESIS", "-DSQLITE_ENABLE_FTS5", "-DSQLITE_ENABLE_JSON1",
    "-DSQLITE_ENABLE_LOAD_EXTENSION=1", "-DSQLITE_ENABLE_RTREE", "-DSQLITE_ENABLE_STAT4",
    "-DSQLITE_SOUNDEX", "-DSQLITE_THREADSAFE=1", "-DSQLITE_USE_URI", "-DHAVE_USLEEP=1",
    "-DHAVE_ISNAN", "-D_POSIX_THREAD_SAFE_FUNCTIONS",
)


def call(args: list[str | Path], cwd: Path, env: dict[str, str] | None = None, timeout: int = 180, allow_failure: bool = False) -> subprocess.CompletedProcess[str]:
    result = subprocess.run(
        [str(arg) for arg in args], cwd=cwd, env=env, text=True,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout,
    )
    if result.returncode and not allow_failure:
        raise RuntimeError(
            f"command failed ({result.returncode}): {' '.join(map(str, args))}\n"
            f"stdout:\n{result.stdout}\nstderr:\n{result.stderr}"
        )
    return result


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def benchmark_source_hashes() -> dict[str, str]:
    output: dict[str, str] = {}
    for path in sorted(BASE.rglob("*")):
        relative = path.relative_to(BASE)
        if not path.is_file() or "__pycache__" in relative.parts:
            continue
        if any(part == ".build" or part.startswith(".build-") for part in relative.parts):
            continue
        output[str(path.relative_to(ROOT))] = sha256(path)
    return output


def build_private_sqlite(directory: Path) -> dict[str, object]:
    candidates = [
        ROOT / ".cache/cargo/registry/src",
        Path.home() / ".cargo/registry/src",
    ]
    sources = [
        path for cache in candidates
        for path in cache.glob("*/libsqlite3-sys-0.40.0/sqlite3/sqlite3.c")
    ]
    if not sources:
        raise RuntimeError("pinned SQLite 3.54.1 source is missing from the local Cargo cache")
    source = sources[0]
    header = source.with_name("sqlite3.h")
    version = next((line.split('"')[1] for line in header.read_text().splitlines() if line.startswith("#define SQLITE_VERSION ")), None)
    if version != "3.54.1":
        raise RuntimeError(f"expected bundled SQLite 3.54.1, found {version}")
    manifest_path = directory / "sqlite-build.json"
    if manifest_path.is_file():
        try:
            previous = json.loads(manifest_path.read_text())
            library = Path(previous["library_path"])
            if (
                previous.get("version") == version
                and previous.get("source_sha256") == sha256(source)
                and previous.get("header_sha256") == sha256(header)
                and previous.get("compile_flags") == list(SQLITE_FLAGS)
                and library.is_file()
                and previous.get("library_sha256") == sha256(library)
            ):
                return previous
        except (OSError, KeyError, TypeError, json.JSONDecodeError):
            pass
    include_dir, library_dir = directory / "include", directory / "lib"
    include_dir.mkdir(parents=True, exist_ok=True)
    library_dir.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(header, include_dir / "sqlite3.h")
    object_file = directory / "sqlite3.o"
    if sys.platform == "darwin":
        library = library_dir / "libsqlite3.dylib"
        compile_args = ["clang", "-O2", "-fPIC", *SQLITE_FLAGS, "-c", source, "-o", object_file]
        link_args = ["clang", "-dynamiclib", "-Wl,-install_name,@rpath/libsqlite3.dylib", "-Wl,-current_version,3.54.1", "-Wl,-compatibility_version,9.0.0", object_file, "-o", library]
    elif sys.platform.startswith("linux"):
        library = library_dir / "libsqlite3.so.0"
        compile_args = ["cc", "-O2", "-fPIC", *SQLITE_FLAGS, "-c", source, "-o", object_file]
        link_args = ["cc", "-shared", "-Wl,-soname,libsqlite3.so.0", object_file, "-o", library]
    else:
        raise RuntimeError("private SQLite build supports macOS and Linux")
    subprocess.run([str(value) for value in compile_args], check=True, stdout=subprocess.DEVNULL)
    subprocess.run([str(value) for value in link_args], check=True, stdout=subprocess.DEVNULL)
    if sys.platform.startswith("linux"):
        (library_dir / "libsqlite3.so").symlink_to(library.name)
    result = {
        "version": version,
        "source_sha256": sha256(source),
        "header_sha256": sha256(header),
        "compile_flags": list(SQLITE_FLAGS),
        "library_path": str(library),
        "library_sha256": sha256(library),
        "library_dir": str(library_dir),
        "include_dir": str(include_dir),
    }
    manifest_path.write_text(json.dumps(result, indent=2, sort_keys=True) + "\n")
    return result


def sqlite_loader_env(sqlite: dict[str, object]) -> dict[str, str]:
    variable = "DYLD_LIBRARY_PATH" if sys.platform == "darwin" else "LD_LIBRARY_PATH"
    inherited = os.environ.get(variable, "")
    library_dir = str(sqlite["library_dir"])
    return {variable: library_dir + (os.pathsep + inherited if inherited else "")}


def native_archives(scatto: Path) -> tuple[Path, Path]:
    def resolve(name: str) -> Path:
        variable = {
            "libscatto_runtime.a": "SCATTO_RUNTIME_ARCHIVE",
            "libscatto_net_adapter.a": "SCATTO_NET_ADAPTER_ARCHIVE",
        }[name]
        explicit = os.environ.get(variable)
        if explicit:
            path = Path(explicit).expanduser().resolve()
            if not path.is_file():
                raise RuntimeError(f"{variable} does not name a file: {path}")
            return path
        adjacent = scatto.parent / name
        if adjacent.is_file():
            return adjacent
        candidates = sorted(
            (scatto.parent / "deps").glob(name.removesuffix(".a") + "-*.a"),
            key=lambda item: item.stat().st_mtime_ns,
            reverse=True,
        )
        if not candidates:
            raise RuntimeError(f"missing Scatto native archive {name}")
        return candidates[0]
    return resolve("libscatto_runtime.a"), resolve("libscatto_net_adapter.a")


def build(scatto: Path) -> tuple[Path, Path, Path, Path, Path, dict[str, object], dict[str, object]]:
    BUILD.mkdir(parents=True, exist_ok=True)
    if not scatto.is_file():
        raise RuntimeError(f"Scatto compiler not found: {scatto}")
    runtime, adapter = native_archives(scatto)
    version = json.loads(call([scatto, "--version", "--json"], ROOT).stdout)
    if not version.get("abi"):
        raise RuntimeError("Scatto version output has no runtime ABI")
    sqlite = build_private_sqlite(BUILD / "sqlite")

    project = BUILD / "scatto"
    shutil.rmtree(project, ignore_errors=True)
    shutil.copytree(BASE / "scatto", project)
    source = (project / "src/main.sctt").read_text()
    # Origin is filled after the ephemeral server starts.
    manifest = (project / "scatto.toml").read_text()
    (project / "scatto.toml").write_text(manifest.replace("__NETWORK_ORIGIN__", "https://127.0.0.1:1"))
    (project / "src/main.sctt").write_text(source)

    rust_dir = BUILD / "rust"
    rust_target = BUILD / "rust-target"
    rust_dir.mkdir(parents=True, exist_ok=True)
    # Cargo.lock is kept with the source so builds are reproducible.
    manifest = BASE / "rust/Cargo.toml"
    lockfile = BASE / "rust/Cargo.lock"
    if not lockfile.exists() or manifest.stat().st_mtime_ns > lockfile.stat().st_mtime_ns:
        call([CARGO, "generate-lockfile", "--offline", "--manifest-path", manifest], ROOT)
    rust_env = os.environ.copy()
    rust_env["CARGO_TARGET_DIR"] = str(rust_target)
    rust_env["SQLITE3_LIB_DIR"] = str(sqlite["library_dir"])
    rust_env["SQLITE3_INCLUDE_DIR"] = str(sqlite["include_dir"])
    rust_env["LIBSQLITE3_SYS_USE_PKG_CONFIG"] = "0"
    rust_env.update(sqlite_loader_env(sqlite))
    call([CARGO, "build", "--release", "--locked", "--manifest-path", manifest], ROOT, rust_env)
    rust_bin = rust_target / "release/scatto-crawl-sqlite-rust"
    server_bin = rust_target / "release/crawl-sqlite-server"

    go_cache = BUILD / "go-cache"
    go_env = os.environ.copy()
    go_env["GOCACHE"] = str(go_cache)
    go_env["GOPROXY"] = "off"
    go_env["GOSUMDB"] = "off"
    go_env.update(sqlite_loader_env(sqlite))
    go_bin = BUILD / "go-crawler"
    if not (BASE / "go/go.sum").exists():
        call(["go", "mod", "tidy"], BASE / "go", go_env)
    call(["go", "build", "-mod=readonly", "-tags", "libsqlite3", "-trimpath", "-o", go_bin, "."], BASE / "go", go_env)
    return project / "dist/program", rust_bin, go_bin, server_bin, runtime, version, sqlite


def start_server(server_bin: Path, pages: int, scratch: Path, http_profile: str, padding_bytes: int, failure_mode: str) -> tuple[subprocess.Popen[str], str, Path]:
    cert = scratch / "server-cert.pem"
    process = subprocess.Popen(
        [server_bin, str(pages), cert, http_profile, str(padding_bytes), failure_mode],
        cwd=scratch, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )
    assert process.stdout is not None
    line = process.stdout.readline().strip()
    if not line.startswith("https://127.0.0.1:"):
        process.kill()
        raise RuntimeError(f"HTTPS fixture did not start: {line!r}")
    return process, line, cert


def runtime_env(language: str, ca: Path, runtime: Path, adapter: Path, database_dir: Path, sqlite: dict[str, object]) -> dict[str, str]:
    env = os.environ.copy()
    env.update(sqlite_loader_env(sqlite))
    if language == "Scatto":
        env["SCATTO_NET_TEST_CA"] = str(ca)
        env["SCATTO_RUNTIME_ARCHIVE"] = str(runtime)
        env["SCATTO_NET_ADAPTER_ARCHIVE"] = str(adapter)
        canonical_root = str(database_dir.resolve())
        env["SCATTO_FS_READ_ROOT_COUNT"] = "1"
        env["SCATTO_FS_READ_ROOT_0"] = canonical_root
        env["SCATTO_FS_WRITE_ROOT_COUNT"] = "1"
        env["SCATTO_FS_WRITE_ROOT_0"] = canonical_root
        env["SCATTO_ENV_ACCESS_COUNT"] = "0"
        env["SCATTO_ENV_ARGS_ALLOWED"] = "1"
    return env


def server_connection_count(seed_url: str, ca: Path) -> int:
    parsed = urlsplit(seed_url)
    connection = http.client.HTTPSConnection(
        parsed.hostname, parsed.port or 443,
        context=ssl.create_default_context(cafile=str(ca)), timeout=10,
    )
    try:
        connection.request("GET", "/__stats", headers={"Connection": "close"})
        response = connection.getresponse()
        body = response.read(64)
        if response.status != 200:
            raise RuntimeError(f"fixture stats endpoint returned HTTP {response.status}")
        return int(body)
    finally:
        connection.close()


def run_one(language: str, binary: Path, url: str, ca: Path, runtime: Path, adapter: Path, scratch: Path, sqlite: dict[str, object], http_profile: str, expected_failure: bool = False, expected_partial_rows: int = 0) -> tuple[float, dict[str, object]]:
    database_dir = BUILD / "scatto/.data" if language == "Scatto" else scratch
    database_dir.mkdir(parents=True, exist_ok=True)
    db = database_dir / f"{language.lower()}-{time.time_ns()}.sqlite"
    if language == "Scatto":
        command = [binary, str(db), url, http_profile]
    elif language == "Rust":
        command = [binary, str(db), url, ca, http_profile]
    elif language == "Go":
        command = [binary, str(db), url, ca, http_profile]
    else:
        command = [sys.executable, BASE / "python/main.py", str(db), url, ca, http_profile]
    tcp_before = server_connection_count(url, ca)
    started = time.perf_counter_ns()
    try:
        result = call(command, scratch, runtime_env(language, ca, runtime, adapter, database_dir, sqlite), timeout=120, allow_failure=expected_failure)
    except BaseException:
        for path in (db, Path(str(db) + "-journal"), Path(str(db) + "-wal"), Path(str(db) + "-shm")):
            path.unlink(missing_ok=True)
        raise
    elapsed_ms = (time.perf_counter_ns() - started) / 1_000_000
    tcp_after = server_connection_count(url, ca)
    tcp_connections = tcp_after - tcp_before - 1  # Exclude the trailing /__stats probe.
    if tcp_connections < 0:
        raise RuntimeError(f"{language}: fixture TCP connection counter moved backwards")
    try:
        if expected_failure:
            lines = result.stdout.strip().splitlines()
            succeeded = result.returncode == 0 and len(lines) == 8
            if succeeded:
                raise RuntimeError(f"{language}: unexpectedly completed the injected failure")
            if result.returncode == 0 and (len(lines) != 1 or not lines[0].startswith("-")):
                raise RuntimeError(f"{language}: failure did not produce the expected error status: {result.stdout!r}")
            if not db.is_file():
                raise RuntimeError(f"{language}: did not leave the SQLite checkpoint database for inspection")
            with sqlite3.connect(db) as probe:
                stored_count, stored_sum = probe.execute(
                    "SELECT count(*), coalesce(sum(id), 0) FROM pages"
                ).fetchone()
            expected_sum = expected_partial_rows * (expected_partial_rows + 1) // 2
            if (stored_count, stored_sum) != (expected_partial_rows, expected_sum):
                raise RuntimeError(
                    f"{language}: failure checkpoint mismatch; got {(stored_count, stored_sum)}, "
                    f"expected {(expected_partial_rows, expected_sum)}"
                )
            return elapsed_ms, {
                "exit_code": result.returncode,
                "stdout": result.stdout.strip(),
                "stderr_tail": result.stderr[-500:],
                "partial_rows": stored_count,
                "partial_id_checksum": stored_sum,
                "checkpoint_matches": True,
            }
        lines = result.stdout.strip().splitlines()
        if len(lines) != 8:
            raise RuntimeError(f"{language}: unexpected output {result.stdout!r}")
        try:
            phases = [float(value) for value in lines[3:]]
        except ValueError as error:
            raise RuntimeError(f"{language}: phase timings must be numeric: {result.stdout!r}") from error
        if any(value < 0 or not math.isfinite(value) for value in phases):
            raise RuntimeError(f"{language}: phase timings must be finite and nonnegative")
        outcome: dict[str, object] = {
            "pages": lines[0], "id_checksum": lines[1], "sqlite_version": lines[2],
            "fetch_ms": phases[0], "json_decode_ms": phases[1],
            "sqlite_open_ms": phases[2], "sqlite_insert_ms": phases[3],
            "sqlite_verify_ms": phases[4], "tcp_connections": tcp_connections,
        }
        return elapsed_ms, outcome
    finally:
        for path in (db, Path(str(db) + "-journal"), Path(str(db) + "-wal"), Path(str(db) + "-shm")):
            path.unlink(missing_ok=True)


def percentile95(values: list[float]) -> float:
    ordered = sorted(values)
    return ordered[max(0, math.ceil(0.95 * len(ordered)) - 1)]


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--scatto", type=Path, default=Path(os.environ.get("SCATTO_BIN", ROOT / "target/release/scatto")))
    parser.add_argument("--pages", type=int, default=128)
    parser.add_argument("--rounds", type=int, default=9)
    parser.add_argument("--warmups", type=int, default=2)
    parser.add_argument("--http-profile", choices=("close", "keep-alive"), default="close")
    parser.add_argument("--padding-bytes", type=int, default=0, help="extra JSON string bytes per response, up to 1048000")
    parser.add_argument("--failure-mode", choices=("none", "http-429", "http-503", "malformed-json", "timeout"), default="none")
    parser.add_argument("--build-dir", type=Path, help="isolated build/cache directory; otherwise a unique temporary directory is used")
    parser.add_argument("--keep-build", action="store_true", help="retain .build to reuse release artifacts across a matrix of runs")
    parser.add_argument("--output", type=Path, default=ROOT / "benches/raw/crawl-sqlite-loopback.json")
    args = parser.parse_args()
    args.scatto = args.scatto.expanduser().resolve()
    args.output = args.output.expanduser().resolve()
    if not 1 <= args.pages <= 10_000 or args.rounds < 1 or args.warmups < 0 or not 0 <= args.padding_bytes <= 1_048_000:
        parser.error("pages must be 1..10000, rounds >= 1, warmups >= 0, padding bytes 0..1048000")
    if args.failure_mode != "none" and args.pages < 4:
        parser.error("failure scenarios need at least four pages")

    global BUILD
    owns_temporary_build = args.build_dir is None
    BUILD = (
        Path(tempfile.mkdtemp(prefix=".build-run-", dir=BASE)).resolve()
        if owns_temporary_build
        else args.build_dir.resolve()
    )
    BUILD.mkdir(parents=True, exist_ok=True)
    build_lock = BUILD / ".run.lock"
    try:
        descriptor = os.open(build_lock, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
        os.close(descriptor)
    except FileExistsError:
        parser.error(f"build directory is already in use: {BUILD}")
    source_hashes = benchmark_source_hashes()

    try:
        binaries = build(args.scatto)
    except BaseException:
        build_lock.unlink(missing_ok=True)
        if owns_temporary_build or not args.keep_build:
            shutil.rmtree(BUILD, ignore_errors=True)
        raise
    scatto_bin, rust_bin, go_bin, server_bin, runtime, scatto_version, sqlite = binaries
    _runtime, adapter = native_archives(args.scatto)
    results: dict[str, list[dict[str, object]]] = {name: [] for name in LANGUAGES}
    process = None
    expected = {"pages": str(args.pages), "id_checksum": str(args.pages * (args.pages + 1) // 2)}
    try:
        with tempfile.TemporaryDirectory(prefix="crawl-sqlite-", dir=BUILD) as temp:
            scratch = Path(temp)
            process, seed_url, ca = start_server(server_bin, args.pages, scratch, args.http_profile, args.padding_bytes, args.failure_mode)
            project = BUILD / "scatto"
            manifest = (project / "scatto.toml").read_text()
            origin = seed_url.rsplit("/page/", 1)[0]
            manifest = manifest.replace("https://127.0.0.1:1", origin)
            manifest = manifest.replace(
                '[permissions]\nnetwork =',
                '[permissions]\nargs = true\nfilesystem_read = ["./.data"]\nfilesystem_write = ["./.data"]\nnetwork =',
            )
            (project / ".data").mkdir(exist_ok=True)
            (project / "scatto.toml").write_text(manifest)
            # Rebuild because the checked network-origin grant is part of the executable.
            env = os.environ.copy()
            env["SCATTO_HOME"] = str(BUILD / "scatto-home")
            env["SCATTO_RUNTIME_ARCHIVE"] = str(runtime)
            env["SCATTO_NET_ADAPTER_ARCHIVE"] = str(adapter)
            call([args.scatto, "build", "--release", "--offline", "--locked"], project, env)
            bins = {"Scatto": scatto_bin, "Rust": rust_bin, "Go": go_bin, "Python": Path()}

            if args.failure_mode != "none":
                failed_page = max(2, (args.pages + 1) // 2)
                committed_prefix = ((failed_page - 1) // BATCH_SIZE) * BATCH_SIZE
                for language in LANGUAGES:
                    elapsed, outcome = run_one(
                        language, bins[language], seed_url, ca, runtime, adapter,
                        scratch, sqlite, args.http_profile, expected_failure=True,
                        expected_partial_rows=committed_prefix,
                    )
                    results[language].append({
                        "status": "expected-failure",
                        "failure_mode": args.failure_mode,
                        "failure_page": failed_page,
                        "elapsed_ms": round(elapsed, 3),
                        **outcome,
                    })
                report = {
                    "schema": "scatto.crawl-sqlite-benchmark.v2",
                    "created_at": dt.datetime.now(dt.timezone.utc).isoformat(),
                    "host": {"platform": platform.platform(), "machine": platform.machine(), "python": sys.version.split()[0]},
                    "scatto": scatto_version,
                    "sqlite": {key: value for key, value in sqlite.items() if key not in {"library_dir", "include_dir"}},
                    "source_sha256": source_hashes,
                    "workload": {
                        "kind": "fail-fast-checkpoint",
                        "pages": args.pages,
                        "sqlite_batch_size": BATCH_SIZE,
                        "failure_mode": args.failure_mode,
                        "failure_page": failed_page,
                        "expected_persisted_pages": committed_prefix,
                        "failure_validation": "checks only the committed full-batch prefix; rows fetched since the last commit are intentionally not persisted",
                        "protocol": f"local HTTPS TLS 1.2+; {args.http_profile}",
                    },
                    "notes": ["Failure injection validates the committed batch prefix, not every fetched row."],
                    "results": results,
                }
                args.output.parent.mkdir(parents=True, exist_ok=True)
                args.output.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
                print(args.output)
                for language in LANGUAGES:
                    print(f"{language}: failure={args.failure_mode} elapsed={results[language][0]['elapsed_ms']} ms checkpoint=ok")
                return

            # Correctness is checked for every language before any timing is recorded.
            for language in LANGUAGES:
                elapsed, outcome = run_one(language, bins[language], seed_url, ca, runtime, adapter, scratch, sqlite, args.http_profile)
                if outcome["pages"] != expected["pages"] or outcome["id_checksum"] != expected["id_checksum"]:
                    raise RuntimeError(f"{language}: correctness mismatch {outcome}")
                if outcome["sqlite_version"] != sqlite["version"]:
                    raise RuntimeError(f"{language}: SQLite {outcome['sqlite_version']} differs from pinned {sqlite['version']}")
                results[language].append({"correctness_ms": round(elapsed, 3), **outcome})

            samples_by_language: dict[str, list[float]] = {language: [] for language in LANGUAGES}
            phase_samples: dict[str, dict[str, list[float]]] = {
                language: {name: [] for name in ("fetch_ms", "json_decode_ms", "sqlite_open_ms", "sqlite_insert_ms", "sqlite_verify_ms")}
                for language in LANGUAGES
            }
            tcp_samples: dict[str, list[int]] = {language: [] for language in LANGUAGES}
            outcomes_by_language: dict[str, dict[str, object]] = {}
            for index in range(args.warmups + args.rounds):
                offset = index % len(LANGUAGES)
                order = LANGUAGES[offset:] + LANGUAGES[:offset]
                for language in order:
                    elapsed, outcome = run_one(language, bins[language], seed_url, ca, runtime, adapter, scratch, sqlite, args.http_profile)
                    if outcome["pages"] != expected["pages"] or outcome["id_checksum"] != expected["id_checksum"]:
                        raise RuntimeError(f"{language}: timed correctness mismatch {outcome}")
                    if outcome["sqlite_version"] != sqlite["version"]:
                        raise RuntimeError(f"{language}: SQLite {outcome['sqlite_version']} differs from pinned {sqlite['version']}")
                    if index >= args.warmups:
                        samples_by_language[language].append(elapsed)
                        for phase in phase_samples[language]:
                            phase_samples[language][phase].append(float(outcome[phase]))
                        tcp_samples[language].append(int(outcome["tcp_connections"]))
                        outcomes_by_language[language] = outcome

            for language in LANGUAGES:
                samples = samples_by_language[language]
                results[language].append({
                    "samples_ms": [round(value, 3) for value in samples],
                    "phase_samples_ms": {name: [round(value, 3) for value in values] for name, values in phase_samples[language].items()},
                    "phase_median_ms": {name: round(statistics.median(values), 3) for name, values in phase_samples[language].items()},
                    "tcp_connections_per_sample": tcp_samples[language],
                    "median_ms": round(statistics.median(samples), 3),
                    "p95_ms": round(percentile95(samples), 3),
                    "pages_per_second": round(args.pages / (statistics.median(samples) / 1000), 2),
                    "sqlite_version": outcomes_by_language[language]["sqlite_version"],
                    "pages": args.pages,
                    "id_checksum": expected["id_checksum"],
                })
            report = {
                "schema": "scatto.crawl-sqlite-benchmark.v2",
                "created_at": dt.datetime.now(dt.timezone.utc).isoformat(),
                "host": {"platform": platform.platform(), "machine": platform.machine(), "python": sys.version.split()[0]},
                "scatto": scatto_version,
                "sqlite": {key: value for key, value in sqlite.items() if key != "library_dir" and key != "include_dir"},
                "http": {
                    "profile": args.http_profile,
                    "close": {"request": "Connection: close", "client_idle_connections_per_host": 0},
                    "keep-alive": {
                        "request": "persistent HTTP/1.1",
                        "idle_connections_per_host": 1,
                        "idle_age_seconds": 15,
                        "clients": {
                            "Scatto": "HttpSession pool max_idle_connections=1, max_idle_connections_per_host=1, max_idle_age_ms=15000",
                            "Rust": "scatto-net pool max_idle_connections=1, max_idle_connections_per_host=1, max_idle_age_ms=15000",
                            "Go": "http.Transport MaxIdleConns=1, MaxIdleConnsPerHost=1, IdleConnTimeout=15s",
                            "Python": "one persistent HTTPSConnection per host, manually expired after 15s idle",
                        },
                    },
                    "tcp_connection_count": "fixture accepted TCP connections delta between HTTPS /__stats probes, minus the trailing stats probe; the leading probe is included in the before count",
                },
                "workload": {"pages": args.pages, "sqlite_batch_size": BATCH_SIZE, "payload_padding_bytes": args.padding_bytes, "body": "JSON object with one next-link and an ignored padding string", "protocol": f"local HTTPS TLS 1.2+; {args.http_profile}", "database": "fresh SQLite file per process; one connection and prepared insert reused within each 16-row transaction; transactions start only after fetching the batch; count/sum verification", "warmups": args.warmups, "rounds": args.rounds, "timing": "process startup through verified SQLite query; phase timings reported separately"},
                "notes": ["When failure injection is enabled, validation checks the committed full-batch prefix, not every fetched row."],
                "source_sha256": source_hashes,
                "results": results,
            }
            args.output.parent.mkdir(parents=True, exist_ok=True)
            args.output.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
            print(args.output)
            for language in LANGUAGES:
                summary = results[language][-1]
                print(f"{language}: median={summary['median_ms']} ms p95={summary['p95_ms']} ms pages/s={summary['pages_per_second']} sqlite={summary['sqlite_version']}")
    finally:
        if process is not None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
        build_lock.unlink(missing_ok=True)
        if owns_temporary_build or not args.keep_build:
            shutil.rmtree(BUILD, ignore_errors=True)


if __name__ == "__main__":
    main()
