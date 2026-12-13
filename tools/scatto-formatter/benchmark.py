"""Reproduce the formatter comparison from two prebuilt release pairs."""

import argparse
import hashlib
import json
import platform
import re
import resource
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from run_pipeline import REPO, ROOT, format_source


def workloads(revision):
    dense = "fn rule_{i}(x:Int)->Int{{\n\t// applies an adjustment\nlet y=x+ -1\nreturn ( y*2 )\n}}\n"
    longer = (
        "fn calculate_the_standard_adjustment_for_registered_input_{i}(x:Int)->Int{{\n"
        "\t// Keep this longer comment in the formatted output for the registered input.\n"
        "let y=x+ -1\nreturn ( y*2 )\n}}\n"
    )
    nested = (
        "fn example_{i}(x:Int)->Int{{\nif x<0{{\n\tif x== -1{{\n// nested fallback\nreturn  0\n}}\n"
        "return x+1\n}}\nreturn x*2\n}}\n"
    )
    canonical = (
        "fn rule_{i}(x: Int) -> Int {{\n    // applies an adjustment\n"
        "    let y = x + -1\n    return (y * 2)\n}}\n"
    )
    canonical_nested = (
        "fn rule_with_a_longer_identifier_{i}(x: Int) -> Int {{\n    if x < 0 {{\n        if x == -1 {{\n"
        "            // use the configured adjustment for negative values\n            return 0\n"
        "        }}\n        return x + 1\n    }}\n    return x * 2\n}}\n"
    )

    def functions(template, count):
        return "".join(template.format(i=i) for i in range(count)).encode()

    yield "dense-24000", functions(dense, 24000)
    yield "long-dense-24000", functions(longer, 24000)
    yield "nested-dense-12000", functions(nested, 12000)
    yield "canonical-16000", functions(canonical, 16000)
    yield "canonical-nested-10000", functions(canonical_nested, 10000)
    comment = b"/*" + b"x" * (8 * 1024 * 1024 - 2) + b"*/\n"
    yield "comment-heavy-4000", comment + functions(dense, 4000)
    yield "expanding-comments-85000", (
        b"fn main()->Unit{\n" + b"if true{\n" * 8
        + b"// preserve indentation on this line\n" * 85000 + b"}\n" * 9
    )
    original = subprocess.check_output(
        ["git", "show", f"{revision}:tools/scatto-formatter/src/main.sctt"], cwd=REPO
    )
    mixed = b"".join(
        line.lstrip(b" ") if line.startswith(b"    ") else line
        for line in original.splitlines(keepends=True)
        if not line.startswith(b"import ")
    )
    yield "mixed-formatter-120", mixed * 120
    wide = "// short addition {i}\n" + " " * 300 + "// small fallback\n"
    yield "wide-15000", b"fn main()->Unit{\n" + functions(wide, 15000) + b"}\n"


def timed(call):
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    parent = time.process_time_ns()
    start = time.perf_counter_ns()
    call()
    elapsed = time.perf_counter_ns() - start
    parent_cpu = time.process_time_ns() - parent
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    children_cpu = after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime
    return [round(elapsed / 1000), round(children_cpu * 1_000_000 + parent_cpu / 1000)]


def check_output(path, expected):
    if path.read_bytes() != expected:
        raise RuntimeError(f"formatter output mismatch in {path}")


def measure_peaks(work, source, result, pair):
    # Measure each process separately, outside the timing loop.
    darwin = sys.platform == "darwin"
    flag = "-l" if darwin else "-v"
    scale = 1 if darwin else 1024
    if darwin:
        marker = rb"(\d+)\s+maximum resident set size"
    else:
        marker = rb"Maximum resident set size \(kbytes\):\s*(\d+)"
    wrappers = []
    logs = []
    for role, binary in zip(("worker", "renderer"), pair):
        wrapper = work / role
        log = work / (role + ".rss")
        wrapper.write_text(
            "#!/bin/sh\nexport LC_ALL=C\n"
            f'exec /usr/bin/time {flag} {shlex.quote(str(binary))} "$@" 2> {shlex.quote(str(log))}\n'
        )
        wrapper.chmod(0o700)
        wrappers.append(wrapper)
        logs.append(log)
    command = [
        sys.executable, "-B", "-c",
        "import resource, sys, run_pipeline\n"
        "run_pipeline.format_source(*sys.argv[1:], sys.stdout.buffer)\n"
        "print(resource.getrusage(resource.RUSAGE_SELF).ru_maxrss, file=sys.stderr)",
        source, *wrappers,
    ]
    with result.open("wb") as out:
        measured = subprocess.run(command, cwd=ROOT, stdout=out, stderr=subprocess.PIPE, check=True)
    peaks = [int(measured.stderr)]
    for log in logs:
        match = re.search(marker, log.read_bytes())
        if not match:
            raise RuntimeError(f"missing peak RSS in {log}")
        peaks.append(int(match.group(1)))
    return [value * scale for value in peaks]


