#!/usr/bin/env python3
"""Read-only cockpit server. It answers GET and HEAD on loopback, runs no commands and writes no files."""
from __future__ import annotations
import argparse
import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / 'lean-aci'))
from contracts import conform, load_json  # noqa: E402

SCHEMA = load_json((HERE / 'schema/cockpit_snapshot.v1.schema.json').read_bytes())
FIXTURE = HERE / 'fixtures/sample_snapshot.json'
STATIC = {
    '/': ('index.html', 'text/html; charset=utf-8'),
    '/index.html': ('index.html', 'text/html; charset=utf-8'),
    '/styles.css': ('styles.css', 'text/css; charset=utf-8'),
    '/app.js': ('app.js', 'text/javascript; charset=utf-8'),
    '/tokens.json': ('tokens.json', 'application/json'),
    '/favicon.svg': ('favicon.svg', 'image/svg+xml'),
}
HEADERS = {
    'Content-Security-Policy': "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; "
                               "connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
    'X-Content-Type-Options': 'nosniff',
    'Referrer-Policy': 'no-referrer',
    'Cache-Control': 'no-store',
}
MAX_BYTES = 2 * 1024 * 1024


def degraded(code, message):
    return 503, {'status': 'degraded', 'error': {'code': code, 'message': message}}


def read_snapshot(path):
    """HTTP status and payload. A bad file yields an error code, never substitute values."""
    try:
        if not path.exists():
            return degraded('SNAPSHOT_MISSING', 'snapshot file does not exist')
        if not path.is_file():
            return degraded('SNAPSHOT_UNREADABLE', 'snapshot is not a regular file')
        if not path.resolve().is_relative_to(path.parent.resolve()):
            return degraded('SNAPSHOT_UNREADABLE', 'snapshot link leaves its directory')
        with path.open('rb') as handle:
            raw = handle.read(MAX_BYTES + 1)
    except OSError as err:
        return degraded('SNAPSHOT_UNREADABLE', err.strerror or 'read failed')
    if len(raw) > MAX_BYTES:
        return degraded('SNAPSHOT_TOO_LARGE', f'snapshot exceeds {MAX_BYTES} bytes')
    try:
        value = load_json(raw.decode())
        json.dumps(value, ensure_ascii=False).encode()  # a lone surrogate has no UTF-8 form
    except (ValueError, RecursionError):
        return degraded('SNAPSHOT_INVALID_JSON', 'snapshot is not valid JSON')
    try:
        conform(value, SCHEMA)
    except ValueError as err:
        return degraded('SNAPSHOT_INVALID_SCHEMA', str(err))
    return 200, value


class Handler(BaseHTTPRequestHandler):
    server_version = 'cockpit'
    sys_version = ''
    timeout = 10

    def __getattr__(self, name):
        # The base class looks up do_<METHOD>, so every method without a handler is refused here.
        if name.startswith('do_'):
            return self.refuse
        raise AttributeError(name)

    def end_headers(self):
        for name, value in HEADERS.items():
            self.send_header(name, value)
        super().end_headers()

    def reply(self, status, body, kind='application/json', **headers):
        if not isinstance(body, bytes):
            body = json.dumps(body, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header('Content-Type', kind)
        self.send_header('Content-Length', str(len(body)))
        for name, value in headers.items():
            self.send_header(name, value)
        self.end_headers()
        if self.command != 'HEAD':
            self.wfile.write(body)

    def refuse(self):
        self.reply(405, {'error': 'read-only server'}, Allow='GET, HEAD')

    def do_GET(self):
        port = self.server.server_port
        # A foreign Host header means a web page rebound its own name to loopback.
        if self.headers.get('Host') not in {f'{name}:{port}' for name in ('127.0.0.1', 'localhost')}:
            return self.reply(403, {'error': 'unexpected Host header'})
        path = self.path.partition('?')[0]
        if path == '/api/snapshot':
            return self.reply(*read_snapshot(self.server.snapshot))
        if path == '/api/health':
            status, payload = read_snapshot(self.server.snapshot)
            error = None if status == 200 else payload['error']['code']
            return self.reply(200, {'status': 'degraded' if error else 'ok', 'snapshot_error': error})
        if path not in STATIC:
            return self.reply(404, {'error': 'not found'})
        name, kind = STATIC[path]
        target = (self.server.root / name).resolve()
        if not target.is_relative_to(self.server.root):
            return self.reply(403, {'error': 'outside the serving root'})
        try:
            body = target.read_bytes()
        except OSError:
            return self.reply(404, {'error': 'not found'})
        self.reply(200, body, kind)

    do_HEAD = do_GET


def make_server(snapshot, port=0, root=HERE):
    server = ThreadingHTTPServer(('127.0.0.1', port), Handler)
    server.snapshot, server.root = Path(snapshot), Path(root).resolve()
    return server


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--host', default='127.0.0.1', choices=['127.0.0.1'], help='loopback only')
    parser.add_argument('--port', type=int, default=8765)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument('--snapshot', type=Path, help='snapshot JSON, read again on every request')
    source.add_argument('--demo', action='store_true', help='serve the bundled example')
    args = parser.parse_args()
    server = make_server(FIXTURE if args.demo else args.snapshot, args.port)
    print(f'cockpit: http://{args.host}:{server.server_port}/', flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == '__main__':
    main()
