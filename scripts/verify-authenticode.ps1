# SPDX-License-Identifier: MPL-2.0
# Verify an explicitly selected, already signed candidate. Does not sign or publish.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string[]] $Files,
    [Parameter(Mandatory)][ValidatePattern('^[A-Fa-f0-9]{40}$')][string] $PublisherThumbprint,
    [Parameter(Mandatory)][string] $Output
)
$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath $Output) { throw 'Evidence path already exists.' }
$records = @()
$allValid = $true
foreach ($file in $Files) {
    $path = (Resolve-Path -LiteralPath $file).Path
    $item = Get-Item -LiteralPath $path
    if ($item.PSIsContainer -or $item.Extension -notin '.exe','.dll','.msi') {
        throw "Expected explicit PE or MSI file: $path"
    }
    $signature = Get-AuthenticodeSignature -LiteralPath $path
    $signer = $signature.SignerCertificate
    $timestamp = $signature.TimeStamperCertificate
    $valid = ($signature.Status -eq 'Valid') -and ($null -ne $signer) -and
             ($signer.Thumbprint -eq $PublisherThumbprint) -and ($null -ne $timestamp)
    $allValid = $allValid -and $valid
    $records += [ordered]@{
        file = $item.Name
        sha256 = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
        status = [string]$signature.Status
        signer_thumbprint = if ($signer) { $signer.Thumbprint } else { $null }
        timestamper_thumbprint = if ($timestamp) { $timestamp.Thumbprint } else { $null }
        approved_signer_and_timestamp = $valid
    }
}
$report = [ordered]@{
    scope = 'Signature evidence for explicitly selected files only; not release approval'
    all_selected_valid = $allValid
    records = $records
}
$stream = [IO.File]::Open($Output,[IO.FileMode]::CreateNew)
try {
    $writer = [IO.StreamWriter]::new($stream,[Text.UTF8Encoding]::new($false))
    try { $writer.WriteLine(($report | ConvertTo-Json -Depth 8)) } finally { $writer.Dispose() }
} finally { $stream.Dispose() }
if (!$allValid) { throw 'Selected files failed Authenticode/publisher/timestamp checks.' }
