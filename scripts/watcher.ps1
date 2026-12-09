param([switch]$Once)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')

$cfg = Get-LEConfig
$mutex = New-Object System.Threading.Mutex($false, 'LocalEgressWatcher')
if (-not $mutex.WaitOne(0)) { exit 0 }
Write-LELog $cfg "watcher started (pid=$PID once=$Once)"

function Remove-StaleWintun {
    Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.InstanceId -like 'SWD\WINTUN*' } | ForEach-Object {
        Write-LELog $cfg "removing stale wintun device: $($_.FriendlyName) status=$($_.Status)"
        & pnputil.exe /remove-device $_.InstanceId 2>&1 | Out-Null
    }
}

function Remove-DnsRoute {
    $state = Get-LEState $cfg
    $gw = if ($state -and $state.gateway) { $state.gateway } else { Get-LEGateway $cfg }
    if ($gw) { & route.exe delete $gw mask 255.255.255.255 2>&1 | Out-Null }
    & ipconfig.exe /flushdns 2>&1 | Out-Null
}

function Stop-Tun($proc) {
    if ($proc) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue }
    Get-Process -Name mihomo -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Remove-DnsRoute
}

function Start-Tun {
    Remove-StaleWintun
    $gateway = Get-LEGateway $cfg
    if ($gateway) { Write-LELog $cfg "gateway sampled: $gateway" }
    else { Write-LELog $cfg 'WARN: no non-TUN default route, DNS route will be skipped' }

    $rendered = Render-LEMihomoConfig $cfg
    $test = Test-LEMihomoConfig $cfg
    if (-not $test.Ok) {
        Write-LELog $cfg "mihomo config test failed: $($test.Output)"
        return $null
    }

    $exe = Get-LEMihomoExe $cfg
    $dir = Get-LEMihomoDir $cfg
    $p = Start-Process -FilePath $exe -ArgumentList @('-d', $dir, '-f', $rendered) -WorkingDirectory $dir -PassThru
    Write-LELog $cfg "mihomo started pid=$($p.Id)"

    $adapter = $null
    for ($i = 0; $i -lt [int]$cfg.supervisor.start_timeout_s; $i++) {
        Start-Sleep -Seconds 1
        if ($p.HasExited) { break }
        $adapter = Get-LETunAdapter $cfg
        if ($adapter) { break }
    }
    if (-not $adapter) {
        Write-LELog $cfg "TUN adapter not created (exited=$($p.HasExited))"
        Stop-Tun $p
        return $null
    }

    if ($cfg.ip.disable_ipv6_on_tun) {
        Disable-NetAdapterBinding -Name $cfg.tun.adapter_name -ComponentID 'ms_tcpip6' -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 500
    }
    if ($gateway) {
        & route.exe delete $gateway mask 255.255.255.255 2>&1 | Out-Null
        & route.exe add $gateway mask 255.255.255.255 0.0.0.0 if $adapter.ifIndex metric 1 2>&1 | Out-Null
    }
    Save-LEState $cfg ([pscustomobject]@{ gateway = $gateway; adapter = $adapter.Name; startedAt = (Get-Date).ToString('o') })

    Start-Sleep -Seconds 4
    if (Test-LEHealth $cfg) {
        Write-LELog $cfg "TUN healthy adapter=$($adapter.Name) ifIndex=$($adapter.ifIndex) ipv6Disable=$($cfg.ip.disable_ipv6_on_tun)"
        return $p
    }
    Write-LELog $cfg 'TUN health check failed, rolling back'
    Stop-Tun $p
    return $null
}

$tunProc = $null
$failCount = 0
$lastFail = [datetime]::MinValue
$healthFails = 0
$lastHealthCheck = [datetime]::MinValue

# adopt existing mihomo/adapter on start
if (Test-LEUpstream $cfg) {
    $existM = Get-Process -Name mihomo -ErrorAction SilentlyContinue | Select-Object -First 1
    $existAd = Get-LETunAdapter $cfg
    if ($existM -and $existAd) {
        $tunProc = $existM
        if ($cfg.ip.disable_ipv6_on_tun) { Disable-NetAdapterBinding -Name $cfg.tun.adapter_name -ComponentID 'ms_tcpip6' -ErrorAction SilentlyContinue }
        Write-LELog $cfg "adopted existing mihomo pid=$($existM.Id) adapter=$($existAd.Name)"
    }
}

while ($true) {
    $up = Test-LEUpstream $cfg
    $adapter = Get-LETunAdapter $cfg

    if ($up -and -not $tunProc) {
        if ($failCount -ge [int]$cfg.supervisor.max_failures_in_10min -and ((Get-Date) - $lastFail).TotalMinutes -lt 10) {
            Write-LELog $cfg "paused after $failCount failures, waiting for cooldown"
            Start-Sleep -Seconds 5
            if ($Once) { break }
            continue
        }
        $tunProc = Start-Tun
        if (-not $tunProc) {
            $failCount++
            $lastFail = Get-Date
            $backoff = 5
            if ($failCount -le $cfg.supervisor.restart_backoff_s.Count) { $backoff = [int]$cfg.supervisor.restart_backoff_s[$failCount - 1] }
            Write-LELog $cfg "start failed ($failCount), backoff ${backoff}s"
            Start-Sleep -Seconds $backoff
        } else {
            $failCount = 0
            $healthFails = 0
        }
    }
    elseif (-not $up -and $tunProc) {
        Write-LELog $cfg 'upstream gone, stopping TUN'
        Stop-Tun $tunProc
        $tunProc = $null
        $failCount = 0
        $healthFails = 0
    }
    elseif ($tunProc -and $tunProc.HasExited) {
        Write-LELog $cfg 'mihomo exited unexpectedly, cleaning up'
        Stop-Tun $tunProc
        $tunProc = $null
    }
    elseif (-not $up -and -not $tunProc -and $adapter) {
        Write-LELog $cfg 'orphan TUN adapter found, cleaning up'
        Stop-Tun $null
    }
    elseif ($tunProc -and $up -and ((Get-Date) - $lastHealthCheck).TotalSeconds -ge [int]$cfg.supervisor.health_interval_s) {
        $lastHealthCheck = Get-Date
        if (Test-LEHealth $cfg) {
            $healthFails = 0
        } else {
            $healthFails++
            Write-LELog $cfg "health check failed ($healthFails/$($cfg.supervisor.fail_threshold))"
            if ($healthFails -ge [int]$cfg.supervisor.fail_threshold) {
                Write-LELog $cfg 'TUN unhealthy x threshold, restarting'
                Stop-Tun $tunProc
                $tunProc = $null
                $healthFails = 0
                $failCount++
                $lastFail = Get-Date
            }
        }
    }

    if ($Once) { break }
    Start-Sleep -Seconds 3
}

Write-LELog $cfg 'watcher exiting'
