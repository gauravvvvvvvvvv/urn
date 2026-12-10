#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Deterministic loopback-only fixtures; never serve arbitrary filesystem paths."""
import argparse
import http.client
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlsplit

PAYLOAD = b"URN synthetic attachment\n"
ROOT = Path(__file__).resolve().parent
ATTACHMENT = 'attachment; filename="fixture.bin"'
AUTH_PATH = "/fixture-auth/"
AUTH_COOKIE = "urn_fixture=synthetic"
STREAM_CHUNKS = {"/slow-attachment": 128, "/large-attachment": 512, "/oversize-attachment": 1025}
RESUME_ROUTES = {"/resume-attachment", "/resume-changed", "/resume-bad-range"}
RESUME_TAG = '"urn-fixture-v1"'
RESUME_BODY = b"first block\n" * 4096 + b"last block\n" * 4096
RESUME_SPLIT = len(b"first block\n") * 4096


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        path = urlsplit(self.path).path
        if path in ("/", "/index.html", "/second.html"):
            name = "second.html" if path == "/second.html" else "index.html"
            self.send_bytes((ROOT / name).read_bytes(), "text/html; charset=utf-8")
            return
        if path == AUTH_PATH:
            body = (b'<!doctype html><title>URN authenticated fixture</title>'
                    b'<h1>Authenticated fixture</h1><a href="attachment">Download authenticated attachment</a>')
            self.send_bytes(body, "text/html; charset=utf-8",
                            cookie=f"{AUTH_COOKIE}; Path={AUTH_PATH}; HttpOnly; SameSite=Strict")
            return
        if path == AUTH_PATH + "attachment":
            cookies = {cookie.strip() for cookie in self.headers.get("Cookie", "").split(";")}
            if AUTH_COOKIE not in cookies:
                self.send_error(403, "Synthetic fixture session required")
                return
            self.send_bytes(PAYLOAD, "application/octet-stream", ATTACHMENT)
            return
        if path == "/redirect-attachment":
            self.send_response(302)
            self.send_header("Location", "/attachment")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if path not in STREAM_CHUNKS and path not in RESUME_ROUTES and path not in (
            "/attachment", "/truncated-attachment", "/inline"
        ):
            self.send_error(404)
            return
        if self.headers.get("Cookie") or self.headers.get("Authorization"):
            self.send_error(403, "Fixture attachments must omit credentials")
            return
        if path in RESUME_ROUTES:
            self.send_resumable(path)
            return
        if path == "/inline":
            self.send_bytes(PAYLOAD, "text/plain")
            return
        if path == "/attachment":
            self.send_bytes(PAYLOAD, "application/octet-stream", ATTACHMENT)
            return
        if path == "/truncated-attachment":
            self.send_response(200)
            self.send_header("Content-Disposition", ATTACHMENT)
            self.send_header("Content-Length", "4096")
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(b"partial")
            self.close_connection = True
            return
        count = STREAM_CHUNKS[path]
        chunk = b"x" * (64 * 1024)
        self.send_response(200)
        self.send_header("Content-Disposition", ATTACHMENT)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(count * len(chunk)))
        self.end_headers()
        try:
            for _ in range(count):
                self.wfile.write(chunk)
                self.wfile.flush()
                if path == "/slow-attachment":
                    time.sleep(0.25 if urlsplit(self.path).query.startswith("parallel=") else 0.1)
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
            self.close_connection = True

    def send_resumable(self, path):
        requested = self.headers.get("Range")
        if requested is not None and (
            requested != f"bytes={RESUME_SPLIT}-" or self.headers.get("If-Range") != RESUME_TAG
            or self.headers.get("Accept-Encoding") != "identity"
        ):
            self.send_error(400, "Unexpected continuation headers")
            return
        status = 206 if requested else 200
        offset = RESUME_SPLIT if requested else 0
        body = RESUME_BODY[offset:] if requested else RESUME_BODY[:RESUME_SPLIT]
        self.send_response(status)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Disposition", ATTACHMENT)
        tag = '"urn-fixture-changed"' if requested and path == "/resume-changed" else RESUME_TAG
        self.send_header("ETag", tag)
        self.send_header("Content-Length", str(len(RESUME_BODY) - offset))
        self.send_header("Connection", "close")
        if requested:
            start = offset + 1 if path == "/resume-bad-range" else offset
            self.send_header("Content-Range", f"bytes {start}-{len(RESUME_BODY)-1}/{len(RESUME_BODY)}")
        self.end_headers()
        self.wfile.write(body)
        self.close_connection = True

    def send_bytes(self, body, content_type, disposition=None, *, cookie=None):
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        if disposition:
            self.send_header("Content-Disposition", disposition)
        if cookie:
            self.send_header("Set-Cookie", cookie)
        self.end_headers()
        self.wfile.write(body)


