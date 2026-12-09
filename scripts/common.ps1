# LocalEgress shared helpers (PowerShell 5.1 compatible)
$ErrorActionPreference = 'Stop'

function Get-LEConfig {
    if ($script:LEConfig) { return $script:LEConfig }
    $root = Split-Path -Parent $PSScriptRoot
    $cfgPath = Join-Path $root 'config\localegress.json'
    if (-not (Test-Path -LiteralPath $cfgPath)) { throw "config not found: $cfgPath" }
    $cfg = [IO.File]::ReadAllText($cfgPath, [Text.Encoding]::UTF8) | ConvertFrom-Json

    if ($null -eq $cfg.version -or [int]$cfg.version -ne 1) { throw 'unsupported config version (expected 1)' }
    if ($null -eq $cfg.paths) { $cfg | Add-Member -NotePropertyName paths -NotePropertyValue ([pscustomobject]@{}) -Force }
    if (-not $cfg.paths.root -or $cfg.paths.root -eq 'auto') { $cfg.paths.root = $root }
    if (-not $cfg.paths.data -or $cfg.paths.data -eq 'auto') { $cfg.paths.data = Join-Path $root 'data' }

    Assert-LEConfig $cfg
    $script:LEConfig = $cfg
    return $cfg
}

function Assert-LEConfig($cfg) {
    if ($cfg.upstream.type -notin @('socks5', 'http')) { throw "upstream.type must be socks5 or http" }
    if ([int]$cfg.upstream.port -lt 1 -or [int]$cfg.upstream.port -gt 65535) { throw "upstream.port out of range" }
    if ([int]$cfg.tun.mtu -lt 1280 -or [int]$cfg.tun.mtu -gt 9000) { throw "tun.mtu out of range" }
    if ($cfg.rules.preset -notin @('cn-direct', 'global', 'direct', 'browser-only')) { throw "rules.preset invalid" }
    if ($cfg.proxy_policy.mode -notin @('managed', 'respect-user')) { throw "proxy_policy.mode invalid" }
    if ($cfg.dns.mode -ne 'fake-ip') { throw "only dns.mode=fake-ip is supported in v1" }
}

function Write-LELog($cfg, $msg, [string]$name = 'watcher') {
    $dir = Join-Path $cfg.paths.data 'logs'
    New-Item -ItemType Directory -Path $dir -Force | Out-Null
    $file = Join-Path $dir "$name.log"
    $max = [int64]$cfg.supervisor.log_rotate_mb * 1MB
    if ((Test-Path $file) -and (Get-Item $file).Length -gt $max) {
        $keep = [int]$cfg.supervisor.log_keep
        for ($i = $keep - 1; $i -ge 1; $i--) {
            $src = "$file.$i"
            if (Test-Path $src) { Move-Item -LiteralPath $src -Destination "$file.$($i + 1)" -Force }
        }
        Move-Item -LiteralPath $file -Destination "$file.1" -Force
    }
    $line = '{0} {1}' -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'), $msg
    [IO.File]::AppendAllText($file, $line + "`r`n", (New-Object Text.UTF8Encoding($false)))
}

function Test-LETcp([string]$hostName, [int]$port, [int]$timeoutMs = 800) {
    try {
        $c = New-Object Net.Sockets.TcpClient
        $ar = $c.BeginConnect($hostName, $port, $null, $null)
        $ok = $ar.AsyncWaitHandle.WaitOne($timeoutMs)
        $res = $ok -and $c.Connected
        $c.Close()
        return $res
    } catch { return $false }
}

function Test-LEUpstream($cfg) {
    return Test-LETcp $cfg.upstream.host ([int]$cfg.upstream.port) ([int]$cfg.upstream.health_timeout_ms)
}

function Test-LEHealth($cfg) {
    $target = [string]$cfg.supervisor.health_target
    $parts = $target.Split(':')
    return Test-LETcp $parts[0] ([int]$parts[1]) 6000
}

function Get-LETunAdapter($cfg) {
    return Get-NetAdapter -Name $cfg.tun.adapter_name -ErrorAction SilentlyContinue |
        Where-Object { $_.Status -eq 'Up' } | Select-Object -First 1
}

function Get-LEGateway($cfg) {
    $r = Get-NetRoute -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue |
        Where-Object { $_.InterfaceAlias -ne $cfg.tun.adapter_name } |
        Sort-Object RouteMetric, ifIndex | Select-Object -First 1
    if ($r) { return $r.NextHop }
    return $null
}

function Get-LEStatePath($cfg) { return (Join-Path $cfg.paths.data 'state.json') }

function Save-LEState($cfg, $state) {
    New-Item -ItemType Directory -Path $cfg.paths.data -Force | Out-Null
    [IO.File]::WriteAllText((Get-LEStatePath $cfg), ($state | ConvertTo-Json -Depth 5), (New-Object Text.UTF8Encoding($false)))
}

function Get-LEState($cfg) {
    $p = Get-LEStatePath $cfg
    if (Test-Path $p) { return ([IO.File]::ReadAllText($p, [Text.Encoding]::UTF8) | ConvertFrom-Json) }
    return $null
}

function Get-LEMihomoDir($cfg) { return (Join-Path $cfg.paths.root 'bin\mihomo') }
function Get-LEMihomoExe($cfg) { return (Join-Path (Get-LEMihomoDir $cfg) 'mihomo.exe') }
function Get-LEGeneratedConfig($cfg) { return (Join-Path (Get-LEMihomoDir $cfg) 'config.generated.yaml') }

