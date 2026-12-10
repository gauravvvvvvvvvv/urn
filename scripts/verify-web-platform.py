# SPDX-License-Identifier: MPL-2.0
"""Exercise web APIs through the staged browser against bounded loopback fixtures."""
import argparse
import base64
import ctypes as c
from ctypes import wintypes as w
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from io import BytesIO
import json
import os
from pathlib import Path
import queue
import ssl
import subprocess
from threading import Thread
import time
from urllib.parse import urlencode
import wave

PAGE = (Path(__file__).resolve().parents[1] / "tests/fixtures/web-platform.html").read_bytes()
SVG = b'<svg xmlns="http://www.w3.org/2000/svg" width="14" height="10"><rect width="14" height="10" fill="green"/></svg>'
VALUE = b"urn-fixture"
with BytesIO() as stream:
    with wave.open(stream, "wb") as audio:
        audio.setparams((1, 1, 8000, 0, "NONE", "not compressed"))
        audio.writeframes(bytes([128]) * 2000)
    AUDIO = stream.getvalue()
EXPECTED = {
    "HTML and JavaScript", "CSS Grid", "Flexbox", "CSS transitions", "CSS animations",
    "SVG image drawn to Canvas", "SVG getBBox", "External SVG and image decoding",
    "Canvas 2D", "Fetch",
    "HTTP redirect", "WebSocket receive", "Cookie", "LocalStorage", "SessionStorage",
    "IndexedDB", "Forms", "System font metrics", "Same-origin DOM restriction",
    "Untrusted TLS certificate",
    "WebGL context", "WebRTC API", "CSS mask syntax", "WAV media playback",
    "Notification permission denial",
}
STATUSES = {"verified working", "failed", "unsupported", "implemented but unverified"}


