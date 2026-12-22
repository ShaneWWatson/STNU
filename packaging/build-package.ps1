# SPDX-License-Identifier: GPL-3.0-only
# Copyright (C) 2026 Shane Watson

<#
.SYNOPSIS
    Builds the single-file release: dist\STNU-Setup-<version>.exe (signed).

.DESCRIPTION
    End users just double-click the result: it installs itself (no PowerShell,
    no admin rights except one optional UAC prompt to trust a self-signed
    certificate). See src\installer.rs for what the exe does.

    This script (for the developer only):
      1. Picks the signing certificate (its Subject must equal the Publisher).
      2. Makes a release copy of AppxManifest.xml without the STNUCli console
         app (the setup ships only stnu.exe).
      3. Packs and signs that as STNU.identity.msix.
      4. Exports the certificate's public part as STNU.cer, only when it is the
         self-signed dev cert (so the installer can offer to trust it).
      5. Builds and signs stnu.exe (the tray app).
      6. Builds stnu-setup.exe with STNU_PAYLOAD_DIR pointing at the signed
         stnu.exe, the msix and the cer; build.rs embeds them.
      7. Copies it to dist\STNU-Setup-<version>.exe, signs it, prints SHA-256.

    Builds go to target\dist, so the normal target\release (used by
    register-dev.ps1) stays a plain dev build.

    Signing certificate (pick one; default = the self-signed dev cert):
      -CertThumbprint <sha1>   a code-signing cert in Cert:\CurrentUser\My
      -PfxPath <file> [-PfxPassword <SecureString>]

    The certificate's Subject must equal the Publisher in AppxManifest.xml,
    app.manifest and cli.manifest (currently "CN=STNU Dev"). To ship with a real
    certificate, change Publisher in all three files and rebuild.

.PARAMETER TimestampUrl
    Optional RFC 3161 timestamp server (keeps signatures valid after the cert
    expires). Contacting it sends the file hash to that server; off by default.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File packaging\build-package.ps1
