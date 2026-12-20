# rollback.ps1 — restore bin\app and scripts from a previous installation copy.
#
# Preview first, by design: with no switch this script only prints what it *would* replace.
# Add -Apply to execute. -WhatIf / -DryRun are accepted as explicit aliases of the preview mode.
#
# What it touches:  <root>\bin\app\*.exe|*.dll|*.config  and  <root>\scripts\*.ps1|*.vbs
# What it never touches: data\ (status, journals, logs, controller.json), config\ (unless -IncludeConfig),
#                        bin\mihomo\ (the core and its geo files), firewall rules, routes, the proxy registry.
# Nothing is deleted: files present in the destination but absent from the backup are kept and listed.
#
# Example:
#   # preview only (safe, read-only)
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\rollback.ps1 -BackupPath C:\ProgramData\LocalEgress\backup_before_rollback_20261220-163000
#   # execute
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\rollback.ps1 -BackupPath <dir> -Apply

param(
    [Parameter(Mandatory = $true)][string]$BackupPath,
    [string]$Root = 'C:\ProgramData\LocalEgress',
    [switch]$Apply,
    [switch]$WhatIf,
    [switch]$DryRun,
    [switch]$IncludeConfig,
    [switch]$SkipServiceControl
)

$ErrorActionPreference = 'Stop'

function Fail([string]$msg) { Write-Host ("rollback: " + $msg); exit 2 }
function Info([string]$msg) { Write-Host ("rollback: " + $msg) }

