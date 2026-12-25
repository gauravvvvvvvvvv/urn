# URN Slint frontend experiment

This is an actual imported, MPL-2.0 Hermes Browser interface and Talaria controller,
adapted to URN Engine rather than a fork of Chromium or an embedded WebView2.
See upstream.json for exact source commit and file provenance.

The native Windows URN host remains the baseline. This independent Cargo workspace
does not replace it. The initial renderer bridge uses software screenshot readback;
no zero-copy GPU or performance claim is made. Normal browsing is intentionally
unavailable: only literal loopback fixtures are permitted by the address handler
and engine request policy. The renderer sandbox is not verified, so use only
controlled fixtures and no sensitive data. Bookmarks, history, tab sessions and appearance are memory-only by default; opt in to a separate fixture-only profile with `--preview-profile`.

## Browser UI sources

The native shell uses the imported Hermes Browser and Talaria implementation.
The vertical sidebar separates pinned and regular tabs following
[Arc's sidebar](https://arc.net/) and [Zen's compact mode](https://zen-browser.app/whatsnew/?v=1.22b).
The [Brave download bubble](https://github.com/brave/brave-browser/issues/34451)
informs the toolbar entry point. The sidebar History shortcut follows the
[Vivaldi panel workflow](https://vivaldi.com/desktop/).

The downloads and sidebar SVGs come from the MPL-2.0 Zen Browser source at
`137e73850fc14c6e559bf0a9cfa29a1fd3c6a763`.
The Firefox-specific preprocessing and context-fill attributes were replaced
for local Slint image tinting. Original sources
([downloads](https://github.com/zen-browser/desktop/blob/137e73850fc14c6e559bf0a9cfa29a1fd3c6a763/src/browser/themes/shared/zen-icons/nucleo/downloads.svg)
and [sidebar](https://github.com/zen-browser/desktop/blob/137e73850fc14c6e559bf0a9cfa29a1fd3c6a763/src/browser/themes/shared/zen-icons/nucleo/sidebar.svg)).

## Quick Commands

Press **Ctrl+K** or type `>` at the start of the address bar. Filter by name
or shortcut, use the arrow keys, then press Enter or click a result. Escape
restores the current address. Try `>tab`, `>zoom` or `>history`. Ctrl+H opens
History and Ctrl+J opens Downloads directly in the integrated build. Commands
come from a fixed local list. Web titles, URLs and bookmarks cannot register
commands. Normal address entry still uses the literal loopback policy.

## Windows build and acceptance

Preferred automated local workflow (run from the URN root after dot-sourcing
`../urn-engine/scripts/enter-windows-dev.ps1`):

```powershell
python scripts/verify-step1.py --servo-checkout C:\path\to\servo --allow-network
```

The script creates an isolated sparse checkout at the pinned commit, checks/applies
the reviewed patch plan, verifies Cargo package identity, builds the combined
frontend, locates its ANGLE runtime, and runs controller, frontend and engine
regressions. It writes per-step logs and report.json in `target/step1-evidence`.
The original Servo checkout is left intact. For cached offline builds, omit
`--allow-network`. Use `--prepared-servo C:\path\to\patched-servo` to reuse
a checkout after exact verification of the reviewed source changes. See the
[Windows Step 1 results](windows-step1-results.md) for the interactive checks.

For manual builds:

Use the URN Engine daily-driver-integration revision in the repository's
`engine.lock` or a descendant, with the existing guarded vendor patches applied. Use the same
MSVC environment and ANGLE runtime as the native preview. The Slint workspace has
its own checked-in lockfile. Use the reviewed combined configuration for the
locked integrated build.

From the URN root:

```powershell
cargo test --manifest-path experiments/urn-slint/Cargo.toml -p talaria-core -j 1
cargo build --manifest-path experiments/urn-slint/Cargo.toml -j 1
```

From another terminal, serve a controlled fixture using Python:
```powershell
python experiments/urn-slint/fixtures/server.py --self-test
python experiments/urn-slint/fixtures/server.py
```

Launch the built urn-slint.exe with http://127.0.0.1:8765/ (ensure the pinned
ANGLE DLLs are on PATH, as for the native host). Verify two independently loaded
tabs, back/forward, close/reopen, tab reordering, pinning, vertical tabs,
address suggestions, zoom, keyboard/IME, mouse, bookmarks and themes. A
non-loopback navigation must be rejected. Check that inactive-tab screenshots
never appear after a tab switch. Repeat after resizing and changing DPI.
Do not mark the frontend verified before these Windows checks pass.

For opt-in history, tab session, bookmark and appearance persistence:

```powershell
& experiments/urn-slint/target/debug/urn-slint.exe --preview-profile http://127.0.0.1:8765/
```

This uses the native browser's existing exclusive atomic writer and bookmark
library, in a separate `%LOCALAPPDATA%\URN\slint-local-preview` directory.
Full fixture URLs and titles are stored in plaintext. Do not use
sensitive data. The selected tab, ordering, pinned tabs, visited URLs, history
recording preference and appearance survive restart. Background restored tabs
load on first selection. With integrated-browser-services, the actual ordered
Servo URL history (up to 64 entries per tab) and selected index are saved and
restored as cold history entries. Only the selected entry loads on restoration.
POST bodies, document state, cookies and passwords are not serialized. A second writer or a malformed stored file is rejected at startup.
Launch without the flag to use memory-only browser data.
Verify bookmark creation, removal, restart, theme, gradient, vertical/collapsed
tabs, simultaneous writer rejection, and default memory-only operation.
Run the frontend's regression tests with:

```powershell
cargo test --manifest-path experiments/urn-slint/Cargo.toml -p urn-slint -j 1
```

Also switch rapidly between two fixture tabs while resizing and navigating;
no obsolete frames should appear, and a pending screenshot in an inactive
tab must not stall the selected tab.

## History, session and context menu checks

Open fixture A, follow the second-page link, open a second tab, pin one tab,
and reorder/select tabs. Use History to reopen an entry; pause recording,
visit a new fixture URL, confirm it was not added, resume, then clear history.
Restart with --preview-profile alone (without a new URL), verify the selected tab, ordered pinned
prefix, recorded history and preference. Use a dedicated synthetic profile;
verify malformed/non-loopback sessions fail closed. Unselected restored tabs
must not request their pages until selected. Check normal back/forward within
a live tab and after restart with integrated-browser-services. The restored
entries must navigate through Servo's actual joint session history, without
requesting the non-selected history entries before traversal.

Right-click a rendered page and use the actual Servo menu, including enabled
and disabled items, separators, Escape and selection. Repeat in vertical-tab
mode, after switching pages and across DPI settings. No renderer-supplied
path or browser-chrome command ID is accepted by the native menu.

## Integrated browser services build and checks

Use the existing reviewed combined Servo checkout (pinned upstream revision
4e136d8ef31b7c4748fbfac606ca463f3efd7537), with the engine's
`scripts/apply-candidate.py` plan applied and its generated
`scripts/candidate-cargo.py` Cargo config. Preserve existing guarded IPC
vendor overrides; do not mix patched and registry Servo package identities.
Set `$servoSource` and `$servoConfig` to those existing absolute paths. If
starting with a fresh exact pinned checkout, run apply-candidate dry-run first
and apply only after review, then generate a new config using candidate-cargo.

```powershell
$manifest = 'experiments/urn-slint/Cargo.toml'
cargo metadata --locked --manifest-path $manifest --format-version 1 --filter-platform x86_64-pc-windows-msvc --features integrated-browser-services --config $servoConfig | Set-Content -Encoding utf8 slint-metadata.json
if ($LASTEXITCODE -ne 0) { throw 'Cargo graph resolution failed' }
python ../urn-engine/scripts/candidate-cargo.py --source $servoSource --metadata slint-metadata.json --frontend-without-devtools
if ($LASTEXITCODE -ne 0) { throw 'Mixed Servo dependency graph' }
cargo test --locked --manifest-path $manifest -p urn-slint --features integrated-browser-services --config $servoConfig -j 1 -- --nocapture --test-threads=1
if ($LASTEXITCODE -ne 0) { throw 'Rust tests failed' }
cargo build --locked --manifest-path $manifest --features integrated-browser-services --config $servoConfig -j 1
```

The frontend test command also runs the sibling engine's browser-services
regression with the exact graph used to build the frontend. The engine
regression can run independently against the same combined source graph:

```powershell
cargo test --manifest-path ../urn-engine/Cargo.toml -p urn-engine --test integrated_browser_services --features owned-download,url-session-restore --config $servoConfig -j 1 -- --test-threads=1
```

Open Downloads from the browser menu. Use the explicit URL field and native
Save As. Choose a new local NTFS destination; compare `/attachment` with the
exact bytes `URN synthetic attachment` plus LF and verify its zone marker:

```powershell
Get-Content -LiteralPath 'C:\\path\\fixture.bin' -Stream Zone.Identifier
```

Exercise Save As cancellation (no HTTP request), `/slow-attachment` with
active cancellation, `/truncated-attachment`, `/inline`, `/redirect-attachment`
and `/oversize-attachment`. These failures must not publish a completed file.
Existing filenames must not be overwritten. Check byte count, terminal
status, download list clearing and cancellation/join on normal shutdown.
Also click the attachment link in the fixture page. The original admitted
navigation response is diverted before document delivery, buffered in memory,
and offered for native Save As without issuing a replacement request. Verify
one server request, exact payload, unchanged committed page/history, cancellation
without disk publication, and subsequent successful navigation. The engine
regression also checks a synthetic session cookie on the original request.
Automatic capture admits one original website attachment from the selected
controlled-loopback view. That transfer can overlap with up to three direct
download jobs. Each has its own cancellation control. A transfer is limited to
64 MiB and a bounded lifetime. The original HTTP producer bounds recognized
attachment bodies before accumulation and propagates premature EOF as an error.

For a direct download from a loopback fixture, the engine automatically makes
one continuation request after a connection failure during an identity-encoded
body. It requires a strong ETag and a known complete length, sends
`Range` and `If-Range` to the same URL, and accepts only a matching `206`
that covers the exact remaining bytes. The original Save As choice, cancellation
control and staging file remain in effect. A changed representation, full
response, or malformed range fails the job and removes its partial file.
[HTTP conditional and range requests](https://www.rfc-editor.org/rfc/rfc9110.html#section-13.1.5)

In the download panel, start one or more direct transfers from
`/slow-attachment?parallel=1` using distinct filenames. Cancel one row while
another is running. Verify only the remaining file is published. Enter
`/resume-attachment` as a direct download URL to exercise the continuation.
`/resume-changed` and `/resume-bad-range` must leave no final file. Direct
downloads omit cookies and authorization and reject redirects. Website
attachments retain the original browser response and never retry it. Resume
applies only to an interrupted active direct job, with no resume after user
cancellation or browser restart. With --preview-profile, the terminal download list persists in the same
exclusive atomic profile; without that option it stays in memory. Clear list
removes records only, not downloaded files. Neither path is certified for hostile renderers or general sites.

General-site downloads, resume across sessions, files over 64 MiB, native GPU texture integration,
permission UI, verified site-data persistence, renderer confinement and real-site
compatibility remain outside the verified Windows preview. The existing native
host remains available.

## Windows isolation gates

Run these from the URN root with the verified engine and patched Servo
checkout. For an existing Windows IPC registry installation, first update
the reviewed IPC source. Fresh registry installs include the change.

~~~powershell
python ../urn-engine/upstream/patches/windows-ipc-registry/apply.py --repo ../urn-engine --upgrade-local-channel --apply
~~~

Use the Cargo configuration and staged ANGLE directory from your local
verification run. The following commands assume its directory is in $evidence.

~~~powershell
$env:PATH = "$evidence/stage;$env:PATH"
cargo test --locked --offline --manifest-path experiments/urn-slint/Cargo.toml --config "$evidence/servo.toml" --features renderer-confinement-gate --test container-ipc
cargo test --locked --offline --manifest-path experiments/urn-slint/Cargo.toml --config "$evidence/servo.toml" --features renderer-confinement-gate --test renderer-confinement
~~~

Both gates are currently red. The first exercises the IPC bootstrap using
a fixed scalar and a reply endpoint. It observes an AppContainer host-pipe
connection failure after successful local channel creation. The second
requires Windows denials and actual Servo JavaScript and pixel output. A
direct socket timeout fails this gate. The ordinary integrated service
tests exercise loopback functionality and do not establish isolation.
