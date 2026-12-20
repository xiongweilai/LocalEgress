<#
  LocalEgress - one-shot rollback for scripts\deploy-merge-b12.ps1 (PowerShell 5.1)

  Restores bin\app, config\localegress.json, VERSION and data\controller.json from a
  backup dir created by the deployment script, then restarts the service.

  Usage:
    powershell -ExecutionPolicy Bypass -File .\rollback-merge-b12.ps1            # newest backup
    powershell -ExecutionPolicy Bypass -File .\rollback-merge-b12.ps1 -Backup "C:\ProgramData\LocalEgress\backup_\deploy-20261219-210000"
    ... -Plan     print what would be restored, touch nothing
#>
[CmdletBinding()]
param(
    [string]$Backup = '',
    [string]$Root = 'C:\ProgramData\LocalEgress',
    [switch]$Plan,
    [switch]$NoService
)

$ErrorActionPreference = 'Stop'
$svcName = 'LocalEgress'
$appDir = Join-Path $Root 'bin\app'

function Say($m) { Write-Host $m }
function Fail($m) { Write-Host ("FAILED: " + $m) -ForegroundColor Red; exit 1 }

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin -and -not $Plan) { Fail 'run this from an elevated PowerShell (5.1) window' }

if (-not $Backup) {
    $cand = Get-ChildItem -Path (Join-Path $Root 'backup_\deploy-*') -Directory -ErrorAction SilentlyContinue |
            Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $cand) { Fail 'no backup_\deploy-* folder found; pass -Backup explicitly' }
    $Backup = $cand.FullName
}
if (-not (Test-Path -LiteralPath $Backup)) { Fail ("backup not found: " + $Backup) }
if (-not (Test-Path -LiteralPath (Join-Path $Backup 'bin-app'))) { Fail 'backup is incomplete: bin-app missing' }

Say "== rollback =="
Say ("  from : " + $Backup)
Say ("  to   : " + $Root)
Get-ChildItem -LiteralPath (Join-Path $Backup 'bin-app') -File | ForEach-Object { Say ("  restore: " + $_.Name) }
Say '  restore: config\localegress.json, VERSION, data\controller.json (if present in backup)'

if ($Plan) { Say ''; Say 'PLAN only: nothing was changed'; return }

Say ''
Say '== stop service =='
if ($NoService) {
    Say '  SKIPPED (-NoService rehearsal)'
} else {
    & sc.exe stop $svcName | Out-Null
    $deadline = (Get-Date).AddSeconds(45)
    while ((Get-Date) -lt $deadline) {
        if ((Get-Service -Name $svcName).Status -eq 'Stopped') { break }
        Start-Sleep -Milliseconds 500
    }
    if ((Get-Service -Name $svcName).Status -ne 'Stopped') { Fail 'service did not reach Stopped in 45s' }
    Get-Process -Name 'LocalEgress.Gui', 'LocalEgress.Tray' -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Milliseconds 800
    Say '  stopped'
}

Say ''
Say '== restore files =='
Copy-Item -Path (Join-Path $Backup 'bin-app\*') -Destination $appDir -Force
if (Test-Path -LiteralPath (Join-Path $Backup 'localegress.json')) {
    Copy-Item -LiteralPath (Join-Path $Backup 'localegress.json') -Destination (Join-Path $Root 'config\localegress.json') -Force
}
if (Test-Path -LiteralPath (Join-Path $Backup 'VERSION')) {
    Copy-Item -LiteralPath (Join-Path $Backup 'VERSION') -Destination (Join-Path $Root 'VERSION') -Force
}
if (Test-Path -LiteralPath (Join-Path $Backup 'controller.json')) {
    Copy-Item -LiteralPath (Join-Path $Backup 'controller.json') -Destination (Join-Path $Root 'data\controller.json') -Force
    & icacls.exe (Join-Path $Root 'data\controller.json') /inheritance:r /grant:r '*S-1-5-18:F' '*S-1-5-32-544:F' | Out-Null
}
Say '  restored'

Say ''
Say '== start service =='
if ($NoService) {
    Say '  SKIPPED (-NoService rehearsal)'
    Say ('  VERSION now: ' + ((Get-Content -LiteralPath (Join-Path $Root 'VERSION') -Raw) -replace "`r", '').Trim())
    Say ''
    Say 'rollback (files only) done.'
    return
}
& sc.exe start $svcName | Out-Null
$deadline = (Get-Date).AddSeconds(60)
while ((Get-Date) -lt $deadline) {
    if ((Get-Service -Name $svcName).Status -eq 'Running') { break }
    Start-Sleep -Milliseconds 500
}
$st = (Get-Service -Name $svcName).Status
Say ('  service: ' + $st)
if ($st -ne 'Running') { Fail 'service did not restart; check data\logs and bin\mihomo\config.generated.yaml' }
Say ('  VERSION now: ' + ((Get-Content -LiteralPath (Join-Path $Root 'VERSION') -Raw) -replace "`r", '').Trim())
Say ''
Say 'rollback done. If the GUI still shows the new build, close it and reopen from bin\app.'