# ---- resolve paths ------------------------------------------------------------------------------
$backup = (Resolve-Path -LiteralPath $BackupPath -ErrorAction SilentlyContinue)
if (-not $backup) { Fail "backup path not found: $BackupPath" }
$backup = $backup.Path.TrimEnd('\')
$rootPath = [IO.Path]::GetFullPath($Root).TrimEnd('\')
if (-not (Test-Path -LiteralPath $rootPath)) { Fail "installation root not found: $rootPath" }
if ([string]::Equals($backup, $rootPath, [StringComparison]::OrdinalIgnoreCase)) { Fail 'backup path cannot be the installation root itself' }

$srcApp = Join-Path $backup 'bin\app'
if (-not (Test-Path -LiteralPath $srcApp)) {
    $nested = Join-Path $backup 'LocalEgress\bin\app'
    if (Test-Path -LiteralPath $nested) { $backup = Join-Path $backup 'LocalEgress'; $srcApp = $nested }
}
if (-not (Test-Path -LiteralPath $srcApp)) { Fail "no bin\app under $backup; point -BackupPath at a copy that contains bin\app" }

$dstApp = Join-Path $rootPath 'bin\app'
$srcScripts = Join-Path $backup 'scripts'
$dstScripts = Join-Path $rootPath 'scripts'
$srcConfig = Join-Path $backup 'config'
$dstConfig = Join-Path $rootPath 'config'

$appPatterns = @('*.exe', '*.dll', '*.config')
$scriptPatterns = @('*.ps1', '*.vbs')

function Get-SourceFiles([string]$dir, [string[]]$patterns) {
    if (-not (Test-Path -LiteralPath $dir)) { return @() }
    $list = @()
    foreach ($p in $patterns) { $list += @(Get-ChildItem -LiteralPath $dir -Filter $p -File -ErrorAction SilentlyContinue) }
    return $list
}

$plan = @()
foreach ($f in (Get-SourceFiles $srcApp $appPatterns)) {
    $plan += [pscustomobject]@{ Kind = 'bin\app'; Source = $f.FullName; Target = (Join-Path $dstApp $f.Name); Size = $f.Length }
}
foreach ($f in (Get-SourceFiles $srcScripts $scriptPatterns)) {
    $plan += [pscustomobject]@{ Kind = 'scripts'; Source = $f.FullName; Target = (Join-Path $dstScripts $f.Name); Size = $f.Length }
}
if ($IncludeConfig) {
    foreach ($f in (Get-SourceFiles $srcConfig @('*.json'))) {
        $plan += [pscustomobject]@{ Kind = 'config'; Source = $f.FullName; Target = (Join-Path $dstConfig $f.Name); Size = $f.Length }
    }
}
if ($plan.Count -eq 0) { Fail "backup contains no files to restore: $backup" }

function Get-HashSafe([string]$path) {
    try { if (Test-Path -LiteralPath $path) { return (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash } } catch { }
    return ''
}

$apply = $Apply -and -not $WhatIf -and -not $DryRun

# ---- version comparison -------------------------------------------------------------------------
$srcVersion = ''
$dstVersion = ''
foreach ($candidate in @((Join-Path $backup 'VERSION'), (Join-Path $srcApp 'VERSION'))) {
    if (Test-Path -LiteralPath $candidate) { $srcVersion = (Get-Content -LiteralPath $candidate -Raw).Trim(); break }
}
$dstVersionFile = Join-Path $rootPath 'VERSION'
if (Test-Path -LiteralPath $dstVersionFile) { $dstVersion = (Get-Content -LiteralPath $dstVersionFile -Raw).Trim() }

Info ("backup  : " + $backup)
Info ("target  : " + $rootPath)
Info ("version : installed '" + $dstVersion + "' -> backup '" + $srcVersion + "'")
Info ("mode    : " + $(if ($apply) { 'APPLY' } else { 'PREVIEW (pass -Apply to execute)' }))
Write-Host ''

$replaceCount = 0
$addCount = 0
$sameCount = 0
$lines = @()
foreach ($item in ($plan | Sort-Object Kind, Target)) {
    $exists = Test-Path -LiteralPath $item.Target
    $srcHash = Get-HashSafe $item.Source
    $dstHash = if ($exists) { Get-HashSafe $item.Target } else { '' }
    $state = if (-not $exists) { 'ADD' } elseif ($srcHash -eq $dstHash) { 'same' } else { 'REPLACE' }
    switch ($state) {
        'ADD' { $addCount++ }
        'REPLACE' { $replaceCount++ }
        default { $sameCount++ }
    }
    $rel = $item.Target.Substring($rootPath.Length + 1)
    $lines += ("  {0,-8} {1} ({2:N0} B)" -f $state, $rel, $item.Size)
}
$lines | ForEach-Object { Write-Host $_ }

# files that exist on the target but not in the backup: listed, never deleted
$keep = @()
foreach ($pair in @(@{ Src = $srcApp; Dst = $dstApp; Pat = $appPatterns }, @{ Src = $srcScripts; Dst = $dstScripts; Pat = $scriptPatterns })) {
    foreach ($f in (Get-SourceFiles $pair.Dst $pair.Pat)) {
        if (-not (Test-Path -LiteralPath (Join-Path $pair.Src $f.Name))) {
            $keep += $f.FullName.Substring($rootPath.Length + 1)
        }
    }
}
Write-Host ''
Info ("files   : {0} replace, {1} add, {2} unchanged" -f $replaceCount, $addCount, $sameCount)
if ($keep.Count -gt 0) {
    Info ("kept    : {0} file(s) only in the installed copy (not deleted)" -f $keep.Count)
    $keep | Select-Object -First 10 | ForEach-Object { Write-Host ("  keep     " + $_) }
    if ($keep.Count -gt 10) { Write-Host ("  keep     ... " + ($keep.Count - 10) + " more") }
}
Info 'untouched: data\ (status, journals, logs, controller.json), bin\mihomo\, firewall rules, routes, proxy registry'

if (-not $apply) {
    Write-Host ''
    Info 'preview only — nothing was changed. Re-run with -Apply to restore.'
    exit 0
}

# ---- apply ---------------------------------------------------------------------------------------
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Fail 'apply needs an elevated shell (bin\app is ACL-locked to SYSTEM + Administrators)'
}

$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$safety = Join-Path $rootPath ("backup_before_rollback_" + $stamp)
New-Item -ItemType Directory -Path (Join-Path $safety 'bin\app') -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $safety 'scripts') -Force | Out-Null
Get-SourceFiles $dstApp $appPatterns | Copy-Item -Destination (Join-Path $safety 'bin\app') -Force
Get-SourceFiles $dstScripts $scriptPatterns | Copy-Item -Destination (Join-Path $safety 'scripts') -Force
if (Test-Path -LiteralPath $dstVersionFile) { Copy-Item -LiteralPath $dstVersionFile -Destination $safety -Force }
Info ("safety copy: " + $safety)

$service = 'LocalEgress'
$wasRunning = $false
if (-not $SkipServiceControl) {
    $q = & sc.exe query $service 2>&1
    if ($LASTEXITCODE -eq 0) {
        $wasRunning = (($q -join ' ') -match 'RUNNING')
        if ($wasRunning) {
            Info 'stopping service...'
            & sc.exe stop $service 2>&1 | Out-Null
            for ($i = 0; $i -lt 30; $i++) {
                Start-Sleep -Milliseconds 700
                $s = (& sc.exe query $service 2>&1) -join ' '
                if ($s -match 'STOPPED' -or $s -match '1060') { break }
            }
        }
    } else {
        Info 'service not installed; restoring files only'
    }
} else {
    Info 'service control skipped (-SkipServiceControl); files may be locked'
}

$copied = 0
$failed = @()
foreach ($item in $plan) {
    try {
        $dir = Split-Path -Parent $item.Target
        if (-not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }
        Copy-Item -LiteralPath $item.Source -Destination $item.Target -Force
        $copied++
    } catch {
        $failed += ("{0}: {1}" -f $item.Target, $_.Exception.Message)
    }
}
Info ("restored {0}/{1} file(s)" -f $copied, $plan.Count)
if ($failed.Count -gt 0) {
    $failed | ForEach-Object { Write-Host ("  failed   " + $_) }
}

if (-not $SkipServiceControl -and $wasRunning) {
    Info 'starting service...'
    & sc.exe start $service 2>&1 | Out-Null
    Start-Sleep -Seconds 2
    $s = (& sc.exe query $service 2>&1) -join ' '
    if ($s -match 'RUNNING') { Info 'service RUNNING' } else { Write-Host 'rollback: service is not RUNNING; check data\logs\watcher.log' }
}

Write-Host ''
Info 'done. The proxy guard (scripts\proxy-guard.ps1) picks the restored script up at next logon.'
if ($failed.Count -gt 0) { exit 1 }
exit 0