class Tests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        cls.worker = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.worker.start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()
        cls.worker.join()

    def get(self, path, headers=None):
        conn = http.client.HTTPConnection("127.0.0.1", self.server.server_port, timeout=3)
        self.addCleanup(conn.close)
        conn.request("GET", path, headers=headers or {})
        return conn.getresponse()

    def test_attachment_and_inline(self):
        response = self.get("/attachment")
        self.assertEqual(response.status, 200)
        self.assertEqual(response.getheader("Content-Disposition"), ATTACHMENT)
        self.assertEqual(response.read(), PAYLOAD)
        response = self.get("/inline")
        self.assertIsNone(response.getheader("Content-Disposition"))
        self.assertEqual(response.read(), PAYLOAD)

    def test_redirect_and_truncation(self):
        response = self.get("/redirect-attachment")
        self.assertEqual(response.status, 302)
        self.assertEqual(response.getheader("Location"), "/attachment")
        response = self.get("/truncated-attachment")
        with self.assertRaises(http.client.IncompleteRead):
            response.read()

    def test_credentials_and_unknown_paths_are_rejected(self):
        for headers in ({"Cookie": "synthetic=1"}, {"Authorization": "synthetic"}):
            self.assertEqual(self.get("/attachment", headers).status, 403)
        self.assertEqual(self.get("/../../private").status, 404)

    def test_authenticated_attachment_requires_fixture_session(self):
        attachment = AUTH_PATH + "attachment"
        self.assertEqual(self.get(attachment).status, 403)
        landing = self.get(AUTH_PATH)
        self.assertEqual(landing.status, 200)
        cookie, _, attributes = landing.getheader("Set-Cookie").partition(";")
        self.assertIn(f"Path={AUTH_PATH}", attributes)
        landing.read()
        response = self.get(attachment, {"Cookie": cookie})
        self.assertEqual(response.status, 200)
        self.assertEqual(response.getheader("Content-Disposition"), ATTACHMENT)
        self.assertEqual(response.read(), PAYLOAD)

    def test_large_fixture_streams_exact_bytes(self):
        response = self.get("/large-attachment")
        self.assertEqual(response.status, 200)
        self.assertEqual(int(response.getheader("Content-Length")), 32 * 1024 * 1024)
        block = b"x" * (64 * 1024)
        for _ in range(512):
            self.assertEqual(response.read(len(block)), block)
        self.assertEqual(response.read(1), b"")

    def test_resumable_fixture_requires_exact_continuation(self):
        initial = self.get("/resume-attachment")
        self.assertEqual(initial.getheader("ETag"), RESUME_TAG)
        with self.assertRaises(http.client.IncompleteRead) as truncated:
            initial.read()
        self.assertEqual(truncated.exception.partial, RESUME_BODY[:RESUME_SPLIT])
        headers = {"Range": f"bytes={RESUME_SPLIT}-", "If-Range": RESUME_TAG}
        resumed = self.get("/resume-attachment", headers)
        self.assertEqual(resumed.status, 206)
        self.assertEqual(resumed.read(), RESUME_BODY[RESUME_SPLIT:])
        self.assertEqual(self.get("/resume-attachment", {"Range": "bytes=1-"}).status, 400)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=8765)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        raise SystemExit(not unittest.TextTestRunner(verbosity=2).run(
            unittest.defaultTestLoader.loadTestsFromTestCase(Tests)).wasSuccessful())
    with ThreadingHTTPServer(("127.0.0.1", args.port), Handler) as server:
        print(f"URN fixtures: http://127.0.0.1:{server.server_port}/", flush=True)
        server.serve_forever()
