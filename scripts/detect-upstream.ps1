param([switch]$All, [switch]$Best, [switch]$Json)
$ErrorActionPreference = 'Stop'
$curl = Join-Path $env:WINDIR 'System32\curl.exe'
if (-not (Test-Path $curl)) {
    if ($Json -or $Best) { Write-Output '[]' }
    else { Write-Host 'curl.exe not found' }
    exit 1
}

function Test-Proxy([string]$scheme, [int]$port) {
    $cargs = @()
    if ($scheme -eq 'socks5') { $cargs += @('--socks5-hostname', "127.0.0.1:$port") }
    else { $cargs += @('-x', "http://127.0.0.1:$port") }
    $cargs += @('-sS', '-o', 'NUL', '--max-time', '4',
                '-w', '%{http_code}', 'https://cp.cloudflare.com/generate_204')
    try {
        $out = & $curl @cargs 2>$null
        $code = ($out | Select-Object -Last 1).ToString().Trim()
        return ($code -eq '204' -or $code -eq '200')
    } catch { return $false }
}

function Get-ExitIp([string]$scheme, [int]$port) {
    $cargs = @()
    if ($scheme -eq 'socks5') { $cargs += @('--socks5-hostname', "127.0.0.1:$port") }
    else { $cargs += @('-x', "http://127.0.0.1:$port") }
    $cargs += @('-sS', '--max-time', '6', 'https://ifconfig.me/ip')
    try {
        $out = & $curl @cargs 2>$null
        $ip = ($out -join '').Trim()
        if ($ip -match '^[0-9a-fA-F:.]+$') { return $ip }
        return '?'
    } catch { return '?' }
}

if (-not ($Best -or $Json)) { Write-Host 'Scanning loopback listening TCP ports...' }

$common = @(1080,1081,1086,1087,1088,1089,2080,2081,2082,2086,2087,
            7890,7891,7892,7897,8080,8081,8888,8889,11808,11809,
            10808,10809,10810,10811,10812,10813,10814,10815,10816,
            20170,20171,20172,20173)
$proxyProc = 'clash|verge|v2ray|xray|sing-box|mihomo|nekoray|shadow|trojan|hysteria|warp|openvpn|wireguard|tailscale'
$exclude = @(9090)

$rows = @()
$seen = @{}
$conns = Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue |
    Where-Object { $_.LocalAddress -in @('127.0.0.1','::1') }

foreach ($c in $conns) {
    $port = [int]$c.LocalPort
    if ($exclude -contains $port) { continue }
    if ($seen.ContainsKey($port)) { continue }
    $procName = ''
    try { $procName = (Get-Process -Id $c.OwningProcess -ErrorAction SilentlyContinue).ProcessName } catch { }
    if (-not $All -and ($common -notcontains $port) -and ($procName -notmatch $proxyProc)) { continue }
    $seen[$port] = $true
    $socks = Test-Proxy 'socks5' $port
    $http = Test-Proxy 'http' $port
    if ($socks -or $http) {
        $type = if ($socks) { 'socks5' } else { 'http' }
        $exitIp = Get-ExitIp $type $port
        $rows += [pscustomobject]@{
            type = $type
            host = '127.0.0.1'
            port = $port
            process = $procName
            socks5 = $socks
            http = $http
            exit_ip = $exitIp
        }
    }
}

if ($Json) {
    foreach ($r in ($rows | Sort-Object port)) { $r | ConvertTo-Json -Compress }
    exit 0
}
if ($Best) {
    if ($rows.Count -eq 0) { Write-Output '[]'; exit 2 }
    $r = $rows | Sort-Object port | Select-Object -First 1
    [pscustomobject]@{ type = $r.type; host = $r.host; port = [int]$r.port; exit_ip = $r.exit_ip } | ConvertTo-Json -Compress
    exit 0
}

if ($rows.Count -eq 0) {
    Write-Host 'No working loopback HTTP/SOCKS5 proxy found.'
    exit 0
}

Write-Host ''
Write-Host ('{0,-6} {1,-12} {2,-24} {3,-8} {4,-8} {5}' -f 'Port', 'Type', 'Process', 'SOCKS5', 'HTTP', 'ExitIP')
Write-Host ('{0,-6} {1,-12} {2,-24} {3,-8} {4,-8} {5}' -f '----', '----', '-------', '------', '----', '------')
foreach ($r in ($rows | Sort-Object port)) {
    Write-Host ('{0,-6} {1,-12} {2,-24} {3,-8} {4,-8} {5}' -f $r.port, $r.type, $r.process, $r.socks5, $r.http, $r.exit_ip)
}
Write-Host ''
Write-Host 'Use the working port in LocalEgress -> Upstream; confirm the exit IP before saving.'
