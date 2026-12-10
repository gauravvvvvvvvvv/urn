# Local Windows consolidation acceptance

## Handoff to another Windows device

Clone both `codex/local-consolidation` branches into the same parent directory. The engine companion for this evidence is commit `c7c8dcae67af79687211f62d9adea45b1c53082a`. The guarded installers reconstruct its local dependency overrides from pinned archives.

```powershell
git clone --branch codex/local-consolidation https://github.com/gauravvvvvvvvvv/urn-engine.git
git clone --branch codex/local-consolidation https://github.com/gauravvvvvvvvvv/urn.git
Set-Location urn-engine
# Open x64 PowerShell 7 with the engine's documented MSVC and LLVM prerequisites.
. ./scripts/enter-windows-dev.ps1
cargo info servo-storage@0.8.0
cargo info ipc-channel@0.23.1
python upstream/patches/profile-isolation/apply.py --repo . --apply --refresh-lock --allow-network
python upstream/patches/windows-ipc-bootstrap/apply.py --repo . --apply
python upstream/patches/windows-ipc-registry/apply.py --repo . --apply
Set-Location ../urn
python scripts/build-preview.py --allow-network --test
pwsh -NoProfile -File scripts/launch-preview.ps1
```

The cold-cache setup above adds pinned registry archive downloads to the locally verified installation sequence. See the [engine's Windows setup guide](https://github.com/gauravvvvvvvvvv/urn-engine/blob/c7c8dcae67af79687211f62d9adea45b1c53082a/docs/development/local-verification.md) for native prerequisites. The executable and ZIP are local development artifacts. The source branches carry these portable results:

- [Native results](acceptance/windows-2026-12-10/native-browser.json) and [window controls](acceptance/windows-2026-12-10/window-controls.json)
- [Screenshot](acceptance/windows-2026-12-10/urn-native.png) and [staged SHA-256 manifest](acceptance/windows-2026-12-10/staged-manifest.json)
- [URN loopback web features](acceptance/windows-2026-12-10/web-platform.json) and [upstream-only Servo WPT](acceptance/windows-2026-12-10/upstream-wpt-tests.json)
- [Matched performance](acceptance/windows-2026-12-10/matched-performance.json) and [multiprocess endurance](acceptance/windows-2026-12-10/endurance-120s.json)
- [Remaining release blockers](windows-release-blockers.md)

## Starting revisions

Initial candidate revisions were browser `c32df383c4441b9762b65d8d9be246b39477cf5b` and engine `62c703bc7c48e8577f279db0e63b34be10b73e53`. Fetching both remotes found the same consolidation tips. The isolated checkouts are on `codex/local-consolidation`. Earlier Engine verification and modified files remain in the original checkout.

## Dependency repair

The registry publishes both `servo-devtools` and `servo-devtools-traits` 0.8.0. The candidate manifests declare the optional debugger and local storage features, but the inherited lockfile lacked their edges. Cargo also resolves the storage marker during baseline lock resolution. The storage override, authenticated IPC bootstrap, and IPC registry installed in that dependency order. The controlled refresh retained the existing registry package versions and checksums and repeated resolution locked and offline.

```powershell
# Run in the isolated urn-engine checkout on first preparation.
. ./scripts/enter-windows-dev.ps1
$env:CARGO_BUILD_JOBS = '1'
$env:CARGO_TARGET_DIR = 'C:/Users/Harry/Documents/urn-engine/target'
python upstream/patches/profile-isolation/apply.py --repo . --apply --refresh-lock --allow-network
python upstream/patches/windows-ipc-bootstrap/apply.py --repo . --apply
python upstream/patches/windows-ipc-registry/apply.py --repo . --apply

# Run in the sibling urn checkout from the same initialized shell.
python scripts/build-preview.py --test
```

The combined source recipe checks the reviewed file hashes after normalizing Git's Windows checkout line endings. It overlays the installed IPC-aware Constellation sources and marked storage source on a separate Servo checkout. The original Servo checkout remains the comparison baseline.

## Branch and patch inventory

The browser ancestry includes the native split and tab host, the credential-vault and owned-download host modules, and the document source panel. The engine ancestry includes the stable surfaces, source inspector, synthetic autofill transport and navigation-origin work. Several of those merges contribute API adapters or patch recipes. The baseline uses the published Servo packages, locally patched Constellation, net and storage, and the local IPC override. It therefore cannot demonstrate Servo runtime changes that exist only in the combined source recipe.

The combined experiment uses the guarded host-download API, original Fetch stream, response metadata, in-process actor transport, synthetic autofill transport, navigation origin guard, WebRender alpha-mask, storage and authenticated IPC-aware process overlays. `candidate-cargo.py` checks the resolved Cargo identities before the experimental browser build. Keep its generated file under a directory such as `.cargo/servo.toml`. Cargo 1.99.1 on this host panicked when the config file was placed directly at the root of D:.

Separate branch tips include debugger pause recovery, OS handle leases, renderer broker policy and confinement, profile IndexedDB and zoom acceptance extensions, optional web features, web compatibility and separate release evidence. On the browser side, profile-control and signed-update branches remain outside the candidate ancestry. A similar feature name in the candidate does not imply the separate branch tip is integrated.

## Evidence status

| Area | Status | Observed evidence |
| --- | --- | --- |
| Consolidated dependency resolution | Verified | The baseline resolved offline. The browser combined-source graph also resolved offline with 55 verified local Servo package identities and no duplicate Servo source identities among the used packages. |
| Windows IPC bootstrap and registry | Verified in sandbox test binaries | Authenticated bootstrap and channel transfer, PID rejection before receive, registration, large registered transfer, and revoked and unregistered peer rejection executed successfully. |
| Windows IPC frame and object validation | Verified in a separate engine test checkout | With the Phase 1 acceptance overlay, four additional tests passed for malformed metadata or indices, invalid handle types, invalid section or fragmentation bounds, and valid transfers. |
| AppContainer | Verified standalone | The synthetic file read was denied. The probe rejected malformed IPC and terminated a stalled child. This run used the isolated engine's standalone probe. |
| Dependency audit | Failed advisories | Bans, licenses and sources passed. RUSTSEC-2023-0071, RUSTSEC-2026-0459 and RUSTSEC-2026-0594 remain open. |
| Unmodified pinned Servo WPT | Partially working | Six tests ran. Four test harnesses ended `OK`; the clip-path reftest passed. There were 80 passing and 18 failing subtests. The service-worker test ended `ERROR` because the pinned configuration had no `navigator.serviceWorker`. The runner reported all outcomes as expected. This is upstream evidence. |
| Actual consolidated browser | Verified working | The baseline compiled and linked in 25m05s. The locked test binary reported 28 passing tests, zero failures and one ignored credential-manager test. Startup and local rendering succeeded from the staged executable. |

## Browser verification

The Windows x64 development build used the `servo-multiprocess` and `brave-content-blocking` features. Its executable SHA-256 is `035a703ea0720aabc7576e643a32d04f3caa33370014e5a65637a3095a79724e`. The staged manifest records the source revisions and marks both trees dirty because the guarded dependencies and build fixes were applied locally. The browser links Urn Engine and Servo and uses the staged ANGLE libraries. The build and unit test logs are under `target/preview/20261210-022315-639875*.log`.

| Feature | Status | Evidence and scope |
| --- | --- | --- |
| Window, startup, shutdown, address bar, navigation, back, forward, reload | Verified working | Native HWND messages drove real multiprocess rendering of loopback pages. A privileged address was rejected. |
| Search | Partially working | Unit coverage verifies explicit search URL construction. Live search was outside the loopback suite. |
| Bookmarks, history, session restoration, workspace, pins | Verified working | Native loopback controls and synthetic session/library data. The suite verifies deferred restoration and state clearing. |
| Tabs and auxiliary surfaces | Verified working | Create, close, undo close, switch independent documents, and swap live panes without a document refetch. |
| Stable independent painters | Partially working | Distinct retained native HWNDs and no-refetch switching were observed. The physical drag step required foreground activation, which Windows denied in the command session. |
| Mouse and keyboard, shortcuts, resize and DPI | Partially working | Native resize, maximize, minimize and restore preserved the active painter. Per-monitor-aware geometry was tested on the current display. Physical input, cross-monitor DPI, focus, selection, clipboard, IME, context menus and dialogs remain unverified as a full acceptance set. |
| Zoom | Implemented but unverified | Profile zoom and extended native acceptance remain outside the verified baseline. |
| DOM outline, request diagnostics and console | Verified working | The native suite observed DOM outline refresh, redacted request diagnostics and console isolation/clear. |
| Document source and document-scoped debugger | Implemented but unverified | The candidate includes source and actor adapters. The baseline evidence covers outline only. Pause/disconnect recovery needs its independent tip reviewed and exercised. |
| Cookie, LocalStorage and SessionStorage | Verified working | Actual loopback browser fixture round trips in a single running baseline session. |
| Persistent website profiles, IndexedDB and profile DOM integration | Implemented but unverified | Baseline IndexedDB was unsupported. Persistent-profile source integration requires an experimental build with an explicitly opted-in synthetic directory. |
| Temporary browsing and parent-death cleanup | Verified working | Temporary windows avoided normal browser state. The temporary supervisor removed its synthetic root after the controlled crash. Actual renderer death/recovery is a separate gate. |
| HTML, JavaScript, Grid, Flexbox, Canvas 2D, transitions, animations, fonts and forms | Verified working | Executed in the staged browser. The native capture verifies grid and inline SVG pixels and a JavaScript-generated readiness title. |
| SVG | Partially working | External decoding and inline rendering passed. Drawing an SVG image into Canvas returned a transparent pixel. The prior engine reference host reproduced that failure. SVG geometry via `getBBox` was unsupported. |
| CSS masks, WebGL, WebRTC and media playback | Unsupported | Baseline fixture had no CSS mask support, WebGL context, WebRTC API or WAV playback. The experimental mask implementation needs a separate graphics run. |
| Fetch, HTTP redirects and WebSocket receive | Verified working | Native synthetic loopback fixture with server-observed requests. |
| TLS and origin restrictions | Verified working | The untrusted synthetic certificate caused a TLS failure before the HTTP handler. Cross-origin DOM access was denied. Wider origin-aware process allocation remains unverified. |
| Permissions and content blocking | Partially working | Navigation policy rejected the privileged URL. The Notification permission API was unavailable. Broader web permission and content blocking behavior requires its own coverage. |
| Response metadata | Implemented but unverified | Available in the guarded combined-source recipe. Baseline evidence is limited to redacted request diagnostics. |
| Owned downloads, original network stream and exclusive callbacks | Partially working | Download receiver and sink tests passed for sequencing, filename/path safety and file handling. Browser-owned acceptance, callbacks and the original network stream depend on the experimental build. |
| Credential vault and document-bound autofill | Partially working | The explicit Windows Credential Manager test stored, recovered and removed a uniquely named synthetic record. Browser coordinator tests also passed. Runtime autofill authorization and trusted mutation remain unverified. |
| Authenticated IPC and malformed frames | Verified working | Standalone patched IPC tests exercised authentication, registry membership, handle types and frame bounds. |
| Broker, HWND/process isolation, handle leases and confinement | Partially working | Real multiprocess rendering and observed process cleanup passed. Standalone AppContainer isolation passed. Real renderer restrictions and broker-owned handle authorization remain unverified. |
| Web compatibility | Partially working | URN fixture outcomes and upstream WPT outcomes have independent evidence. Real-site compatibility remains unverified. |
| Install and distribution | Partially working | Local archive creation, SHA-256 integrity, extraction and manifest verification worked. Signed releases and complete distribution inventory remain open. |

The native baseline passed 22 checks. Its JSON is in `target/verification/native-browser-20261210-025336-667531/native-results.json`. An expanded run passed window-state transitions and then timed out during bookmark navigation. The window-state check can be run separately with `--window-controls`. The browser web fixture result is `target/acceptance/urn-web-platform-extended.json`. The fixture returns exit 1 when a feature fails, and the SVG-to-Canvas pixel assertion failed. The unmodified Servo WPT stream is `target/acceptance/upstream-wpt.jsonl`.

## Native capture, package and measurements

- Screenshot `target/acceptance/urn-native.png`. The capture verified a grid color and two inline SVG colors from the controlled fixture.
- The native shell opened in 58.07 ms and showed the fixture JavaScript title in 310.95 ms on one run. A second loopback navigation reached its title in 456.59 ms. New-tab control response took 13.97 ms and switching to the loaded first tab and title took 51.0 ms. These are single-run control observations.
- The 120-second multiprocess endurance fixture recorded 211 heartbeats and up to five browser-tree processes. It exited cleanly with no observed child left running. Process-tree private memory increased by 73,904,128 bytes from the first sample to the last. This short run cannot establish long-run memory stability. See `target/acceptance/endurance-120s-close-by-control.json`.
- The development executable is 218,486,784 bytes. The ZIP is 232,229,958 bytes. SHA-256 `1815797bcdec2ea06f46fd643251c0549af31690141b705944bf342923e21598`.
- Ten alternating warm single-process pairs used the same loopback fixture, default host viewport sizes at 125% scaling, and an i5-11320H with Iris Xe. URN and unmodified Servo median native-window times were 574.6 ms and 590.5 ms. Median fixture-ready title times were 1,308.95 ms and 1,194.65 ms. Median sampled host working sets were 144.5 MiB and 221.9 MiB. Median idle CPU was 12.73% and 14.43% of one core. Builds were active during measurement. Cold startup and first contentful paint were unavailable. See `target/acceptance/matched-perf-summary.json`.
- One separate URN process counter sample reported 4,046,848 shared GPU bytes, zero dedicated bytes and zero sampled busiest-engine utilization. This is a point observation.

## Reproduce the baseline acceptance

```powershell
# Sibling checkout shell configuration is above.
$stage = 'target/preview/20261210-022315-639875'
$exe = "$stage/urn-browser.exe"
$py = '../../servo-urn-v0.8.0/.venv/Scripts/python.exe'
python scripts/verify-native-browser.py --exe $exe
python scripts/verify-native-browser.py --exe $exe --window-controls
& $py scripts/verify-temporary-supervisor.py --exe $exe
python scripts/capture-native-preview.py --exe $exe --output target/acceptance/urn-native-rerun.png
python scripts/verify-web-platform.py --exe $exe --tls-fixture ../../servo-urn-v0.8.0/components/net/tests --output target/acceptance/urn-web-platform-rerun.json
& $py ../urn-engine/scripts/run-endurance.py --exe $exe --output target/acceptance/endurance-rerun-120s.json --seconds 120 --mode multi
python scripts/pack-preview.py --stage $stage --output target/acceptance/urn-development-rerun.zip
$zip = 'target/acceptance/urn-development-rerun.zip'
$installRoot = New-Item -ItemType Directory -Path target/acceptance/installed-rerun
python scripts/install-preview.py --archive $zip --root $installRoot.FullName --sha256 (Get-FileHash $zip).Hash
pwsh -NoProfile -File scripts/launch-preview.ps1
```

The build, baseline unit tests, regular native suite, temporary supervisor, capture, package installation and two-minute endurance rerun exited successfully. The separate stable-tab drag attempt exited 1. The dependency audit exited 1 on the recorded advisories.

The Phase 1 engine suite, 600-second endurance test, independent-painter regression rerun and combined-feature build were still active at the handoff. Their progress is under `target/acceptance` and in the sibling `urn-combined/target/acceptance/combined-build-ntfs.log`. The first combined build on exFAT stopped during Cargo's Git index read. A sparse NTFS source checkout passed the 32-file patch validation and resumed compilation with its separate D: artifact target.

## Release gates

See [remaining release blockers](windows-release-blockers.md).
