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
# \w, \s and \b are ASCII here, so src/audit.rs can run the same pattern text. Leak rules count other letters as \w.
LEAKS = {
    'private-path': r'/(?:home|Users|root|mnt|run/user)/[\w\x80-\U0010ffff.-]|[a-z]:\\Users\\',
    'email': r'[\w\x80-\U0010ffff.%+-]@[\w\x80-\U0010ffff-]+(?:\.[\w\x80-\U0010ffff-]+)*\.[a-z]{2,}',
    'network': r'(?<![\d.])(?!127\.0\.0\.1(?![\d.]))(?:\d{1,3}\.){3}\d{1,3}(?![\d.])|\.(?:internal|intranet|localdomain|corp|lan)\b',
    'credential': r'-----BEGIN [A-Z0-9 ]*PRIVATE KEY|\b(?:AKIA|ASIA)[A-Z0-9]{16}\b|\b(?:gh[pousr]_|github_pat_|glpat-|sk-|xox[baprs]-)[\w-]{16,}|\beyJ[\w-]+\.[\w-]+\.[\w-]+',
}
LEAKS = {rule: re.compile(pattern, re.I | re.A) for rule, pattern in LEAKS.items()}
ARTIFACT = re.compile(r'(?:^|/)(?:target|__pycache__|scratch|checks)/|\.(?:olean|pyc|log|jsonl)$'
                      r'|(?:^|/)(?:attestation\.json|RECEIPT\.md|lean-credit\.md|\.env[^/]*)$', re.A)
SUBJECT = re.compile(r'(?:build|chore|ci|docs|feat|fix|perf|refactor|revert|style|test)(?:\([\w./-]+\))?!?: \S.*', re.A)
LINK = re.compile(r'\]\((?!https?:|#)([^)#\s]+)', re.A)
FLAG = re.compile(r'(?<![\w-])--[a-z][\w-]+', re.A)
EXPORT = re.compile(r'^export (\w+)', re.M | re.A)
# The dashboard must work offline. The SVG namespace is an identifier, not a request.
REMOTE = re.compile(r'(?:https?:)?//(?!www\.w3\.org/2000/svg)[\w-]+\.\w', re.I | re.A)
VARIABLE = re.compile(r'\bCONJECTION_[A-Z_]+\b', re.A)
# The only dependency entry allowed: another crate of this repository.
IN_TREE = re.compile(r'[\w-]+ = \{ path = "([\w./-]+)" \}', re.A)
RELEASED = re.compile(r'(?ma)^## \[(\d+\.\d+\.\d+)\]')
SHOWN = re.compile(r'(?a)\*\*v(\d+\.\d+\.\d+)\b')
# Flags of tools this repository calls but does not define.
FOREIGN_FLAGS = {'--all-targets', '--git', '--locked', '--offline', '--path', '--release', '--workspace'}
# Public modules of every supported Python, 3.10 to 3.14, so the verdict does not depend on the interpreter.
STDLIB = {m for m in sys.stdlib_module_names if m == '__future__' or not m.startswith('_')} - set(
    'aifc annotationlib asynchat asyncore audioop binhex cgi cgitb chunk compression crypt distutils imghdr imp '
    'lib2to3 mailcap msilib nis nntplib ossaudiodev pipes smtpd sndhdr spwd sunau telnetlib tomllib uu xdrlib'.split())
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


def resolve(name, link):
    """Repository path a relative link in file name points to, or None if it leaves the repository."""
    parts = []
    for part in (*name.split('/')[:-1], *link.split('/')):
        if part == '..':
            if not parts:
                return None
            parts.pop()
        elif part not in ('', '.'):
            parts.append(part)
    return '/'.join(parts)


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
        if name.endswith(('.html', '.css', '.js', '.svg')) and REMOTE.search(body):
            found.append(f'remote-asset {name}')
    if files.get(SUMS) != checksums(files):
        found.append(f'checksum {SUMS} is stale, run audit_tree.py --write-checksums')

    python = {n: b for n, b in text.items() if n.endswith('.py')}
    local = {Path(n).stem for n in python}
    for name, body in python.items():
        found += [f'dependency {name} imports {module}' for module in sorted(set(imports(body)))
                  if module not in STDLIB and module not in local]
    for name, body in text.items():
        if name.endswith('Cargo.toml'):
            # A dependency table may name crates of this repository and nothing else.
            for table in re.split(r'(?m)^(?=\[)', body):
                header, _, rest = table.partition('\n')
                entries = [line.strip() for line in rest.split('\n') if line.strip() and not line.strip().startswith('#')]
                if 'dependencies' in header and ('.' in header or not all(
                        (own := IN_TREE.fullmatch(line)) and resolve(name, own[1] + '/Cargo.toml') in files
                        for line in entries)):
                    found.append(f'dependency {name} {header}')
            if 'unsafe_code = "forbid"' not in body.split('\n'):
                found.append(f'lint-policy {name}')

    code = '\n'.join(b for n, b in text.items() if n.endswith(('.py', '.rs')) and 'test_' not in n
                     and not n.startswith('tests/') and n not in ('lean-aci/audit_tree.py', 'src/audit.rs'))
    for name, body in text.items():
        if not name.endswith('.md'):
            continue
        for link in LINK.findall(body):
            if resolve(name, link) not in files:
                found.append(f'dead-link {name} to {link}')
        found += [f'unknown-flag {name} {flag}' for flag in sorted(set(FLAG.findall(body)) - FOREIGN_FLAGS)
                  if not re.search(re.escape(flag) + r'(?![\w-])', code, re.A)]
        found += [f'unread-variable {name} {var}'
                  for var in sorted(set(EXPORT.findall(body)) | set(VARIABLE.findall(body)))
                  if f"environ.get('{var}'" not in code and f'var_os("{var}")' not in code]
        if '/adrs/' in name:
            found += [f'adr {name} lacks {part}' for part in ADR_SECTIONS if f'\n{part}\n' not in body]
    released = RELEASED.search(text.get('CHANGELOG.md', ''))
    shown = SHOWN.search(text.get('README.md', ''))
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
