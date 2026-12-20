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
    $profileIds = @{}
    foreach ($pp in @($cfg.proxy_profiles)) {
        if (-not $pp) { continue }
        if (-not $pp.id -or [string]$pp.id -notmatch '^[A-Za-z0-9_-]{1,32}$') { throw 'proxy profile id invalid' }
        if ($profileIds.ContainsKey([string]$pp.id)) { throw "proxy profile id duplicated: $($pp.id)" }
        $profileIds[[string]$pp.id] = $true
        if (-not $pp.name -or -not $pp.host) { throw 'proxy profile name/host missing' }
        if ($pp.type -notin @('socks5','http')) { throw "proxy profile type invalid: $($pp.name)" }
        if ([int]$pp.port -lt 1 -or [int]$pp.port -gt 65535) { throw "proxy profile port out of range: $($pp.name)" }
        if ([string]$pp.host -notmatch '^[\p{L}\p{N}._:%-]+$' -or [string]$pp.host -match '["'',/\\\s]') { throw "proxy profile host invalid: $($pp.name)" }
    }
    foreach ($rule in @($cfg.rules.traffic_rules)) {
        if (-not $rule) { continue }
        if (-not $rule.name) { throw 'traffic rule name missing' }
        if ($rule.action -notin @('proxy','direct','block','profile')) { throw "traffic rule action invalid: $($rule.name)" }
        $hasMatch = $false
        if ($rule.process) {
            if ([string]$rule.process -match '[,()"''/\\\r\n\t]') { throw "traffic rule process invalid: $($rule.name)" }
            $hasMatch = $true
        }
        if ($rule.source_cidr) {
            if ([string]$rule.source_cidr -notmatch '^.+/\d{1,3}$') { throw "traffic rule source CIDR invalid: $($rule.name)" }
            $hasMatch = $true
        }
        if ($rule.target_type) {
            if ($rule.target_type -notin @('domain','domain-suffix','ip-cidr') -or -not $rule.target) { throw "traffic rule target invalid: $($rule.name)" }
            if ([string]$rule.target -match '[,()\s*?]') { throw "traffic rule target invalid: $($rule.name)" }
            $hasMatch = $true
        }
        if ($rule.ports) {
            foreach ($part in ([string]$rule.ports -split '[;,]')) {
                $portMatch = [regex]::Match([string]$part, '^\s*(\d{1,5})(-(\d{1,5}))?\s*$')
                if (-not $portMatch.Success) { throw "traffic rule ports invalid: $($rule.name)" }
                $first = [int]$portMatch.Groups[1].Value
                $last = if ($portMatch.Groups[3].Success) { [int]$portMatch.Groups[3].Value } else { $first }
                if ($first -lt 1 -or $last -gt 65535 -or $first -gt $last) { throw "traffic rule ports invalid: $($rule.name)" }
            }
            $hasMatch = $true
        }
        if ($rule.enabled -and -not $hasMatch) { throw "traffic rule needs a match: $($rule.name)" }
        if ($rule.action -eq 'profile' -and -not $profileIds.ContainsKey([string]$rule.profile_id)) { throw "traffic rule profile missing: $($rule.name)" }
    }
}

