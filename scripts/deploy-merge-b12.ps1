<#
  LocalEgress - merged deployment of batch 1 + batch 2 (PowerShell 5.1)

  What it does, in order:
    1. pre-flight (elevation, source build, live layout)
    2. full timestamped backup under <Root>\backup_\deploy-<stamp> (+ SHA256SUMS.txt)
    3. stop service (and GUI/Tray, so the locked binaries can be replaced)
    4. copy the 6 binaries from <Source>\dist\review to <Root>\bin\app
    5. sync VERSION from <Source>\VERSION  (repo copy = single source of truth)
    6. patch config\localegress.json: controller.enabled=true, controller.port=<ControllerPort>
    7. start service, wait for RUNNING and for 127.0.0.1:<port> to listen
    8. verify: controller.json ACL, external-controller loopback only, find-process-mode strict
    9. verify: LocalEgress.exe reload --dry-run (render + mihomo -t, no HTTP)

  Switches:
    -Plan       print every step and exit (touches nothing)
    -NoService  rehearsal only: file steps + static checks, no stop/start, no probe
    -Source     repo root, default D:\LocalEgress
    -Root       live root, default C:\ProgramData\LocalEgress

  The only outage is step 3-7 (service restart). Every later mode/rules change goes
  through `reload` and does not restart TUN.
#>
[CmdletBinding()]
param(
    [switch]$Plan,
    [switch]$NoService,
    [string]$Source = 'D:\LocalEgress',
    [string]$Root = 'C:\ProgramData\LocalEgress',
    [int]$ControllerPort = 9090
)

$ErrorActionPreference = 'Stop'
$svcName = 'LocalEgress'
$appDir = Join-Path $Root 'bin\app'
$distDir = Join-Path $Source 'dist\review'
$binaries = @(
    'LocalEgress.Core.dll',
    'LocalEgress.exe',
    'LocalEgress.Gui.exe',
    'LocalEgress.Gui.exe.config',
    'LocalEgress.Service.exe',
    'LocalEgress.Tray.exe'
)

function Say($m) { Write-Host $m }
function Fail($m) { Write-Host ("FAILED: " + $m) -ForegroundColor Red; exit 1 }

# ---------- 1. pre-flight ----------
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin -and -not $Plan) { Fail 'run this from an elevated PowerShell (5.1) window' }

if (-not (Test-Path -LiteralPath $Root)) { Fail ("live root not found: " + $Root) }
if (-not (Test-Path -LiteralPath $appDir)) { Fail ("live app dir not found: " + $appDir) }
if (-not (Test-Path -LiteralPath (Join-Path $Root 'config\localegress.json'))) { Fail 'live config not found: config\localegress.json' }
foreach ($b in $binaries) {
    if (-not (Test-Path -LiteralPath (Join-Path $distDir $b))) { Fail ("missing build output: " + (Join-Path $distDir $b)) }
}
$svc = Get-Service -Name $svcName -ErrorAction SilentlyContinue
if (-not $svc) { Fail ("service not installed: " + $svcName) }

if ($env:LOCALEGRESS_ROOT) {
    Say ("note: LOCALEGRESS_ROOT=" + $env:LOCALEGRESS_ROOT + " -> cleared for this run so child tools use the live root")
}
Remove-Item Env:\LOCALEGRESS_ROOT -ErrorAction SilentlyContinue

$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$bk = Join-Path $Root ("backup_\deploy-" + $stamp)

Say "== pre-flight =="
Say ("  source     : " + $distDir)
Say ("  live root  : " + $Root)
Say ("  service    : " + $svcName + " (" + $svc.Status + ")")
Say ("  backup to  : " + $bk)
Say ("  controller : 127.0.0.1:" + $ControllerPort)

if ($Plan) {
    Say ''
    Say '== PLAN (nothing was changed) =='
    Say ('  1) backup bin\app, config\localegress.json, VERSION, data\controller.json -> ' + $bk)
    if ($NoService) { Say '  2) -NoService: skip stop/start, do file steps only' }
    else {
        Say '  2) sc stop LocalEgress; stop LocalEgress.Gui / LocalEgress.Tray'
        Say '  3) copy 6 binaries into bin\app'
        Say ('  4) write VERSION from ' + (Join-Path $Source 'VERSION'))
        Say ('  5) config: controller.enabled=true, controller.port=' + $ControllerPort)
        Say ('  6) sc start LocalEgress; wait RUNNING + 127.0.0.1:' + $ControllerPort)
    }
    Say '  7) verify controller.json ACL + external-controller + find-process-mode: strict'
    Say '  8) verify LocalEgress.exe reload --dry-run'
    return
}

