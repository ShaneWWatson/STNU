# SPDX-License-Identifier: GPL-3.0-only
# Copyright (C) 2026 Shane Watson

<#
.SYNOPSIS
    Builds, signs and registers STNU's sparse identity package for local testing.

.DESCRIPTION
    1. (optional) cargo build --release  -> target\release\stnu.exe + stnu-cli.exe
    2. Writes placeholder logo PNGs next to the exes (the manifest's assets are
       resolved from the external location, not from the .msix)
    3. Creates (or reuses) a self-signed code-signing cert "CN=STNU Dev" in
       Cert:\CurrentUser\My and trusts its PUBLIC part in
       Cert:\CurrentUser\TrustedPeople and Cert:\LocalMachine\TrustedPeople
       (the machine store needs one UAC prompt, only the first time)
    4. MakeAppx pack -> out\STNU.identity.msix, SignTool sign
    5. Stops a running stnu.exe, removes any older registration, then
       Add-AppxPackage -Path <msix> -ExternalLocation <target\release>

    Undo everything with unregister-dev.ps1 (-RemoveCert also removes the cert).
    To make a distributable, signed package instead, use build-package.ps1.

.PARAMETER SkipBuild
    Do not run cargo build; use the existing target\release executables.

.NOTES
    Run from Windows PowerShell 5.1 or PowerShell 7. Requires the Windows SDK
    (makeappx.exe / signtool.exe).
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')

# The Appx module is only fully supported in Windows PowerShell 5.1.
if ($PSVersionTable.PSEdition -eq 'Core') {
    Import-Module Appx -UseWindowsPowerShell -WarningAction SilentlyContinue
}

$RepoRoot = Split-Path -Parent $PSScriptRoot           # D:\STNU
$ExeDir   = Join-Path $RepoRoot 'target\release'
$OutDir   = Join-Path $PSScriptRoot 'out'
$Msix     = Join-Path $OutDir 'STNU.identity.msix'
$CerPath  = Join-Path $OutDir 'STNU-Dev.cer'

# 1. Build ------------------------------------------------------------------
if (-not $SkipBuild) {
    Write-Host '==> cargo build --release' -ForegroundColor Cyan
    Push-Location $RepoRoot
    try {
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    } finally { Pop-Location }
}
foreach ($exe in 'stnu.exe', 'stnu-cli.exe') {
    if (-not (Test-Path (Join-Path $ExeDir $exe))) { throw "Missing $ExeDir\$exe. Build first (or drop -SkipBuild)." }
}

# 2. Assets -------------------------------------------------------------------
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
$InstalledDir = if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'Programs\STNU' } else { $null }
Get-Process stnu, stnu-cli -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and (($_.Path -like "$ExeDir*") -or ($InstalledDir -and ($_.Path -like "$InstalledDir*"))) } |
    ForEach-Object {
        Write-Host "    stopping running $($_.ProcessName).exe (pid $($_.Id))"
        $_ | Stop-Process -Force
    }
Get-AppxPackage -Name $script:PackageName | ForEach-Object {
    Write-Host "    removing old $($_.PackageFullName)"
    Remove-AppxPackage -Package $_.PackageFullName
}
Add-AppxPackage -Path $Msix -ExternalLocation $ExeDir
$pkg = Get-AppxPackage -Name $script:PackageName
if (-not $pkg) { throw 'Registration reported success but the package is not listed.' }

Write-Host ''
Write-Host "Registered $($pkg.PackageFullName)" -ForegroundColor Green
Write-Host "External location: $ExeDir"
Write-Host ''
Write-Host 'Next:'
Write-Host "  & '$ExeDir\stnu.exe'              # the tray app"
Write-Host "  & '$ExeDir\stnu-cli.exe' access   # console tools"
