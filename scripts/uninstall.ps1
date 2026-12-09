param([switch]$DryRun)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$cfg = Get-LEConfig

$tasks = @('LocalEgress-TUN-Auto', 'LocalEgress-ProxyGuard', 'LocalEgress-ProxyGuard-KeepAlive', 'LocalEgress-Tray')
Write-Host "LocalEgress uninstall (DryRun=$DryRun)"

foreach ($t in $tasks) {
    if ($DryRun) { Write-Host "  DRY-RUN: end/delete $t"; continue }
    & schtasks.exe /end /tn $t 2>&1 | Out-Null
    & schtasks.exe /delete /tn $t /f 2>&1 | Out-Null
    Write-Host "  removed task: $t"
}

if ($DryRun) {
    Write-Host "  DRY-RUN: stop mihomo, remove DNS route, flushdns, restore proxy"
    return
}

Get-Process -Name mihomo -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Seconds 2

$state = Get-LEState $cfg
$gw = if ($state -and $state.gateway) { $state.gateway } else { Get-LEGateway $cfg }
if ($gw) { & route.exe delete $gw mask 255.255.255.255 2>&1 | Out-Null }
& ipconfig.exe /flushdns 2>&1 | Out-Null

$backup = Join-Path $cfg.paths.data 'proxy-backup.json'
if (Test-Path $backup) {
    $b = [IO.File]::ReadAllText($backup, [Text.Encoding]::UTF8) | ConvertFrom-Json
    $k = 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings'
    Set-ItemProperty -LiteralPath $k -Name ProxyEnable -Value ([int]$b.Enable) -Type DWord
    if ($b.Server) { Set-ItemProperty -LiteralPath $k -Name ProxyServer -Value ([string]$b.Server) }
    if ($null -ne $b.Override) { Set-ItemProperty -LiteralPath $k -Name ProxyOverride -Value ([string]$b.Override) }
    Write-Host "  proxy restored from backup"
} else {
    Write-Host "  no proxy backup, leaving current proxy state"
}

Write-Host "uninstall done"
