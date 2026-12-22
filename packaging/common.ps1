# SPDX-License-Identifier: GPL-3.0-only
# Copyright (C) 2026 Shane Watson

<#
.SYNOPSIS
    Shared helpers for STNU's packaging scripts (dot-source this file).

.DESCRIPTION
    Find-SdkTool          locate makeappx.exe / signtool.exe in the Windows SDK
    Write-PlaceholderPng  draw the simple logo PNGs the package manifest references
    Write-Assets          write all logos into <dir>\Assets (missing ones only)
    Get-DevCert           create or reuse the self-signed "CN=STNU Dev" cert
    Set-DevCertTrust      trust that cert's public part (needs one UAC prompt)
    New-IdentityMsix      MakeAppx-pack AppxManifest.xml into an identity .msix
    Invoke-Sign           SignTool-sign a file (package or exe)
#>

Set-StrictMode -Version Latest

$script:PackageName = 'ShadowHawkX.STNU'
$script:DevSubject  = 'CN=STNU Dev'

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

function Write-Assets([string]$Dir) {
    $assets = Join-Path $Dir 'Assets'
    New-Item -ItemType Directory -Force $assets | Out-Null
    @{ 'StoreLogo.png' = 50; 'Square150x150Logo.png' = 150; 'Square44x44Logo.png' = 44 }.GetEnumerator() | ForEach-Object {
        $p = Join-Path $assets $_.Key
        if (-not (Test-Path $p)) { Write-PlaceholderPng $p $_.Value }
    }
}

function Get-DevCert {
    $cert = Get-ChildItem Cert:\CurrentUser\My |
        Where-Object { $_.Subject -eq $script:DevSubject -and $_.NotAfter -gt (Get-Date).AddDays(1) -and $_.HasPrivateKey } |
        Sort-Object NotAfter -Descending | Select-Object -First 1
    if (-not $cert) {
        $cert = New-SelfSignedCertificate -Type Custom -Subject $script:DevSubject `
            -KeyUsage DigitalSignature -FriendlyName 'STNU dev package signing' `
            -CertStoreLocation 'Cert:\CurrentUser\My' `
            -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}') `
            -NotAfter (Get-Date).AddYears(1)
        Write-Host "    created dev cert $($cert.Thumbprint)"
    } else {
        Write-Host "    reusing dev cert $($cert.Thumbprint)"
    }
    return $cert
}

function Set-DevCertTrust([string]$CerPath, [string]$Thumbprint) {
    if (-not (Get-ChildItem Cert:\CurrentUser\TrustedPeople | Where-Object Thumbprint -eq $Thumbprint)) {
        Import-Certificate -FilePath $CerPath -CertStoreLocation Cert:\CurrentUser\TrustedPeople | Out-Null
        Write-Host '    trusted public cert in CurrentUser\TrustedPeople'
    }
    # Despite the docs, Add-AppxPackage on build 28000 rejected a cert trusted only
    # per-user (0x800B0109). LocalMachine\TrustedPeople needs elevation (UAC prompt).
    if (-not (Get-ChildItem Cert:\LocalMachine\TrustedPeople | Where-Object Thumbprint -eq $Thumbprint)) {
        Write-Host '    trusting public cert in LocalMachine\TrustedPeople (UAC prompt)...' -ForegroundColor Yellow
        $escaped = $CerPath.Replace("'", "''")
        $cmd = "Import-Certificate -FilePath '$escaped' -CertStoreLocation Cert:\LocalMachine\TrustedPeople | Out-Null"
        $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($cmd))
        $p = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -ArgumentList @(
            '-NoProfile', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', $encoded)
        if ($p.ExitCode -ne 0) { throw "Elevated certificate import failed ($($p.ExitCode))." }
    }
}

function New-IdentityMsix([string]$ManifestPath, [string]$WorkDir, [string]$MsixPath) {
    $stage = Join-Path $WorkDir 'stage'
    if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
    New-Item -ItemType Directory -Force $stage | Out-Null
    Copy-Item $ManifestPath (Join-Path $stage 'AppxManifest.xml')
    $makeappx = Find-SdkTool 'makeappx.exe'
    & $makeappx pack /o /d $stage /nv /p $MsixPath | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "makeappx failed ($LASTEXITCODE)" }
}

<#
    Signs $Path. Pass either -Thumbprint (cert in CurrentUser\My) or -PfxPath
    (+ -PfxPassword). -TimestampUrl is optional: a timestamp keeps signatures
    valid after the certificate expires, but contacts that server.
#>
function Invoke-Sign {
    param(
        [Parameter(Mandatory)] [string]$Path,
        [string]$Thumbprint,
        [string]$PfxPath,
        [SecureString]$PfxPassword,
        [string]$TimestampUrl
    )
    $signtool = Find-SdkTool 'signtool.exe'
    $signArgs = @('sign', '/fd', 'SHA256')
    $bstr = [IntPtr]::Zero
    try {
        if ($PfxPath) {
            $signArgs += @('/f', $PfxPath)
            if ($PfxPassword) {
                $bstr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($PfxPassword)
                $plain = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($bstr)
                $signArgs += @('/p', $plain)
            }
        } else {
            $signArgs += @('/sha1', $Thumbprint, '/s', 'My')
        }
        if ($TimestampUrl) { $signArgs += @('/tr', $TimestampUrl, '/td', 'SHA256') }
        & $signtool @signArgs $Path | Out-Host
        if ($LASTEXITCODE -ne 0) { throw "signtool failed on $Path ($LASTEXITCODE)" }
    } finally {
        if ($bstr -ne [IntPtr]::Zero) {
            [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr)
        }
    }
}
