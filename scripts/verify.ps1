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

$adapter = Get-LETunAdapter $cfg
Add-Result 'tun-adapter' ([bool]$adapter) $(if ($adapter) { "ifIndex=$($adapter.ifIndex)" } else { 'absent' })

$route = Get-NetRoute -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue |
    Where-Object { $_.InterfaceAlias -eq $cfg.tun.adapter_name } | Select-Object -First 1
Add-Result 'default-route' ([bool]$route) $(if ($route) { "via $($route.NextHop)" } else { 'not via TUN' })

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
