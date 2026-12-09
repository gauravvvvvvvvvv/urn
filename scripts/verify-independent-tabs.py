#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Drive the independent-tab native experiment against synthetic loopback pages."""
import argparse
from collections import Counter
from contextlib import contextmanager
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import subprocess
import threading
import unittest
from urllib.error import HTTPError
from urllib.request import urlopen

MARKER = 'URN_NATIVE_STABLE_TAB_ROTATION=PASS'
PATHS = tuple(f'/tab/{i}' for i in (1, 2, 3))


@contextmanager
def fixture():
    counts = Counter()
    lock = threading.Lock()

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path not in PATHS:
                self.send_error(404)
                return
            index = int(self.path[-1])
            with lock:
                counts[self.path] += 1
            body = (f'<!doctype html><title>tab-{index}-count-0</title>'
                    '<style>html,body{margin:0;width:100%;height:100%}button{width:100%;height:100%}</style>'
                    f'<button onclick="document.title=\'tab-{index}-count-\'+(++window.clicks)">Tab {index}: increment</button>'
                    '<script>window.clicks=0</script>').encode('utf-8')
            self.send_response(200)
            self.send_header('Content-Type', 'text/html; charset=utf-8')
            self.send_header('Cache-Control', 'no-store')
            self.send_header('Content-Security-Policy', "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'")
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        def snapshot():
            with lock:
                return dict(counts)
        yield f'http://127.0.0.1:{server.server_port}/', snapshot
    finally:
        server.shutdown()
        server.server_close()
        thread.join()


def verify_counts(counts):
    if counts != {path: 1 for path in PATHS}:
        raise ValueError(f'expected exactly one document request per tab: {counts}')


def run(exe, output):
    import os
    if os.name != 'nt':
        raise RuntimeError('native acceptance requires Windows')
    exe = exe.resolve(strict=True)
    if not exe.is_file():
        raise ValueError('expected a native fixture executable')
    with exe.open('rb') as stream:
        before = hashlib.file_digest(stream, 'sha256').hexdigest()
    output.mkdir(parents=True, exist_ok=False)
    log = output/'native.log'
    with fixture() as (origin, snapshot), log.open('xb') as stream:
        proc = subprocess.run([str(exe), '--fixture', origin, '--self-test'], cwd=exe.parent,
                              stdout=stream, stderr=subprocess.STDOUT, timeout=120, check=False)
        counts = snapshot()
    with exe.open('rb') as stream:
        after = hashlib.file_digest(stream, 'sha256').hexdigest()
    if before != after:
        raise ValueError('fixture executable changed during run')
    if proc.returncode != 0 or MARKER not in log.read_text(encoding='utf-8', errors='replace').splitlines():
        raise RuntimeError('native acceptance failed; see native.log')
    verify_counts(counts)
    print('EXE_SHA256=' + before)
    print('URN_NATIVE_STABLE_TAB_NO_REFETCH=PASS')


class Tests(unittest.TestCase):
    def test_actual_loopback_routes_and_counts(self):
        with fixture() as (origin, snapshot):
            for index, path in enumerate(PATHS, 1):
                with urlopen(origin.rstrip('/') + path, timeout=2) as response:
                    self.assertEqual(response.status, 200)
                    self.assertEqual(response.headers['Cache-Control'], 'no-store')
                    self.assertIn(f'tab-{index}-count-0'.encode(), response.read())
            with self.assertRaises(HTTPError) as error:
                urlopen(origin + 'tab/4', timeout=2)
            self.assertEqual(error.exception.code, 404)
            verify_counts(snapshot())
            with urlopen(origin + 'tab/1', timeout=2) as response:
                response.read()
            with self.assertRaises(ValueError):
                verify_counts(snapshot())

    def test_missing_or_extra_counts_rejected(self):
        for counts in ({}, {PATHS[0]: 1}, {**dict.fromkeys(PATHS, 1), '/unexpected': 1}):
            with self.assertRaises(ValueError):
                verify_counts(counts)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--self-test', action='store_true')
    args = parser.parse_args()
    if args.self_test:
        raise SystemExit(not unittest.TextTestRunner(verbosity=2).run(unittest.defaultTestLoader.loadTestsFromTestCase(Tests)).wasSuccessful())
    if not args.exe or not args.output:
        parser.error('--exe and --output required')
    run(args.exe, args.output)
