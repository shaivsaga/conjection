#!/usr/bin/env python3
"""Time the conjection binary against the Python audit and write BENCHMARKS.json."""
import argparse
import datetime
import json
import math
import os
import platform
import random
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DROP = ['sudo', '-n', 'sh', '-c', 'sync; echo 3 > /proc/sys/vm/drop_caches']


def output(*argv):
    return subprocess.run(argv, capture_output=True, text=True, check=True).stdout.strip()


def once(argv):
    start = time.perf_counter_ns()
    code = subprocess.run(argv, cwd=ROOT, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode
    return (time.perf_counter_ns() - start) / 1e6, code


def summary(samples, codes):
    ordered = sorted(samples)
    return {'runs': len(samples), 'median_ms': round(statistics.median(ordered), 3),
            'p95_ms': round(ordered[math.ceil(len(ordered) * 0.95) - 1], 3), 'min_ms': round(ordered[0], 3),
            'exit_codes': sorted(set(codes)), 'samples_ms': [round(s, 3) for s in samples]}


def series(argv, runs, warmups=3, before=None):
    for _ in range(warmups):
        once(argv)
    results = []
    for _ in range(runs):
        if before:
            subprocess.run(before, check=True)
        results.append(once(argv))
    return summary(*zip(*results))


def large_tree(root):
    """About 40 MB in 4000 files of code-like text, with a few planted findings."""
    rng = random.Random(40)
    words = ['value', 'proof', 'lemma', 'state', 'bound', 'check', 'result', 'index']

    def line(number):
        a, b, c = rng.sample(words, 3)
        return f'{a}_{number} = {b}.{c}("{a}/{b}-{c}", {rng.randrange(999)}.5)  # {a} {b} {c}\n'

    pool = [line(n) for n in range(5000)]
    for n in range(4000):
        path = root / f'd{n % 40}' / f'f{n}{(".py", ".rs", ".md", ".txt")[n % 4]}'
        path.parent.mkdir(exist_ok=True)
        body = ''.join(rng.choices(pool, k=160))
        if n % 500 == 7:
            # Assembled so this file passes the audit.
            body += '# 10.1' + '.2.3 and someone' + '@' + 'example.org\n'
        path.write_text(body)
    git = ['git', '-C', str(root), '-c', 'user.name=bench', '-c', 'user.email=bench@invalid']
    for argv in (['init', '-q'], ['add', '-A'], ['commit', '-q', '-m', 'test: bench tree']):
        subprocess.run(git + argv, check=True)
    return sum(p.stat().st_size for p in root.glob('d*/*'))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('--static', type=Path, help='a statically linked build whose size to record')
    options = parser.parse_args()
    binary = str(options.binary.resolve(strict=True))
    python_audit = ['python3', '-B', str(ROOT / 'lean-aci/audit_tree.py')]
    commands = {'help': [binary, '--help'], 'doctor_json': [binary, 'doctor', '--json'],
                'audit_json': [binary, 'audit', '--json'], 'python_audit': python_audit}
    cpu = next((line.split(':', 1)[1].strip() for line in Path('/proc/cpuinfo').read_text().splitlines()
                if line.startswith('model name')), 'unknown')
    report = {
        'date_utc': datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ'),
        'machine': {'cpu': cpu, 'vcpus': os.cpu_count(), 'kernel': platform.release(),
                    'rustc': output('rustc', '--version'), 'python': platform.python_version()},
        'warmups': 3,
        'warm': {name: series(argv, 50) for name, argv in commands.items()},
    }
    if subprocess.run(DROP, capture_output=True).returncode == 0:
        report['cold_page_cache'] = {name: series(argv, 50, warmups=0, before=DROP) for name, argv in commands.items()}
    else:
        report['cold_page_cache'] = 'not measured: dropping the page cache was not permitted'
    sections = [line.split() for line in output('size', '-A', binary).splitlines()]
    report['binary'] = {'bytes': os.path.getsize(binary),
                        'sections': {s[0]: int(s[1]) for s in sections if len(s) == 3 and s[1].isdigit()}}
    if options.static:
        report['static_binary'] = {'bytes': options.static.stat().st_size,
                                   'help': series([str(options.static.resolve()), '--help'], 50)}
    with tempfile.TemporaryDirectory() as scratch:
        root = Path(scratch)
        size = large_tree(root)
        rust = [binary, 'audit', str(root)]
        python = python_audit + ['--root', str(root)]
        found = [subprocess.run(argv, capture_output=True, text=True).stdout for argv in (rust, python)]
        if found[0] != found[1] or not found[0]:
            raise SystemExit('the two audits disagree on the generated tree')
        timed = {'rust': series(rust, 5, warmups=1), 'python': series(python, 5, warmups=1)}
        report['large_tree'] = {
            'files': 4000, 'bytes': size, 'findings': len(found[0].splitlines()), 'warmups': 1, **timed,
            'speedup_median': round(timed['python']['median_ms'] / timed['rust']['median_ms'], 1),
        }
    (ROOT / 'BENCHMARKS.json').write_text(json.dumps(report, indent=1) + '\n')
    for name, row in report['warm'].items():
        print(f'{name}: median {row["median_ms"]} ms, p95 {row["p95_ms"]} ms')
    print(f'large tree: {report["large_tree"]["speedup_median"]}x, binary {report["binary"]["bytes"]} bytes')


if __name__ == '__main__':
    main()
