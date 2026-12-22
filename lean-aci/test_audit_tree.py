"""Each rule must stay quiet on this tree and reject a planted violation."""
import unittest
import audit_tree


class AuditTree(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.files, cls.links = audit_tree.tree(audit_tree.ROOT)

    def plant(self, name, content, append=False):
        files = dict(self.files)
        files[name] = files.get(name, b'') + content if append else content
        if name != audit_tree.SUMS:
            files[audit_tree.SUMS] = audit_tree.checksums(files)
        return audit_tree.audit(files)

    def test_repository_is_clean(self):
        self.assertEqual(self.links + audit_tree.audit(self.files), [])

    def test_planted_violations_are_rejected(self):
        adr = next(n for n in self.files if '/adrs/' in n)
        # Payloads are assembled here so this file passes its own audit.
        for rule, name, content, append in [
            ('private-path', 'README.md', '/ho' + 'me/someone/x', True),
            ('email', 'README.md', 'someone' + '@' + 'example.org', True),
            ('network', 'README.md', '10.0' + '.0.7', True),
            ('network', 'README.md', '127.0' + '.0.10', True),
            ('remote-asset', 'dashboard/index.html', '<script src="//cdn.example.org/x.js"></script>', True),
            ('remote-asset', 'dashboard/styles.css', '@import "https://fonts.example.org/x";', True),
            ('credential', 'README.md', 'gh' + 'p_' + 'Z' * 36, True),
            ('credential', 'lean-aci/x.py', '# AK' + 'IA' + 'A' * 16, False),
            ('artifact', 'lean-aci/run.log', 'x', False),
            ('artifact', 'verifier/target/x', 'x', False),
            ('artifact', 'attestation.json', '{}', False),
            ('encoding', 'blob', b'\xff\xfe', False),
            ('checksum', audit_tree.SUMS, 'stale', True),
            ('dependency', 'lean-aci/x.py', 'import requests\n', False),
            ('dependency', 'lean-aci/x.py', 'def f():\n    from yaml import load\n', False),
            ('dependency', 'verifier/Cargo.toml', '\nserde = "1"\n', True),
            ('dependency', 'verifier/Cargo.toml', '\n[dev-dependencies.serde]\nversion = "1"\n', True),
            ('lint-policy', 'verifier/Cargo.toml', '[dependencies]\n', False),
            ('dead-link', 'README.md', '[x](docs/gone.md)', True),
            ('unknown-flag', 'lean-aci/README.md', '`--no-such-flag`', True),
            ('unread-variable', 'lean-aci/README.md', '\nexport FC_REV=x\n', True),
            ('unread-variable', 'lean-aci/README.md', '`CONJECTION_NO_SUCH`', True),
            ('adr', adr, '# 9. Title\n\n## Status\nAccepted\n', False),
            ('version', 'CHANGELOG.md', '# Changelog\n\n## [9.9.9] - Unreleased\n', False),
        ]:
            with self.subTest(rule=rule, name=name, content=str(content)[:24]):
                content = content if isinstance(content, bytes) else content.encode()
                found = self.plant(name, content, append)
                self.assertTrue(any(f.startswith(rule + ' ') for f in found), found)

    def test_findings_never_quote_the_match(self):
        leaked = 'gh' + 'p_' + 'Z' * 36
        self.assertNotIn(leaked, '\n'.join(self.plant('README.md', leaked.encode(), True)))

    def test_commit_subjects(self):
        for good in ('fix(aci): support standalone gates', 'feat!: drop v1b', 'docs: add map'):
            self.assertTrue(audit_tree.SUBJECT.fullmatch(good), good)
        for bad in ('Update files', 'fix:', 'feature: x', 'fix(aci) support'):
            self.assertFalse(audit_tree.SUBJECT.fullmatch(bad), bad)


if __name__ == '__main__':
    unittest.main()
