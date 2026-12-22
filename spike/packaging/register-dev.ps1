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

# The Appx module is only fully supported in Windows PowerShell 5.1.
if ($PSVersionTable.PSEdition -eq 'Core') {
    Import-Module Appx -UseWindowsPowerShell -WarningAction SilentlyContinue
}

$PackageName = 'ShadowHawkX.STNU.Spike'
$Subject     = 'CN=STNU Dev'
$SpikeRoot   = Split-Path -Parent $PSScriptRoot           # ...\spike
$ExeDir      = Join-Path $SpikeRoot 'target\release'
$Exe         = Join-Path $ExeDir 'stnu-spike.exe'
$OutDir      = Join-Path $PSScriptRoot 'out'
$StageDir    = Join-Path $OutDir 'stage'
$Msix        = Join-Path $OutDir 'STNU.Spike.identity.msix'
$CerPath     = Join-Path $OutDir 'STNU-Dev.cer'

function Find-SdkTool([string]$Name) {
    $root = "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
    $hit = Get-ChildItem $root -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match '^10\.' } |
        Sort-Object { [version]$_.Name } -Descending |
        ForEach-Object { Join-Path $_.FullName "x64\$Name" } |
        Where-Object { Test-Path $_ } |
        Select-Object -First 1
    if (-not $hit) { throw "$Name not found under $root. Install the Windows 10/11 SDK." }
    return $hit
}

function Write-PlaceholderPng([string]$Path, [int]$Size) {
    Add-Type -AssemblyName System.Drawing
    $bmp = New-Object System.Drawing.Bitmap $Size, $Size
    try {
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        try {
            $g.Clear([System.Drawing.Color]::FromArgb(255, 40, 44, 52))
            $font = New-Object System.Drawing.Font 'Segoe UI', ([float]([math]::Max(6, $Size / 5))), ([System.Drawing.FontStyle]::Bold)
            $fmt = New-Object System.Drawing.StringFormat
            try {
                $fmt.Alignment = 'Center'; $fmt.LineAlignment = 'Center'
                $rect = New-Object System.Drawing.RectangleF 0, 0, $Size, $Size
                $g.DrawString('STNU', $font, [System.Drawing.Brushes]::White, $rect, $fmt)
            } finally {
                $fmt.Dispose()
                $font.Dispose()
            }
        } finally { $g.Dispose() }
        $bmp.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
    } finally { $bmp.Dispose() }
}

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
$assets = Join-Path $ExeDir 'Assets'
New-Item -ItemType Directory -Force $assets | Out-Null
@{ 'StoreLogo.png' = 50; 'Square150x150Logo.png' = 150; 'Square44x44Logo.png' = 44 }.GetEnumerator() | ForEach-Object {
    $p = Join-Path $assets $_.Key
    if (-not (Test-Path $p)) { Write-PlaceholderPng $p $_.Value }
}

# 3. Dev certificate --------------------------------------------------------
Write-Host '==> Dev signing certificate' -ForegroundColor Cyan
New-Item -ItemType Directory -Force $OutDir | Out-Null
$cert = Get-ChildItem Cert:\CurrentUser\My |
    Where-Object { $_.Subject -eq $Subject -and $_.NotAfter -gt (Get-Date).AddDays(1) -and $_.HasPrivateKey } |
    Sort-Object NotAfter -Descending | Select-Object -First 1
if (-not $cert) {
    $cert = New-SelfSignedCertificate -Type Custom -Subject $Subject `
        -KeyUsage DigitalSignature -FriendlyName 'STNU dev package signing' `
        -CertStoreLocation 'Cert:\CurrentUser\My' `
        -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}') `
        -NotAfter (Get-Date).AddYears(1)
    Write-Host "    created $($cert.Thumbprint)"
} else {
    Write-Host "    reusing $($cert.Thumbprint)"
}
Export-Certificate -Cert $cert -FilePath $CerPath | Out-Null
if (-not (Get-ChildItem Cert:\CurrentUser\TrustedPeople | Where-Object Thumbprint -eq $cert.Thumbprint)) {
    Import-Certificate -FilePath $CerPath -CertStoreLocation Cert:\CurrentUser\TrustedPeople | Out-Null
    Write-Host '    trusted public cert in CurrentUser\TrustedPeople'
}
# Despite the docs, Add-AppxPackage on build 28000 rejected a cert trusted only
# per-user (0x800B0109). Trust in LocalMachine\TrustedPeople is required; that
# needs elevation, so we launch one elevated Import-Certificate (UAC prompt).
if (-not (Get-ChildItem Cert:\LocalMachine\TrustedPeople | Where-Object Thumbprint -eq $cert.Thumbprint)) {
    Write-Host '    trusting public cert in LocalMachine\TrustedPeople (UAC prompt)...' -ForegroundColor Yellow
    $escaped = $CerPath.Replace("'", "''")
    $cmd = "Import-Certificate -FilePath '$escaped' -CertStoreLocation Cert:\LocalMachine\TrustedPeople | Out-Null"
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($cmd))
    $p = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -ArgumentList @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', $encoded)
    if ($p.ExitCode -ne 0) { throw "Elevated certificate import failed ($($p.ExitCode))." }
}

# 4. Pack + sign ------------------------------------------------------------
Write-Host '==> MakeAppx pack' -ForegroundColor Cyan
if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
New-Item -ItemType Directory -Force $StageDir | Out-Null
Copy-Item (Join-Path $PSScriptRoot 'AppxManifest.xml') $StageDir
$makeappx = Find-SdkTool 'makeappx.exe'
& $makeappx pack /o /d $StageDir /nv /p $Msix
if ($LASTEXITCODE -ne 0) { throw "makeappx failed ($LASTEXITCODE)" }

Write-Host '==> SignTool sign' -ForegroundColor Cyan
$signtool = Find-SdkTool 'signtool.exe'
& $signtool sign /fd SHA256 /sha1 $cert.Thumbprint /s My $Msix
if ($LASTEXITCODE -ne 0) { throw "signtool failed ($LASTEXITCODE)" }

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
