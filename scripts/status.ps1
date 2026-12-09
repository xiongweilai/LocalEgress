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
Write-Host ''
foreach ($t in @('LocalEgress-TUN-Auto', 'LocalEgress-ProxyGuard', 'LocalEgress-ProxyGuard-KeepAlive')) {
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
Write-Host ''
$log = Join-Path $cfg.paths.data 'logs\watcher.log'
if (Test-Path $log) { Write-Host '--- watcher.log (tail) ---'; Get-Content $log -Tail 5 }
