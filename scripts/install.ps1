param([switch]$DryRun, [switch]$SkipStart, [switch]$TasksOnly)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')

$cfg = Get-LEConfig
$root = $cfg.paths.root
$guardVbs = Join-Path $PSScriptRoot 'guard-hidden.vbs'
$keepVbs = Join-Path $PSScriptRoot 'keepalive-hidden.vbs'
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

    # VERSION: the repo copy (D:\LocalEgress\VERSION) is the single source of truth. VersionConflictGuard
    # compares the VERSION text of every running LocalEgress.* process, so the live root must carry the
    # of it, or a fresh build reports a version conflict against the previous install.
    $versionSrc = Join-Path (Split-Path $PSScriptRoot -Parent) 'VERSION'
    $versionDst = Join-Path $root 'VERSION'
    if (Test-Path -LiteralPath $versionSrc) {
        $versionText = ((Get-Content -LiteralPath $versionSrc -Raw) -replace "`r", '').Trim()
        $versionNow = if (Test-Path -LiteralPath $versionDst) { ((Get-Content -LiteralPath $versionDst -Raw) -replace "`r", '').Trim() } else { '' }
        if ($DryRun) {
            Write-Host "  DRY-RUN: VERSION $versionNow -> $versionText ($versionDst)"
        }
        elseif ($versionNow -eq $versionText) {
            Write-Host "  VERSION already $versionText"
        }
        else {
            # WriteAllText keeps the existing file (and its inherited ACL) instead of re-copying it.
            [IO.File]::WriteAllText($versionDst, $versionText + [Environment]::NewLine, (New-Object Text.UTF8Encoding($false)))
            Write-Host "  VERSION synced: '$versionNow' -> '$versionText'"
        }
    }
    else {
        Write-Host "  WARN: VERSION not found at $versionSrc; live VERSION left untouched"
    }

    $cli = Join-Path $root 'bin\app\LocalEgress.exe'
    if (-not (Test-Path -LiteralPath $cli)) { throw "CLI missing: $cli. Build or install the Windows service package first." }
    if ($DryRun) {
        Write-Host "  DRY-RUN: LocalEgress.exe install (Windows service + user proxy tasks)"
        return
    }
    & $cli install
    if ($LASTEXITCODE -ne 0) { throw "LocalEgress service installation failed: $LASTEXITCODE" }
    return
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
$cmds += ,@('Proxy guardian (user)', "wscript.exe //B `"$guardVbs`"", '/sc', 'ONLOGON', '/delay', '0000:05', '/rl', 'HIGHEST')
$cmds += ,@('Keepalive (user)', "wscript.exe //B `"$keepVbs`"", '/sc', 'MINUTE', '/mo', '5', '/rl', 'HIGHEST')

foreach ($c in $cmds) {
    $desc = $c[0]
    $tr = $c[1]
    $taskArgs = $c[2..($c.Count - 1)]
    $taskName = switch ($desc) { 'Proxy guardian (user)' { $guardTask } default { $keepTask } }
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
    $toStart += $guardTask
    $toStart += $keepTask
    foreach ($t in $toStart) { & schtasks.exe /run /tn $t 2>&1 | Out-Null }
    Write-Host "  tasks started"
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
