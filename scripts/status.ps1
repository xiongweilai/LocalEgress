$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$cfg = Get-LEConfig

function TaskState($name) {
    $old = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
    $q = & schtasks.exe /query /tn $name /fo LIST 2>&1
    $ErrorActionPreference = $old
    if ($LASTEXITCODE -ne 0) { return 'missing' }
    $s = ($q | Select-String 'Status:') | Select-Object -First 1
    if ($s) { return $s.ToString().Replace('Status:', '').Trim() }
    return 'unknown'
}

Write-Host '=== LocalEgress status ==='
Write-Host ("root        : {0}" -f $cfg.paths.root)
Write-Host ("upstream    : {0} {1}:{2} udp={3}" -f $cfg.upstream.type, $cfg.upstream.host, $cfg.upstream.port, $cfg.upstream.udp)
Write-Host ("preset      : {0}" -f $cfg.rules.preset)
Write-Host ("proxy mode  : {0}" -f $cfg.proxy_policy.mode)
$service = Get-Service -Name 'LocalEgress' -ErrorAction SilentlyContinue
Write-Host ("service     : {0}" -f $(if ($service) { $service.Status } else { 'not installed' }))
Write-Host ''
foreach ($t in @('LocalEgress-ProxyGuard', 'LocalEgress-ProxyGuard-KeepAlive')) {
    Write-Host ("task {0,-34} {1}" -f $t, (TaskState $t))
}
$m = Get-Process -Name mihomo -ErrorAction SilentlyContinue | Select-Object -First 1
Write-Host ("mihomo      : {0}" -f $(if ($m) { "pid=$($m.Id)" } else { 'not running' }))
Write-Host ("adapter     : {0}" -f $(if (Get-LETunAdapter $cfg) { 'Up' } else { 'absent' }))
Write-Host ("upstream TCP: {0}" -f $(if (Test-LEUpstream $cfg) { 'alive' } else { 'dead' }))
Write-Host ("health      : {0}" -f $(if (Test-LEHealth $cfg) { 'ok' } else { 'fail' }))
$ie = Get-ItemProperty 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings'
Write-Host ("proxy       : Enable={0} Server='{1}'" -f $ie.ProxyEnable, $ie.ProxyServer)
$route = Get-NetRoute -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue |
    Where-Object { $_.InterfaceAlias -eq $cfg.tun.adapter_name } | Select-Object -First 1
Write-Host ("default route via TUN: {0}" -f $(if ($route) { 'yes' } else { 'no' }))
$lease = Get-LEState $cfg
Write-Host ("system lease: {0}" -f $(if ($lease) { "$($lease.phase) id=$($lease.leaseId)" } else { 'none' }))
$lastSystemLease = Join-Path $cfg.paths.data 'state.last.json'
if (Test-Path -LiteralPath $lastSystemLease) {
    try {
        $last = [IO.File]::ReadAllText($lastSystemLease, [Text.Encoding]::UTF8) | ConvertFrom-Json
        Write-Host ("last restore: {0} at {1}" -f $last.phase, $last.completedAt)
    } catch { Write-Host 'last restore: unreadable' }
}
$userLease = Join-Path $env:LOCALAPPDATA 'LocalEgress\proxy-lease.json'
if (Test-Path -LiteralPath $userLease) {
    try {
        $proxyLease = [IO.File]::ReadAllText($userLease, [Text.Encoding]::UTF8) | ConvertFrom-Json
        Write-Host ("user proxy lease: {0} id={1}" -f $proxyLease.phase, $proxyLease.leaseId)
    } catch { Write-Host 'user proxy lease: unreadable (recovery required)' }
} else { Write-Host 'user proxy lease: none' }
Write-Host ''
$log = Join-Path $cfg.paths.data 'logs\watcher.log'
if (Test-Path $log) { Write-Host '--- watcher.log (tail) ---'; Get-Content $log -Tail 5 }