#>
[CmdletBinding()]
param(
    [string]$CertThumbprint,
    [string]$PfxPath,
    [SecureString]$PfxPassword,
    [string]$TimestampUrl
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')

$RepoRoot = Split-Path -Parent $PSScriptRoot
$Version  = (Select-String -Path (Join-Path $RepoRoot 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$DistRoot = Join-Path $RepoRoot 'dist'
$Work     = Join-Path $DistRoot 'work'
$Payload  = Join-Path $Work 'payload'
$Setup    = Join-Path $DistRoot "STNU-Setup-$Version.exe"
$Manifest = Join-Path $PSScriptRoot 'AppxManifest.xml'
$TargetDir = Join-Path $RepoRoot 'target\dist'

$appxDoc = [xml](Get-Content $Manifest -Raw)
$Publisher = $appxDoc.Package.Identity.Publisher
$ExpectedVersion = "$Version.0"
if ($appxDoc.Package.Identity.Version -ne $ExpectedVersion) {
    throw "AppxManifest.xml Identity Version '$($appxDoc.Package.Identity.Version)' does not match Cargo.toml version '$ExpectedVersion'."
}
foreach ($m in 'app.manifest', 'cli.manifest', 'setup.manifest') {
    $mPath = Join-Path $RepoRoot $m
    $mDoc = [xml](Get-Content $mPath -Raw)
    if ($mDoc.assembly.assemblyIdentity.version -ne $ExpectedVersion) {
        throw "$m assemblyIdentity version '$($mDoc.assembly.assemblyIdentity.version)' does not match Cargo.toml version '$ExpectedVersion'."
    }
    if ($m -ne 'setup.manifest' -and $mDoc.assembly.msix.publisher -ne $Publisher) {
        throw "$m msix publisher '$($mDoc.assembly.msix.publisher)' does not match AppxManifest.xml Publisher '$Publisher'."
    }
}

# 1. Certificate ----------------------------------------------------------------
Write-Host '==> Signing certificate' -ForegroundColor Cyan
$signArgs = @{}
$devCert = $null
if ($PfxPath) {
    $pfx = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2
    $bstr = [IntPtr]::Zero
    try {
        $plain = if ($PfxPassword) {
            $bstr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($PfxPassword)
            [Runtime.InteropServices.Marshal]::PtrToStringBSTR($bstr)
        } else { $null }
        $pfx.Import((Resolve-Path $PfxPath).Path, $plain, 'DefaultKeySet')
        $subject = $pfx.Subject
    } finally {
        if ($bstr -ne [IntPtr]::Zero) {
            [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr)
        }
        $pfx.Dispose()
    }
    $signArgs = @{ PfxPath = (Resolve-Path $PfxPath).Path; PfxPassword = $PfxPassword }
} elseif ($CertThumbprint) {
    $c = Get-ChildItem Cert:\CurrentUser\My | Where-Object Thumbprint -eq $CertThumbprint
    if (-not $c) { throw "No certificate $CertThumbprint in Cert:\CurrentUser\My." }
    $subject = $c.Subject
    $signArgs = @{ Thumbprint = $CertThumbprint }
} else {
    $devCert = Get-DevCert
    $subject = $devCert.Subject
    $signArgs = @{ Thumbprint = $devCert.Thumbprint }
}
if ($subject -ne $Publisher) {
    throw "Certificate subject '$subject' does not match Publisher '$Publisher' in AppxManifest.xml / app.manifest / cli.manifest."
}
if ($TimestampUrl) { $signArgs.TimestampUrl = $TimestampUrl }
Write-Host "    $subject"

# 2-4. Identity package (+ dev cert) ---------------------------------------------
Write-Host '==> Identity package' -ForegroundColor Cyan
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
New-Item -ItemType Directory -Force $Payload | Out-Null

[xml]$doc = Get-Content $Manifest -Raw
$ns = New-Object System.Xml.XmlNamespaceManager $doc.NameTable
$ns.AddNamespace('m', 'http://schemas.microsoft.com/appx/manifest/foundation/windows10')
$cli = $doc.SelectSingleNode("//m:Application[@Id='STNUCli']", $ns)
if ($cli) { [void]$cli.ParentNode.RemoveChild($cli) }
$releaseManifest = Join-Path $Work 'AppxManifest.xml'
$doc.Save($releaseManifest)

$msix = Join-Path $Payload 'STNU.identity.msix'
New-IdentityMsix $releaseManifest $Work $msix
Invoke-Sign -Path $msix @signArgs
if ($devCert) {
    Export-Certificate -Cert $devCert -FilePath (Join-Path $Payload 'STNU.cer') -Type CERT | Out-Null
    Write-Host '    embedding the dev certificate (the installer offers to trust it)'
}

# 5. The tray app ------------------------------------------------------------------
Write-Host '==> cargo build --release --bin stnu' -ForegroundColor Cyan
Push-Location $RepoRoot
try {
    Remove-Item Env:\STNU_PAYLOAD_DIR -ErrorAction SilentlyContinue
    cargo build --release --bin stnu --target-dir $TargetDir
    if ($LASTEXITCODE -ne 0) { throw "cargo build (stnu) failed ($LASTEXITCODE)" }
} finally { Pop-Location }
$stnuExe = Join-Path $Payload 'stnu.exe'
Copy-Item (Join-Path $TargetDir 'release\stnu.exe') $stnuExe
Invoke-Sign -Path $stnuExe @signArgs

# 6. The setup, carrying the payload ----------------------------------------------------
Write-Host '==> cargo build --release --bin stnu-setup (with payload)' -ForegroundColor Cyan
Push-Location $RepoRoot
$env:STNU_PAYLOAD_DIR = $Payload
try {
    cargo build --release --bin stnu-setup --target-dir $TargetDir
    if ($LASTEXITCODE -ne 0) { throw "cargo build (stnu-setup) failed ($LASTEXITCODE)" }
} finally {
    Remove-Item Env:\STNU_PAYLOAD_DIR -ErrorAction SilentlyContinue
    Pop-Location
}

# 7. Setup exe ----------------------------------------------------------------------
Write-Host "==> $Setup" -ForegroundColor Cyan
Get-ChildItem $DistRoot -Filter 'STNU-*' -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force
Copy-Item (Join-Path $TargetDir 'release\stnu-setup.exe') $Setup
Invoke-Sign -Path $Setup @signArgs
Remove-Item -Recurse -Force $Work

Write-Host ''
Write-Host "Setup: $Setup ($([math]::Round((Get-Item $Setup).Length / 1KB)) KB)" -ForegroundColor Green
'{0}  {1}' -f (Get-FileHash $Setup -Algorithm SHA256).Hash.ToLower(), (Split-Path $Setup -Leaf)
