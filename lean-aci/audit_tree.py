"""Check repository rules that prose cannot enforce. Findings never quote matched text."""
from __future__ import annotations
import argparse
import ast
import hashlib
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SUMS = 'SHA256SUMS.txt'
LEAKS = {
    'private-path': r'/(?:home|Users|root|mnt|run/user)/[\w.-]|[a-z]:\\Users\\',
    'email': r'[\w.%+-]+@[\w-]+(?:\.[\w-]+)*\.[a-z]{2,}',
    'network': r'(?<![\d.])(?!127\.0\.0\.1(?![\d.]))(?:\d{1,3}\.){3}\d{1,3}(?![\d.])|\.(?:internal|intranet|localdomain|corp|lan)\b',
    'credential': r'-----BEGIN [A-Z0-9 ]*PRIVATE KEY|\b(?:AKIA|ASIA)[A-Z0-9]{16}\b|\b(?:gh[pousr]_|github_pat_|glpat-|sk-|xox[baprs]-)[\w-]{16,}|\beyJ[\w-]+\.[\w-]+\.[\w-]+',
}
LEAKS = {rule: re.compile(pattern, re.I) for rule, pattern in LEAKS.items()}
ARTIFACT = re.compile(r'(?:^|/)(?:target|__pycache__|scratch|checks)/|\.(?:olean|pyc|log|jsonl)$'
                      r'|(?:^|/)(?:attestation\.json|RECEIPT\.md|lean-credit\.md|\.env[^/]*)$')
SUBJECT = re.compile(r'(?:build|chore|ci|docs|feat|fix|perf|refactor|revert|style|test)(?:\([\w./-]+\))?!?: \S.*')
LINK = re.compile(r'\]\((?!https?:|#)([^)#\s]+)')
FLAG = re.compile(r'(?<![\w-])--[a-z][\w-]+')
EXPORT = re.compile(r'^export (\w+)', re.M)
# The dashboard must work offline. The SVG namespace is an identifier, not a request.
REMOTE = re.compile(r'(?:https?:)?//(?!www\.w3\.org/2000/svg)[\w-]+\.\w', re.I)
VARIABLE = re.compile(r'\bCONJECTION_[A-Z_]+\b')
# Flags of tools this repository calls but does not define.
FOREIGN_FLAGS = {'--offline', '--locked', '--release'}
ADR_SECTIONS = ('## Status', '## Context', '## Decision', '## Positive consequences', '## Negative consequences')


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def checksums(files):
    return ''.join(f'{digest(files[p])}  {p}\n' for p in sorted(files) if p != SUMS).encode()


def imports(source):
    for node in ast.walk(ast.parse(source)):
        if isinstance(node, ast.Import):
            yield from (alias.name.split('.')[0] for alias in node.names)
        elif isinstance(node, ast.ImportFrom) and not node.level:
            yield node.module.split('.')[0]


def audit(files):
    """Map of repository path to bytes in, sorted finding strings out."""
    found = []
    text = {}
    for name, raw in files.items():
        if ARTIFACT.search(name):
            found.append(f'artifact {name}')
        try:
            text[name] = raw.decode()
        except UnicodeError:
            found.append(f'encoding {name}')
    for name, body in text.items():
        for number, line in enumerate(body.splitlines(), 1):
            found += [f'{rule} {name} line {number}' for rule, pattern in LEAKS.items() if pattern.search(line)]
        if name.endswith(('.html', '.css', '.js')) and REMOTE.search(body):
            found.append(f'remote-asset {name}')
    if files.get(SUMS) != checksums(files):
        found.append(f'checksum {SUMS} is stale, run audit_tree.py --write-checksums')

    python = {n: b for n, b in text.items() if n.endswith('.py')}
    local = {Path(n).stem for n in python}
    for name, body in python.items():
        found += [f'dependency {name} imports {module}' for module in sorted(set(imports(body)))
                  if module not in sys.stdlib_module_names and module not in local]
    for name, body in text.items():
        if name.endswith('Cargo.toml'):
            # A dependency table may exist but must stay empty.
            for table in re.split(r'(?m)^(?=\[)', body):
                header, _, rest = table.partition('\n')
                if 'dependencies' in header and ('.' in header or re.search(r'(?m)^\s*[^#\s]', rest)):
                    found.append(f'dependency {name} {header}')
            if not re.search(r'(?m)^unsafe_code = "forbid"$', body):
                found.append(f'lint-policy {name}')

    code = '\n'.join(b for n, b in text.items() if n.endswith(('.py', '.rs')) and 'test_' not in n
                     and n != 'lean-aci/audit_tree.py')
    for name, body in text.items():
        if not name.endswith('.md'):
            continue
        for link in LINK.findall(body):
            parts = []
            for part in (*Path(name).parent.parts, *Path(link).parts):
                parts = parts[:-1] if part == '..' else parts if part == '.' else [*parts, part]
            if '/'.join(parts) not in files:
                found.append(f'dead-link {name} to {link}')
        found += [f'unknown-flag {name} {flag}' for flag in sorted(set(FLAG.findall(body)) - FOREIGN_FLAGS)
                  if not re.search(re.escape(flag) + r'(?![\w-])', code)]
        found += [f'unread-variable {name} {var}'
                  for var in sorted(set(EXPORT.findall(body)) | set(VARIABLE.findall(body)))
                  if not re.search(rf"environ\.get\('{var}'", code)]
        if '/adrs/' in name:
            found += [f'adr {name} lacks {part}' for part in ADR_SECTIONS if f'\n{part}\n' not in body]
    released = re.search(r'(?m)^## \[(\d+\.\d+\.\d+)\]', text.get('CHANGELOG.md', ''))
    shown = re.search(r'\*\*v(\d+\.\d+\.\d+)\b', text.get('README.md', ''))
    if not released or not shown or released[1] != shown[1]:
        found.append('version README.md and CHANGELOG.md disagree')
    return sorted(found)


def tree(root):
    names = subprocess.check_output(['git', '-C', str(root), 'ls-files', '-z', '--cached', '--others',
                                     '--exclude-standard'], text=True).split('\0')
    files, found = {}, []
    for name in filter(None, names):
        path = root / name
        if path.is_symlink():
            found.append(f'symlink {name}')
        elif path.is_file():
            files[name] = path.read_bytes()
    return files, found


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=Path, default=ROOT)
    parser.add_argument('--write-checksums', action='store_true')
    args = parser.parse_args()
    files, found = tree(args.root)
    if args.write_checksums:
        files[SUMS] = checksums(files)
        (args.root / SUMS).write_bytes(files[SUMS])
    subject = subprocess.check_output(['git', '-C', str(args.root), 'log', '-1', '--format=%s'], text=True).strip()
    if not SUBJECT.fullmatch(subject):
        found.append('commit-subject HEAD is not a Conventional Commit')
    found += audit(files)
    print('\n'.join(found) or 'audit: ok')
    return int(bool(found))


if __name__ == '__main__':
    sys.exit(main())
