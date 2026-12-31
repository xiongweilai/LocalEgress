#Requires -Version 5.1
<#
.SYNOPSIS
    First-time install of LocalEgress (Rust build) from a release folder.

.DESCRIPTION
    For a machine that has never had LocalEgress before. It:

      1. copies the release payload into the install root
         (`bin\app\LocalEgress.exe`, `LocalEgress.Service.exe`, `LocalEgress.Gui.exe`, `VERSION`, and
         `bin\clash-rs\*` for the B-plan core);
      2. registers the `LocalEgress` service with StartType **Manual** (demand) - it is started once
         here so the window has something to talk to, but it does not come back on its own after a
         reboot; starting it at logon stays an explicit choice (the window's autostart toggle);
      3. starts it once and waits for Running;
      4. writes the desktop / Start-menu shortcuts.

    It touches no network setting: routes, DNS, firewall and the tunnel are only changed when the
    operator asks for a takeover in the window.

    Upgrading an existing install is `scripts\cutover.ps1`, not this script.

.PARAMETER Release
    Release folder to install from. Defaults to the newest `dist\release-*` under the repo.

.PARAMETER Config
    Optional path to a `localegress.json` to seed `<InstallRoot>\config\localegress.json`. Without it
    an existing config is kept as is, and a fresh install starts from the built-in defaults.

.PARAMETER NoStart
    Register the service but do not start it now.

.PARAMETER DryRun
    Print what would be done; change nothing.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\install.ps1

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\install.ps1 -Release dist\release-6.1.2 -NoStart
#>
[CmdletBinding()]
param(
    [string]$Release = '',
    [string]$InstallRoot = (Join-Path $env:ProgramData 'LocalEgress'),
    [string]$Config = '',
    [switch]$NoStart,
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
$ServiceName = 'LocalEgress'
$DisplayName = 'LocalEgress Supervisor'
$repo = Split-Path -Parent $PSScriptRoot

function Write-Step([string]$text) { Write-Host ''; Write-Host "== $text" -ForegroundColor Cyan }
function Write-Ok([string]$text) { Write-Host "   ok   $text" }
function Write-Skip([string]$text) { Write-Host "   --   $text" -ForegroundColor DarkGray }

function Test-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    return (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not (Test-Admin) -and -not $DryRun) {
    Write-Host 'Requesting administrator privileges...'
    $arg = "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`""
    if ($Release) { $arg += " -Release `"$Release`"" }
    $arg += " -InstallRoot `"$InstallRoot`""
    if ($Config) { $arg += " -Config `"$Config`"" }
    if ($NoStart) { $arg += ' -NoStart' }
    try {
        $p = Start-Process -FilePath 'powershell.exe' -ArgumentList $arg -Verb RunAs -Wait -PassThru
        if ($p -and $null -ne $p.ExitCode) { exit $p.ExitCode }
        exit 0
    } catch {
        Write-Host ('Elevation cancelled or failed: ' + $_.Exception.Message)
        exit 1
    }
}

if (-not $Release) {
    $candidates = @(Get-ChildItem -LiteralPath (Join-Path $repo 'dist') -Directory -Filter 'release-*' -ErrorAction SilentlyContinue |
        Sort-Object Name -Descending)
    if ($candidates.Count -eq 0) { throw "no dist\release-* folder under $repo; build one with scripts\package.ps1 first" }
    $Release = $candidates[0].FullName
} elseif (-not (Test-Path -LiteralPath $Release)) {
    $Release = Join-Path $repo $Release
}
if (-not (Test-Path -LiteralPath $Release)) { throw "release folder not found: $Release" }

Write-Host "LocalEgress first install (DryRun=$DryRun)"
Write-Host "release     : $Release"
Write-Host "install root: $InstallRoot"

$required = @('VERSION', 'LocalEgress.exe', 'LocalEgress.Service.exe', 'LocalEgress.Gui.exe')
foreach ($name in $required) {
    if (-not (Test-Path -LiteralPath (Join-Path $Release $name))) { throw "release is missing $name" }
}
$version = (Get-Content -LiteralPath (Join-Path $Release 'VERSION') -Raw).Trim()
Write-Host "version     : $version"

$existing = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if ($existing) {
    if (-not $DryRun) {
        $msg = "service '$ServiceName' is already registered ($($existing.Status)). " +
            'Upgrading an install is scripts\cutover.ps1; removing it first is scripts\uninstall.ps1'
        throw $msg
    }
    Write-Host "note        : service '$ServiceName' already exists ($($existing.Status)); a real run would refuse (use cutover.ps1 / uninstall.ps1)" -ForegroundColor Yellow
}

# --- 1. copy payload -----------------------------------------------------------
Write-Step 'copy payload'
$appDir = Join-Path $InstallRoot 'bin\app'
$coreDir = Join-Path $InstallRoot 'bin\clash-rs'
if ($DryRun) {
    Write-Skip "would copy release -> $appDir"
    if (Test-Path -LiteralPath (Join-Path $Release 'clash-rs')) { Write-Skip "would copy clash-rs -> $coreDir" }
} else {
    New-Item -ItemType Directory -Force -Path $appDir | Out-Null
    foreach ($name in @('LocalEgress.exe', 'LocalEgress.Service.exe', 'LocalEgress.Gui.exe')) {
        Copy-Item -LiteralPath (Join-Path $Release $name) -Destination (Join-Path $appDir $name) -Force
    }
    Copy-Item -LiteralPath (Join-Path $Release 'VERSION') -Destination (Join-Path $InstallRoot 'VERSION') -Force
    Write-Ok "binaries -> $appDir"
    $coreSrc = Join-Path $Release 'clash-rs'
    if (Test-Path -LiteralPath $coreSrc) {
        New-Item -ItemType Directory -Force -Path $coreDir | Out-Null
        Copy-Item -Path (Join-Path $coreSrc '*') -Destination $coreDir -Force -Recurse
        Write-Ok "core payload -> $coreDir"
    } else {
        Write-Skip 'release carries no clash-rs\ folder; bin\clash-rs left as is'
    }
}

# --- 2. config (optional seed) -------------------------------------------------
Write-Step 'config'
$cfgDir = Join-Path $InstallRoot 'config'
$cfgFile = Join-Path $cfgDir 'localegress.json'
if ($Config) {
    if (-not (Test-Path -LiteralPath $Config)) { throw "config file not found: $Config" }
    if ($DryRun) {
        Write-Skip "would seed $cfgFile from $Config"
    } else {
        New-Item -ItemType Directory -Force -Path $cfgDir | Out-Null
        Copy-Item -LiteralPath $Config -Destination $cfgFile -Force
        Write-Ok "config seeded from $Config"
    }
} elseif (Test-Path -LiteralPath $cfgFile) {
    Write-Skip "existing config kept: $cfgFile"
} else {
    Write-Skip 'no config yet: the service starts from built-in defaults; choose the upstream in the window'
}

# --- 3. register the service as Manual (demand) --------------------------------
# sc.exe is picky about its `name= value` tokens: handing PowerShell an argument array makes it quote each
# token ("start= demand") and sc rejects the whole line with 1639. One pre-quoted command line through
# Start-Process is what actually works (verified on this machine: array -> 1639, single line -> 0).
function Invoke-ScLine([string]$line) {
    $p = Start-Process -FilePath $sc -ArgumentList $line -Wait -NoNewWindow -PassThru
    return $p.ExitCode
}

Write-Step 'register service (StartType Manual)'
$svcExe = Join-Path $appDir 'LocalEgress.Service.exe'
$sc = "$env:SystemRoot\System32\sc.exe"
if ($DryRun) {
    Write-Skip ("would run: sc create {0} binPath= `"{1}`" start= demand DisplayName= `"{2}`"" -f $ServiceName, $svcExe, $DisplayName)
} else {
    $code = Invoke-ScLine ("create {0} binPath= `"{1}`" start= demand `"DisplayName= {2}`"" -f $ServiceName, $svcExe, $DisplayName)
    if ($code -ne 0) { throw "sc create failed with exit code $code" }
    [void](Invoke-ScLine ("description {0} `"LocalEgress full-machine egress supervisor (start on demand)`"" -f $ServiceName))
    [void](Invoke-ScLine ("failure {0} reset= 86400 actions= restart/60000/restart/60000/restart/60000" -f $ServiceName))
    # Locale-safe check through CIM: SCM's own StartMode word is 'Manual' for a demand-start service.
    $registered = Get-CimInstance Win32_Service -Filter "Name='$ServiceName'" -ErrorAction SilentlyContinue
    if (-not $registered) { throw 'service was created but SCM does not list it' }
    if ($registered.StartMode -ne 'Manual') { throw "service StartMode is '$($registered.StartMode)', expected 'Manual'" }
    Write-Ok ("service registered: StartMode={0} (demand start)" -f $registered.StartMode)
}

# --- 4. start once -------------------------------------------------------------
Write-Step 'start service'
if ($NoStart) {
    Write-Skip 'skipped (-NoStart): the service stays Stopped until started on demand'
} elseif ($DryRun) {
    Write-Skip "would start $ServiceName and wait for Running"
} else {
    & $sc start $ServiceName | Out-Null
    $deadline = (Get-Date).AddSeconds(20)
    $state = ''
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 500
        $state = (& $sc query $ServiceName 2>&1 | Select-String 'STATE') -join ' '
        if ($state -match 'RUNNING') { break }
    }
    if ($state -match 'RUNNING') { Write-Ok 'service Running' }
    else { throw "service did not reach Running within 20 s: $state" }
}

# --- 5. shortcuts --------------------------------------------------------------
Write-Step 'shortcuts'
$gui = Join-Path $appDir 'LocalEgress.Gui.exe'
$shortcutDirs = @(
    (Join-Path $env:PUBLIC 'Desktop'),
    (Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs')
)
if ($DryRun) {
    Write-Skip "would write LocalEgress.lnk into: $($shortcutDirs -join '; ')"
} else {
    try {
        $ws = New-Object -ComObject WScript.Shell
        foreach ($dir in $shortcutDirs) {
            if (-not (Test-Path -LiteralPath $dir)) { continue }
            $lnk = $ws.CreateShortcut((Join-Path $dir 'LocalEgress.lnk'))
            $lnk.TargetPath = $gui
            $lnk.WorkingDirectory = $appDir
            $lnk.IconLocation = "$gui,0"
            $lnk.Description = 'LocalEgress 全机出口管理'
            $lnk.Save()
        }
        Write-Ok 'shortcuts written (Public Desktop + Start Menu)'
    } catch {
        Write-Host ('   warn shortcut creation failed: ' + $_.Exception.Message) -ForegroundColor Yellow
    }
}

Write-Host ''
Write-Host "install done: LocalEgress $version (service StartType = Manual)" -ForegroundColor Green
exit 0
