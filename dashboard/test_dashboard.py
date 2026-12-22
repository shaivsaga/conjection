"""Contract and refusal tests for the read-only server. No Lean, no network beyond loopback."""
import copy
import http.client
import json
import shutil
import subprocess
import tempfile
import threading
import unittest
from pathlib import Path

import serve_readonly
from contracts import ContractError, conform

SAMPLE = json.loads(serve_readonly.FIXTURE.read_text())


class Schema(unittest.TestCase):
    def test_fixture_conforms_and_is_marked_demo(self):
        conform(SAMPLE, serve_readonly.SCHEMA)
        self.assertEqual(SAMPLE['meta']['source_mode'], 'demo')

    def test_violations_are_rejected(self):
        for path, value in [
            (('meta', 'schema_version'), '2.0'),
            (('meta', 'generated_at_utc'), '2026-02-30T00:00:00Z'),
            (('meta', 'generated_at_utc'), '2026-01-01T00:00:00Z\n'),
            (('meta', 'stale_after_sec'), True),
            (('meta', 'extra'), 1),
            (('frontier_spread', 0, 'status'), 'PROVED'),
            (('frontier_spread', 0, 'baseline'), float('inf')),
            (('compute_topology', 0, 'budget_used'), -1),
            (('release_channels', 'registry_slot', 'state'), None),
            (('hotl_ship_gate', 0, 'copyable_command'), 'true\nfalse'),
            (('round_ledger', 0, 'edits_used'), '5'),
            (('round_ledger', 0, 'receipt'), '../receipt.json'),
        ]:
            with self.subTest(path=path, value=value):
                bad = copy.deepcopy(SAMPLE)
                node = bad
                for key in path[:-1]:
                    node = node[key]
                node[path[-1]] = value
                with self.assertRaises(ContractError):
                    conform(bad, serve_readonly.SCHEMA)
        for key in SAMPLE:
            with self.subTest(missing=key), self.assertRaises(ContractError):
                conform({k: v for k, v in SAMPLE.items() if k != key}, serve_readonly.SCHEMA)

    def test_unsupported_schema_keyword_is_an_error(self):
        with self.assertRaises(ContractError):
            conform(1, {'type': 'integer', 'maximum': 0})


class Scale(unittest.TestCase):
    @unittest.skipUnless(shutil.which('node'), 'node runs the page script outside a browser')
    def test_only_a_passed_target_puts_the_marker_right_of_the_tick(self):
        cases = [(16.9369517, 18.6, 16.5), (61.9354839, 75.9462255, 64.999), (44, 40, 44), (42, 40, 44), (40, 40, 44)]
        script = (serve_readonly.HERE / 'app.js').read_text() + (
            f'\nconsole.log(JSON.stringify([TARGET_PCT, ...{json.dumps(cases)}.map((row) => position(...row))]));')
        out = subprocess.run(['node', '--input-type=module', '-'], input=script, capture_output=True,
                             text=True, check=True, timeout=20).stdout
        target, uncrossed, crossed, met, half, start = json.loads(out)
        self.assertLess(uncrossed, target)
        self.assertGreater(crossed, target)
        self.assertLess(crossed, 100)
        # Equal steps in the value are equal steps on the page.
        self.assertEqual((start, half, met), (0, target / 2, target))


