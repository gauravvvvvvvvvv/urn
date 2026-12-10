# SPDX-License-Identifier: MPL-2.0
#Requires -Version 7.0
[CmdletBinding()]
param(
    [string] $Url = 'about:blank'
)

$ErrorActionPreference = 'Stop'
$preview = Join-Path $PSScriptRoot '../target/preview'
$staged = Get-ChildItem -LiteralPath $preview -Directory |
    Where-Object { $_.Name -match '^\d{8}-\d{6}-\d{6}$' -and
        (Test-Path -LiteralPath (Join-Path $_.FullName 'manifest.json') -PathType Leaf) } |
    Sort-Object Name -Descending |
    Select-Object -First 1
if (!$staged) {
    throw 'No staged preview found. Run python scripts/build-preview.py --test first.'
}

$manifest = Get-Content -Raw -LiteralPath (Join-Path $staged.FullName 'manifest.json') |
    ConvertFrom-Json -AsHashtable
$hashes = $manifest['sha256']
if ($hashes -isnot [System.Collections.IDictionary]) {
    throw 'The preview manifest has no checksum inventory.'
}
foreach ($required in 'urn-browser.exe', 'libEGL.dll', 'libGLESv2.dll') {
    if (!$hashes.Contains($required)) { throw "Missing preview checksum for $required." }
}
foreach ($item in $hashes.GetEnumerator()) {
    if ($item.Key -notmatch '^[A-Za-z0-9][A-Za-z0-9._-]*$' -or $item.Value -notmatch '^[0-9a-f]{64}$') {
        throw "Invalid preview checksum entry for $($item.Key)."
    }
    $file = Join-Path $staged.FullName $item.Key
    if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ine $item.Value) {
        throw "Preview checksum mismatch for $($item.Key)."
    }
}

$uri = [Uri]::new($Url, [UriKind]::Absolute)
if ($uri.AbsoluteUri -ne 'about:blank' -and
    (!$uri.IsLoopback -or $uri.Scheme -notin 'http', 'https' -or $uri.UserInfo)) {
    throw 'Use about:blank or a controlled loopback HTTP or HTTPS fixture.'
}
$start = [Diagnostics.ProcessStartInfo]::new((Join-Path $staged.FullName 'urn-browser.exe'))
$start.WorkingDirectory = $staged.FullName
$start.ArgumentList.Add($uri.AbsoluteUri)
foreach ($setting in 'URN_SESSION_FILE', 'URN_LIBRARY_FILE', 'URN_SITE_PROFILE_DIR', 'URN_DOCUMENT_INSPECTOR') {
    [void] $start.Environment.Remove($setting)
}
$process = [Diagnostics.Process]::Start($start)
try {
    if ($process.WaitForExit(500)) {
        throw "URN exited during launch with code $($process.ExitCode)."
    }
    Write-Output "Started URN (PID $($process.Id)) from $($staged.FullName)"
} finally {
    $process.Dispose()
}