def measure(work, data, pairs, rust):
    (work / "src").mkdir()
    manifest = work / "scatto.toml"
    manifest.write_text('[package]\nname="fixture"\nversion="0.1.0"\nedition="2026"\nkind="bin"\n')
    source = work / "src/main.sctt"
    result = work / "result"

    def run_rust(directory):
        subprocess.run(rust, cwd=directory, stdout=subprocess.DEVNULL, check=True)

    source.write_bytes(data)
    run_rust(work)
    expected = source.read_bytes()
    source.write_bytes(data)
    # Rust rewrites its input in place. Prepare a fresh copy for each iteration.
    for i in range(10):
        directory = work / f"rust-{i}"
        (directory / "src").mkdir(parents=True)
        shutil.copyfile(manifest, directory / "scatto.toml")
        (directory / "src/main.sctt").write_bytes(data)

    def series(rewrite):
        order = ["rust", *pairs]
        rows = {name: [] for name in order}
        for i in range(10):
            start = i % len(order)
            for name in order[start:] + order[:start]:
                if rewrite:
                    source.write_bytes(data)
                if name == "rust":
                    directory = work if rewrite else work / f"rust-{i}"
                    row = timed(lambda: run_rust(directory))
                    check_output(directory / "src/main.sctt", expected)
                else:
                    with result.open("wb") as out:
                        row = timed(lambda: format_source(source, *pairs[name], out))
                    check_output(result, expected)
                if i:
                    rows[name].append(row)
        return rows

    case = {
        "source_bytes": len(data),
        "source_sha256": hashlib.sha256(data).hexdigest(),
        "output_bytes": len(expected),
        "pipeline_samples": series(False),
    }
    if data == expected:
        case["fresh_source_samples"] = series(True)
    peaks = {name: [] for name in pairs}
    order = list(pairs)
    for i in range(7):
        for name in order:
            sample = measure_peaks(work, source, result, pairs[name])
            check_output(result, expected)
            if i:
                peaks[name].append(sample)
        order.reverse()
    case["peak_rss_bytes"] = peaks
    return case


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base-revision", required=True, help="Git revision for the mixed workload")
    parser.add_argument("--base", type=Path, nargs=2, metavar=("HELPER", "RENDERER"), required=True)
    parser.add_argument("--updated", type=Path, nargs=2, metavar=("HELPER", "RENDERER"), required=True)
    parser.add_argument("--rust", default="scatto", help="Reference Scatto CLI")
    args = parser.parse_args()
    rust = shutil.which(args.rust)
    if not rust:
        parser.error(f"reference CLI not found: {args.rust}")
    rust = Path(rust).resolve()
    if not Path("/usr/bin/time").is_file() or sys.platform not in ("darwin", "linux"):
        parser.error("peak RSS measurements require /usr/bin/time on macOS or Linux")
    pairs = {
        name: [path.resolve(strict=True) for path in paths]
        for name, paths in (("base", args.base), ("updated", args.updated))
    }
    revision = subprocess.check_output(
        ["git", "rev-parse", "--verify", "--end-of-options", args.base_revision + "^{commit}"],
        cwd=REPO, text=True,
    ).strip()
    report = {
        "platform": platform.platform(),
        "timing": (
            "One warmup, then nine rotating runs. CPU includes the loaded launcher and all workers. "
            "The reference formats separate copies in place. Fresh input is rewritten before each run. "
            "Outputs are compared byte for byte."
        ),
        "memory": "One warmup, then six alternating peak RSS measurements per process outside timing.",
        "baseline_commit": revision,
        "reference": json.loads(subprocess.check_output([rust, "--version", "--json"])),
        "helper_renderer_sha256": {
            name: [hashlib.sha256(path.read_bytes()).hexdigest() for path in pair]
            for name, pair in pairs.items()
        },
        "sample_columns": ["elapsed_us", "cpu_us"],
        "peak_columns": ["launcher", "worker", "renderer"],
        "cases": {},
    }
    reference = [rust, "fmt"]
    if b"--engine" in subprocess.check_output([*reference, "--help"]):
        reference.extend(["--engine", "rust"])
    inputs = ROOT / ".scatto/inputs"
    inputs.mkdir(parents=True, exist_ok=True)
    for name, data in workloads(revision):
        with tempfile.TemporaryDirectory(dir=inputs) as directory:
            case = measure(Path(directory), data, pairs, reference)
            if name.startswith("canonical-") and "fresh_source_samples" not in case:
                raise RuntimeError(f"reference reformatted the canonical case {name}")
            report["cases"][name] = case
    json.dump(report, sys.stdout, indent=2)
    print()


if __name__ == "__main__":
    main()
