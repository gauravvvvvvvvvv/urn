# Experimental browser site profile and zoom

This branch extends the native browser library integration. It requires the engine [profile-zoom branch](https://github.com/gauravvvvvvvvvv/urn-engine/tree/engineering/profile-zoom), including the guarded servo-storage override and all previously applied local IPC patches. The build helper checks that the required engine commit is in the sibling engine checkout's ancestry; a cherry-picked commit with different identity will not satisfy that check. Prefer a reviewed integration merge on a locally preserved working branch.

Follow [engine profile acceptance](https://github.com/gauravvvvvvvvvv/urn-engine/blob/engineering/profile-zoom/docs/phase-3/persistent-profile-zoom.md) before building this browser. Then:

```powershell
. ../urn-engine/scripts/enter-windows-dev.ps1
$env:CARGO_BUILD_JOBS = "1"
python scripts/build-preview.py --test
```

If the browser lockfile predates the new branch, inspect the existing graph and explicitly use --refresh-lock if required. The root Cargo patch now includes servo-storage. Use an existing trusted empty directory for site data:

```powershell
$dir = Join-Path $env:LOCALAPPDATA ("URN-Site-Experiment-" + [Guid]::NewGuid().ToString())
New-Item -ItemType Directory -Path $dir | Out-Null
$env:URN_SITE_PROFILE_DIR = $dir
$env:URN_EXPERIMENTAL_MULTIPROCESS = "1"
# Launch the newly staged preview with trusted loopback content only.
```

Ctrl+= / Ctrl+Plus zooms in, Ctrl+Minus zooms out, Ctrl+0 resets. Zoom is stored per open tab and applied to replacement views; it is not persisted between sessions. Actual layout-pixel verification is in the engine profile_persistence harness. Physical keyboard and browser UI checks remain pending.

Site profiles may contain plaintext cookies, HTTP authentication cache and SQLite files. IndexedDB persistence, private windows, complete site-data clearing and actual renderer confinement are not established. No real account login or untrusted website use. Remove URN_SITE_PROFILE_DIR to use the temporary-storage baseline. The native control verification script removes this environment variable to avoid reading any user's site data.
