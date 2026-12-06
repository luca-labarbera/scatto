#!/usr/bin/env python3
"""Check Scatto's miss path when consecutive searches use different subjects."""

import argparse
import hashlib
import json
import os
import shutil
import statistics
import subprocess
import tempfile
from pathlib import Path

from run import HERE, ROUNDS, fixture


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('scatto', 'runtime', 'baseline-runtime', 'scratch', 'out'):
        parser.add_argument(f'--{name}', required=True, type=Path)
    parser.add_argument('--samples', type=int, default=15)
    parser.add_argument('--near-miss', action='store_true',
                        help='include the literal prefix in every record, followed by invalid hex')
    args = parser.parse_args()
    if args.samples < 3:
        parser.error('--samples must be at least 3')
    args.scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='regex-alternating-', dir=args.scratch) as root:
        project = Path(root).resolve()
        (project / 'src').mkdir()
        data = project / 'data'
        data.mkdir()
        shutil.copyfile(HERE / 'scatto/scatto.toml', project / 'scatto.toml')
        shutil.copyfile(HERE / 'alternating.sctt', project / 'src/main.sctt')
        left = fixture(False)
        if args.near_miss:
            left = left.replace(b'profile=', b'session=g')
        right = left[:-2] + b'x\n'
        subjects = {'left.txt': left, 'right.txt': right}
        for name, content in subjects.items():
            (data / name).write_bytes(content)
        env = os.environ.copy()
        env.pop('SCATTO_GC_STRESS', None)
        env.update(SCATTO_HOME=str(project / 'home'), SCATTO_FS_READ_ROOT_COUNT='1',
                   SCATTO_FS_READ_ROOT_0=str(data))
        build = [args.scatto.resolve(), 'build', '--release', '--locked', '--offline']
        programs = {}
        hashes = {}
        for name, archive in [('baseline', args.baseline_runtime), ('candidate', args.runtime)]:
            subprocess.run(build, cwd=project, check=True,
                           env=env | {'SCATTO_RUNTIME_ARCHIVE': str(archive.resolve())})
            programs[name] = project / f'dist/{name}'
            shutil.copy2(project / 'dist/program', programs[name])
            with archive.open('rb') as binary:
                hashes[name] = hashlib.file_digest(binary, 'sha256').hexdigest()
        samples = {name: [] for name in programs}
        order = list(programs)
        for index in range(-1, args.samples):
            for name in (order if index % 2 == 0 else order[::-1]):
                output = subprocess.check_output([programs[name]], cwd=project, env=env, text=True)
                score, elapsed = map(int, output.splitlines())
                if score != 0:
                    raise ValueError(f'{name} unexpectedly matched an alternating subject')
                if index >= 0:
                    samples[name].append(elapsed)
    report = {
        'schema': 1,
        'workload': 'alternating distinct no-match subjects, two is_match calls per iteration',
        'rounds_per_sample': ROUNDS,
        'verified_score': 0,
        'near_miss': args.near_miss,
        'input_sha256': {name: hashlib.sha256(content).hexdigest() for name, content in subjects.items()},
        'runtime_sha256': hashes,
        'samples_ms': samples,
        'median_loop_ms': {name: statistics.median(values) for name, values in samples.items()},
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + '\n')
    print(report['median_loop_ms'])


if __name__ == '__main__':
    main()
