#!/usr/bin/env python3
"""Compare Scatto HTML extraction with its Rust engine and Python Beautiful Soup."""

import argparse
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
from datetime import datetime, timezone
from pathlib import Path


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SELECTOR = "article.is-latest-news h3 a[href]"
ROUNDS = 20


def invoke(argv, *, cwd, env, capture=True, timeout=600):
    return subprocess.run(
        [str(arg) for arg in argv], cwd=cwd, env=env, check=True,
        stdout=subprocess.PIPE if capture else None,
        stderr=subprocess.PIPE if capture else None,
        text=capture, timeout=timeout,
    )


def process_env(data, runtime, scratch):
    env = os.environ.copy()
    env.pop("SCATTO_GC_STRESS", None)
    env.update(
        SCATTO_RUNTIME_ARCHIVE=str(runtime.resolve()),
        SCATTO_HOME=str((scratch / "home").resolve()),
        SCATTO_FS_READ_ROOT_COUNT="1",
        SCATTO_FS_READ_ROOT_0=str(data.resolve()),
    )
    return env


def output_parts(stdout):
    lines = stdout.splitlines()
    if not lines:
        raise ValueError("program returned empty stdout")
    last = lines[-1]
    loop_ms = float(last)
    return "\n".join(lines[:-1]) + "\n", loop_ms


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scatto", type=Path, required=True, help="release Scatto CLI")
    parser.add_argument("--runtime", type=Path, required=True, help="matching release runtime archive")
    parser.add_argument("--rust", type=Path, required=True, help="release Rust baseline executable")
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--samples", type=int, default=9)
    parser.add_argument("--warmups", type=int, default=2)
    parser.add_argument("--scratch", type=Path, default=HERE / ".build")
    parser.add_argument("--out", type=Path, default=HERE / ".build/html-extract-raw.json")
    parser.add_argument("--prepare-only", action="store_true", help="build and verify outputs without timing samples")
    args = parser.parse_args()
    if args.samples < 3 or args.warmups < 0:
        parser.error("--samples must be >= 3 and --warmups >= 0")

    page = args.input.resolve(strict=True)
    page_bytes = page.read_bytes()
    args.scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="html-extract-", dir=args.scratch) as temporary:
        scratch = Path(temporary).resolve()
        project = scratch / "scatto-project"
        data = project / "data"
        (project / "src").mkdir(parents=True)
        data.mkdir()
        shutil.copyfile(HERE / "scatto/scatto.toml", project / "scatto.toml")
        shutil.copyfile(HERE / "scatto/src/main.sctt", project / "src/main.sctt")
        shutil.copyfile(page, data / "page.html")

        compiler = args.scatto.resolve(strict=True)
        runtime = args.runtime.resolve(strict=True)
        rust = args.rust.resolve(strict=True)
        env = process_env(data, runtime, scratch)
        invoke([compiler, "build", "--release", "--locked", "--offline"], cwd=project, env=env, capture=False)
        commands = {
            "Scatto": ([project / "dist/program"], project),
            "Rust": ([rust, page], ROOT),
            "Python": ([sys.executable, HERE / "python/main.py", page], ROOT),
        }

        outputs = {}
        for name, (command, cwd) in commands.items():
            completed = invoke(command, cwd=cwd, env=env)
            outputs[name], _ = output_parts(completed.stdout)
        if len(set(outputs.values())) != 1:
            raise SystemExit("Scatto, Rust, and Python produced different ordered href/title output")
        expected = outputs["Scatto"]
        if int(expected.splitlines()[0]) < 1:
            raise SystemExit("selector matched no links")

        results = None
        if not args.prepare_only:
            results = {name: [] for name in commands}
            names = list(commands)
            total_runs = args.warmups + args.samples
            for index in range(total_runs):
                offset = index % len(names)
                order = names[offset:] + names[:offset]
                for name in order:
                    command, cwd = commands[name]
                    started = time.perf_counter_ns()
                    completed = invoke(command, cwd=cwd, env=env)
                    process_ms = (time.perf_counter_ns() - started) / 1_000_000
                    output, loop_ms = output_parts(completed.stdout)
                    if output != expected:
                        raise SystemExit(f"{name} output changed in timed run {index}")
                    if index >= args.warmups:
                        results[name].append({"loop_ms": loop_ms, "process_ms": round(process_ms, 4)})

        report = {
            "schema": 1,
            "benchmark": "scatto-html-extract-cross-language-v1",
            "measured_utc": datetime.now(timezone.utc).isoformat(),
            "platform": platform.platform(),
            "machine": platform.machine(),
            "processor": platform.processor(),
            "rustc": subprocess.check_output(["rustc", "--version", "--verbose"], text=True).strip(),
            "cargo": subprocess.check_output(["cargo", "--version"], text=True).strip(),
            "scatto_version": json.loads(subprocess.check_output([compiler, "--version", "--json"], cwd=ROOT, env=env, text=True)),
            "python": sys.version,
            "beautifulsoup4": __import__("bs4").__version__,
            "python_parser": "html.parser (Python standard library)",
            "scatto_cli": str(compiler),
            "runtime_archive": str(runtime),
            "rust_baseline": str(rust),
            "input": {"name": page.name, "bytes": len(page_bytes), "sha256": hashlib.sha256(page_bytes).hexdigest()},
            "selector": SELECTOR,
            "matches": int(expected.splitlines()[0]),
            "verified_output_sha256": hashlib.sha256(expected.encode("utf-8")).hexdigest(),
            "workload": "UTF-8 file read/decode, HTML parse, CSS select in document order, href and text extraction; no network",
            "rounds_per_process": ROUNDS,
            "warmups": args.warmups,
            "results": results,
            "limitations": [
                "Scatto std.html and Rust baseline share scatto-html's snapshot parser and selector implementation; this compares binding/runtime overhead, not independent parser libraries.",
                "Python uses Beautiful Soup 4 with html.parser; parser implementation differs.",
                "loop_ms is measured inside each program around 20 parses/selects/extractions; process_ms also includes fresh-process startup, file read/decode and output capture.",
                "One captured ANSA page; page markup and matched articles can change in a future capture.",
            ],
        }
        if results is not None:
            report["medians"] = {
                name: {
                    "loop_ms_per_parse": round(statistics.median(row["loop_ms"] for row in samples) / ROUNDS, 4),
                    "process_ms_per_parse": round(statistics.median(row["process_ms"] for row in samples) / ROUNDS, 4),
                }
                for name, samples in results.items()
            }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
    print(json.dumps({key: value for key, value in report.items() if key != "results"}, indent=2, ensure_ascii=False))
    if results is not None:
        print(json.dumps(results, indent=2, ensure_ascii=False))
    print(f"raw: {args.out}")


if __name__ == "__main__":
    main()