class Handler(BaseHTTPRequestHandler):
    def reply(self, body, content_type):
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        path = self.path.split("?", 1)[0]
        if path == "/" and not self.server.cross:
            self.reply(PAGE, "text/html; charset=utf-8")
        elif path == "/cross" and self.server.cross:
            self.server.cross_loads.put_nowait(True)
            self.reply(b"<!doctype html><title>other controlled origin</title>", "text/html")
        elif path == "/shape.svg":
            self.reply(SVG, "image/svg+xml")
        elif path == "/silence.wav":
            self.reply(AUDIO, "audio/wav")
        elif path == "/value":
            self.reply(VALUE, "text/plain")
        elif path == "/redirect":
            self.send_response(302)
            self.send_header("Location", "/value")
            self.send_header("Content-Length", "0")
            self.end_headers()
        elif path == "/socket":
            self.websocket()
        elif path == "/certificate-control" and isinstance(self.server, CertificateServer):
            self.server.http_requests.put_nowait(True)
            self.reply(VALUE, "text/plain")
        else:
            self.send_error(404)

    def websocket(self):
        key = self.headers.get("Sec-WebSocket-Key", "")
        if (self.headers.get("Upgrade", "").lower() != "websocket" or
                self.headers.get("Origin") != self.server.origin or
                len(key) != 24):
            self.send_error(400)
            return
        token = (key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode("ascii")
        accept = base64.b64encode(hashlib.sha1(token).digest()).decode("ascii")
        self.protocol_version = "HTTP/1.1"
        self.send_response(101)
        self.send_header("Connection", "Upgrade")
        self.send_header("Upgrade", "websocket")
        self.send_header("Sec-WebSocket-Accept", accept)
        self.end_headers()
        self.wfile.write(bytes((0x81, len(VALUE))) + VALUE)
        self.wfile.write(b"\x88\x02\x03\xe8")
        self.wfile.flush()
        self.close_connection = True

    def do_POST(self):
        if self.path != "/report" or self.server.cross:
            self.send_error(404)
            return
        try:
            size = int(self.headers.get("Content-Length", "0"))
            if not 0 < size <= 16 * 1024:
                raise ValueError("Invalid report size")
            report = json.loads(self.rfile.read(size))
            if (not isinstance(report, dict) or report.keys() != EXPECTED or
                    any(not isinstance(result, dict) or result.get("status") not in STATUSES
                        for result in report.values())):
                raise ValueError("Incomplete or invalid report")
            self.server.results.put_nowait(report)
        except (ValueError, queue.Full):
            self.send_error(400)
            return
        self.reply(b"ok", "text/plain")

    def log_message(self, *_):
        pass


class CertificateServer(ThreadingHTTPServer):
    def __init__(self, certificate_dir):
        self.context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.context.load_cert_chain(
            certificate_dir / "self_signed_certificate_for_testing.crt",
            certificate_dir / "privatekey_for_testing.key",
        )
        self.rejected = queue.Queue()
        self.http_requests = queue.Queue()
        super().__init__(("127.0.0.1", 0), Handler)

    def get_request(self):
        stream, address = super().get_request()
        stream.settimeout(5)
        try:
            return self.context.wrap_socket(stream, server_side=True), address
        except ssl.SSLError as error:
            self.rejected.put_nowait(str(error))
            stream.close()
            raise


def fixture_server(cross, certificate_dir=None):
    if certificate_dir:
        server = CertificateServer(certificate_dir)
        server.origin = f"https://127.0.0.1:{server.server_port}"
    else:
        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        server.origin = f"http://127.0.0.1:{server.server_port}"
    server.cross = cross
    server.cross_loads = queue.Queue()
    server.results = queue.Queue(maxsize=1)
    worker = Thread(target=server.serve_forever, daemon=True)
    worker.start()
    return server, worker


def close_browser(browser):
    user = c.WinDLL("user32", use_last_error=True)
    enum = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
    user.EnumWindows.argtypes = [enum, w.LPARAM]
    user.GetWindowThreadProcessId.argtypes = [w.HWND, c.POINTER(w.DWORD)]
    user.PostMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]
    user.IsWindowVisible.argtypes = [w.HWND]

    @enum
    def close(hwnd, _):
        owner = w.DWORD()
        user.GetWindowThreadProcessId(hwnd, c.byref(owner))
        if owner.value == browser.pid and user.IsWindowVisible(hwnd):
            user.PostMessageW(hwnd, 0x0010, 0, 0)
        return True

    user.EnumWindows(close, 0)
    try:
        browser.wait(timeout=8)
    except subprocess.TimeoutExpired:
        browser.kill()
        browser.wait(timeout=8)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--tls-fixture", type=Path, help="Pinned Servo net test certificate directory")
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    results = None
    browser = None
    primary, primary_thread = fixture_server(False)
    cross, cross_thread = fixture_server(True)
    fixtures = [(primary, primary_thread), (cross, cross_thread)]
    tls = None
    try:
        destinations = {"cross": cross.origin + "/cross"}
        if args.tls_fixture:
            tls, tls_thread = fixture_server(False, args.tls_fixture)
            fixtures.append((tls, tls_thread))
            destinations["tls"] = tls.origin + "/certificate-control"
        current = primary.origin + "/?" + urlencode(destinations)
        env = os.environ.copy()
        for key in ("URN_SESSION_FILE", "URN_LIBRARY_FILE", "URN_SITE_PROFILE_DIR",
                    "URN_DOCUMENT_INSPECTOR", "URN_ADBLOCK_FILTERS", "URN_EXPERIMENTAL_MULTIPROCESS"):
            env.pop(key, None)
        browser = subprocess.Popen([str(exe), current], cwd=exe.parent, env=env)
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline and browser.poll() is None:
            try:
                results = primary.results.get(timeout=0.2)
                break
            except queue.Empty:
                continue
    finally:
        if browser is not None:
            close_browser(browser)
        for server, worker in fixtures:
            server.shutdown()
            server.server_close()
            worker.join()
    if results is None:
        raise RuntimeError("The staged browser did not send a fixture report")
    if cross.cross_loads.empty():
        results["Same-origin DOM restriction"] = {
            "status": "failed", "detail": "The distinct origin never received a request",
        }
    if tls is not None and (tls.rejected.empty() or not tls.http_requests.empty()):
        results["Untrusted TLS certificate"] = {
            "status": "failed", "detail": "No observed TLS rejection before the HTTP handler",
        }
    with exe.open("rb") as executable:
        digest = hashlib.file_digest(executable, "sha256").hexdigest()
    report = {"fixture_sha256": hashlib.sha256(PAGE).hexdigest(),
              "executable_sha256": digest,
              "results": results}
    with args.output.open("x", encoding="utf-8") as output:
        json.dump(report, output, indent=2)
        output.write("\n")
    for name, result in sorted(results.items()):
        print(f"{name}: {result['status']}")
    return int(any(value["status"] == "failed" for value in results.values()))


if __name__ == "__main__":
    raise SystemExit(main())
