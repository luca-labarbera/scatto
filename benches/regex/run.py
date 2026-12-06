#!/usr/bin/env python3
"""Compare compiled regex operations in Scatto, Rust and Python on ASCII logs."""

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
ROUNDS = 24000  # Also fixed in the three workload programs.


def fixture(with_matches):
    return ''.join(
        f'2026-12-06T12:00:00Z INFO session={index:012x} action=read account={index % 17}\n'
        if with_matches else
        f'2026-12-06T12:00:00Z INFO profile={index:012x} action=read account={index % 17}\n'
        for index in range(128)
    ).encode('ascii')


def run(command, project, env):
    started = time.perf_counter_ns()
    data = subprocess.run(command, cwd=project, env=env, check=True, stdout=subprocess.PIPE).stdout
    wall_ms = (time.perf_counter_ns() - started) / 1_000_000
    preview, score, elapsed = data.rstrip(b'\n').rsplit(b'\n', 2)
    return preview, int(score), float(elapsed), wall_ms


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('scatto', 'runtime', 'rust', 'out', 'scratch'):
        parser.add_argument(f'--{name}', type=Path, required=True)
    parser.add_argument('--baseline-runtime', type=Path,
                        help='ABI-compatible runtime for interleaved Scatto A/B samples')
    parser.add_argument('--samples', type=int, default=9)
    args = parser.parse_args()
    if args.samples < 3:
        parser.error('--samples must be at least 3')
    args.scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='regex-bench-', dir=args.scratch) as scratch:
        project = Path(scratch).resolve() / 'project'
        shutil.copytree(HERE / 'scatto', project)
        data = project / 'data'
        data.mkdir()
        compiler = args.scatto.resolve()
        env = os.environ.copy()
        env.pop('SCATTO_GC_STRESS', None)
        env.update(
            SCATTO_RUNTIME_ARCHIVE=str(args.runtime.resolve()),
            SCATTO_HOME=str(Path(scratch).resolve() / 'home'),
            SCATTO_FS_READ_ROOT_COUNT='1',
            SCATTO_FS_READ_ROOT_0=str(data),
        )
        build = [compiler, 'build', '--release', '--locked', '--offline']
        artifact = project / 'dist/program'
        if args.baseline_runtime:
            baseline_env = env | {'SCATTO_RUNTIME_ARCHIVE': str(args.baseline_runtime.resolve())}
            subprocess.run(build, cwd=project, env=baseline_env, check=True)
            baseline = project / 'dist/program-baseline'
            shutil.copy2(artifact, baseline)
        subprocess.run(build, cwd=project, env=env, check=True)
        commands = {
            'scatto': [artifact],
            'rust': [args.rust.resolve()],
            'python': [sys.executable, HERE / 'python.py'],
        }
        if args.baseline_runtime:
            commands['scatto_baseline'] = [baseline]
        results = {}
        for workload, is_match in [('redact', True), ('no_match', False)]:
            input_bytes = fixture(is_match)
            (data / 'input.txt').write_bytes(input_bytes)
            expected_preview = b'\n'.join(
                line[:line.index(b'session=') + len(b'session=')] + b'[redacted]' + line[line.index(b' action='):]
                for line in input_bytes.splitlines()
            ) + b'\n' if is_match else input_bytes
            expected_score = ROUNDS * (len(expected_preview) + (21 if is_match else 0))
            rows = {name: [] for name in commands}
            names = list(commands)
            for index in range(-1, args.samples):
                rotation = index % len(names)
                for name in names[rotation:] + names[:rotation]:
                    preview, score, elapsed, wall = run(commands[name], project, env)
                    if preview != expected_preview or score != expected_score:
                        raise ValueError(f'{workload}/{name}: output or score mismatch ({score} != {expected_score})')
                    if index >= 0:
                        rows[name].append({'loop_ms': elapsed, 'process_ms': wall})
            results[workload] = {
                'input_bytes': len(input_bytes),
                'input_sha256': hashlib.sha256(input_bytes).hexdigest(),
                'verified_score': expected_score,
                'samples': rows,
                'median_loop_ms': {name: statistics.median(row['loop_ms'] for row in samples) for name, samples in rows.items()},
                'median_process_ms': {name: statistics.median(row['process_ms'] for row in samples) for name, samples in rows.items()},
            }
        report = {
            'schema': 1,
            'measured_utc': datetime.now(timezone.utc).isoformat(),
            'platform': platform.platform(),
            'cpu': subprocess.check_output(['sysctl', '-n', 'machdep.cpu.brand_string'], text=True).strip()
            if sys.platform == 'darwin' else platform.processor(),
            'scatto': json.loads(subprocess.check_output([compiler, '--version', '--json'], cwd=project, env=env)),
            'rust_regex': '1.13.2',
            'rustc': subprocess.check_output(['rustc', '--version'], text=True).strip(),
            'python': platform.python_version(),
            'rounds_per_sample': ROUNDS,
            'workloads': results,
        }
        if args.baseline_runtime:
            for name, archive in [('scatto', args.runtime), ('scatto_baseline', args.baseline_runtime)]:
                with archive.open('rb') as binary:
                    report.setdefault('runtime_sha256', {})[name] = hashlib.file_digest(binary, 'sha256').hexdigest()
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + '\n')
    for name, result in results.items():
        print(name, result['median_loop_ms'])


if __name__ == '__main__':
    main()