class Server(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.scratch = Path(scratch.name)
        self.server = serve_readonly.make_server(serve_readonly.FIXTURE)
        thread = threading.Thread(target=self.server.serve_forever, kwargs={'poll_interval': 0.01})
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)

    def ask(self, method, path, headers=None):
        connection = http.client.HTTPConnection('127.0.0.1', self.server.server_port, timeout=5)
        self.addCleanup(connection.close)
        connection.request(method, path, headers=headers or {})
        response = connection.getresponse()
        return response, response.read()

    def test_pages_and_api_answer_with_security_headers(self):
        self.assertEqual(self.server.server_address[0], '127.0.0.1')
        for path in ('/', '/index.html', '/styles.css', '/app.js', '/tokens.json', '/api/health', '/api/snapshot?x=1'):
            with self.subTest(path=path):
                response, body = self.ask('GET', path)
                self.assertEqual(response.status, 200)
                self.assertTrue(body)
                self.assertIn("default-src 'none'", response.headers['Content-Security-Policy'])
                self.assertEqual(response.headers['X-Content-Type-Options'], 'nosniff')
                self.assertEqual(response.headers['Cache-Control'], 'no-store')
        self.assertEqual(json.loads(self.ask('GET', '/api/snapshot')[1]), SAMPLE)
        response, body = self.ask('HEAD', '/')
        self.assertEqual((response.status, body), (200, b''))

    def test_other_methods_are_refused(self):
        for method in ('POST', 'PUT', 'PATCH', 'DELETE', 'OPTIONS', 'TRACE', 'MADEUP'):
            with self.subTest(method=method):
                response, _ = self.ask(method, '/api/snapshot')
                self.assertEqual((response.status, response.headers['Allow']), (405, 'GET, HEAD'))

    def test_traversal_and_unlisted_files_are_refused(self):
        for path in ('/../lean-aci/contracts.py', '/%2e%2e/lean-aci/contracts.py', '/..%2f..%2fetc/passwd',
                     '//etc/passwd', '/serve_readonly.py', '/fixtures/sample_snapshot.json'):
            with self.subTest(path=path):
                self.assertIn(self.ask('GET', path)[0].status, (403, 404))

    def test_symlink_out_of_the_root_is_refused(self):
        root = self.scratch / 'root'
        root.mkdir()
        (self.scratch / 'secret').write_text('x')
        (root / 'app.js').symlink_to(self.scratch / 'secret')
        self.server.root = root.resolve()
        self.assertEqual(self.ask('GET', '/app.js')[0].status, 403)

    def test_foreign_host_header_is_refused(self):
        self.assertEqual(self.ask('GET', '/api/snapshot', {'Host': 'example.org'})[0].status, 403)

    def test_favicon_is_served_and_images_are_same_origin_only(self):
        response, body = self.ask('GET', '/favicon.svg')
        self.assertEqual((response.status, response.headers['Content-Type']), (200, 'image/svg+xml'))
        self.assertEqual(body, (serve_readonly.HERE / 'favicon.svg').read_bytes())
        self.assertIn("img-src 'self';", response.headers['Content-Security-Policy'])

    def test_a_snapshot_link_may_not_leave_its_directory(self):
        folder = self.scratch / 'state'
        folder.mkdir()
        (self.scratch / 'outside.json').write_text(json.dumps(SAMPLE))
        (folder / 'inside.json').write_text(json.dumps(SAMPLE))
        link = folder / 'snapshot.json'
        self.server.snapshot = link
        for target, status in (('inside.json', 200), ('../outside.json', 503)):
            with self.subTest(target=target):
                link.unlink(missing_ok=True)
                link.symlink_to(target)
                response, body = self.ask('GET', '/api/snapshot')
                self.assertEqual(response.status, status)
                if status != 200:
                    self.assertEqual(json.loads(body)['error']['code'], 'SNAPSHOT_UNREADABLE')
                    self.assertNotIn(str(self.scratch), body.decode())

    def test_bad_snapshots_give_an_error_code_and_no_data(self):
        path = self.scratch / 'snapshot.json'
        self.server.snapshot = path
        for code, content in [
            ('SNAPSHOT_MISSING', None),
            ('SNAPSHOT_INVALID_JSON', b'{"meta": '),
            ('SNAPSHOT_INVALID_JSON', b'\xff'),
            ('SNAPSHOT_INVALID_JSON', b'[' * 100000),
            ('SNAPSHOT_INVALID_JSON', b'{"a": 1, "a": 2}'),
            ('SNAPSHOT_INVALID_JSON', json.dumps(SAMPLE).encode('utf-16')),
            ('SNAPSHOT_INVALID_JSON', json.dumps(SAMPLE).encode('utf-16-le')),
            ('SNAPSHOT_INVALID_JSON', b'"\\ud800"'),
            ('SNAPSHOT_INVALID_JSON', json.dumps(SAMPLE).replace('Workstation', '\\udc00').encode()),
            ('SNAPSHOT_INVALID_SCHEMA', b'{}'),
            ('SNAPSHOT_TOO_LARGE', b' ' * (serve_readonly.MAX_BYTES + 1)),
        ]:
            with self.subTest(code=code):
                if content is not None:
                    path.write_bytes(content)
                response, body = self.ask('GET', '/api/snapshot')
                payload = json.loads(body)
                self.assertEqual((response.status, payload['error']['code']), (503, code))
                self.assertEqual(set(payload), {'status', 'error'})
                self.assertNotIn(str(self.scratch), body.decode())
                health = json.loads(self.ask('GET', '/api/health')[1])
                self.assertEqual(health, {'status': 'degraded', 'snapshot_error': code})


if __name__ == '__main__':
    unittest.main()