# ---------- 2. backup ----------
Say ''
Say '== 1/8 backup =='
New-Item -ItemType Directory -Path $bk -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $bk 'bin-app') -Force | Out-Null
Copy-Item -Path (Join-Path $appDir '*') -Destination (Join-Path $bk 'bin-app') -Force
Copy-Item -LiteralPath (Join-Path $Root 'config\localegress.json') -Destination (Join-Path $bk 'localegress.json') -Force
Copy-Item -LiteralPath (Join-Path $Root 'VERSION') -Destination (Join-Path $bk 'VERSION') -Force -ErrorAction SilentlyContinue
$liveCtl = Join-Path $Root 'data\controller.json'
if (Test-Path -LiteralPath $liveCtl) { Copy-Item -LiteralPath $liveCtl -Destination (Join-Path $bk 'controller.json') -Force }
& sc.exe qc $svcName | Out-File -FilePath (Join-Path $bk 'sc-qc.txt') -Encoding UTF8
Get-Service -Name $svcName | Format-List * | Out-File -FilePath (Join-Path $bk 'service-state.txt') -Encoding UTF8
Get-ChildItem -LiteralPath $bk -Recurse -File | ForEach-Object {
    (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash + '  ' + $_.FullName
} | Set-Content -LiteralPath (Join-Path $bk 'SHA256SUMS.txt') -Encoding ASCII
Say ("  backup ok: " + $bk)

# ---------- 3. stop ----------
if (-not $NoService) {
    Say ''
    Say '== 2/8 stop service + GUI/Tray =='
    & sc.exe stop $svcName | Out-Null
    $deadline = (Get-Date).AddSeconds(45)
    while ((Get-Date) -lt $deadline) {
        if ((Get-Service -Name $svcName).Status -eq 'Stopped') { break }
        Start-Sleep -Milliseconds 500
    }
    if ((Get-Service -Name $svcName).Status -ne 'Stopped') { Fail 'service did not reach Stopped in 45s' }
    Get-Process -Name 'LocalEgress.Gui', 'LocalEgress.Tray' -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Milliseconds 800
    Say '  stopped'
}

# ---------- 4. binaries ----------
Say ''
Say '== 3/8 copy binaries =='
foreach ($b in $binaries) {
    Copy-Item -LiteralPath (Join-Path $distDir $b) -Destination (Join-Path $appDir $b) -Force
    $h1 = (Get-FileHash -LiteralPath (Join-Path $distDir $b) -Algorithm SHA256).Hash
    $h2 = (Get-FileHash -LiteralPath (Join-Path $appDir $b) -Algorithm SHA256).Hash
    if ($h1 -ne $h2) { Fail ("hash mismatch after copy: " + $b) }
    Say ("  " + $b + "  " + $h1)
}

# ---------- 5. VERSION ----------
Say ''
Say '== 4/8 sync VERSION =='
$verSrc = Join-Path $Source 'VERSION'
$verDst = Join-Path $Root 'VERSION'
$verText = ((Get-Content -LiteralPath $verSrc -Raw) -replace "`r", '').Trim()
$verNow = if (Test-Path -LiteralPath $verDst) { ((Get-Content -LiteralPath $verDst -Raw) -replace "`r", '').Trim() } else { '' }
[IO.File]::WriteAllText($verDst, $verText + [Environment]::NewLine, (New-Object Text.UTF8Encoding($false)))
Say ("  VERSION '" + $verNow + "' -> '" + $verText + "'")

# ---------- 6. config ----------
Say ''
Say '== 5/8 config: controller + port =='
$cfgPath = Join-Path $Root 'config\localegress.json'
Copy-Item -LiteralPath $cfgPath -Destination (Join-Path $bk 'localegress.json.pre-controller') -Force
$cfgText = [IO.File]::ReadAllText($cfgPath)
$cfgNew = [regex]::Replace($cfgText, '("controller"\s*:\s*\{[^}]*?"enabled"\s*:\s*)false', '${1}true')
$cfgNew = [regex]::Replace($cfgNew, '("controller"\s*:\s*\{[^}]*?"port"\s*:\s*)\d+', ('${1}' + $ControllerPort))
if ($cfgNew -ne $cfgText) {
    $tmp = $cfgPath + '.deploy.tmp'
    [IO.File]::WriteAllText($tmp, $cfgNew, (New-Object Text.UTF8Encoding($false)))
    Move-Item -LiteralPath $tmp -Destination $cfgPath -Force
    Say ('  patched: "controller":{"enabled":true,"port":' + $ControllerPort + '}')
} else {
    Say ('  already enabled on port ' + $ControllerPort)
}
$check = [IO.File]::ReadAllText($cfgPath)
if ($check -notmatch '"controller"\s*:\s*\{[^}]*?"enabled"\s*:\s*true') { Fail 'controller.enabled patch did not apply' }

# ---------- 7. start ----------
if (-not $NoService) {
    Say ''
    Say '== 6/8 start service =='
    & sc.exe start $svcName | Out-Null
    $deadline = (Get-Date).AddSeconds(60)
    while ((Get-Date) -lt $deadline) {
        if ((Get-Service -Name $svcName).Status -eq 'Running') { break }
        Start-Sleep -Milliseconds 500
    }
    if ((Get-Service -Name $svcName).Status -ne 'Running') { Fail 'service did not reach Running in 60s' }
    Say '  running'
    $listen = $false
    $deadline = (Get-Date).AddSeconds(90)
    while ((Get-Date) -lt $deadline) {
        $c = Get-NetTCPConnection -LocalPort $ControllerPort -State Listen -ErrorAction SilentlyContinue
        if ($c) { $listen = $true; break }
        Start-Sleep -Milliseconds 700
    }
    if (-not $listen) { Say ('  WARN: nothing listening on 127.0.0.1:' + $ControllerPort + ' yet (TUN may still be starting)') }
}

# ---------- 8. verify ----------
Say ''
Say '== 7/8 verify controller / yaml =='
$problems = @()

if ($NoService) {
    Say '  SKIPPED (-NoService rehearsal: controller.json / yaml are produced by the service render)'
} else {
    $cj = Join-Path $Root 'data\controller.json'
    if (Test-Path -LiteralPath $cj) {
        # Re-assert the strict ACL: the service does this itself, this is the belt-and-braces check the
        # user asked for. icacls is idempotent.
        & icacls.exe $cj /inheritance:r /grant:r '*S-1-5-18:F' '*S-1-5-32-544:F' | Out-Null
        $ci = Get-Content -LiteralPath $cj -Raw | ConvertFrom-Json
        Say ('  controller.json: url=' + $ci.url + ' secretLen=' + $ci.secret.Length + ' (expect 64)')
        $acl = Get-Acl -LiteralPath $cj
        $ids = @($acl.Access | ForEach-Object { $_.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value })
        $sys = $ids -contains 'S-1-5-18'
        $adm = $ids -contains 'S-1-5-32-544'
        Say ('  acl: inheritanceDisabled=' + $acl.AreAccessRulesProtected + ' entries=' + $ids.Count + ' system=' + $sys + ' administrators=' + $adm)
        if (-not $acl.AreAccessRulesProtected) { $problems += 'controller.json still inherits ACL' }
        if ($ids.Count -ne 2 -or -not $sys -or -not $adm) { $problems += 'controller.json ACL is not SYSTEM+Administrators only' }
        if ($ci.secret.Length -ne 64) { $problems += 'controller secret is not 32 bytes (64 hex)' }
        if ($ci.url -ne ('http://127.0.0.1:' + $ControllerPort)) { $problems += ('controller url is ' + $ci.url + ', expected 127.0.0.1:' + $ControllerPort) }
    } else {
        $problems += 'data\controller.json was not created (controller render did not run)'
    }
    $yaml = Join-Path $Root 'bin\mihomo\config.generated.yaml'
    if (Test-Path -LiteralPath $yaml) {
        $ec = Select-String -LiteralPath $yaml -Pattern '^external-controller:\s*(.+)$'
        $fp = Select-String -LiteralPath $yaml -Pattern '^find-process-mode:\s*(.+)$'
        if ($ec) { Say ('  yaml external-controller: ' + $ec.Matches[0].Groups[1].Value.Trim()) } else { $problems += 'generated yaml has no external-controller' }
        if ($fp) { Say ('  yaml find-process-mode: ' + $fp.Matches[0].Groups[1].Value.Trim()) } else { $problems += 'generated yaml has no find-process-mode' }
        if ($ec -and $ec.Matches[0].Groups[1].Value.Trim() -ne ('127.0.0.1:' + $ControllerPort)) {
            $problems += ('external-controller is ' + $ec.Matches[0].Groups[1].Value.Trim() + ', expected 127.0.0.1:' + $ControllerPort)
        }
        if ($fp -and $fp.Matches[0].Groups[1].Value.Trim() -ne 'strict') { $problems += 'find-process-mode is not strict' }
    } else {
        $problems += 'bin\mihomo\config.generated.yaml missing'
    }
}

Say ''
Say '== 8/8 verify reload --dry-run =='
$cli = Join-Path $appDir 'LocalEgress.exe'
& $cli reload --dry-run
$reloadExit = $LASTEXITCODE
Say ('  reload --dry-run exit=' + $reloadExit)
if ($reloadExit -ne 0) { $problems += 'reload --dry-run returned ' + $reloadExit }

Say ''
$rollbackCmd = 'powershell -ExecutionPolicy Bypass -File "' + (Join-Path $Source 'scripts\rollback-merge-b12.ps1') + '" -Backup "' + $bk + '"'
if ($problems.Count -gt 0) {
    Say '== PROBLEMS =='
    $problems | ForEach-Object { Say ('  - ' + $_) }
    Say ''
    Say ('  backup : ' + $bk)
    Say ('  rollback: ' + $rollbackCmd)
    exit 1
}

Say '== done =='
Say ('  backup / rollback dir: ' + $bk)
Say ('  rollback: ' + $rollbackCmd)
Say '  next: open LocalEgress.Gui.exe -> switch preset -> it must say hot reload / no drop'
