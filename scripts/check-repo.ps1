# SPDX-License-Identifier: GPL-3.0-only
# Copyright (C) 2026 Shane Watson

<#
.SYNOPSIS
    Runs repository hygiene checks (SPDX headers, manifest alignment, and personal-path guard).
#>
[CmdletBinding()]
param(
    [string]$RepoRoot
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if (-not $RepoRoot) {
    $RepoRoot = Split-Path -Parent $PSScriptRoot
}
$RepoRoot = (Resolve-Path -LiteralPath $RepoRoot).ProviderPath

$errors = [System.Collections.Generic.List[string]]::new()

# 1. SPDX license header check -----------------------------------------------
$sourceFiles = @(git -C $RepoRoot ls-files '*.rs' '*.ps1')
if ($LASTEXITCODE -ne 0) { throw "git ls-files '*.rs' '*.ps1' failed ($LASTEXITCODE)" }
foreach ($rel in $sourceFiles) {
    if (-not $rel) { continue }
    $full = Join-Path $RepoRoot $rel
    if (-not (Test-Path -LiteralPath $full)) { continue }
    $head = @(Get-Content -LiteralPath $full -TotalCount 2)
    $hasSpdx = $false
    foreach ($line in $head) {
        if ($line -match 'SPDX-License-Identifier:\s*GPL-3\.0-only') {
            $hasSpdx = $true
            break
        }
    }
    if (-not $hasSpdx) {
        $errors.Add("Missing 'SPDX-License-Identifier: GPL-3.0-only' in first 2 lines: $rel")
    }
}

# 2. Manifest version and publisher alignment --------------------------------
$cargoToml = Join-Path $RepoRoot 'Cargo.toml'
if (-not (Test-Path -LiteralPath $cargoToml)) {
    $errors.Add("Missing Cargo.toml at $cargoToml")
} else {
    $verMatch = Select-String -LiteralPath $cargoToml -Pattern '^\s*version\s*=\s*"([^"]+)"' | Select-Object -First 1
    if (-not $verMatch) {
        $errors.Add('Could not parse package version from Cargo.toml')
    } else {
        $expectedVersion = "$($verMatch.Matches[0].Groups[1].Value).0"
        $appxPath = Join-Path $RepoRoot 'packaging\AppxManifest.xml'
        if (-not (Test-Path -LiteralPath $appxPath)) {
            $errors.Add('Missing packaging/AppxManifest.xml')
        } else {
            [xml]$appxDoc = Get-Content -LiteralPath $appxPath -Raw
            $appxVer = $appxDoc.Package.Identity.Version
            $publisher = $appxDoc.Package.Identity.Publisher
            if ($appxVer -ne $expectedVersion) {
                $errors.Add("packaging/AppxManifest.xml Identity Version '$appxVer' != '$expectedVersion'")
            }
            foreach ($m in 'app.manifest', 'cli.manifest', 'setup.manifest') {
                $mPath = Join-Path $RepoRoot $m
                if (-not (Test-Path -LiteralPath $mPath)) {
                    $errors.Add("Missing $m")
                    continue
                }
                [xml]$mDoc = Get-Content -LiteralPath $mPath -Raw
                $mVer = $mDoc.assembly.assemblyIdentity.version
                if ($mVer -ne $expectedVersion) {
                    $errors.Add("$m assemblyIdentity version '$mVer' != '$expectedVersion'")
                }
                if ($m -ne 'setup.manifest') {
                    $mPub = $mDoc.assembly.msix.publisher
                    if ($mPub -ne $publisher) {
                        $errors.Add("$m msix publisher '$mPub' != AppxManifest.xml Publisher '$publisher'")
                    }
                }
            }
        }
    }
}

# 3. Personal-machine path guard ---------------------------------------------
$binaryExts = @('.png', '.ico', '.exe', '.msix', '.cer')
$trackedFiles = @(git -C $RepoRoot ls-files)
if ($LASTEXITCODE -ne 0) { throw "git ls-files failed ($LASTEXITCODE)" }

$dDrivePattern = '(?i)\bD:[\\/](?:STNU|ClaudeCode|VS[\\/]BuildTools|Rust)(?![A-Za-z0-9])'
$usersStrictPattern = '(?i)\bC:[\\/]Users[\\/](?!(?:Public[\\/]|Default[\\/]|<))'
$usersInstallerPattern = '(?i)\bC:[\\/]Users[\\/](?!(?:A B[\\/]|A%20B[\\/]|x[\\/]|Public[\\/]|Default[\\/]|<))'

foreach ($rel in $trackedFiles) {
    if (-not $rel) { continue }
    $normRel = $rel -replace '\\', '/'
    if ($normRel -eq 'scripts/check-repo.ps1') { continue }
    $ext = [System.IO.Path]::GetExtension($rel).ToLowerInvariant()
    if ($binaryExts -contains $ext) { continue }
    $full = Join-Path $RepoRoot $rel
    if (-not (Test-Path -LiteralPath $full)) { continue }
    $uPattern = if ($normRel -eq 'src/installer.rs') { $usersInstallerPattern } else { $usersStrictPattern }
    $lineNum = 0
    foreach ($line in [System.IO.File]::ReadLines($full)) {
        $lineNum++
        if ($line -match $dDrivePattern -or $line -match $uPattern) {
            $errors.Add("Personal-machine path detected at ${normRel}:${lineNum}")
        }
    }
}

if ($errors.Count -gt 0) {
    foreach ($err in $errors) {
        Write-Error -Message $err -ErrorAction Continue
    }
    Write-Host "Repo hygiene check failed with $($errors.Count) error(s)." -ForegroundColor Red
    exit 1
}

Write-Host "Repo hygiene checks passed ($($sourceFiles.Count) source files, 4 manifests, $($trackedFiles.Count) tracked files)." -ForegroundColor Green
exit 0
