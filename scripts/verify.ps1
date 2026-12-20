param([switch]$SkipNetwork)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$cfg = Get-LEConfig
$results = New-Object System.Collections.Generic.List[object]

function Add-Result($name, $ok, $detail) {
    $results.Add([pscustomobject]@{ Check = $name; Result = $(if ($ok) { 'PASS' } else { 'FAIL' }); Detail = $detail })
}

Add-Result 'config' $true "version=$($cfg.version) preset=$($cfg.rules.preset)"

$exe = Get-LEMihomoExe $cfg
Add-Result 'core' (Test-Path $exe) $(if (Test-Path $exe) { $exe } else { 'missing mihomo.exe' })

$renderOk = $false; $renderDetail = ''
try {
    $null = Render-LEMihomoConfig $cfg
    $t = Test-LEMihomoConfig $cfg
    $renderOk = $t.Ok; $renderDetail = $t.Output
} catch { $renderDetail = $_.Exception.Message }
Add-Result 'config-render' $renderOk $renderDetail

$alive = Test-LEUpstream $cfg
Add-Result 'upstream' $alive ("{0}:{1}" -f $cfg.upstream.host, $cfg.upstream.port)

# Hotspot compatibility mode: while a Windows Mobile Hotspot is up the supervisor deliberately yields the
# TUN (ICS + Meta auto-route cannot both forward DIRECT on this host). "No adapter / direct route not via
# Meta" is then the intended state, so it must not be reported as a failure - and the phone proxy the
# service advertises in status.json is what actually has to be listening.
$hotspotCompat = $false; $hotspotProxy = ''
try {
    # The repo tree and the installed tree both carry a data\status.json; the freshest one is the service.
    $candidates = @()
    if ($env:LOCALEGRESS_ROOT) { $candidates += (Join-Path $env:LOCALEGRESS_ROOT 'data\status.json') }
    $candidates += (Join-Path $cfg.paths.data 'status.json')
    $candidates += 'C:\ProgramData\LocalEgress\data\status.json'
    $statusPath = $candidates | Where-Object { Test-Path -LiteralPath $_ } |
        Sort-Object { (Get-Item -LiteralPath $_).LastWriteTimeUtc } -Descending | Select-Object -First 1
    if ($statusPath) {
        $sj = Get-Content -LiteralPath $statusPath -Raw -Encoding UTF8 | ConvertFrom-Json
        $hotspotCompat = [bool]$sj.hotspotCompat
        if ($sj.hotspotProxy) { $hotspotProxy = [string]$sj.hotspotProxy }
    }
} catch { }

$adapter = Get-LETunAdapter $cfg
if ($hotspotCompat) {
    Add-Result 'tun-adapter' $true 'yielded (hotspot compat mode)'
} else {
    Add-Result 'tun-adapter' ([bool]$adapter) $(if ($adapter) { "ifIndex=$($adapter.ifIndex)" } else { 'absent' })
}

# mihomo's auto-route does not install a literal 0.0.0.0/0. It splits the default path into a minimal
# set of prefixes (0.0.0.0/5, 8.0.0.0/7, ...) whose next hop is the TUN peer 198.18.0.2, so matching on
# "DestinationPrefix -eq '0.0.0.0/0'" reported FAIL on a perfectly healthy TUN. Ask the stack which
# adapter a public destination really resolves to instead.
$sample = '8.8.8.8'
$tunAlias = $cfg.tun.adapter_name
$probe = @()
try { $probe = @(Find-NetRoute -RemoteIPAddress $sample -ErrorAction Stop) } catch { $probe = @() }
$best = $probe | Where-Object { $_.PSObject.Properties['DestinationPrefix'] -and $_.DestinationPrefix } | Select-Object -First 1
if (-not $best) { $best = $probe | Where-Object { $_.PSObject.Properties['InterfaceAlias'] } | Select-Object -First 1 }
$viaTun = [bool]($best -and $best.InterfaceAlias -eq $tunAlias)
$routeDetail = if ($best) {
    "{0} -> {1} via {2} {3}" -f $sample, $best.InterfaceAlias, $best.NextHop, $best.DestinationPrefix
} else { "$sample -> route lookup failed" }
if ($hotspotCompat) {
    # Physical adapter expected: the TUN is intentionally gone, DIRECT must leave through the NIC itself.
    $viaNic = [bool]($best -and $best.InterfaceAlias -ne $tunAlias)
    Add-Result 'default-route' $viaNic ("hotspot compat: " + $routeDetail)
    $lanOk = $false; $lanDetail = 'no hotspotProxy advertised in status.json'
    if ($hotspotProxy -match '^(\d{1,3}(\.\d{1,3}){3}):(\d{1,5})$') {
        $lanPort = [int]$Matches[3]
        $lanOk = [bool](Get-NetTCPConnection -State Listen -LocalPort $lanPort -ErrorAction SilentlyContinue)
        $lanDetail = "phone proxy $hotspotProxy listening=$lanOk"
    }
    Add-Result 'hotspot-proxy' $lanOk $lanDetail
} else {
    Add-Result 'default-route' $viaTun $routeDetail
}

$healthy = if ($adapter) { Test-LEHealth $cfg } else { $false }
$ie = Get-ItemProperty 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings'
$expected = 0
if (-not $alive) { $expected = 0 }
elseif ($adapter -and $healthy) { $expected = 0 }
else { $expected = 1 }
Add-Result 'proxy-policy' ([int]$ie.ProxyEnable -eq $expected) ("Enable=$($ie.ProxyEnable) expected=$expected")

if (-not $SkipNetwork) {
    try { $g = (Invoke-WebRequest 'https://www.google.com' -UseBasicParsing -TimeoutSec 15).StatusCode } catch { $g = 0 }
    Add-Result 'google' ($g -eq 200) "status=$g"
    try { $b = (Invoke-WebRequest 'https://www.baidu.com' -UseBasicParsing -TimeoutSec 15).StatusCode } catch { $b = 0 }
    Add-Result 'baidu' ($b -eq 200) "status=$b"
    try {
        $ip = ([IO.File]::ReadAllText((Join-Path $env:TEMP 'le_exit.json'), [Text.Encoding]::UTF8) | ConvertFrom-Json).ip
    } catch { $ip = $null }
    if (-not $ip) {
        try { $ip = ((Invoke-WebRequest 'https://api64.ipify.org?format=json' -UseBasicParsing -TimeoutSec 15).Content | ConvertFrom-Json).ip } catch { $ip = $null }
    }
    $isV4 = $ip -match '^\d{1,3}(\.\d{1,3}){3}$'
    Add-Result 'exit-ipv4' $isV4 ("ip=$ip")
}

$results | Format-Table -AutoSize | Out-String -Width 120 | Write-Host
$failed = @($results | Where-Object { $_.Result -eq 'FAIL' }).Count
$total = $results.Count
$passed = $total - $failed
Write-Host ("RESULT: {0} passed, {1} failed" -f [int]$passed, [int]$failed)
if ($failed -gt 0) { exit 1 }
