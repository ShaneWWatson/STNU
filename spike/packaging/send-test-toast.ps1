# SPDX-License-Identifier: GPL-3.0-only
# Copyright (C) 2026 Shane Watson

<#
.SYNOPSIS
    Posts test toasts from Windows PowerShell (a *different* app than STNU), so
    the spike can watch / remove them.

.PARAMETER Count
    Number of toasts to send (default 1).

.PARAMETER IntervalSeconds
    Delay between toasts (default 3).

.PARAMETER Title
    Toast title. A counter is appended when Count > 1.

.EXAMPLE
    powershell -File .\send-test-toast.ps1 -Count 5 -IntervalSeconds 4

.NOTES
    Uses the documented WinRT ToastNotificationManager API with Windows
    PowerShell's own registered AUMID. Must run in Windows PowerShell 5.1
    (powershell.exe); PowerShell 7 cannot load these WinRT types, so the script
    relaunches itself in 5.1 if needed.
#>
[CmdletBinding()]
param(
    [ValidateRange(1, 100)][int]$Count = 1,
    [ValidateRange(0, 600)][int]$IntervalSeconds = 3,
    [string]$Title = 'STNU test toast'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ($PSVersionTable.PSEdition -eq 'Core') {
    & "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -File $PSCommandPath `
        -Count $Count -IntervalSeconds $IntervalSeconds -Title $Title
    exit $LASTEXITCODE
}

[void][Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]
[void][Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime]

# Windows PowerShell's AUMID (registered by Windows itself).
$aumid = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe'
$notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($aumid)

function ConvertTo-XmlText([string]$s) { [System.Security.SecurityElement]::Escape($s) }

for ($i = 1; $i -le $Count; $i++) {
    $t = if ($Count -gt 1) { "$Title #$i" } else { $Title }
    $stamp = (Get-Date).ToString('HH:mm:ss.fff')
    $xml = New-Object Windows.Data.Xml.Dom.XmlDocument
    $xml.LoadXml(@"
<toast>
  <visual>
    <binding template="ToastGeneric">
      <text>$(ConvertTo-XmlText $t)</text>
      <text>Sent at $stamp. If STNU hush is running, this should vanish.</text>
    </binding>
  </visual>
</toast>
"@)
    $notifier.Show([Windows.UI.Notifications.ToastNotification]::new($xml))
    Write-Host "[$stamp] sent: $t"
    if ($i -lt $Count) { Start-Sleep -Seconds $IntervalSeconds }
}
