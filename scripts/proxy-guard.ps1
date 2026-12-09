param([switch]$Once)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')

$cfg = Get-LEConfig
$mutex = New-Object System.Threading.Mutex($false, 'LocalEgressProxyGuard')
if (-not $mutex.WaitOne(0)) { exit 0 }

function Write-GuardLog($msg) { Write-LELog $cfg $msg 'guard' }

Write-GuardLog "guard started (pid=$PID once=$Once mode=$($cfg.proxy_policy.mode))"

$script:wininetLoaded = $false
function Invoke-ProxyRefresh {
    if (-not $script:wininetLoaded) {
        Add-Type -ErrorAction SilentlyContinue -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public class LocalEgressWinInet {
    [DllImport("wininet.dll", SetLastError = true)]
    public static extern bool InternetSetOption(IntPtr h, int opt, IntPtr buf, int len);
}
'@
        $script:wininetLoaded = $true
    }
    [void][LocalEgressWinInet]::InternetSetOption([IntPtr]::Zero, 39, [IntPtr]::Zero, 0)
    [void][LocalEgressWinInet]::InternetSetOption([IntPtr]::Zero, 37, [IntPtr]::Zero, 0)
}

function Get-ProxyState {
    $p = Get-ItemProperty 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings' -ErrorAction SilentlyContinue
    return [pscustomobject]@{ Enable = [int]$p.ProxyEnable; Server = [string]$p.ProxyServer; Override = [string]$p.ProxyOverride }
}

function Backup-ProxyOnce {
    $backup = Join-Path $cfg.paths.data 'proxy-backup.json'
    if (-not (Test-Path $backup)) {
        New-Item -ItemType Directory -Path $cfg.paths.data -Force | Out-Null
        (Get-ProxyState) | ConvertTo-Json | Set-Content -LiteralPath $backup -Encoding UTF8
        Write-GuardLog "proxy backup created: $backup"
    }
}

function Set-ProxyOff {
    $k = 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings'
    Set-ItemProperty -LiteralPath $k -Name ProxyEnable -Value 0 -Type DWord
    if ($cfg.governor.flush_dns) { & ipconfig.exe /flushdns 2>&1 | Out-Null }
    Invoke-ProxyRefresh
}

function Set-ProxyOn {
    $k = 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings'
    Set-ItemProperty -LiteralPath $k -Name ProxyServer -Value ("{0}:{1}" -f $cfg.upstream.host, $cfg.upstream.port)
    Set-ItemProperty -LiteralPath $k -Name ProxyEnable -Value 1 -Type DWord
    Invoke-ProxyRefresh
}

$lastTunCheck = [datetime]::MinValue
$tunOk = $false
$lastMode = ''

if ($cfg.proxy_policy.backup_original) { Backup-ProxyOnce }

while ($true) {
    $alive = Test-LEUpstream $cfg
    $meta = Get-LETunAdapter $cfg
    if ($alive -and $meta -and ((Get-Date) - $lastTunCheck).TotalSeconds -ge [int]$cfg.governor.tun_health_interval_s) {
        $tunOk = Test-LEHealth $cfg
        $lastTunCheck = Get-Date
    }
    $proxy = Get-ProxyState
    $expectedServer = "{0}:{1}" -f $cfg.upstream.host, $cfg.upstream.port

    if ($cfg.proxy_policy.mode -eq 'respect-user' -and $proxy.Enable -eq 1 -and $proxy.Server -and $proxy.Server -ne $expectedServer) {
        if ($lastMode -ne 'respect-user') { Write-GuardLog "SKIP: user manages proxy ($($proxy.Server))" }
        $lastMode = 'respect-user'
    }
    elseif (-not $alive) {
        if ($proxy.Enable -eq 1) { Set-ProxyOff; Write-GuardLog 'CLEANED: upstream down, proxy disabled' }
        $lastMode = 'upstream-down'
    }
    elseif ($meta -and $tunOk) {
        if ($proxy.Enable -eq 1) { Set-ProxyOff; Write-GuardLog 'TUN healthy: proxy disabled (browser via TUN)' }
        $lastMode = 'tun-healthy'
    }
    elseif ($meta -and -not $tunOk) {
        if ($proxy.Enable -eq 0) { Set-ProxyOn; Write-GuardLog 'RESTORED: TUN unhealthy, proxy enabled' }
        $lastMode = 'tun-unhealthy'
    }
    else {
        if ($proxy.Enable -eq 0) { Set-ProxyOn; Write-GuardLog 'RESTORED: TUN missing, proxy enabled' }
        $lastMode = 'tun-missing'
    }

    if ($Once) { break }
    Start-Sleep -Milliseconds ([int]$cfg.governor.poll_ms)
}

Write-GuardLog 'guard exiting'
