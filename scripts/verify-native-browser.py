#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Verify a staged URN browser via real Win32 controls and local fixtures only."""
import argparse
import ctypes
from ctypes import wintypes
from datetime import datetime, timezone
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import threading
import time

ROOT = Path(__file__).resolve().parents[1]

def require(condition, message):
    if not condition:
        raise RuntimeError(message)

def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()

def native_smoke(exe, evidence, response_metadata=False, stable_tabs=False, window_controls=False, chrome_controls=False):
    user = ctypes.WinDLL("user32", use_last_error=True)
    # Explicit ctypes signatures are necessary on x64, especially HWND and LPARAM.
    callback_type = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    user.EnumWindows.argtypes = [callback_type, wintypes.LPARAM]
    user.EnumWindows.restype = wintypes.BOOL
    user.EnumChildWindows.argtypes = [wintypes.HWND, callback_type, wintypes.LPARAM]
    user.EnumChildWindows.restype = wintypes.BOOL
    user.GetParent.argtypes = [wintypes.HWND]
    user.GetParent.restype = wintypes.HWND
    user.SetProcessDpiAwarenessContext.argtypes = [wintypes.HANDLE]
    require(user.SetProcessDpiAwarenessContext(-4), "Cannot measure native bounds in physical pixels")
    user.GetWindowRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
    user.GetWindowRect.restype = wintypes.BOOL
    user.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
    user.GetWindowThreadProcessId.restype = wintypes.DWORD
    user.GetDlgItem.argtypes = [wintypes.HWND, ctypes.c_int]
    user.GetDlgItem.restype = wintypes.HWND
    user.IsWindowVisible.argtypes = [wintypes.HWND]
    user.IsWindowVisible.restype = wintypes.BOOL
    user.IsWindow.argtypes = [wintypes.HWND]
    user.IsWindow.restype = wintypes.BOOL
    user.GetCursorPos.argtypes = [ctypes.POINTER(wintypes.POINT)]
    user.GetCursorPos.restype = wintypes.BOOL
    user.SetCursorPos.argtypes = [ctypes.c_int, ctypes.c_int]
    user.SetCursorPos.restype = wintypes.BOOL
    user.IsWindowEnabled.argtypes = [wintypes.HWND]
    user.IsWindowEnabled.restype = wintypes.BOOL
    user.IsIconic.argtypes = [wintypes.HWND]
    user.IsIconic.restype = wintypes.BOOL
    user.IsZoomed.argtypes = [wintypes.HWND]
    user.IsZoomed.restype = wintypes.BOOL
    user.ShowWindowAsync.argtypes = [wintypes.HWND, ctypes.c_int]
    user.ShowWindowAsync.restype = wintypes.BOOL
    user.SetWindowPos.argtypes = [wintypes.HWND, wintypes.HWND, ctypes.c_int,
        ctypes.c_int, ctypes.c_int, ctypes.c_int, wintypes.UINT]
    user.SetWindowPos.restype = wintypes.BOOL
    user.GetWindowTextW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
    user.GetWindowTextW.restype = ctypes.c_int
    user.SendMessageTimeoutW.argtypes = [wintypes.HWND, wintypes.UINT,
        wintypes.WPARAM, wintypes.LPARAM, wintypes.UINT, wintypes.UINT,
        ctypes.POINTER(ctypes.c_size_t)]
    user.SendMessageTimeoutW.restype = ctypes.c_ssize_t
    user.PostMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
    user.PostMessageW.restype = wintypes.BOOL
    WM_SETTEXT, WM_GETTEXT, WM_COMMAND, WM_CLOSE = 0x000C, 0x000D, 0x0111, 0x0010
    CB_GETCOUNT, CB_GETCURSEL, CB_GETLBTEXT, CB_SETCURSEL = 0x146, 0x147, 0x148, 0x14E
    html = (ROOT.parent/"urn-engine/tests/fixtures/native-browser.html").read_bytes() + b"<script>console.log(\'URN_CONSOLE_\'+(location.pathname===\'/b\'?\'B\':\'A\'))</script>"
    if chrome_controls:
        # Real layout viewport changes are reported by JavaScript in each
        # independent document, not inferred from a toolbar label.
        html = b"""<!doctype html><title>URN zoom pending</title>
        <meta name="viewport" content="width=device-width, initial-scale=1">
        <body><div style="width:200px;height:100px;background:rgb(33,170,121)">Zoom fixture</div>
        <script>
        const name = location.pathname === '/b' ? 'B' : 'A';
        function report() { document.title = 'URN Zoom ' + name + ' ' + innerWidth; }
        report(); setInterval(report, 100);
        </script>"""
    counts = {"/a":0,"/b":0}
    counter_lock = threading.Lock()
    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            path = self.path.split("?",1)[0]
            if path not in counts:
                self.send_error(404)
                return
            with counter_lock:
                counts[path] += 1
            self.send_response(200)
            self.send_header("Content-Type","text/html; charset=utf-8")
            self.send_header("Cache-Control","no-store")
            self.send_header("Content-Length",str(len(html)))
            self.end_headers()
            self.wfile.write(html)
        def log_message(self, *_):
            pass
    server = ThreadingHTTPServer(("127.0.0.1",0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    env = os.environ.copy()
    env["URN_EXPERIMENTAL_MULTIPROCESS"]="1"
    env.pop("URN_STABLE_TAB_HOST", None)
    if stable_tabs:
        env["URN_STABLE_TAB_HOST"]="1"
    env.pop("URN_ADBLOCK_FILTERS",None)
    env.pop("URN_DOCUMENT_INSPECTOR", None)
    session_file = evidence/"session.txt"
    env["URN_SESSION_FILE"] = str(session_file)
    env.pop("URN_SITE_PROFILE_DIR", None)
    library_file = evidence/"library.txt"
    env["URN_LIBRARY_FILE"] = str(library_file)
    proc = None
    parent = None
    results = []
    timings = {}
    split_geometry = {}
    def measure(name, started):
        timings[name] = round((time.perf_counter() - started) * 1000, 2)
    def passed(name):
        results.append(name)
        print(name + ": passed",flush=True)
    def wait_for(name, predicate, seconds=30):
        end = time.monotonic()+seconds
        while time.monotonic()<end:
            require(proc.poll() is None, f"Host exited early: {proc.returncode}")
            value = predicate()
            if value:
                return value
            time.sleep(.05)
        detail = f"; native split bounds={split_geometry}" if split_geometry else ""
        raise RuntimeError("Timed out: " + name + detail)
    def send(hwnd,msg,wparam=0,lparam=0):
        result = ctypes.c_size_t()
        # SMTO_ABORTIFHUNG | SMTO_BLOCK; avoid unbounded cross-process waits.
        status = user.SendMessageTimeoutW(hwnd,msg,wparam,lparam,3,2000,ctypes.byref(result))
        require(status != 0, f"Native message {msg:#x} failed: {ctypes.get_last_error()}")
        return ctypes.c_ssize_t(result.value).value
    def title(hwnd):
        buf=ctypes.create_unicode_buffer(512)
        user.GetWindowTextW(hwnd,buf,len(buf))
        return buf.value
    def own_window():
        found=[]
        @callback_type
        def visit(hwnd,_):
            pid=wintypes.DWORD()
            user.GetWindowThreadProcessId(hwnd,ctypes.byref(pid))
            if pid.value==proc.pid and user.IsWindowVisible(hwnd) and user.GetDlgItem(hwnd,9):
                found.append(hwnd)
            return True
        user.EnumWindows(visit,0)
        return found[0] if found else None
    def control(cid):
        hwnd=user.GetDlgItem(parent,cid)
        require(hwnd, f"Missing native control {cid}")
        return hwnd
    def rect(hwnd):
        box = wintypes.RECT()
        require(user.GetWindowRect(hwnd, ctypes.byref(box)), "Cannot read native geometry")
        return box.left, box.top, box.right, box.bottom
    def primary_window():
        # Before split creation, the actual page occupies the large content
        # area; toolbar/strip controls are not full-height children.
        a,b,c,d = rect(parent)
        found=[]
        @callback_type
        def visit(hwnd, _):
            if user.GetParent(hwnd) == parent and user.IsWindowVisible(hwnd):
                x,y,x2,y2 = rect(hwnd)
                if x2-x > (c-a)*0.75 and y2-y > (d-b)*0.40:
                    found.append(hwnd)
            return True
        user.EnumChildWindows(parent,visit,0)
        return found[0] if len(found)==1 else None
    def verify_window_lifecycle():
        painter = wait_for("initial native painter", primary_window)
        def size(hwnd):
            x, y, right, bottom = rect(hwnd)
            return right-x, bottom-y
        initial = size(painter)
        width, height = size(parent)
        require(user.SetWindowPos(parent, None, 0, 0, width-144, height-96, 0x16),
                "Could not resize browser window")
        wait_for("painter follows native resize", lambda: size(painter) != initial)
        require(primary_window() == painter, "Resize replaced active painter")
        require(user.ShowWindowAsync(parent, 3), "Could not request maximize")
        wait_for("maximized window", lambda: user.IsZoomed(parent))
        require(user.ShowWindowAsync(parent, 6), "Could not request minimize")
        wait_for("minimized window", lambda: user.IsIconic(parent))
        require(user.ShowWindowAsync(parent, 9), "Could not restore window")
        wait_for("visible original painter after restore",
                 lambda: not user.IsIconic(parent) and primary_window() == painter)
        require(user.ShowWindowAsync(parent, 1), "Could not restore normal window size")
        wait_for("normal window bounds", lambda: not user.IsZoomed(parent))
        require(user.SetWindowPos(parent, None, 0, 0, width, height, 0x16),
                "Could not restore browser size")
        wait_for("original painter size restored", lambda: size(painter) == initial)
        page("A")
    def split_windows():
        gutter = rect(control(41))
        visible = []
        left, right = [], []
        @callback_type
        def visit(hwnd, _):
            if user.GetParent(hwnd) != parent or not user.IsWindowVisible(hwnd):
                return True
            a,b,c,d = rect(hwnd)
            if d-b > 100:
                visible.append((a,b,c,d))
            if (b,d) != (gutter[1],gutter[3]) or c-a < 100:
                return True
            if c == gutter[0]:
                left.append(hwnd)
            elif a == gutter[2]:
                right.append(hwnd)
            return True
        user.EnumChildWindows(parent,visit,0)
        split_geometry.update(gutter=gutter, visible=visible, status=text_of(control(10)))
        return (left[0],right[0]) if len(left)==len(right)==1 else None
    def drag_tab_to_pane(command_id, target):
        # Requires an unlocked interactive desktop. Restore the physical
        # cursor even on failure; drive the native subclass, not a test hook.
        button = control(command_id)
        original = wintypes.POINT()
        require(user.GetCursorPos(ctypes.byref(original)), "Cannot read cursor")
        x,y,x2,y2 = rect(button)
        a,b,c,d = rect(target)
        require(user.IsWindowVisible(button), "Tab is not visible")
        class GuiThreadInfo(ctypes.Structure):
            _fields_ = [
                ("size", wintypes.DWORD), ("flags", wintypes.DWORD),
                ("active", wintypes.HWND), ("focus", wintypes.HWND),
                ("capture", wintypes.HWND), ("menu_owner", wintypes.HWND),
                ("move_size", wintypes.HWND), ("caret", wintypes.HWND),
                ("caret_rect", wintypes.RECT),
            ]
        user.GetGUIThreadInfo.argtypes = [wintypes.DWORD, ctypes.POINTER(GuiThreadInfo)]
        user.SetForegroundWindow.argtypes = [wintypes.HWND]
        user.GetForegroundWindow.restype = wintypes.HWND
        user.SetForegroundWindow(parent)
        require(user.GetForegroundWindow() == parent, "Native drag requires the browser foreground window")
        down = False
        try:
            require(user.SetCursorPos((x+x2)//2,(y+y2)//2), "Cannot place cursor on tab")
            send(button, 0x0201, 1, ((y2-y)//2 << 16) | ((x2-x)//2))
            down = True
            info = GuiThreadInfo(size=ctypes.sizeof(GuiThreadInfo))
            require(user.GetGUIThreadInfo(user.GetWindowThreadProcessId(button, None), ctypes.byref(info)),
                    "Cannot inspect the tab's native input queue")
            require(info.capture == button, "The tab button did not capture the mouse")
            require(user.SetCursorPos((a+c)//2,(b+d)//2), "Cannot place cursor on pane")
            send(button, 0x0202, 0, 0xffffffff)
            down = False
        finally:
            if down:
                try: send(button, 0x001f)  # WM_CANCELMODE
                except RuntimeError: pass
            user.SetCursorPos(original.x, original.y)
    def text_of(hwnd):
        buf=ctypes.create_unicode_buffer(16385)
        send(hwnd,WM_GETTEXT,len(buf),ctypes.addressof(buf))
        return buf.value
    def command(cid, notification=0):
        # Drive the real toolbar's WM_COMMAND route. This is not physical
        # keyboard/mouse input and does not claim IME or clipboard coverage.
        send(parent,WM_COMMAND,cid|(notification<<16),control(cid))
    def address(path):
        buf=ctypes.create_unicode_buffer(path)
        require(send(control(9),WM_SETTEXT,0,ctypes.addressof(buf))!=0,"Address edit failed")
        command(5)
    def page(name):
        return wait_for("page "+name,lambda: ("URN Native "+name) in title(parent))
    def combo_label(index):
        # Labels are bounded to 80 Unicode scalar values by the host.
        buf=ctypes.create_unicode_buffer(256)
        require(send(control(8),CB_GETLBTEXT,index,ctypes.addressof(buf))>=0,"Combo label unavailable")
        return buf.value
    def select(index):
        require(send(control(8),CB_SETCURSEL,index)>=0,"Tab selection failed")
        command(8,1)
    def zoom_width(name):
        match = re.search(r"URN Zoom " + name + r" (\d+)", title(parent))
        return int(match.group(1)) if match else 0

    def verify_chrome_controls():
        baseline = wait_for("A layout width", lambda: zoom_width("A"))
        require(baseline > 100, "Invalid initial layout viewport")
        wait_for("observed origin", lambda: text_of(control(52)) == "Origin: " + base)
        require(not user.IsWindowVisible(control(15)), "Tools should begin collapsed")
        painter = wait_for("compact painter", primary_window)
        compact = rect(painter)
        command(51)
        wait_for("expanded tools", lambda: user.IsWindowVisible(control(15)))
        wait_for("expanded chrome reserves space", lambda: rect(painter)[1] > compact[1])
        command(51)
        wait_for("compact tools", lambda: not user.IsWindowVisible(control(15)))
        wait_for("original painter bounds", lambda: rect(painter) == compact)
        passed("native_compact_tools_preserve_painter")

        with counter_lock:
            before = dict(counts)
        command(49)
        wait_for("explicit search draft", lambda: text_of(control(9)) == "? ")
        require(text_of(control(52)) == "Origin: " + base, "Address editing replaced observed origin")
        send(control(9), 0x0100, 0x1b, 0)  # WM_KEYDOWN / VK_ESCAPE
        wait_for("escape restores address", lambda: text_of(control(9)) == base + "/a")
        with counter_lock:
            require(counts == before, "Search focus or cancellation triggered navigation")
        passed("native_explicit_search_escape_and_origin")

        require(text_of(control(47)) == "100%", "Initial zoom was not 100%")
        command(48)
        wait_for("zoom in label", lambda: text_of(control(47)) == "110%")
        zoomed = wait_for("actual A layout zoom", lambda: (w if 0 < (w := zoom_width("A")) < baseline else 0))
        require(zoomed < baseline, "Zoom did not change real layout viewport")
        command(6)
        wait_for("new tab selected", lambda: send(control(8), CB_GETCURSEL) == 1)
        require(text_of(control(47)) == "100%", "New tab inherited another tab's zoom")
        address(base+"/b")
        other = wait_for("B layout width", lambda: zoom_width("B"))
        require(abs(other - baseline) <= 2, "New tab viewport did not reset")
        select(0)
        wait_for("A zoom label restored", lambda: text_of(control(47)) == "110%")
        wait_for("A zoomed layout restored", lambda: abs(zoom_width("A")-zoomed) <= 2)
        command(47)
        wait_for("reset label", lambda: text_of(control(47)) == "100%")
        wait_for("reset layout viewport", lambda: abs(zoom_width("A")-baseline) <= 2)
        command(46)
        wait_for("zoom out label", lambda: text_of(control(47)) == "90%")
        wait_for("zoom out layout", lambda: zoom_width("A") > baseline)
        select(1)
        wait_for("B unchanged zoom", lambda: text_of(control(47)) == "100%")
        wait_for("B unchanged layout", lambda: abs(zoom_width("B")-other) <= 2)
        passed("native_layout_zoom_independent_tabs")

    try:
        with (evidence/"native-host.log").open("w",encoding="utf-8") as log:
            started = time.perf_counter()
            proc=subprocess.Popen([str(exe),base+"/a"],cwd=exe.parent,env=env,
                stdout=log,stderr=subprocess.STDOUT)
            parent=wait_for("native parent window",own_window)
            measure("startup_window_ms", started)
            if chrome_controls:
                verify_chrome_controls()
                require(user.PostMessageW(parent, WM_CLOSE, 0, 0), "Close message failed")
                require(proc.wait(timeout=30) == 0, "Native host did not exit cleanly")
                passed("native_graceful_shutdown")
                return
            # The full original suite also exercises physically visible tools.
            tools = user.GetDlgItem(parent, 51)
            if tools and not user.IsWindowVisible(control(15)):
                command(51)
                wait_for("tools expanded", lambda: user.IsWindowVisible(control(15)))
            page("A")
            wait_for("first tab label",lambda: combo_label(0)=="URN Native A")
            measure("startup_script_title_ms", started)
            passed("staged_native_startup_javascript_title")
            if window_controls:
                verify_window_lifecycle()
                passed("native_resize_minimize_maximize_and_restore")
                require(user.PostMessageW(parent, WM_CLOSE, 0, 0), "Close message failed")
                require(proc.wait(timeout=30) == 0, "Native host did not exit cleanly")
                passed("native_graceful_shutdown")
                return
            first_hwnd = wait_for("first stable child", primary_window) if stable_tabs else None
            started = time.perf_counter()
            address(base+"/b")
            page("B")
            measure("loopback_navigation_title_ms", started)
            wait_for("back button enabled",lambda:user.IsWindowEnabled(control(1)))
            command(1)
            page("A")
            wait_for("forward button enabled",lambda:user.IsWindowEnabled(control(2)))
            command(2)
            page("B")
            passed("native_address_back_forward")
            wait_for("recent history has both pages", lambda: send(control(17), CB_GETCOUNT) == 3)
            command(15)
            wait_for("bookmark added", lambda: send(control(16), CB_GETCOUNT) == 2)
            wait_for("bookmark state", lambda: text_of(control(15)) == "Unbookmark")
            address(base+"/a")
            page("A")
            require(send(control(16), CB_SETCURSEL, 1) == 1, "Select saved bookmark")
            command(16, 1)
            page("B")
            passed("native_bookmark_add_and_navigation")
            command(15)
            wait_for("bookmark removed", lambda: send(control(16), CB_GETCOUNT) == 1)
            command(15)
            wait_for("bookmark re-added", lambda: send(control(16), CB_GETCOUNT) == 2)
            passed("native_bookmark_toggle")
            started = time.perf_counter()
            command(6)
            wait_for("second tab",lambda:send(control(8),CB_GETCOUNT)==2
                and send(control(8),CB_GETCURSEL)==1)
            measure("new_tab_control_ms", started)
            address(base+"/a")
            page("A")
            wait_for("second label",lambda:combo_label(1)=="URN Native A")
            second_hwnd = wait_for("second stable child", primary_window) if stable_tabs else None
            if stable_tabs:
                require(first_hwnd != second_hwnd, "Two tabs share a native child")
                require(user.IsWindow(first_hwnd) and not user.IsWindowVisible(first_hwnd), "First tab child was destroyed or left visible")
            with counter_lock:
                switch_counts = dict(counts)
            started = time.perf_counter()
            select(0)
            page("B")
            wait_for("first tab URL",lambda:text_of(control(9))==base+"/b")
            measure("switch_first_url_and_title_ms", started)
            if stable_tabs:
                wait_for("first original HWND", lambda: primary_window()==first_hwnd)
                require(user.IsWindow(second_hwnd) and not user.IsWindowVisible(second_hwnd), "Second child lost while inactive")
            select(1)
            page("A")
            wait_for("second tab URL",lambda:text_of(control(9))==base+"/a")
            passed("native_tab_identity_switching_and_titles")
            if stable_tabs:
                wait_for("second original HWND", lambda: primary_window()==second_hwnd)
                time.sleep(.5)
                with counter_lock:
                    require(counts==switch_counts, "Selecting stable tabs refetched documents")
                passed("stable_normal_host_distinct_retained_hwnds_no_refetch")
                # Both tab documents have completed before the explicit drag.
                select(0)
                wait_for("loaded first tab", lambda: text_of(control(10))=="Loaded")
                select(1)
                wait_for("loaded second tab", lambda: text_of(control(10))=="Loaded")
                command(29)
                pair = wait_for("split windows before retained assignment", split_windows)
                require(pair[0]==second_hwnd, "Primary surface changed on split open")
                # Initial separate split navigates to A. Wait for that request
                # before measuring the retained assignment, not after.
                wait_for("secondary address", lambda: text_of(control(31))==base+"/a")
                time.sleep(.5)
                with counter_lock:
                    drag_counts = dict(counts)
                drag_tab_to_pane(1000, pair[1])
                wait_for("original first tab HWND in secondary pane",
                         lambda: split_windows()==(second_hwnd,first_hwnd))
                require(text_of(control(31))==base+"/b", "Retained pane address wrong")
                require(send(control(8),CB_GETCOUNT)==2, "Retained assignment changed membership")
                wait_for("old anonymous pane destroyed", lambda: not user.IsWindow(pair[1]))
                time.sleep(.5)
                with counter_lock:
                    require(counts==drag_counts, "Retained assignment refetched document")
                # Selecting the borrowed tab collapses the secondary role but
                # preserves its native window and the other background view.
                select(0)
                wait_for("borrowed split collapsed", lambda: not user.IsWindowVisible(control(31)))
                wait_for("borrowed tab becomes original primary", lambda: primary_window()==first_hwnd)
                require(user.IsWindow(second_hwnd), "Other tab destroyed by role release")
                select(1)
                wait_for("second tab restored after role release", lambda: primary_window()==second_hwnd)
                with counter_lock:
                    require(counts==drag_counts, "Role release refetched document")
                passed("stable_normal_host_retained_split_assignment_no_refetch")
            command(7)
            wait_for("closed tab",lambda:send(control(8),CB_GETCOUNT)==1)
            page("B")
            passed("native_close_tab_restores_previous")
            if stable_tabs:
                wait_for("closed stable child released", lambda: not user.IsWindow(second_hwnd))
                wait_for("surviving stable child retained", lambda: primary_window()==first_hwnd)
                passed("stable_normal_host_child_release")
            command(14)
            wait_for("reopened tab", lambda: send(control(8), CB_GETCOUNT) == 2
                and send(control(8), CB_GETCURSEL) == 1)
            page("A")
            passed("native_reopen_closed_tab")
            select(0)
            page("B")
            address("file:///C:/URN_TEST_NOT_A_REAL_FILE")
            wait_for("privileged scheme rejected",lambda:"denied" in text_of(control(10)).lower())
            require("URN Native B" in title(parent),"Rejected address changed page")
            passed("native_privileged_address_rejected")
            # Reload is a real command; no-store makes a fresh request observable.
            with counter_lock:
                before=counts["/b"]
            command(3)
            wait_for("reload request",lambda:counts["/b"]>before)
            page("B")
            passed("native_reload_request")
            require(user.PostMessageW(parent,WM_CLOSE,0,0),"Close message failed")
            require(proc.wait(timeout=30)==0,"Native host did not exit cleanly")
            passed("native_graceful_shutdown")
            require(session_file.is_file(), "Opt-in session was not written")
            lines = session_file.read_text(encoding="utf-8").splitlines()
            require(lines == ["URN-SESSION-2", "0", "1", "0\t0\t"+base+"/b", "0\t0\t"+base+"/a"],
                "Session snapshot did not preserve tab order and selection")
            passed("native_session_snapshot")
            require(library_file.is_file(), "Opt-in library was not written")
            lines = library_file.read_text(encoding="utf-8").splitlines()
            require(lines[0] == "URN-LIBRARY-1", "Unexpected library file version")
            require(any(line.startswith("B\t"+base+"/b\t") for line in lines),
                    "Saved bookmark absent")
            require(all(any(line.startswith("H\t"+base+path+"\t") for line in lines)
                        for path in ("/a", "/b")), "Recent history did not persist")
            passed("native_library_snapshot")
            with counter_lock:
                before_a = counts["/a"]
                before_b = counts["/b"]
            proc = subprocess.Popen([str(exe)], cwd=exe.parent, env=env,
                stdout=log, stderr=subprocess.STDOUT)
            parent = wait_for("restored parent window", own_window)
            wait_for("restored two tabs", lambda: send(control(8), CB_GETCOUNT) == 2
                and send(control(8), CB_GETCURSEL) == 0)
            page("B")
            wait_for("restored active request", lambda: counts["/b"] > before_b)
            # Bounded observation, not a general proof of lazy-loading behavior.
            time.sleep(0.5)
            with counter_lock:
                require(counts["/a"] == before_a, "Inactive restored URL was requested before selection")
            if stable_tabs:
                primary = wait_for("restored primary HWND", primary_window)
                with counter_lock:
                    b_before_split = counts["/b"]
                command(29)
                pair = wait_for("anonymous pane before lazy restore", split_windows)
                require(pair[0] == primary, "Opening split changed primary painter")
                wait_for("anonymous pane requested its own B", lambda: counts["/b"] > b_before_split)
                with counter_lock:
                    require(counts["/a"] == before_a, "Unvisited tab loaded before drop")
                drag_tab_to_pane(1001, pair[1])
                borrowed = wait_for("lazy tab borrowed into split",
                    lambda: (p[1] if (p := split_windows()) and p[0] == primary and p[1] != pair[1] else None))
                wait_for("lazy tab script completed", lambda: combo_label(1) == "URN Native A")
                wait_for("lazy tab requested A", lambda: counts["/a"] > before_a)
                require(text_of(control(31)) == base+"/a", "Initial blank replaced restored address")
                require(send(control(8), CB_GETCOUNT) == 2, "Lazy assignment changed tab membership")
                require(send(control(8), CB_GETCURSEL) == 0, "Lazy assignment selected tab as primary")
                wait_for("anonymous pane released", lambda: not user.IsWindow(pair[1]))
                command(29)
                wait_for("lazy split closed", lambda: not user.IsWindowVisible(control(31)))
                require(user.IsWindow(borrowed), "Closing split destroyed restored tab")
                select(1)
                page("A")
                wait_for("restored painter selected", lambda: primary_window() == borrowed)
                time.sleep(.5)
                with counter_lock:
                    require(counts["/a"] == before_a + 1, "Lazy split restoration refetched A")
                passed("stable_normal_host_lazy_split_restoration_once")
            else:
                select(1)
                page("A")
                wait_for("lazy restored request", lambda: counts["/a"] > before_a)
            passed("native_session_restore_and_deferred_navigation")
            wait_for("restored bookmark", lambda: send(control(16), CB_GETCOUNT) == 2)
            wait_for("restored history", lambda: send(control(17), CB_GETCOUNT) == 3)
            wait_for("restored page load completed", lambda: text_of(control(10)) == "Loaded")
            command(18)
            wait_for("cleared history", lambda: send(control(17), CB_GETCOUNT) == 1)
            require(send(control(16), CB_GETCOUNT) == 2, "Clear history affected bookmarks")
            passed("native_library_restore_and_clear")
            command(24)
            wait_for("pinned state", lambda: text_of(control(24)) == "Unpin")
            command(7)
            wait_for("pin protection", lambda: "Unpin" in text_of(control(10)))
            require(send(control(8), CB_GETCOUNT) == 2, "Pinned tab was closed")
            command(23)
            wait_for("moved to Work", lambda: send(control(22), CB_GETCURSEL) == 1)
            require(user.IsWindowVisible(control(1001)), "Moved tab absent from strip")
            require(not user.IsWindowVisible(control(1000)), "Other workspace tab visible in strip")
            command(26)
            wait_for("history paused", lambda: text_of(control(26)) == "History: off")
            require(send(control(17), CB_GETCOUNT) == 1, "History changed before the paused navigation")
            command(25)
            wait_for("duplicated tab", lambda: send(control(8), CB_GETCOUNT) == 3)
            page("A")
            wait_for("duplicated tab visible", lambda: user.IsWindowVisible(control(1002)))
            require(send(control(17), CB_GETCOUNT) == 1, "History recorded while paused")
            command(1001)
            wait_for("stable strip click", lambda: send(control(8), CB_GETCURSEL) == 1)
            wait_for("pinned selection", lambda: text_of(control(24)) == "Unpin")
            require(send(control(22), CB_SETCURSEL, 0) == 0, "Workspace selection failed")
            command(22, 1)
            page("B")
            wait_for("workspace switch", lambda: send(control(8), CB_GETCURSEL) == 0)
            require(user.IsWindowVisible(control(1000)), "Personal strip tab missing")
            require(not user.IsWindowVisible(control(1001)), "Work strip tab visible")
            passed("native_workspace_strip_pin_duplicate_and_history_setting")
            command(27)
            wait_for("console pane visible", lambda: user.IsWindowVisible(control(28)))
            command(3)
            wait_for("console captured active page", lambda: "URN_CONSOLE_B" in text_of(control(28)))
            require(send(control(22), CB_SETCURSEL, 1) == 1, "Workspace selection failed")
            command(22, 1)
            page("A")
            wait_for("per-tab console separation", lambda: "URN_CONSOLE_B" not in text_of(control(28)))
            command(27)
            wait_for("console closed", lambda: not user.IsWindowVisible(control(28)))
            require(text_of(control(28)) == "", "Closing console did not clear the transcript")
            require(send(control(22), CB_SETCURSEL, 0) == 0, "Workspace selection failed")
            command(22, 1)
            page("B")
            passed("native_console_capture_isolation_and_clear")
            command(29)
            wait_for("split controls visible", lambda: user.IsWindowVisible(control(31))
                and text_of(control(29)) == "Close split")
            with counter_lock:
                before_a = counts["/a"]
            buf = ctypes.create_unicode_buffer(base+"/a")
            require(send(control(31), WM_SETTEXT, 0, ctypes.addressof(buf)) != 0, "Right address edit failed")
            command(30)
            wait_for("right pane independently requested A", lambda: counts["/a"] > before_a)
            require("URN Native B" in title(parent), "Right navigation changed primary page")
            require(text_of(control(9)) == base+"/b", "Right navigation changed primary address")
            require(send(control(8), CB_GETCOUNT) == 3, "Right pane modified tab membership")
            # Use an asymmetric layout so widths must also exchange, not just x.
            command(38)
            command(38)
            def asymmetric_windows():
                pair = split_windows()
                if not pair:
                    return None
                left, right = (rect(hwnd) for hwnd in pair)
                lw, rw = left[2]-left[0], right[2]-right[0]
                # Wait for both queued five-point resize commands (40/60).
                return pair if abs(lw/(lw+rw)-0.4) < .015 else None
            first = wait_for("two asymmetric live pane windows", asymmetric_windows)
            before = tuple(rect(hwnd) for hwnd in first)
            require(before[0][2]-before[0][0] < before[1][2]-before[1][0], "Expected asymmetric split")
            with counter_lock:
                requests = dict(counts)
            command(42)
            wait_for("same native windows on opposite sides", lambda: split_windows() == first[::-1]
                and tuple(rect(hwnd) for hwnd in first) == before[::-1])
            require(text_of(control(9)) == base+"/b" and text_of(control(31)) == base+"/a",
                    "Swap changed role-bound addresses")
            require(send(control(8),CB_GETCOUNT)==3,"Swap changed tab membership")
            command(42)
            wait_for("same windows restored to original sides", lambda: split_windows()==first
                and tuple(rect(hwnd) for hwnd in first)==before)
            time.sleep(.5)
            with counter_lock:
                require(counts == requests, "Swapping live panes unexpectedly requested a document")
            passed("native_live_pane_swap_without_refetch")
            command(29)
            wait_for("split closed", lambda: not user.IsWindowVisible(control(31))
                and text_of(control(29)) == "Split")
            page("B")
            passed("native_split_independent_navigation_and_close")
            command(32)
            wait_for("settings controls visible", lambda: all(user.IsWindowVisible(control(i)) for i in (33,34,35,36)))
            command(37)
            wait_for("DOM outline", lambda: "[DOM outline: page-derived; tag names only]" in text_of(control(28)))
            require("html" in text_of(control(28)), "DOM root missing")
            command(36)
            wait_for("request recording enabled", lambda: text_of(control(36)) == "Requests: on")
            command(3)
            wait_for("request metadata", lambda: "[request] GET "+base in text_of(control(28)))
            require(base+"/b" not in text_of(control(28)), "Request trace includes URL path")
            if response_metadata:
                wait_for("response completion", lambda: "[response] 200 "+base in text_of(control(28)))
                require("Process-wide HTTP response metadata" in text_of(control(28)), "Response scope not labeled")
                require(base+"/b" not in text_of(control(28)), "Response path leaked")
                passed("native_response_metadata")
            command(36)
            wait_for("request recording disabled", lambda: text_of(control(36)) == "Requests: off")
            require("[request]" not in text_of(control(28)), "Request transcript retained")
            require("[response]" not in text_of(control(28)), "Response transcript retained")
            command(27)
            command(32)
            wait_for("settings closed", lambda: not user.IsWindowVisible(control(33)))
            passed("native_settings_request_diagnostics")
            require(user.PostMessageW(parent, WM_CLOSE, 0, 0), "Restored window close failed")
            require(proc.wait(timeout=30) == 0, "Restored host did not exit cleanly")
            passed("native_restored_shutdown")
            lines = session_file.read_text(encoding="utf-8").splitlines()
            require(lines == ["URN-SESSION-2", "0", "0", "0\t0\t"+base+"/b", "1\t1\t"+base+"/a", "1\t0\t"+base+"/a"], "Workspace metadata or settings missing")
            passed("native_workspace_session_snapshot")
            session_before = session_file.read_bytes()
            library_before = library_file.read_bytes()
            temporary_parent = evidence/"temporary-root-parent"
            temporary_parent.mkdir()
            temporary_env = dict(env, TEMP=str(temporary_parent), TMP=str(temporary_parent))
            proc = subprocess.Popen([str(exe), "--temporary-window"], cwd=exe.parent, env=temporary_env, stdout=log, stderr=subprocess.STDOUT)
            parent=wait_for("temporary host window", own_window)
            wait_for("temporary title", lambda: "URN Temporary Preview" in title(parent))
            wait_for("temporary tab initialized", lambda: send(control(8), CB_GETCOUNT) > 0)
            require(send(control(8), CB_GETCOUNT)==1, "Temporary host restored normal tabs")
            wait_for("history disabled", lambda: text_of(control(26))=="History: off")
            address(base+"/a")
            page("A")
            command(26)
            wait_for("history remains disabled", lambda: "disabled" in text_of(control(10)).lower())
            require(send(control(17), CB_GETCOUNT)==1, "Temporary host retained recent pages")
            require(user.PostMessageW(parent, WM_CLOSE, 0, 0), "Temporary close failed")
            require(proc.wait(timeout=30)==0, "Temporary host did not exit cleanly")
            require(not list(temporary_parent.iterdir()), "Temporary host left files in dedicated temporary parent")
            require(session_file.read_bytes()==session_before, "Temporary host modified normal session")
            require(library_file.read_bytes()==library_before, "Temporary host modified normal library")
            passed("native_temporary_host_does_not_restore_or_write_normal_browser_state")
    finally:
        if proc is not None and proc.poll() is None:
            # Terminate only this Popen object; renderer job cleanup is tested separately.
            proc.kill()
            proc.wait(timeout=10)
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)
        (evidence/"native-results.json").write_text(json.dumps({
            "passed":results,"request_counts":counts, "observed_timings":timings,
            "manual_gates":["physical input","clipboard","IME","cross-monitor DPI","real-site compatibility"],
            "scope":"native control message routing and loopback navigation only"
        },indent=2),encoding="utf-8")

def verify_stage(exe):
    require(exe.is_file() and exe.name.lower() == "urn-browser.exe", "Select a staged urn-browser.exe")
    manifest = json.loads((exe.parent / "manifest.json").read_text(encoding="utf-8"))
    require(manifest.get("scope") == "local development only", "Expected a local preview manifest")
    files = manifest.get("sha256", {})
    require(all(name in files for name in ("urn-browser.exe", "libEGL.dll", "libGLESv2.dll")),
            "Preview manifest is incomplete")
    for name, checksum in files.items():
        require(Path(name).name == name and not Path(name).is_absolute(), "Invalid manifest filename")
        require(sha(exe.parent / name) == checksum, f"Staged checksum mismatch: {name}")
    return manifest


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--exe", required=True, type=Path, help="Exact staged browser executable; no rebuild")
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--stable-tabs", action="store_true", help="Exercise opt-in stable normal host and retained child identity")
    mode.add_argument("--window-controls", action="store_true", help="Exercise resize, minimize, maximize and restore independently")
    mode.add_argument("--chrome-controls", action="store_true", help="Exercise compact toolbar, search editing, origin display and real layout zoom")
    args = ap.parse_args()
    require(os.name == "nt" and ctypes.sizeof(ctypes.c_void_p) == 8, "Windows x64 Python required")
    exe = args.exe.resolve()
    stamp = datetime.now(timezone.utc).strftime("%Y%m%d-%H%M%S-%f")
    evidence = ROOT/"target/verification"/("native-browser-"+stamp)
    evidence.mkdir(parents=True)
    try:
        manifest = verify_stage(exe)
        (evidence/"source-manifest.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
        native_smoke(exe, evidence, 'response-metadata' in manifest.get('features', []),
                     args.stable_tabs, args.window_controls, args.chrome_controls)
        print("Verification evidence:", evidence)
        print("Controlled fixture verification only; no sandbox or release claim.")
        return 0
    except Exception as error:
        print("Native browser verification FAILED:", error, file=sys.stderr)
        print("Evidence:", evidence, file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
