#!/usr/bin/env python3
"""Benchmark the complete local-TLS HTTP workflow in Scatto, Rust and Go."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import platform
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path


BASE = Path(__file__).resolve().parent
ROOT = BASE.parents[2]
BUILD = BASE / ".build"
CARGO = ROOT / "scripts/cargo"
CONFIGS = ("Scatto", "Rust", "Go")
DEFAULT_BODY_BYTES = 1_048_576
RUNTIME_ABI = "0.31.0"
NET_ADAPTER_ABI = 5


def invoke(
    argv,
    cwd: Path,
    env: dict[str, str] | None = None,
    timeout: int = 180,
):
    completed = subprocess.run(
        [str(value) for value in argv],
        cwd=cwd,
        env=env,
        text=True,
        capture_output=True,
        timeout=timeout,
        check=False,
    )
    if completed.returncode != 0:
        raise SystemExit(
            f"command failed ({completed.returncode}): "
            f"{' '.join(map(str, argv))}\n"
            f"stdout:\n{completed.stdout}\nstderr:\n{completed.stderr}"
        )
    return completed


def ensure_fresh(path: Path) -> None:
    if path.exists():
        shutil.rmtree(path)
    path.mkdir(parents=True)


def prepare_server(scatto: Path) -> None:
    if not scatto.is_file():
        raise SystemExit(f"missing release Scatto compiler: {scatto}")
    BUILD.mkdir(parents=True, exist_ok=True)
    rust_env = os.environ.copy()
    rust_env["CARGO_TARGET_DIR"] = str(BUILD / "server-target")
    invoke(
        [
            CARGO,
            "build",
            "--release",
            "--locked",
            "--bin",
            "http-server",
            "--manifest-path",
            BASE / "rust/Cargo.toml",
        ],
        ROOT,
        rust_env,
    )


def native_archives(scatto: Path) -> tuple[Path, Path]:
    def resolve_archive(variable: str, basename: str) -> Path:
        explicit = os.environ.get(variable)
        if explicit:
            return Path(explicit)
        adjacent = scatto.parent / basename
        if adjacent.is_file():
            return adjacent
        candidates = sorted(
            (scatto.parent / "deps").glob(basename.removesuffix(".a") + "-*.a"),
            key=lambda path: path.stat().st_mtime_ns,
            reverse=True,
        )
        return candidates[0] if candidates else adjacent

    runtime = resolve_archive("SCATTO_RUNTIME_ARCHIVE", "libscatto_runtime.a")
    adapter = resolve_archive("SCATTO_NET_ADAPTER_ARCHIVE", "libscatto_net_adapter.a")
    missing = [path for path in (runtime, adapter) if not path.is_file()]
    if missing:
        paths = "\n".join(f"  {path}" for path in missing)
        raise SystemExit(
            "missing current Scatto native archives (build the runtime and "
            "network adapter with test-support):\n" + paths
        )
    version = json.loads(invoke([scatto, "--version", "--json"], ROOT).stdout)
    if version.get("abi") != RUNTIME_ABI:
        raise SystemExit(
            f"Scatto ABI {version.get('abi')!r} does not match harness ABI {RUNTIME_ABI}"
        )
    return runtime.resolve(), adapter.resolve()


def start_server(body_bytes: int, scratch: Path):
    server_path = BUILD / "server-target/release/http-server"
    ca_path = scratch / "http-bench-ca.pem"
    process = subprocess.Popen(
        [server_path, "--body-bytes", str(body_bytes), "--ca-out", ca_path],
        cwd=scratch,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    assert process.stdout is not None
    line = process.stdout.readline()
    if not line:
        stderr = process.stderr.read() if process.stderr is not None else ""
        raise SystemExit(f"HTTP server exited during startup: {stderr}")
    fields = line.rstrip("\n").split("\t")
    if len(fields) != 2:
        process.kill()
        raise SystemExit(f"invalid HTTP server startup line: {line!r}")
    return process, Path(fields[0]), fields[1]


def render_scatto(url: str, body_bytes: int) -> Path:
    project = BUILD / "scatto"
    ensure_fresh(project)
    shutil.copytree(BASE / "scatto/src", project / "src")
    manifest = (BASE / "scatto/scatto.toml").read_text()
    network_origin = url.rsplit("/", 1)[0]
    (project / "scatto.toml").write_text(
        manifest.replace("__NETWORK_ORIGIN__", network_origin)
    )
    source = (project / "src/main.sctt").read_text()
    max_body = body_bytes + 4096
    (project / "src/main.sctt").write_text(
        source.replace("__URL__", url).replace(
            "__MAX_BODY_BYTES__", str(max_body)
        )
    )
    return project


def checked_timed(argv, cwd: Path, env: dict[str, str]):
    started = time.perf_counter_ns()
    invoke(argv, cwd, env)
    return (time.perf_counter_ns() - started) / 1_000_000


def build_scatto_twice(
    scatto: Path, project: Path, runtime: Path, adapter: Path
) -> dict[str, float]:
    cache = BUILD / "scatto-home"
    ensure_fresh(cache)
    for path in (project / ".scatto", project / "dist"):
        if path.exists():
            shutil.rmtree(path)
    env = os.environ.copy()
    env["SCATTO_HOME"] = str(cache)
    env["SCATTO_RUNTIME_ARCHIVE"] = str(runtime)
    env["SCATTO_NET_ADAPTER_ARCHIVE"] = str(adapter)
    command = [scatto, "build", "--release", "--offline", "--locked"]
    cold_ms = checked_timed(
        command,
        project,
        env,
    )
    warm_ms = checked_timed(
        command,
        project,
        env,
    )
    return {"cold_ms": cold_ms, "warm_ms": warm_ms}


def build_rust_twice() -> dict[str, float]:
    target = BUILD / "rust-client-target"
    if target.exists():
        shutil.rmtree(target)
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(target)
    command = [
        CARGO,
        "build",
        "--release",
        "--locked",
        "--bin",
        "http-client",
        "--manifest-path",
        BASE / "rust/Cargo.toml",
    ]
    cold_ms = checked_timed(command, ROOT, env)
    warm_ms = checked_timed(command, ROOT, env)
    return {"cold_ms": cold_ms, "warm_ms": warm_ms}


def build_go_twice() -> dict[str, float]:
    go_dir = BUILD / "go"
    ensure_fresh(go_dir)
    cache = BUILD / "go-cache"
    ensure_fresh(cache)
    env = os.environ.copy()
    env["GOCACHE"] = str(cache)
    command = [
        "go",
        "build",
        "-trimpath",
        "-o",
        go_dir / "http-client",
        "./http_client",
    ]
    cold_ms = checked_timed(command, BASE / "go", env)
    warm_ms = checked_timed(command, BASE / "go", env)
    return {"cold_ms": cold_ms, "warm_ms": warm_ms}


def build_clients(scatto: Path, project: Path) -> dict[str, dict[str, float]]:
    runtime, adapter = native_archives(scatto)
    return {
        "Scatto": build_scatto_twice(scatto, project, runtime, adapter),
        "Rust": build_rust_twice(),
        "Go": build_go_twice(),
    }


def executable(config: str, project: Path) -> Path:
    if config == "Scatto":
        return project / "dist/program"
    if config == "Rust":
        return BUILD / "rust-client-target/release/http-client"
    return BUILD / "go/http-client"


def command(config: str, project: Path, url: str, ca: Path, body_bytes: int):
    if config == "Scatto":
        return [executable(config, project)]
    return [
        executable(config, project),
        url,
        ca,
        str(body_bytes + 4096),
    ]


def runtime_env(
    config: str, ca: Path, archives: tuple[Path, Path] | None = None
) -> dict[str, str]:
    env = os.environ.copy()
    if config == "Scatto":
        env["SCATTO_NET_TEST_CA"] = str(ca)
        if archives is not None:
            env["SCATTO_RUNTIME_ARCHIVE"] = str(archives[0])
            env["SCATTO_NET_ADAPTER_ARCHIVE"] = str(archives[1])
    return env


def run_once(
    config: str,
    project: Path,
    url: str,
    ca: Path,
    body_bytes: int,
    archives: tuple[Path, Path] | None = None,
):
    return invoke(
        command(config, project, url, ca, body_bytes),
        project,
        runtime_env(config, ca, archives),
        timeout=15,
    )


def validate(
    project: Path,
    url: str,
    ca: Path,
    body_bytes: int,
    archives: tuple[Path, Path] | None = None,
) -> None:
    expected = f"{body_bytes}\n"
    for config in CONFIGS:
        completed = run_once(config, project, url, ca, body_bytes, archives)
        if completed.stdout != expected:
            raise SystemExit(
                f"{config}: unexpected stdout {completed.stdout!r}, "
                f"expected {expected!r}"
            )


def time_once(
    config: str,
    project: Path,
    url: str,
    ca: Path,
    body_bytes: int,
    archives: tuple[Path, Path] | None = None,
) -> float:
    started = time.perf_counter_ns()
    run_once(config, project, url, ca, body_bytes, archives)
    return (time.perf_counter_ns() - started) / 1_000_000


def parse_rss(stderr: str) -> int:
    for line in stderr.splitlines():
        if sys.platform == "darwin" and "maximum resident set size" in line:
            return int(line.split()[0])
        if sys.platform != "darwin" and "Maximum resident set size (kbytes):" in line:
            return int(line.rsplit(maxsplit=1)[1]) * 1024
    raise SystemExit(f"missing RSS in /usr/bin/time output:\n{stderr}")


def resource_once(
    config: str,
    project: Path,
    url: str,
    ca: Path,
    body_bytes: int,
    archives: tuple[Path, Path] | None = None,
) -> int:
    time_flag = "-l" if sys.platform == "darwin" else "-v"
    completed = invoke(
        [
            "/usr/bin/time",
            time_flag,
            *command(config, project, url, ca, body_bytes),
        ],
        project,
        runtime_env(config, ca, archives),
        timeout=30,
    )
    expected = f"{body_bytes}\n"
    if completed.stdout != expected:
        raise SystemExit(f"{config}: resource run stdout mismatch {completed.stdout!r}")
    return parse_rss(completed.stderr)


def nearest_rank(values: list[float], percentile: float) -> float:
    ordered = sorted(values)
    index = max(0, math.ceil(percentile * len(ordered)) - 1)
    return ordered[index]


def measure(
    project: Path,
    url: str,
    ca: Path,
    body_bytes: int,
    rounds: int,
    executions: int,
    warmups: int,
    resource_rounds: int,
    archives: tuple[Path, Path] | None = None,
):
    for _ in range(warmups):
        for config in CONFIGS:
            run_once(config, project, url, ca, body_bytes, archives)

    samples = {config: [] for config in CONFIGS}
    for round_index in range(rounds):
        offset = round_index % len(CONFIGS)
        order = CONFIGS[offset:] + CONFIGS[:offset]
        for config in order:
            values = [
                time_once(config, project, url, ca, body_bytes, archives)
                for _ in range(executions)
            ]
            samples[config].append(statistics.median(values))

    resources = {config: [] for config in CONFIGS}
    for round_index in range(resource_rounds):
        order = CONFIGS if round_index % 2 == 0 else tuple(reversed(CONFIGS))
        for config in order:
            resources[config].append(
                resource_once(config, project, url, ca, body_bytes, archives)
            )
    return samples, resources


def summarize(samples, resources, project: Path) -> dict:
    summary = {}
    for config in CONFIGS:
        values = samples[config]
        path = executable(config, project)
        summary[config] = {
            "median_ms": statistics.median(values),
            "p95_ms": nearest_rank(values, 0.95),
            "min_ms": min(values),
            "max_ms": max(values),
            "samples_ms": values,
            "median_peak_rss_bytes": int(statistics.median(resources[config])),
            "binary_bytes": path.stat().st_size,
            "binary_sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
        }
    return summary


def git_value(*args: str) -> str:
    return invoke(["git", *args], ROOT).stdout.strip()


def repository_identity(explicit_revision: str | None) -> tuple[str, bool]:
    if explicit_revision is not None:
        return explicit_revision, False
    if not (ROOT / ".git").exists():
        return "archive-without-git", False
    revision = git_value("rev-parse", "HEAD")
    dirty = bool(git_value("status", "--porcelain"))
    return revision, dirty


def toolchains() -> dict[str, str]:
    return {
        "rustc": invoke(["rustup", "run", "1.97.1", "rustc", "--version"], ROOT).stdout.strip(),
        "cargo": invoke([CARGO, "--version"], ROOT).stdout.strip(),
        "go": invoke(["go", "version"], ROOT).stdout.strip(),
    }


def cpu_model() -> str:
    try:
        if sys.platform == "darwin":
            return invoke(
                ["sysctl", "-n", "machdep.cpu.brand_string"], ROOT
            ).stdout.strip()
        if sys.platform.startswith("linux"):
            for line in Path("/proc/cpuinfo").read_text().splitlines():
                if line.startswith("model name"):
                    return line.split(":", 1)[1].strip()
    except (OSError, subprocess.SubprocessError):
        pass
    return platform.processor() or "unknown"


def physical_memory_bytes() -> int | None:
    try:
        return os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES")
    except (ValueError, OSError):
        return None


def host_identity() -> dict:
    try:
        load_average = list(os.getloadavg())
    except OSError:
        load_average = None
    return {
        "platform": platform.platform(),
        "machine": platform.machine(),
        "cpu_model": cpu_model(),
        "cpu_count": os.cpu_count(),
        "memory_bytes": physical_memory_bytes(),
        "load_average_1_5_15": load_average,
    }


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--scatto",
        type=Path,
        default=Path(os.environ.get("SCATTO_BIN", ROOT / "target/release/scatto")),
        help="Scatto compiler binary (default: SCATTO_BIN or target/release/scatto)",
    )
    parser.add_argument(
        "--body-bytes",
        type=int,
        default=DEFAULT_BODY_BYTES,
    )
    parser.add_argument("--rounds", type=int, default=21)
    parser.add_argument("--executions", type=int, default=3)
    parser.add_argument("--warmups", type=int, default=3)
    parser.add_argument("--resource-rounds", type=int, default=5)
    parser.add_argument("--keep", action="store_true")
    parser.add_argument(
        "--revision",
        help="revision label for an extracted source tree without .git",
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=ROOT / "benches/raw/http-cross-language.json",
    )
    args = parser.parse_args()
    if (
        args.body_bytes <= 0
        or args.rounds <= 0
        or args.executions <= 0
        or args.warmups < 0
        or args.resource_rounds <= 0
    ):
        raise SystemExit(
            "body bytes, rounds, executions and resource rounds must be positive; "
            "warmups cannot be negative"
        )
    args.scatto = args.scatto.resolve()
    args.output = args.output.resolve()
    prepare_server(args.scatto)
    BUILD.mkdir(parents=True, exist_ok=True)
    archives = native_archives(args.scatto)
    scratch = Path(tempfile.mkdtemp(prefix="scatto-http-bench-", dir=BUILD))
    server = None
    try:
        server, ca, url = start_server(args.body_bytes, scratch)
        project = render_scatto(url, args.body_bytes)
        compile_times = None
        compile_times = build_clients(args.scatto, project)
        validate(project, url, ca, args.body_bytes, archives)
        samples, resources = measure(
            project,
            url,
            ca,
            args.body_bytes,
            args.rounds,
            args.executions,
            args.warmups,
            args.resource_rounds,
            archives,
        )
        revision, source_dirty = repository_identity(args.revision)
        report = {
            "schema": "scatto-http-cross-language-v1",
            "commit": revision,
            "source_dirty": source_dirty,
            "runtime_abi": RUNTIME_ABI,
            "network_adapter_abi": NET_ADAPTER_ABI,
            "host": host_identity(),
            "toolchains": toolchains(),
            "workload": {
                "transport": "HTTPS TLS 1.2+ over loopback",
                "body_bytes": args.body_bytes,
                "requests_per_process": 1,
                "operation": (
                    "GET, bounded body materialization, UTF-8 validation "
                    "and full character count"
                ),
            },
            "method": {
                "rounds": args.rounds,
                "executions_per_sample": args.executions,
                "warmups": args.warmups,
                "order": "alternating",
                "resource_samples": args.resource_rounds,
                "rss": (
                    "/usr/bin/time -l maximum resident set size"
                    if sys.platform == "darwin"
                    else (
                        "/usr/bin/time -v maximum resident set size, "
                        "converted from KiB"
                    )
                ),
            },
            "compiler": {
                "path": str(args.scatto),
                "sha256": hashlib.sha256(args.scatto.read_bytes()).hexdigest(),
            },
            "native_archives": {
                "runtime": {
                    "path": str(archives[0]),
                    "sha256": hashlib.sha256(archives[0].read_bytes()).hexdigest(),
                },
                "network_adapter": {
                    "path": str(archives[1]),
                    "sha256": hashlib.sha256(archives[1].read_bytes()).hexdigest(),
                },
            },
            "compile": compile_times,
            "expected_stdout": f"{args.body_bytes}\n",
            "summary": summarize(samples, resources, project),
        }
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(report, indent=2) + "\n")
        print("config\tmedian ms\tp95 ms\tpeak RSS MiB\tbinary bytes")
        for config in CONFIGS:
            row = report["summary"][config]
            print(
                f"{config}\t{row['median_ms']:.3f}\t{row['p95_ms']:.3f}\t"
                f"{row['median_peak_rss_bytes'] / 1048576:.2f}\t"
                f"{row['binary_bytes']}"
            )
        if compile_times is not None:
            print("config\tcold build ms\twarm build ms")
            for config in CONFIGS:
                row = compile_times[config]
                print(f"{config}\t{row['cold_ms']:.3f}\t{row['warm_ms']:.3f}")
        print(f"raw: {args.output}")
    finally:
        if server is not None and server.poll() is None:
            server.send_signal(signal.SIGTERM)
            try:
                server.wait(timeout=5)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait()
        if not args.keep:
            shutil.rmtree(scratch, ignore_errors=True)


if __name__ == "__main__":
    main()
