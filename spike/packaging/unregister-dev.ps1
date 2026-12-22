# SPDX-License-Identifier: GPL-3.0-only
# Copyright (C) 2026 Shane Watson

<#
.SYNOPSIS
    Removes the STNU spike's sparse identity package (and optionally its dev cert).

.PARAMETER RemoveCert
    Also delete the "CN=STNU Dev" certificate from CurrentUser\My,
    CurrentUser\TrustedPeople and LocalMachine\TrustedPeople (the machine store
    requires one UAC prompt).
#>
[CmdletBinding()]
param(
    [switch]$RemoveCert
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ($PSVersionTable.PSEdition -eq 'Core') {
    Import-Module Appx -UseWindowsPowerShell -WarningAction SilentlyContinue
}

$PackageName = 'ShadowHawkX.STNU.Spike'
$Subject     = 'CN=STNU Dev'

$pkgs = @(Get-AppxPackage -Name $PackageName)
if ($pkgs.Count -eq 0) {
    Write-Host "No $PackageName package registered."
} else {
    foreach ($p in $pkgs) {
        Remove-AppxPackage -Package $p.PackageFullName
        Write-Host "Removed $($p.PackageFullName)"
    }
}

if ($RemoveCert) {
    foreach ($store in 'Cert:\CurrentUser\My', 'Cert:\CurrentUser\TrustedPeople') {
        Get-ChildItem $store | Where-Object Subject -eq $Subject | ForEach-Object {
            Remove-Item -Path (Join-Path $store $_.Thumbprint)
            Write-Host "Removed cert $($_.Thumbprint) from $store"
        }
    }
    # The machine-wide trust entry needs elevation to remove (one UAC prompt).
    $machine = @(Get-ChildItem Cert:\LocalMachine\TrustedPeople | Where-Object Subject -eq $Subject)
    if ($machine.Count -gt 0) {
        Write-Host 'Removing cert from LocalMachine\TrustedPeople (UAC prompt)...' -ForegroundColor Yellow
        $cmd = "Get-ChildItem Cert:\LocalMachine\TrustedPeople | Where-Object Subject -eq '$Subject' | Remove-Item"
        $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($cmd))
        $p = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', $encoded)
        if ($p.ExitCode -ne 0) { throw "Elevated certificate removal failed ($($p.ExitCode))." }
        Write-Host "Removed $($machine.Count) cert(s) from LocalMachine\TrustedPeople"
    }
}