function Write-LELog($cfg, $msg, [string]$name = 'watcher') {
    $dir = Join-Path $cfg.paths.data 'logs'
    New-Item -ItemType Directory -Path $dir -Force | Out-Null
    $file = Join-Path $dir "$name.log"
    $max = [int64]$cfg.supervisor.log_rotate_mb * 1MB
    if ($max -le 0) { $max = 10MB }
    $keep = [int]$cfg.supervisor.log_keep
    if ($keep -lt 1) { $keep = 1 }
    if ($keep -gt 20) { $keep = 20 }
    if ((Test-Path $file) -and (Get-Item $file).Length -gt $max) {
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

function Get-LEOutboundRoute($cfg) {
    # Mirrors Probes.Outbound() in src/Core.cs. The default path is not always a literal 0.0.0.0/0:
    # mihomo's auto-route splits it into prefixes (0.0.0.0/5, 8.0.0.0/7, ...), and Windows Mobile
    # Hotspot can tie the physical NIC on InterfaceMetric alone, so the sort must be
    # RouteMetric + InterfaceMetric. The ICS/hotspot side (192.168.137.1) has no gateway and is
    # filtered by the NextHop test; virtual adapters are filtered by alias.
    $virtual = 'vEthernet|Hyper-V|VMware|VirtualBox|WSL|Docker|TAP-|Wintun|Wi-Fi Direct|Wireless Direct|Local Area Connection|Npcap|Loopback'
    return Get-NetRoute -AddressFamily IPv4 -DestinationPrefix 0.0.0.0/0, 0.0.0.0/1, 128.0.0.0/1 -ErrorAction SilentlyContinue |
        Where-Object {
            $_.InterfaceAlias -ne $cfg.tun.adapter_name -and
            $_.NextHop -ne '0.0.0.0' -and
            $_.InterfaceAlias -notmatch $virtual
        } |
        Sort-Object @{ Expression = { [int]$_.RouteMetric + [int]$_.InterfaceMetric } }, ifIndex |
        Select-Object -First 1
}

function Get-LEGateway($cfg) {
    $r = Get-LEOutboundRoute $cfg
    if ($r) { return $r.NextHop }
    return $null
}

function Get-LEOutboundInterface($cfg) {
    # Returns the adapter name to pin in `interface-name`, or $null to leave mihomo on auto-detect.
    $r = Get-LEOutboundRoute $cfg
    if (-not $r) { return $null }
    $a = Get-NetAdapter -Name $r.InterfaceAlias -ErrorAction SilentlyContinue
    if (-not $a -or $a.Status -ne 'Up') { return $null }
    if ($a.InterfaceDescription -match 'Wi-Fi Direct|Virtual|Tunnel') { return $null }
    return [string]$a.Name
}

function Get-LEStatePath($cfg) { return (Join-Path $cfg.paths.data 'state.json') }

function Save-LEState($cfg, $state) {
    New-Item -ItemType Directory -Path $cfg.paths.data -Force | Out-Null
    $path = Get-LEStatePath $cfg
    $tmp = "$path.tmp.$PID"
    [IO.File]::WriteAllText($tmp, ($state | ConvertTo-Json -Depth 8), (New-Object Text.UTF8Encoding($false)))
    if (Test-Path -LiteralPath $path) { [IO.File]::Replace($tmp, $path, [NullString]::Value) }
    else { [IO.File]::Move($tmp, $path) }
}

function Get-LEState($cfg) {
    $p = Get-LEStatePath $cfg
    if (Test-Path $p) { return ([IO.File]::ReadAllText($p, [Text.Encoding]::UTF8) | ConvertFrom-Json) }
    return $null
}

function Get-LEMihomoDir($cfg) { return (Join-Path $cfg.paths.root 'bin\mihomo') }
function Get-LEMihomoExe($cfg) { return (Join-Path (Get-LEMihomoDir $cfg) 'mihomo.exe') }
function Get-LEGeneratedConfig($cfg) { return (Join-Path (Get-LEMihomoDir $cfg) 'config.generated.yaml') }

function Get-LEProfileProxyName([string]$id) { return 'LEPROFILE_' + $id }

function Get-LETrafficRuleLine($r, $cfg) {
    $conditions = New-Object System.Collections.Generic.List[string]
    if ($r.process) { $conditions.Add(('PROCESS-NAME,{0}' -f ([string]$r.process).Trim())) }
    if ($r.source_cidr) { $conditions.Add(('SRC-IP-CIDR,{0}' -f ([string]$r.source_cidr).Trim())) }
    if ($r.target_type -and $r.target) {
        switch ([string]$r.target_type) {
            'domain' { $conditions.Add(('DOMAIN,{0}' -f ([string]$r.target).Trim())) }
            'domain-suffix' { $conditions.Add(('DOMAIN-SUFFIX,{0}' -f ([string]$r.target).Trim())) }
            'ip-cidr' { $conditions.Add(('IP-CIDR,{0},no-resolve' -f ([string]$r.target).Trim())) }
        }
    }
    if ($r.ports) { $conditions.Add(('DST-PORT,{0}' -f (([string]$r.ports).Replace(';', ',').Replace(' ', '')))) }
    if ($conditions.Count -eq 0) { return $null }

    $action = 'PROXY'
    switch ([string]$r.action) {
        'direct' { $action = 'DIRECT' }
        'block' { $action = 'REJECT' }
        'profile' { $action = Get-LEProfileProxyName ([string]$r.profile_id) }
        'proxy' { $action = 'PROXY' }
        default { throw "traffic rule action invalid: $($r.name)" }
    }
    if ($conditions.Count -eq 1) { return ('  - {0},{1}' -f $conditions[0], $action) }
    return ('  - AND,(({0})),{1}' -f ($conditions -join '),('), $action)
}

function Render-LEMihomoConfig($cfg, [string[]]$NodeExcludeCidrs = @()) {
    $dir = Get-LEMihomoDir $cfg
    New-Item -ItemType Directory -Path $dir -Force | Out-Null
    $path = Get-LEGeneratedConfig $cfg
    $lines = New-Object System.Collections.Generic.List[string]

    $baseExcludeCidrs = @('127.0.0.0/8', '10.0.0.0/8', '172.16.0.0/12', '192.168.0.0/16', '169.254.0.0/16')
    $dynamicCidrs = @($NodeExcludeCidrs | Where-Object { -not [string]::IsNullOrWhiteSpace($_) } | ForEach-Object { $_.Trim() } | Sort-Object -Unique)
    $pinnedProxySuffixes = @('google.com', 'googleapis.com', 'gstatic.com', 'googleusercontent.com')

    $lines.Add('mode: rule')
    $lines.Add(('ipv6: ' + $(if ($cfg.ip.ipv6) { 'true' } else { 'false' })))
    $lines.Add('log-level: warning')
    $outboundIf = Get-LEOutboundInterface $cfg
    if ($outboundIf) { $lines.Add(('interface-name: "{0}"' -f $outboundIf)) }
    else { $lines.Add('# interface-name: unresolved, relying on tun.auto-detect-interface') }
    # find-process-mode stays "strict" even with the controller on (same as src/Core.cs): "always"
    # resolves the owning process of every connection on a whole-machine TUN for one extra column.
    $lines.Add('find-process-mode: strict')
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
    # Mirrors src/Core.cs: the pin above wins (dialer.DefaultInterface takes precedence over the
    # finder), but keep the finder on so an empty pin can never turn into an unbound DIRECT dial that
    # re-enters our own TUN ("reject loopback connection" on gVisor).
    $lines.Add('  auto-detect-interface: true')
    $lines.Add(('  strict-route: ' + $(if ($cfg.tun.strict_route) { 'true' } else { 'false' })))
    $lines.Add('  route-exclude-address:')
    foreach ($cidr in $baseExcludeCidrs) { $lines.Add(('    - ' + $cidr)) }
    foreach ($cidr in $dynamicCidrs) { $lines.Add(('    - ' + $cidr)) }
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
    foreach ($pp in @($cfg.proxy_profiles)) {
        if (-not $pp) { continue }
        $lines.Add(('  - name: "{0}"' -f (Get-LEProfileProxyName ([string]$pp.id))))
        $lines.Add(('    type: ' + $pp.type))
        $lines.Add(('    server: "{0}"' -f $pp.host))
        $lines.Add(('    port: ' + [int]$pp.port))
        if ($pp.type -eq 'socks5') {
            $udp = $true
            if ($null -ne $pp.udp) { $udp = [bool]$pp.udp }
            $lines.Add(('    udp: ' + $(if ($udp) { 'true' } else { 'false' })))
        }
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
    # Layer 1: proxy kernel and upstream node IP direct bypass BEFORE QUIC reject
    foreach ($p in $cfg.rules.direct_processes) { $lines.Add(('  - PROCESS-NAME,{0},DIRECT' -f $p)) }
    foreach ($cidr in $dynamicCidrs) { $lines.Add(('  - IP-CIDR,{0},DIRECT,no-resolve' -f $cidr)) }
    $lines.Add('  - IP-CIDR,127.0.0.0/8,DIRECT,no-resolve')
    $lines.Add('  - IP-CIDR,192.168.0.0/16,DIRECT,no-resolve')
    $lines.Add('  - IP-CIDR,10.0.0.0/8,DIRECT,no-resolve')
    $lines.Add('  - IP-CIDR,172.16.0.0/12,DIRECT,no-resolve')
    # Layer 2: block app-level QUIC (UDP 443) so clients stay on stable TCP HTTP/2
    $lines.Add('  - AND,((NETWORK,UDP),(DST-PORT,443)),REJECT')

    if ($cfg.rules.preset -eq 'direct') {
        $lines.Add('  - MATCH,DIRECT')
    } else {
        # Layer 3: pin core Google/Gemini domains to single PROXY group before CN rules
        if ($cfg.rules.preset -ne 'browser-only') {
            foreach ($suffix in $pinnedProxySuffixes) { $lines.Add(('  - DOMAIN-SUFFIX,{0},PROXY' -f $suffix)) }
        }
        foreach ($r in @($cfg.rules.traffic_rules)) {
            if ($r -and $r.enabled) {
                $line = Get-LETrafficRuleLine $r $cfg
                if ($line) { $lines.Add($line) }
            }
        }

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
    }

    $tmp = "$path.tmp.$PID"
    [IO.File]::WriteAllText($tmp, ($lines -join "`r`n"), (New-Object Text.UTF8Encoding($false)))
    if (Test-Path -LiteralPath $path) { [IO.File]::Replace($tmp, $path, [NullString]::Value) }
    else { [IO.File]::Move($tmp, $path) }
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
