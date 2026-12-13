#!/usr/bin/env python3
"""Run the same checked compound bridge workload on both native profiles."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import shutil
import statistics
import subprocess
import tempfile
import time


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
FIXTURE = ROOT / "crates/scatto-cli/tests/fixtures/bridge-compound"
GO_WORKER = ROOT / "examples/extensions/go-worker/scatto.toml"
SCATTO_WORKER = ROOT / "examples/extensions/scatto-worker/scatto.toml"


def execute(argv, directory, env, *, timed=False):
    start = time.perf_counter_ns()
    result = subprocess.run(argv, cwd=directory, env=env, capture_output=True,
                            check=False, timeout=90)
    elapsed = time.perf_counter_ns() - start
    if result.returncode or result.stderr:
        raise RuntimeError(f"{argv[0]} {argv[1:3]} exited {result.returncode}:\n"
                           f"{result.stdout.decode(errors='replace')}"
                           f"{result.stderr.decode(errors='replace')}")
    return (result.stdout, elapsed) if timed else result.stdout


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def prepare(path, args, env):
    caller, worker, startup = (path / name for name in ("caller", "worker", "startup"))
    for directory, manifest in [(caller, GO_WORKER), (worker, SCATTO_WORKER), (startup, GO_WORKER)]:
        (directory / "src").mkdir(parents=True)
        shutil.copyfile(manifest, directory / "scatto.toml")
    shutil.copyfile(HERE / "caller.sctt", caller / "src/main.sctt")
    shutil.copyfile(FIXTURE / "scatto_worker.sctt", worker / "src/main.sctt")
    (caller / "src/settings.sctt").write_text(
        f"pub fn calls() -> Int {{ return {args.calls} }}\n"
        f"pub fn codec_iterations() -> Int {{ return {args.codec_iterations} }}\n"
        f"pub fn timeout_ms() -> Int {{ return {args.timeout_ms} }}\n",
        encoding="utf-8",
    )
    (startup / "scatto.toml").write_bytes(GO_WORKER.read_bytes().split(b"[permissions]")[0])
    (startup / "src/main.sctt").write_text(
        'import std.io\nfn main() -> Unit effects [Console] { io.print("ready") }\n',
        encoding="utf-8",
    )
    (startup / "ready.go").write_text(
        'package main\nimport "fmt"\nfunc main() { fmt.Println("ready") }\n',
        encoding="utf-8",
    )

    for directory, scatto, go in [(caller, "scatto", "go"), (worker, "scatto-worker", "go-host")]:
        for target, output in [(scatto, "src"), (go, "go")]:
            command = [args.scatto, "bind", "bridge"]
            options = ["--idl", FIXTURE / "bridge.idl.json", "--lang", target, "--output", output]
            execute(command + ["generate", *options], directory, env)
            execute(command + ["check", *options], directory, env)
    shutil.copyfile(FIXTURE / "go_worker.go", caller / "go/main.go")
    shutil.copyfile(HERE / "host.go", worker / "go/main.go")
    for directory, output in [(caller, "worker"), (worker, "host")]:
        execute(["go", "build", "-trimpath", "-o", output, "go/bridge.go", "go/main.go"], directory, env)
    execute(["go", "build", "-trimpath", "-o", "ready", "ready.go"], startup, env)
    for directory in (caller, worker, startup):
        execute([args.scatto, "build", "--offline"], directory, env)

    scatto_worker = worker / "dist/program"
    commands = {
        "scatto_ready_process": ([startup / "dist/program"], startup),
        "go_ready_process": ([startup / "ready"], startup),
        "scatto_to_go": ([args.scatto, "run", "--allow", "process"], caller),
        "go_to_scatto": ([worker / "host", scatto_worker, digest(scatto_worker),
                          str(args.codec_iterations), str(args.calls), str(args.timeout_ms)], worker),
    }
    binaries = {
        "scatto_ready": startup / "dist/program",
        "go_ready": startup / "ready",
        "scatto_caller": caller / "dist/program",
        "go_worker": caller / "worker",
        "go_host": worker / "host",
        "scatto_worker": scatto_worker,
    }
    return commands, {name: {"bytes": binary.stat().st_size, "sha256": digest(binary)}
                      for name, binary in binaries.items()}


def measure(name, command, args, env):
    argv, directory = command
    output, elapsed = execute(argv, directory, env, timed=True)
    result = {"wall_ns": elapsed}
    if name.endswith("_ready_process"):
        if output != b"ready\n":
            raise ValueError(f"{name} returned unexpected stdout {output!r}")
    else:
        try:
            codec, calls = map(int, output.splitlines())
        except ValueError as error:
            raise ValueError(f"{name} returned unexpected stdout: {output!r}") from error
        if codec <= 0 or calls <= 0:
            raise ValueError(f"{name} batch below timer resolution, increase iterations")
        unit = 1_000_000 if name == "scatto_to_go" else 1
        result["codec_ns_per_iteration"] = codec * unit / args.codec_iterations
        result["round_trip_ns_per_call"] = calls * unit / args.calls
    return result


def stats(samples):
    result = {}
    for key in samples[0]:
        values = sorted(sample[key] for sample in samples)
        result[key] = {"median": statistics.median(values), "p95": values[math.ceil(len(values) * 0.95) - 1]}
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scatto", type=Path, required=True)
    parser.add_argument("--runtime", type=Path, required=True)
    parser.add_argument("--runtime-profile", required=True, choices=("debug", "release"))
    parser.add_argument("--scratch", type=Path, required=True)
    parser.add_argument("--revision", required=True, help="revision used to build scatto and the runtime")
    parser.add_argument("--target-context", required=True, choices=("native", "emulated"))
    parser.add_argument("--cpu", required=True, help="physical host CPU model")
    parser.add_argument("--samples", type=int, default=20)
    parser.add_argument("--warmups", type=int, default=3)
    parser.add_argument("--calls", type=int, default=12)
    parser.add_argument("--codec-iterations", type=int, default=2000)
    parser.add_argument("--timeout-ms", type=int, default=5000)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if min(args.samples, args.calls, args.codec_iterations) < 1 or args.warmups < 0:
        parser.error("samples, calls and codec iterations must be positive; warmups cannot be negative")
    if not 1 <= args.timeout_ms <= 60_000:
        parser.error("timeout must be between 1 and 60000 ms")
    args.scatto, args.runtime, args.scratch = (item.resolve(strict=True)
                                             for item in (args.scatto, args.runtime, args.scratch))

    load_before = os.getloadavg()
    with tempfile.TemporaryDirectory(prefix="scatto-bridge-bench-", dir=args.scratch) as workspace:
        env = os.environ.copy()
        for name in tuple(env):
            if name.startswith(("SCATTO_", "GO")):
                del env[name]
        env.update(SCATTO_RUNTIME_ARCHIVE=str(args.runtime), SCATTO_HOME=f"{workspace}/home",
                   TMPDIR=workspace, GOPROXY="off", GOSUMDB="off", GOTOOLCHAIN="local",
                   GOWORK="off", GOENV="off", CGO_ENABLED="0", GOCACHE=str(args.scratch / "go-cache"))
        path = Path(workspace)
        commands, binaries = prepare(path, args, env)
        cases = {name: {"first": measure(name, command, args, env), "samples": []}
                 for name, command in commands.items()}
        names = list(commands)
        for index in range(args.warmups + args.samples):
            offset = index % len(names)
            for name in names[offset:] + names[:offset]:
                sample = measure(name, commands[name], args, env)
                if index >= args.warmups:
                    cases[name]["samples"].append(sample)
        for case in cases.values():
            case["summary"] = stats(case["samples"])
        report = {
            "schema_version": 1,
            "source_revision": args.revision,
            "system": platform.system(),
            "system_release": platform.release(),
            "machine": platform.machine(),
            "physical_cpu": args.cpu,
            "load_average": {"before": load_before, "after": os.getloadavg()},
            "target_context": args.target_context,
            "toolchains": {
                "scatto": execute([args.scatto, "--version"], path, env).decode().strip(),
                "go": execute(["go", "version"], path, env).decode().strip(),
                "cc": execute(["cc", "--version"], path, env).decode().splitlines()[0],
                "python": platform.python_version(),
                "runtime_archive_sha256": digest(args.runtime),
                "scatto_cli_sha256": digest(args.scatto),
            },
            "fixture_sha256": digest(FIXTURE / "bridge.idl.json"),
            "run": {"runtime_profile": args.runtime_profile, "samples": args.samples,
                    "warmups": args.warmups, "calls_per_batch": args.calls,
                    "codec_iterations_per_batch": args.codec_iterations,
                    "timeout_ms": args.timeout_ms,
                    "rss": None, "rss_reason": "process tree RSS was not sampled"},
            "binaries": binaries,
            "cases": cases,
        }
    args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
