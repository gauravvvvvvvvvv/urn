# Workspace and developer-preview changes

The native shell now includes a workspace-filtered tab strip with stable, never-reused command IDs during one host process. Three fixed workspaces (Personal, Work, Research) can be selected in the workspace picker. Move tab cycles the active tab to the next workspace; pinned tabs are protected from close commands. Duplicate opens the same URL in a new view; it does not clone form data or history. Ctrl+Tab cycles within the selected workspace. The all-tabs picker remains as an overflow and cross-workspace fallback. The strip uses the existing native Win32 controls, not a final custom browser chrome. Drag reorder, named workspace creation, split rendering and multiwindow transfer remain open.

URN-SESSION-2 persists tab workspace, pin and recent-page recording setting alongside the URL and selected tab; version 1 files are read with default metadata. Use a dedicated test session file; older builds cannot read the new format. The History toggle pauses future history recording but does not erase existing library/session records, engine cookies or storage. It persists only with URL session persistence enabled. The console records bounded per-tab text while open and discards all logs when closed; no disk transcript, no JavaScript evaluation or debugger. Page-provided log text is untrusted and sanitized.

## Local native acceptance

```powershell
. ../urn-engine/scripts/enter-windows-dev.ps1
$env:CARGO_BUILD_JOBS = "1"
python scripts/build-preview.py --test
python scripts/verify-native-browser.py --exe "<exact staged urn-browser.exe>"
```

Native results must include the existing library/session checks plus workspace switching, stable strip clicks, pin protection, duplication, paused history, session metadata and console capture/separation/clear. Tests use synthetic pages. Actual keyboard access, high DPI, resize behavior, pin/overflow interaction, and console text scrolling are still manual checks.

## Local preview packaging and installation

```powershell
python scripts/pack-preview.py --self-test
python scripts/install-preview.py --self-test
python scripts/pack-preview.py --stage "<exact staged directory>" --output "<new preview.zip>"
$root = Join-Path $env:LOCALAPPDATA "URN-Preview"
New-Item -ItemType Directory -Path $root -Force | Out-Null
python scripts/install-preview.py --archive "<preview.zip>" --root $root --sha256 "<ZIP SHA-256 from pack script>"
```

The packer only accepts a local-development manifest, verifies all files and rejects extra files, unsafe names, tampering and collisions. The installer verifies a separately supplied expected archive hash, rejects path traversal/symlinks, extracts to a new versioned directory, verifies the resulting files and refuses overwrites. Use a trusted dedicated installation root and trusted hash, not a hostile shared directory. No executable starts, and no registry, browser association or default-browser state changes. This is an installable local preview, not a signed installer or production distribution.

For a separately authorized and signed candidate, use the native signature verifier with an explicitly approved publisher certificate thumbprint:

```powershell
./scripts/verify-authenticode.ps1 -Files "<signed exe>","<signed installer>" -PublisherThumbprint "<40 hex characters>" -Output "<new signature evidence.json>"
```

Signing changes file hashes; rebuild the final signed artifact manifest and independently verify it. No signing certificate, timestamp authority configuration, signature, release upload, signed updater, installer UX or uninstall registry has been created. The pack/install synthetic Python tests ran in Linux, and source blob hashes were compared to the tested files. Native Windows packaging/installation and signature verification remain unexecuted.
