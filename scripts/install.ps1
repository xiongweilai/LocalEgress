param([switch]$DryRun, [switch]$SkipStart, [switch]$TasksOnly)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')

$cfg = Get-LEConfig
$root = $cfg.paths.root
$watcher = Join-Path $PSScriptRoot 'watcher.ps1'
$guardVbs = Join-Path $PSScriptRoot 'guard-hidden.vbs'
$keepVbs = Join-Path $PSScriptRoot 'keepalive-hidden.vbs'
$tunTask = 'LocalEgress-TUN-Auto'
$guardTask = 'LocalEgress-ProxyGuard'
$keepTask = 'LocalEgress-ProxyGuard-KeepAlive'

Write-Host "LocalEgress install (DryRun=$DryRun)"
Write-Host "  root: $root"

if (-not $TasksOnly) {
    if (-not (Test-Path (Get-LEMihomoExe $cfg))) {
        throw "mihomo.exe missing: $(Get-LEMihomoExe $cfg). Run scripts\fetch-core.ps1 -FromLocal <dir> first."
    }
    $rendered = Render-LEMihomoConfig $cfg
    $test = Test-LEMihomoConfig $cfg
    if (-not $test.Ok) { throw "mihomo config test failed: $($test.Output)" }
    Write-Host "  config rendered: $rendered"
    Write-Host "  mihomo -t: OK"
}

function Patch-Task($name) {
    $p = Join-Path $env:TEMP "le_$name.xml"
    & schtasks.exe /query /tn $name /xml 2>&1 | Out-File $p -Encoding Unicode
    $x = Get-Content $p -Raw
    if ($x -notmatch '<ExecutionTimeLimit>') { $x = $x -replace '(<Settings>)', '$1<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>' }
    else { $x = $x -replace '<ExecutionTimeLimit>[^<]*</ExecutionTimeLimit>', '<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>' }
    if ($x -notmatch 'RestartOnFailure') { $x = $x -replace '(<Settings>)', '$1<RestartOnFailure><Interval>PT1M</Interval><Count>3</Count></RestartOnFailure>' }
    $x = $x -replace '<DisallowStartIfOnBatteries>true</DisallowStartIfOnBatteries>', '<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>'
    $x = $x -replace '<StopIfGoingOnBatteries>true</StopIfGoingOnBatteries>', '<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>'
    [IO.File]::WriteAllText($p, $x, (New-Object Text.UnicodeEncoding($false, $true)))
    & schtasks.exe /create /tn $name /xml $p /f 2>&1 | Out-Null
}

$cmds = @()
if (-not $TasksOnly) {
    $cmds += ,@('TUN 看门狗 (SYSTEM)', "powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$watcher`"", '/sc', 'ONLOGON', '/ru', 'SYSTEM', '/rl', 'HIGHEST')
}
$cmds += ,@('代理管家 (用户)', "wscript.exe //B `"$guardVbs`"", '/sc', 'ONLOGON', '/delay', '0000:05')
$cmds += ,@('保活 (用户)', "wscript.exe //B `"$keepVbs`"", '/sc', 'MINUTE', '/mo', '5')

foreach ($c in $cmds) {
    $desc = $c[0]
    $tr = $c[1]
    $taskArgs = $c[2..($c.Count - 1)]
    $taskName = switch ($desc) { 'TUN 看门狗 (SYSTEM)' { $tunTask } '代理管家 (用户)' { $guardTask } default { $keepTask } }
    Write-Host "  task: $taskName"
    if ($DryRun) { Write-Host ("    DRY-RUN: schtasks /create /tn {0} /tr {1} {2} /f" -f $taskName, $tr, ($taskArgs -join ' ')); continue }
    & schtasks.exe /create /tn $taskName /tr $tr @taskArgs /f 2>&1 | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "failed to create task $taskName" }
    Patch-Task $taskName
}

if ($SkipStart -or $DryRun) {
    Write-Host "  start skipped"
} else {
    $toStart = @()
    if (-not $TasksOnly) { $toStart += $tunTask }
    $toStart += $guardTask
    $toStart += $keepTask
    foreach ($t in $toStart) { & schtasks.exe /run /tn $t 2>&1 | Out-Null }
    Write-Host "  tasks started"
    if (-not $TasksOnly) {
        Write-Host "  waiting for TUN (max 30s)"
        $ok = $false
        for ($i = 0; $i -lt 15; $i++) {
            Start-Sleep -Seconds 2
            if ((Get-LETunAdapter $cfg) -and (Test-LEUpstream $cfg)) { $ok = $true; break }
        }
        Write-Host ("  TUN ready: {0}" -f $ok)
    }
}

Write-Host "install done"

# Optional tray/GUI at logon (prefer the full GUI)
$trayExe = Join-Path $root 'bin\app\LocalEgress.Gui.exe'
$trayArgs = ' --tray'
if (-not (Test-Path $trayExe)) {
    $trayExe = Join-Path $root 'bin\app\LocalEgress.Tray.exe'
    $trayArgs = ''
}
if (Test-Path $trayExe) {
    if ($DryRun) {
        Write-Host ("  DRY-RUN: schtasks /create /tn LocalEgress-Tray /tr `"{0}{1}`" /sc ONLOGON /f" -f $trayExe, $trayArgs)
    } else {
        & schtasks.exe /create /tn 'LocalEgress-Tray' /tr ("`"{0}`"{1}" -f $trayExe, $trayArgs) /sc ONLOGON /rl HIGHEST /f 2>&1 | Out-Null
        & schtasks.exe /run /tn 'LocalEgress-Tray' 2>&1 | Out-Null
        Write-Host "  tray/GUI task: LocalEgress-Tray"
    }
}
