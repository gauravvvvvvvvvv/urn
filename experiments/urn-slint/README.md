# URN Slint frontend experiment

This is an actual imported, MPL-2.0 Hermes Browser interface and Talaria controller,
adapted to URN Engine rather than a fork of Chromium or an embedded WebView2.
See upstream.json for exact source commit and file provenance.

The native Windows URN host remains the baseline. This independent Cargo workspace
does not replace it. The initial renderer bridge uses software screenshot readback;
no zero-copy GPU or performance claim is made. Normal browsing is intentionally
unavailable: only literal loopback fixtures are permitted by the address handler
and engine request policy. The renderer sandbox is not verified, so use only
controlled fixtures and no sensitive data. Bookmarks and settings are session-only.

## Windows build and acceptance

Use matching URN Engine daily-driver-integration revision dcc875d069385ddd3bdb6d9b0a730a0337d30c70
or a descendant, with the existing guarded vendor patches applied. Use the same
MSVC environment and ANGLE runtime as the native preview. The Slint workspace has
its own dependency resolution; generate and review its lockfile locally.

From the URN root:

```powershell
cargo test --manifest-path experiments/urn-slint/Cargo.toml -p talaria-core -j 1
cargo build --manifest-path experiments/urn-slint/Cargo.toml -j 1
```

From another terminal, serve a controlled fixture using Python:
```powershell
python -m http.server 8765 --bind 127.0.0.1 --directory experiments/urn-slint/fixtures
```

Launch the built urn-slint.exe with http://127.0.0.1:8765/ (ensure the pinned
ANGLE DLLs are on PATH, as for the native host). Verify two independently loaded
tabs, back/forward, close/reopen, tab reordering, pinning, vertical tabs,
address suggestions, zoom, keyboard/IME, mouse, bookmarks and themes. A
non-loopback navigation must be rejected. Check that inactive-tab screenshots
never appear after a tab switch. Repeat after resizing and changing DPI.
Do not mark the frontend verified before these Windows checks pass.

Remaining: native GPU texture integration, proper context-menu presentation
for this frontend, download and permission UI, verified persistent profile,
security indicator, sandbox and independent real-site compatibility tests.
The existing native host retains its own implementations and regression tests.
