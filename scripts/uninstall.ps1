param([switch]$DryRun)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$cfg = Get-LEConfig

$tasks = @('LocalEgress-TUN-Auto', 'LocalEgress-ProxyGuard', 'LocalEgress-ProxyGuard-KeepAlive', 'LocalEgress-Tray')
Write-Host "LocalEgress uninstall (DryRun=$DryRun)"

if ($DryRun) {
    Write-Host '  DRY-RUN: stop service; keep it installed if system recovery is incomplete'
    Write-Host '  DRY-RUN: stop user proxy guard, restore its per-session lease, then remove tasks'
    return
}

& sc.exe stop LocalEgress 2>&1 | Out-Null
$stopped = $false
for ($i = 0; $i -lt 80; $i++) {
    $serviceText = (& sc.exe query LocalEgress 2>&1 | Out-String)
    if ($serviceText -match 'STOPPED|1060') { $stopped = $true; break }
    Start-Sleep -Milliseconds 250
}
if (-not $stopped) { throw 'service did not stop; keeping service/tasks and recovery journal intact' }

if (Test-Path -LiteralPath (Get-LEStatePath $cfg)) {
    throw 'system lease journal remains; restoration is incomplete, keeping service available for recovery'
}

foreach ($t in $tasks) {
    & schtasks.exe /end /tn $t 2>&1 | Out-Null
    & schtasks.exe /delete /tn $t /f 2>&1 | Out-Null
    Write-Host "  removed task: $t"
}

$currentSession = [Diagnostics.Process]::GetCurrentProcess().SessionId
$guardProcesses = Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" -ErrorAction SilentlyContinue |
    Where-Object { $_.SessionId -eq $currentSession -and $_.CommandLine -match 'proxy-guard\.ps1' }
foreach ($proc in $guardProcesses) {
    try { Stop-Process -Id ([int]$proc.ProcessId) -Force -ErrorAction Stop } catch { }
}

$guard = Join-Path $PSScriptRoot 'proxy-guard.ps1'
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $guard -RestoreOnly
if ($LASTEXITCODE -ne 0) { throw 'user proxy lease could not be restored; service registration is kept for retry' }

& sc.exe delete LocalEgress 2>&1 | Out-Null
Write-Host 'uninstall done'
