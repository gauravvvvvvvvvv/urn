# SPDX-License-Identifier: MPL-2.0
"""Capture the staged browser's own window on a controlled HTTP fixture."""
import argparse
import ctypes as c
from ctypes import wintypes as w
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import struct
import subprocess
import threading
import time
import zlib

PAGE = b"""<!doctype html><meta charset=utf-8><title>URN Windows acceptance</title>
<style>
body { margin: 32px; background: #172333; color: #edf2f8; font: 19px system-ui; }
main { display: grid; grid-template-columns: repeat(3, 1fr); gap: 16px; }
section { background: #25384b; border-inline-start: 5px solid #36bf9c;
          border-radius: 6px; padding: 24px; min-height: 75px; }
</style><h1>URN Windows acceptance</h1><main>
<section><strong>HTML</strong><p>Local fixture loaded.</p></section>
<section><strong>CSS Grid</strong><p>Three columns and native viewport.</p></section>
<section><strong>JavaScript and SVG</strong><p id=status>Waiting for script.</p>
<svg width="42" height="26"><rect width="42" height="26" fill="#efa843"/></svg></section>
</main><script>
requestAnimationFrame(() => requestAnimationFrame(() => {
  document.querySelector('#status').textContent = 'Script executed.';
  document.title += ' ready';
}));
</script>"""


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path != "/":
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(PAGE)))
        self.end_headers()
        self.wfile.write(PAGE)

    def log_message(self, *_):
        pass


def find_ready_window(user, pid):
    callback = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
    user.EnumWindows.argtypes = [callback, w.LPARAM]
    user.GetWindowThreadProcessId.argtypes = [w.HWND, c.POINTER(w.DWORD)]
    user.GetWindowTextW.argtypes = [w.HWND, w.LPWSTR, c.c_int]
    ready = []

    @callback
    def select(window, _):
        owner = w.DWORD()
        user.GetWindowThreadProcessId(window, c.byref(owner))
        if owner.value == pid:
            title = c.create_unicode_buffer(512)
            user.GetWindowTextW(window, title, len(title))
            if "URN Windows acceptance ready" in title.value:
                ready.append(window)
        return True

    user.EnumWindows(select, 0)
    return ready[0] if ready else None


def capture(user, window, path):
    gdi = c.WinDLL("gdi32", use_last_error=True)
    user.GetWindowRect.argtypes = [w.HWND, c.POINTER(w.RECT)]
    user.GetWindowDC.argtypes, user.GetWindowDC.restype = [w.HWND], w.HDC
    user.ReleaseDC.argtypes = [w.HWND, w.HDC]
    user.PrintWindow.argtypes = [w.HWND, w.HDC, w.UINT]
    gdi.CreateCompatibleDC.argtypes, gdi.CreateCompatibleDC.restype = [w.HDC], w.HDC
    gdi.CreateCompatibleBitmap.argtypes = [w.HDC, c.c_int, c.c_int]
    gdi.CreateCompatibleBitmap.restype = w.HBITMAP
    gdi.SelectObject.argtypes, gdi.SelectObject.restype = [w.HDC, w.HANDLE], w.HANDLE
    gdi.GetDIBits.argtypes = [w.HDC, w.HBITMAP, w.UINT, w.UINT, c.c_void_p, c.c_void_p, w.UINT]
    gdi.DeleteObject.argtypes = [w.HANDLE]
    gdi.DeleteDC.argtypes = [w.HDC]
    rect = w.RECT()
    if not user.GetWindowRect(window, c.byref(rect)):
        raise c.WinError(c.get_last_error())
    width, height = rect.right - rect.left, rect.bottom - rect.top
    window_dc = user.GetWindowDC(window)
    memory_dc = gdi.CreateCompatibleDC(window_dc)
    bitmap = gdi.CreateCompatibleBitmap(window_dc, width, height)
    previous = gdi.SelectObject(memory_dc, bitmap)
    try:
        if not user.PrintWindow(window, memory_dc, 2):
            raise RuntimeError("Windows did not capture the browser window")
        gdi.SelectObject(memory_dc, previous)
        previous = None
        info = c.create_string_buffer(struct.pack("<IiiHHIIiiII", 40, width, -height,
                                                  1, 32, 0, 0, 0, 0, 0, 0))
        pixels = c.create_string_buffer(width * height * 4)
        if gdi.GetDIBits(window_dc, bitmap, 0, height, pixels, info, 0) != height:
            raise RuntimeError("Window bitmap read failed")
    finally:
        if previous:
            gdi.SelectObject(memory_dc, previous)
        gdi.DeleteObject(bitmap)
        gdi.DeleteDC(memory_dc)
        user.ReleaseDC(window, window_dc)
    # Read only this process's window. Check a repeated DOM grid tile color,
    # so a capture with a black compositor surface cannot count as evidence.
    bgra = pixels.raw
    if bgra.count(bytes((0x4B, 0x38, 0x25))) < 1000:
        raise RuntimeError("Window capture did not contain the fixture's grid color")
    if bgra.count(bytes((0x43, 0xA8, 0xEF))) < 300:
        raise RuntimeError("Window capture did not contain the inline SVG rectangle color")
    rgb = bytearray(width * height * 3)
    rgb[0::3], rgb[1::3], rgb[2::3] = bgra[2::4], bgra[1::4], bgra[0::4]
    rows = b"".join(b"\0" + rgb[i:i + width * 3] for i in range(0, len(rgb), width * 3))

    def chunk(kind, data):
        return (struct.pack(">I", len(data)) + kind + data +
                struct.pack(">I", zlib.crc32(kind + data)))

    path.write_bytes(b"\x89PNG\r\n\x1a\n" +
                     chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)) +
                     chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    user = c.WinDLL("user32", use_last_error=True)
    user.SetProcessDpiAwarenessContext.argtypes = [w.HANDLE]
    user.SetProcessDpiAwarenessContext(-4)
    user.PostMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        window = None
        env = os.environ.copy()
        for setting in ("URN_SESSION_FILE", "URN_LIBRARY_FILE", "URN_SITE_PROFILE_DIR",
                        "URN_DOCUMENT_INSPECTOR", "URN_EXPERIMENTAL_MULTIPROCESS"):
            env.pop(setting, None)
        browser = subprocess.Popen([str(exe), f"http://127.0.0.1:{server.server_port}/"],
                                   cwd=exe.parent, env=env)
        try:
            deadline = time.monotonic() + 45
            while not window and time.monotonic() < deadline and browser.poll() is None:
                window = find_ready_window(user, browser.pid)
                if not window:
                    time.sleep(0.05)
            if not window:
                raise RuntimeError("Browser did not reach the local ready title")
            time.sleep(0.3)
            capture(user, window, args.output)
        finally:
            try:
                if window:
                    user.PostMessageW(window, 0x0010, 0, 0)
                browser.wait(timeout=8)
            except subprocess.TimeoutExpired:
                browser.kill()
                browser.wait(timeout=8)
            server.shutdown()
            worker.join()
    print(f"Captured {args.output}")


if __name__ == "__main__":
    main()
