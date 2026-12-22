# SPDX-License-Identifier: GPL-3.0-only
# Copyright (C) 2026 Shane Watson

<#
.SYNOPSIS
    Loads the Rust + MSVC build environment into the current PowerShell session.

.DESCRIPTION
    Rust and the C++ Build Tools live on D: on this machine (D:\Rust and
    D:\VS\BuildTools). Rust normally finds MSVC through vswhere.exe, but this
    Build Tools instance is not listed by vswhere. So we import the variables
    that vcvars64.bat sets (PATH, LIB, INCLUDE, VCINSTALLDIR...), and Rust then
    finds link.exe that way.

.EXAMPLE
    . .\dev-env.ps1           # note the leading dot: "dot-source" into this session
    Push-Location spike; cargo build --release; Pop-Location
#>
[CmdletBinding()]
param(
    [string]$VcVars = 'D:\VS\BuildTools\VC\Auxiliary\Build\vcvars64.bat',
    [string]$RustRoot = 'D:\Rust'
)

# Note: this script is dot-sourced, so it deliberately does NOT set
# $ErrorActionPreference (that would leak into the caller's session and make
# native tools' stderr output fatal). Failures are raised explicitly with throw.

if (-not (Test-Path $VcVars)) { throw "vcvars64.bat not found at $VcVars" }

$env:RUSTUP_HOME = Join-Path $RustRoot 'rustup'
$env:CARGO_HOME  = Join-Path $RustRoot 'cargo'

# Run vcvars in cmd, dump the resulting environment, and copy it into this session.
$lines = & cmd.exe /d /s /c "`"$VcVars`" >nul 2>&1 && set"
if ($LASTEXITCODE -ne 0) { throw "vcvars64.bat failed ($LASTEXITCODE)" }
foreach ($line in $lines) {
    $i = $line.IndexOf('=')
    if ($i -gt 0) { Set-Item -Path ("Env:" + $line.Substring(0, $i)) -Value $line.Substring($i + 1) }
}

$cargoBin = Join-Path $env:CARGO_HOME 'bin'
if (($env:Path -split ';') -notcontains $cargoBin) { $env:Path = "$cargoBin;$env:Path" }

Write-Host "Rust + MSVC environment loaded (VCToolsVersion=$env:VCToolsVersion)." -ForegroundColor Green
