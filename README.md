# URN

Rust-native browser using the separately maintained URN Engine and Servo 0.8.0. This branch contains a native Windows development preview, **not a daily-driver release**. Read [SECURITY.md](SECURITY.md) before running it.

## Current implementation

- Native Windows shell with a real rendering surface; no Electron or WebView2 wrapper.
- Address bar, independent tabs, native back/forward/reload controls, keyboard shortcuts, and a reopen button.
- Explicit HTTPS search with `? query`, bounded recently closed tabs, and a reload-driven same-tab crash-recovery path.
- Opt-in URL-only session snapshots, selected-tab restoration and deferred navigation of inactive restored tabs.
- Compiled feature switches for Servo multiprocess mode and Brave network filtering; runtime configuration remains explicit.
- Local build and checksum staging, source-level regression tests, and a real native loopback smoke script.
- Native bookmark toggling (Ctrl+D), bookmark navigation, recent-page list and history clearing, with bounded memory-only storage or opt-in disk persistence.
- Host download file sink primitive with filename, size, collision and cancellation tests; not connected to a network download stream.

The port is derived from the engine reference host at [1b05ebf](https://github.com/gauravvvvvvvvvv/urn-engine/tree/1b05ebf40cb6e9b26a41c01218734ee962194f6a). New browser code and scripts have not been compiled or exercised on Windows in the remote engineering session. No new upstream security or media capability is claimed as verified.

## Local build (Windows x64, PowerShell 7)

Keep the existing `urn` and `urn-engine` directories as siblings. The browser requires the engine's existing local vendor patches, including the authenticated IPC bootstrap/registry changes. Preserve the user's local changes. Do not replace the engine checkout with an unpatched remote main or change its dependency graph blindly.

From the browser directory, after inspecting both Git working trees:

```powershell
. ../urn-engine/scripts/enter-windows-dev.ps1
$env:CARGO_BUILD_JOBS = "1"
python scripts/build-preview.py --test
```

The helper checks the engine revision, patch paths and MSVC host, seeds a missing browser lockfile from the engine lockfile, defaults to offline dependency resolution, and reuses the existing engine target directory unless CARGO_TARGET_DIR is already set. First resolution is allowed to reconcile the workspace packages. Review the generated Cargo.lock before committing it. Subsequent builds are locked. Use `--allow-network` or `--refresh-lock` only after reviewing an actual dependency-resolution failure. The helper does not install the engine's patches; follow the [engine local verification guide](https://github.com/gauravvvvvvvvvv/urn-engine/blob/1b05ebf40cb6e9b26a41c01218734ee962194f6a/docs/development/local-verification.md) and guarded installer instructions if a required source is missing.

The output is a new `target/preview/<timestamp>/urn-browser.exe` with a manifest and checksums, rather than running from the Cargo output directory and leaving the next build's executable locked. To run the staged native tests without rebuilding:

```powershell
python scripts/verify-native-browser.py --exe "target/preview/<timestamp>/urn-browser.exe"
```

Use the exact output path printed by the build. The smoke script starts its own loopback server and validates navigation, tab identity, privileged-address rejection, reload, reopening and URL session restoration. Physical input, actual failed-renderer recovery, CSS compatibility, audio/video, renderer sandboxing and a signed release are separate acceptance gates.

## Preview controls

Ctrl+L focuses the address, Ctrl+T opens a tab, Ctrl+W closes it, Ctrl+Shift+T reopens one, Ctrl+Tab / Ctrl+Shift+Tab switches, Ctrl+R / F5 reloads, Alt+Left / Alt+Right traverses history. Enter a recognizable host or explicit HTTP/HTTPS URL; prefix a search with `?`. The existing engine does not implement host Stop. The preview limits concurrent tabs to 64.

To opt into experimental multiprocess mode and local URL session restoration:

```powershell
$env:URN_EXPERIMENTAL_MULTIPROCESS = "1"
$profileDir = Join-Path $env:LOCALAPPDATA "URN-Preview-Test"
New-Item -ItemType Directory -Path $profileDir -Force | Out-Null
$env:URN_SESSION_FILE = Join-Path $profileDir "session.txt"
# Launch the staged executable using the exact path printed above.
```

Session restoration stores full eligible URLs in plaintext and does not restore cookies or form data. Remove the environment variable for a session that does not write that file. This does not implement a browser private profile. For a trusted local filtering list, set URN_ADBLOCK_FILTERS to its path.

The new bookmark/history library stores full URLs and titles only if you explicitly set URN_LIBRARY_FILE to a dedicated file in a trusted local directory. Use a different file from URN_SESSION_FILE. Without this option the lists remain in memory. The native verification script uses its own synthetic library and session files under its evidence directory.

```powershell
$env:URN_LIBRARY_FILE = Join-Path $profileDir "library.txt"
```

The separately staged [profile-controls branch](https://github.com/gauravvvvvvvvvv/urn/tree/engineering/profile-controls) integrates the experimental persistent site-profile engine and layout zoom; it requires the guarded storage override and is not the baseline browser branch.

## Release blockers

Actual renderer sandboxing, authenticated handle brokering, CSS masks, full web/media compatibility, persistent isolated site storage, permissions, complete native controls, accessibility, network download integration and quarantine, full bookmark/history management, developer tools, performance and endurance evidence, dependency audit, and complete licensed distribution remain open. No GitHub Actions or hosted CI. See [third-party notices](THIRD_PARTY_NOTICES.md).

MPL-2.0; third-party code retains its original licenses and notices.
