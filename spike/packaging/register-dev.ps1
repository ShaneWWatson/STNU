# SPDX-License-Identifier: GPL-3.0-only
# Copyright (C) 2026 Shane Watson

<#
.SYNOPSIS
    Builds, signs and registers the STNU spike's sparse identity package for local testing.

.DESCRIPTION
    1. (optional) cargo build --release
    2. Writes placeholder logo PNGs next to the exe (the manifest's assets are
       resolved from the external location, not from the .msix)
    3. Creates (or reuses) a self-signed code-signing cert "CN=STNU Dev" in
       Cert:\CurrentUser\My and trusts its PUBLIC part in
       Cert:\CurrentUser\TrustedPeople and Cert:\LocalMachine\TrustedPeople
       (the machine store needs one UAC prompt; per-user trust alone was rejected)
    4. MakeAppx pack -> STNU.Spike.identity.msix, SignTool sign
    5. Removes any older registration, then
       Add-AppxPackage -Path <msix> -ExternalLocation <target\release>

    Undo everything with unregister-dev.ps1 (-RemoveCert also removes the cert).

.PARAMETER SkipBuild
    Do not run cargo build; use the existing target\release\stnu-spike.exe.

.NOTES
    Run from Windows PowerShell 5.1 or PowerShell 7. Requires the Windows SDK
    (makeappx.exe / signtool.exe).
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Reuse shared packaging helpers (Find-SdkTool, Write-Assets, Get-DevCert,
# Set-DevCertTrust, New-IdentityMsix, Invoke-Sign).
$SpikeRoot = Split-Path -Parent $PSScriptRoot           # ...\spike
$RepoRoot  = Split-Path -Parent $SpikeRoot              # repo root
. (Join-Path $RepoRoot 'packaging\common.ps1')

# The Appx module is only fully supported in Windows PowerShell 5.1.
if ($PSVersionTable.PSEdition -eq 'Core') {
    Import-Module Appx -UseWindowsPowerShell -WarningAction SilentlyContinue
}

$PackageName = 'ShadowHawkX.STNU.Spike'
$ExeDir      = Join-Path $SpikeRoot 'target\release'
$Exe         = Join-Path $ExeDir 'stnu-spike.exe'
$OutDir      = Join-Path $PSScriptRoot 'out'
$Msix        = Join-Path $OutDir 'STNU.Spike.identity.msix'
$CerPath     = Join-Path $OutDir 'STNU-Dev.cer'

# 1. Build ------------------------------------------------------------------
if (-not $SkipBuild) {
    Write-Host '==> cargo build --release' -ForegroundColor Cyan
    Push-Location $SpikeRoot
    try {
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    } finally { Pop-Location }
}
if (-not (Test-Path $Exe)) { throw "Missing $Exe. Build first (or drop -SkipBuild)." }

# 2. Assets beside the exe ---------------------------------------------------
Write-Host '==> Writing placeholder logos' -ForegroundColor Cyan
Write-Assets $ExeDir

# 3. Dev certificate --------------------------------------------------------
Write-Host '==> Dev signing certificate' -ForegroundColor Cyan
New-Item -ItemType Directory -Force $OutDir | Out-Null
$cert = Get-DevCert
Export-Certificate -Cert $cert -FilePath $CerPath | Out-Null
Set-DevCertTrust $CerPath $cert.Thumbprint

# 4. Pack + sign ------------------------------------------------------------
Write-Host '==> MakeAppx pack + SignTool sign' -ForegroundColor Cyan
New-IdentityMsix (Join-Path $PSScriptRoot 'AppxManifest.xml') $OutDir $Msix
Invoke-Sign -Path $Msix -Thumbprint $cert.Thumbprint

# 5. Register ---------------------------------------------------------------
Write-Host '==> Registering sparse package' -ForegroundColor Cyan
Get-AppxPackage -Name $PackageName | ForEach-Object {
    Write-Host "    removing old $($_.PackageFullName)"
    Remove-AppxPackage -Package $_.PackageFullName
}
Add-AppxPackage -Path $Msix -ExternalLocation $ExeDir
$pkg = Get-AppxPackage -Name $PackageName
if (-not $pkg) { throw 'Registration reported success but the package is not listed.' }

Write-Host ''
Write-Host "Registered $($pkg.PackageFullName)" -ForegroundColor Green
Write-Host "External location: $ExeDir"
Write-Host ''
Write-Host 'Next:'
Write-Host "  & '$Exe' info"
Write-Host "  & '$Exe' access"