function Render-LEMihomoConfig($cfg) {
    $dir = Get-LEMihomoDir $cfg
    New-Item -ItemType Directory -Path $dir -Force | Out-Null
    $path = Get-LEGeneratedConfig $cfg
    $lines = New-Object System.Collections.Generic.List[string]

    $lines.Add('mode: rule')
    $lines.Add(('ipv6: ' + $(if ($cfg.ip.ipv6) { 'true' } else { 'false' })))
    $lines.Add('log-level: warning')
    $lines.Add('')
    $lines.Add('dns:')
    $lines.Add('  enable: true')
    $lines.Add(('  ipv6: ' + $(if ($cfg.ip.ipv6) { 'true' } else { 'false' })))
    $lines.Add('  enhanced-mode: fake-ip')
    $lines.Add(('  fake-ip-range: ' + $cfg.dns.fake_ip_range))
    $lines.Add('  use-hosts: false')
    $lines.Add('  respect-rules: false')
    $lines.Add('  fake-ip-filter:')
    foreach ($f in $cfg.dns.fake_ip_filter) { $lines.Add(('    - "{0}"' -f $f)) }
    $lines.Add('  nameserver:')
    foreach ($n in $cfg.dns.direct_dns) { $lines.Add(('    - "{0}"' -f $n)) }
    $lines.Add('')
    $lines.Add('tun:')
    $lines.Add('  enable: true')
    $lines.Add(('  stack: ' + $cfg.tun.stack))
    $lines.Add(('  interface-name: "{0}"' -f $cfg.tun.adapter_name))
    $lines.Add(('  mtu: ' + [int]$cfg.tun.mtu))
    $lines.Add('  dns-hijack:')
    foreach ($h in $cfg.tun.dns_hijack) { $lines.Add(('    - "{0}"' -f $h)) }
    $lines.Add(('  auto-route: ' + $(if ($cfg.tun.auto_route) { 'true' } else { 'false' })))
    $lines.Add('  auto-detect-interface: true')
    $lines.Add(('  strict-route: ' + $(if ($cfg.tun.strict_route) { 'true' } else { 'false' })))
    $lines.Add('')
    $lines.Add('proxies:')
    $lines.Add('  - name: "Upstream"')
    $lines.Add(('    type: ' + $cfg.upstream.type))
    $lines.Add(('    server: "{0}"' -f $cfg.upstream.host))
    $lines.Add(('    port: ' + [int]$cfg.upstream.port))
    if ($cfg.upstream.type -eq 'socks5') { $lines.Add(('    udp: ' + $(if ($cfg.upstream.udp) { 'true' } else { 'false' }))) }
    if ($cfg.upstream.username) {
        $lines.Add(('    username: "{0}"' -f $cfg.upstream.username))
        $lines.Add(('    password: "{0}"' -f $cfg.upstream.password_dpapi))
    }
    $lines.Add('')
    $lines.Add('proxy-groups:')
    $lines.Add('  - name: "PROXY"')
    $lines.Add('    type: select')
    $lines.Add('    proxies:')
    $lines.Add('      - "Upstream"')
    $lines.Add('      - "DIRECT"')
    $lines.Add('')
    $lines.Add('rules:')
    foreach ($p in $cfg.rules.direct_processes) { $lines.Add(('  - PROCESS-NAME,{0},DIRECT' -f $p)) }
    $lines.Add('  - IP-CIDR,127.0.0.0/8,DIRECT,no-resolve')
    $lines.Add('  - IP-CIDR,192.168.0.0/16,DIRECT,no-resolve')
    $lines.Add('  - IP-CIDR,10.0.0.0/8,DIRECT,no-resolve')
    $lines.Add('  - IP-CIDR,172.16.0.0/12,DIRECT,no-resolve')

    switch ($cfg.rules.preset) {
        'cn-direct' {
            $lines.Add('  - GEOSITE,cn,DIRECT')
            $lines.Add('  - GEOIP,CN,DIRECT,no-resolve')
        }
        'browser-only' {
            foreach ($p in $cfg.rules.proxy_processes) { $lines.Add(('  - PROCESS-NAME,{0},PROXY' -f $p)) }
        }
        'global' { }
        'direct' { }
    }

    foreach ($r in $cfg.rules.custom) {
        switch ($r.type) {
            'domain' { $lines.Add(('  - DOMAIN,{0},{1}' -f $r.value, $r.action.ToUpper())) }
            'domain-suffix' { $lines.Add(('  - DOMAIN-SUFFIX,{0},{1}' -f $r.value, $r.action.ToUpper())) }
            'process' { $lines.Add(('  - PROCESS-NAME,{0},{1}' -f $r.value, $r.action.ToUpper())) }
            'ip-cidr' { $lines.Add(('  - IP-CIDR,{0},{1},no-resolve' -f $r.value, $r.action.ToUpper())) }
        }
    }

    if ($cfg.rules.preset -in @('cn-direct', 'global')) { $lines.Add('  - MATCH,PROXY') }
    else { $lines.Add('  - MATCH,DIRECT') }

    [IO.File]::WriteAllText($path, ($lines -join "`r`n"), (New-Object Text.UTF8Encoding($false)))
    return $path
}

function Test-LEMihomoConfig($cfg) {
    $exe = Get-LEMihomoExe $cfg
    $cfgFile = Get-LEGeneratedConfig $cfg
    if (-not (Test-Path $exe)) { throw "mihomo.exe not found: $exe" }
    $out = & $exe -t -d (Get-LEMihomoDir $cfg) -f $cfgFile 2>&1
    $ok = ($LASTEXITCODE -eq 0)
    return [pscustomobject]@{ Ok = $ok; Output = ($out -join ' ') }
}
