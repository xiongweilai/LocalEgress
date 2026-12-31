<#
.SYNOPSIS
    Preview or perform the switch from the shipped C# build (1.1.7) to the Rust build.

.DESCRIPTION
    The switch replaces three binaries under <InstallRoot>\bin\app and retires the files the Rust build does
    not have. Everything else - config\, data\, the service registration, the root VERSION file - is left
    exactly as it is.

    A B-plan release also carries a `clash-rs\` folder (fork core, A-plan original binary, wintun.dll,
    LICENSE). That folder is installed to <InstallRoot>\bin\clash-rs\, backed up to backup\clash-rs\ and
    restored by -Rollback like the app files. An A-plan release without the folder leaves bin\clash-rs alone.

    Without a switch this script is READ ONLY. It prints what it would back up, what it would replace, what
    it would retire, where the rollback command is, and the verification commands to run afterwards. It
    creates no directory, copies no file and does not talk to the service.

    With -Apply (Administrator, run by hand) it:
      1. refuses to continue unless the release folder holds all three binaries,
      2. backs up every file in <InstallRoot>\bin\app to <InstallRoot>\backup\cutover-<stamp>\,
      3. writes a manifest so -Rollback can undo exactly this switch,
      4. stops the service if it happens to be running, copies the three binaries, retires the C#-only
         files into the backup, starts the service again,
      5. prints the one-line rollback command.

    With -Rollback it restores the newest (or -Backup <dir>) cutover backup: retired and replaced files are
    copied back and files the switch added are deleted.

    Nothing here edits the firewall, the proxy settings or the user's config.

.PARAMETER Apply
    Perform the switch. Requires an elevated shell; refused otherwise.

.PARAMETER Rollback
    Undo the newest cutover backup (or the one named by -Backup).

.PARAMETER Release
    The release folder to install. Defaults to the newest dist\release-* next to this script's parent.

.PARAMETER InstallRoot
    The data root of the installed product. Default C:\ProgramData\LocalEgress.

.PARAMETER Backup
    With -Rollback: the cutover backup folder to restore. With -Apply: where to put this switch's backup.
    Default for -Apply is <InstallRoot>\backup\cutover-<stamp>.

.PARAMETER KeepVersion
    Do not touch <InstallRoot>\VERSION. By default the switch writes the release folder's own version into it,
    because the file is what the install reports and the C# build wrote 1.1.7 there.

.PARAMETER Version
    The version string written on -Apply. Default: whatever the release folder's VERSION file says (2.3.1 for
    dist\release-2.3.1), so the file the install reports can never lag behind the binaries that were copied.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\cutover.ps1
    Read-only preview.

.EXAMPLE
    # elevated shell
    powershell -ExecutionPolicy Bypass -File scripts\cutover.ps1 -Apply

.EXAMPLE
    # elevated shell, back to C# 1.1.7
    powershell -ExecutionPolicy Bypass -File scripts\cutover.ps1 -Rollback
#>
[CmdletBinding()]
param(
    [switch]$Apply,
    [switch]$Rollback,
    [string]$Release,
    [string]$InstallRoot = 'C:\ProgramData\LocalEgress',
    [string]$Backup,
    [switch]$KeepVersion,
    [string]$Version = ''
)

$ErrorActionPreference = 'Stop'
$ServiceName = 'LocalEgress'
$AppDirName = 'app'

# The Rust build ships three executables; the binary names on disk are the ones the service registration
# and the Start menu already point at.
$Binaries = @(
    @{ Source = 'LocalEgress.exe';         Target = 'LocalEgress.exe';         Role = 'CLI / installer helper' },
    @{ Source = 'LocalEgress.Service.exe';  Target = 'LocalEgress.Service.exe';  Role = 'service (SCM entry)' },
    @{ Source = 'LocalEgress.Gui.exe';      Target = 'LocalEgress.Gui.exe';      Role = 'desktop UI' }
)
# Files the C# build needs and the Rust build does not. Retired into the backup, never deleted outright.
$Retired = @('LocalEgress.Core.dll', 'LocalEgress.Tray.exe', 'LocalEgress.Gui.exe.config')

# B plan: the fork core payload lives in a `clash-rs\` subfolder of the release and is installed to
# <InstallRoot>\bin\clash-rs\. Releases without that subfolder (A-plan packages) leave the core folder alone.
$CoreFolder = 'clash-rs'
$CoreBinaries = @(
    @{ Source = 'LocalEgress-Engine.exe'; Target = 'LocalEgress-Engine.exe'; Role = 'fork core (B plan)' },
    @{ Source = 'clash-rs-orig.exe';      Target = 'clash-rs-orig.exe';      Role = 'untouched A-plan binary (level-2 rollback)' },
    @{ Source = 'wintun.dll';             Target = 'wintun.dll';             Role = 'Wintun 0.14.1 amd64' },
    @{ Source = 'LICENSE';                Target = 'LICENSE';                Role = 'clash-rs Apache-2.0 license' }
)

function Write-Head([string]$text) {
    Write-Host ''
    Write-Host "== $text" -ForegroundColor Cyan
}

function Write-Note([string]$text) {
    Write-Host "   $text"
}

function Write-Err([string]$text) {
    Write-Host ("   " + $text) -ForegroundColor Red
}

function Test-Admin {
    $identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object System.Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([System.Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Get-SizeText([long]$bytes) {
    if ($bytes -ge 1MB) { return ('{0:N2} MB' -f ($bytes / 1MB)) }
    if ($bytes -ge 1KB) { return ('{0:N1} KB' -f ($bytes / 1KB)) }
    return "$bytes B"
}

# ---------------------------------------------------------------------------
# Permissions and shortcuts (2.2.6: a default UAC box must open the GUI cleanly)
# ---------------------------------------------------------------------------

# Sensitive tree stays locked to SYSTEM + Administrators only. The only ACEs we add are read/traverse
# for BUILTIN\Users on the paths an unelevated Explorer has to walk to resolve a shortcut, read its
# icon and launch the elevated exe:
#   * install root: traverse only, (NP) so the read right does not propagate to children;
#   * bin\ and bin\app\: inherited read/execute for objects and containers.
# data\, config\, backup\, logs\ and the secret files under them are deliberately never touched.
function Grant-UserRead {
    param([string]$Path, [string]$Flags)
    if (-not (Test-Path -LiteralPath $Path)) {
        Write-Note "skip (absent): $Path"
        return
    }
    icacls $Path /grant:r ("BUILTIN\Users:" + $Flags) | Out-Null
    Write-Note ("granted BUILTIN\Users " + $Flags + " -> " + $Path)
}

# Overwrite a shortcut so it points straight at the installed GUI exe (not at a scheduled task), and
# set the RunAsAdministrator bit. The bit lives in the second LinkFlags byte (offset 0x15); the
# RunAsUser/RunAsAdmin flag is 0x2000, which is 0x20 in that high byte.
function Repair-Shortcut {
    param([string]$LinkPath, [string]$Target, [string]$WorkDir, [string]$Icon, [string]$Description)
    if (-not (Test-Path -LiteralPath $LinkPath)) {
        Write-Note "shortcut absent, will create: $LinkPath"
    }
    $sh = New-Object -ComObject WScript.Shell
    $lnk = $sh.CreateShortcut($LinkPath)
    $lnk.TargetPath = $Target
    $lnk.Arguments = ""
    $lnk.WorkingDirectory = $WorkDir
    $lnk.IconLocation = $Icon
    $lnk.Description = $Description
    $lnk.Save()

    $bytes = [System.IO.File]::ReadAllBytes($LinkPath)
    if ($bytes.Length -gt 0x15) {
        $bytes[0x15] = $bytes[0x15] -bor 0x20
        [System.IO.File]::WriteAllBytes($LinkPath, $bytes)
    }
    Write-Note ("shortcut repaired: " + $LinkPath)
}

function Repair-InstallShortcuts {
    param([string]$AppDir)
    $target = Join-Path $AppDir 'LocalEgress.Gui.exe'
    $icon = $target + ',0'
    $description = 'LocalEgress 全机出口管理'

    # Common Start Menu (all users).
    $startMenu = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\LocalEgress.lnk'
    Repair-Shortcut -LinkPath $startMenu -Target $target -WorkDir $AppDir -Icon $icon -Description $description

    # Every interactive desktop that already carries a LocalEgress shortcut: the stale desktop link
    # used to run a (disabled) scheduled task; it is replaced with the exe directly.
    $desktops = @()
    $userProfiles = Join-Path $env:SystemDrive 'Users'
    if (Test-Path -LiteralPath $userProfiles) {
        $desktops += Get-ChildItem -LiteralPath $userProfiles -Directory -ErrorAction SilentlyContinue |
            ForEach-Object { Join-Path $_.FullName 'Desktop' }
    }
    $desktops += (Join-Path $env:Public 'Desktop')
    foreach ($desktop in $desktops) {
        $link = Join-Path $desktop 'LocalEgress.lnk'
        if (Test-Path -LiteralPath $link) {
            Repair-Shortcut -LinkPath $link -Target $target -WorkDir $AppDir -Icon $icon -Description $description
        }
    }
}

function Get-ServiceImagePath {
    $key = "HKLM:\SYSTEM\CurrentControlSet\Services\$ServiceName"
    if (-not (Test-Path -LiteralPath $key)) { return $null }
    $value = (Get-ItemProperty -LiteralPath $key -Name ImagePath -ErrorAction SilentlyContinue).ImagePath
    if ($null -eq $value) { return $null }
    return $value.Trim('"')
}

# Bring the installed service up after a cutover/rollback, and wait explicitly for Running.
# Earlier releases only started it when it had been Running before the swap: a service that was already
# stopped (or transitional) was left Stopped after the upgrade, so the GUI showed a dead controller until
# the user started it by hand. Now: if the service exists and is not already Running/Starting, start it.
# StartPending/StopPending keep waiting; a missing service or a timeout fails loudly with the log path.
function Ensure-ServiceStarted {
    $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    if (-not $service) {
        Write-Note "service '$ServiceName' not registered; leaving it stopped"
        return
    }
    if ($service.Status -eq 'Running' -or $service.Status -eq 'StartPending') {
        Write-Note ("service already " + $service.Status)
        return
    }
    Write-Head 'start service'
    try {
        Start-Service -Name $ServiceName -ErrorAction Stop
    } catch {
        $logDir = Join-Path $InstallRoot 'data\logs'
        Write-Err ("service '" + $ServiceName + "' failed to start: " + $_.Exception.Message)
        Write-Err ("logs dir : " + $logDir)
        throw ("service " + $ServiceName + " could not start after cutover; see " + $logDir)
    }
    $deadline = (Get-Date).AddSeconds(20)
    $started = $false
    while ((Get-Date) -lt $deadline) {
        $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
        if ($service -and $service.Status -eq 'Running') { $started = $true; break }
        Start-Sleep -Milliseconds 500
    }
    if (-not $started) {
        $logDir = Join-Path $InstallRoot 'data\logs'
        $watchLog = Join-Path $logDir 'watcher.log'
        Write-Err ("service '" + $ServiceName + "' did not report Running within 20s after the upgrade.")
        Write-Err ("logs dir  : " + $logDir)
        Write-Err ("watch log : " + $watchLog)
        throw ("service " + $ServiceName + " failed to come up after cutover; see " + $logDir)
    }
    Write-Note 'started'
}

function Resolve-Release([string]$requested) {
    if ($requested) {
        if (-not (Test-Path -LiteralPath $requested)) { throw "release folder not found: $requested" }
        return (Resolve-Path -LiteralPath $requested).Path
    }
    $repo = Split-Path -Parent $PSScriptRoot
    $candidates = @(Get-ChildItem -LiteralPath (Join-Path $repo 'dist') -Directory -Filter 'release-*' -ErrorAction SilentlyContinue |
        Sort-Object Name -Descending)
    if ($candidates.Count -eq 0) {
        throw "no dist\release-* folder under $repo; build one first (see the R6 packaging step)"
    }
    return $candidates[0].FullName
}

function Get-ReleaseFiles([string]$dir) {
    $rows = @()
    foreach ($binary in $Binaries) {
        $path = Join-Path $dir $binary.Source
        $exists = Test-Path -LiteralPath $path
        $length = 0
        $hash = ''
        if ($exists) {
            $item = Get-Item -LiteralPath $path
            $length = $item.Length
            $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.Substring(0, 16).ToLowerInvariant()
        }
        $rows += [pscustomobject]@{
            Source = $binary.Source
            Target = $binary.Target
            Role = $binary.Role
            Exists = $exists
            Bytes = $length
            Size = (Get-SizeText $length)
            Sha = $hash
        }
    }
    return $rows
}

# The B-plan core payload is optional as a folder: when the release has no `clash-rs\` subfolder the
# package is an A-plan one and this returns an empty list, leaving <InstallRoot>\bin\clash-rs untouched.
function Get-CoreFiles([string]$dir) {
    $rows = @()
    $folder = Join-Path $dir $CoreFolder
    if (-not (Test-Path -LiteralPath $folder)) { return $rows }
    foreach ($binary in $CoreBinaries) {
        $path = Join-Path $folder $binary.Source
        $exists = Test-Path -LiteralPath $path
        $length = 0
        $hash = ''
        if ($exists) {
            $item = Get-Item -LiteralPath $path
            $length = $item.Length
            $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.Substring(0, 16).ToLowerInvariant()
        }
        $rows += [pscustomobject]@{
            Source = $binary.Source
            Target = $binary.Target
            Role = $binary.Role
            Exists = $exists
            Bytes = $length
            Size = (Get-SizeText $length)
            Sha = $hash
        }
    }
    return $rows
}

function Show-Current([string]$appDir) {
    $installedVersion = Join-Path $InstallRoot 'VERSION'
    if (Test-Path -LiteralPath $installedVersion) {
        Write-Note ("installed VERSION : " + (Get-Content -LiteralPath $installedVersion -TotalCount 1))
    } else {
        Write-Note 'installed VERSION : (absent)'
    }
    $image = Get-ServiceImagePath
    if ($image) { Write-Note "service ImagePath : $image" } else { Write-Note "service ImagePath : (service $ServiceName not registered)" }
    $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    if ($service) {
        Write-Note ("service state     : " + $service.Status + " / " + $service.StartType)
    } else {
        Write-Note 'service state     : (not installed)'
    }
    if (Test-Path -LiteralPath $appDir) {
        $files = @(Get-ChildItem -LiteralPath $appDir -File | Sort-Object Name)
        Write-Note ("current app dir   : " + $appDir + " (" + $files.Count + " files)")
        foreach ($file in $files) {
            Write-Note ("  {0,-28} {1,10}  {2}" -f $file.Name, (Get-SizeText $file.Length), $file.LastWriteTime.ToString('yyyy-MM-dd HH:mm'))
        }
    } else {
        Write-Note ("current app dir   : " + $appDir + " (absent)")
    }
}

# ---------------------------------------------------------------------------
# Preview (also the body of -Apply, which prints it before doing anything)
# ---------------------------------------------------------------------------

# The version the install will report. -Version wins; otherwise the release folder's own VERSION file, so the
# number written into <InstallRoot>\VERSION cannot lag behind the binaries that were just copied (2.3.0 shipped
# with a hardcoded default and wrote 2.3.0 over a 2.3.1 install - the service then logged version=2.3.0).
function Get-ReleaseVersion([string]$releaseDir) {
    if ($Version) { return $Version.Trim() }
    $file = Join-Path $releaseDir 'VERSION'
    if (Test-Path -LiteralPath $file) {
        $text = (Get-Content -LiteralPath $file -TotalCount 1).Trim()
        if ($text) { return $text }
    }
    return '0.0.0'
}

function Show-Plan([string]$releaseDir, [string]$appDir, [string]$backupDir, [bool]$writable, [string]$coreDir, $coreRows) {
    Write-Head 'release'
    Write-Note "folder : $releaseDir"
    $versionFile = Join-Path $releaseDir 'VERSION'
    if (Test-Path -LiteralPath $versionFile) {
        Write-Note ("VERSION: " + (Get-Content -LiteralPath $versionFile -TotalCount 1))
    } else {
        Write-Note 'VERSION: (absent)'
    }
    $rows = Get-ReleaseFiles $releaseDir
    Write-Note ''
    Write-Note ("{0,-24} {1,-24} {2,10}  {3,-16} {4}" -f 'source', 'target', 'size', 'sha256[:16]', 'role')
    foreach ($row in $rows) {
        $flag = ''
        if (-not $row.Exists) { $flag = '  <- MISSING' }
        Write-Note ("{0,-24} {1,-24} {2,10}  {3,-16} {4}{5}" -f $row.Source, $row.Target, $row.Size, $row.Sha, $row.Role, $flag)
    }
    if ($coreRows.Count -gt 0) {
        Write-Note ''
        Write-Note ("core payload -> " + $coreDir)
        foreach ($row in $coreRows) {
            $flag = ''
            if (-not $row.Exists) { $flag = '  <- MISSING' }
            Write-Note ("{0,-24} {1,-24} {2,10}  {3,-16} {4}{5}" -f ($CoreFolder + '\' + $row.Source), $row.Target, $row.Size, $row.Sha, $row.Role, $flag)
        }
    } else {
        Write-Note ''
        Write-Note 'core payload: (absent from release - A-plan package, bin\clash-rs left untouched)'
    }
    $missing = @($rows | Where-Object { -not $_.Exists }) + @($coreRows | Where-Object { -not $_.Exists })
    if ($missing.Count -gt 0) {
        Write-Note ''
        Write-Note ("REFUSED: " + $missing.Count + " binary/binaries missing from the release folder.")
    }

    Write-Head 'what changes'
    foreach ($row in $rows) {
        $target = Join-Path $appDir $row.Target
        $action = 'create'
        if (Test-Path -LiteralPath $target) { $action = 'replace' }
        Write-Note ("{0,-10} {1}" -f $action, $row.Target)
    }
    foreach ($row in $coreRows) {
        $target = Join-Path $coreDir $row.Target
        $action = 'create'
        if (Test-Path -LiteralPath $target) { $action = 'replace' }
        Write-Note ("{0,-10} {1}" -f $action, ('bin\' + $CoreFolder + '\' + $row.Target))
    }
    foreach ($name in $Retired) {
        $path = Join-Path $appDir $name
        if (Test-Path -LiteralPath $path) {
            Write-Note ("{0,-10} {1}  (C#-only file, moved into the backup)" -f 'retire', $name)
        }
    }
    Write-Note ("{0,-10} {1}  (config, data, logs, install layout all untouched)" -f 'keep', "$InstallRoot\config, $InstallRoot\data")
    $installedVersion = Join-Path $InstallRoot 'VERSION'
    $currentVersion = '(absent)'
    if (Test-Path -LiteralPath $installedVersion) { $currentVersion = (Get-Content -LiteralPath $installedVersion -TotalCount 1).Trim() }
    if ($KeepVersion) {
        Write-Note ("{0,-10} {1}  (stays {2}, -KeepVersion)" -f 'keep', 'VERSION', $currentVersion)
    } else {
        Write-Note ("{0,-10} {1}  ({2} -> {3})" -f 'set', 'VERSION', $currentVersion, (Get-ReleaseVersion $releaseDir))
    }

    Write-Head 'backup'
    Write-Note "destination : $backupDir"
    if (Test-Path -LiteralPath $appDir) {
        $files = @(Get-ChildItem -LiteralPath $appDir -File)
        $total = 0
        foreach ($file in $files) { $total += $file.Length }
        Write-Note ("contents    : " + $files.Count + " files, " + (Get-SizeText $total) + " (every file in the app dir)")
    } else {
        Write-Note 'contents    : (app dir absent - nothing to back up)'
    }
    if ($coreRows.Count -gt 0) {
        if (Test-Path -LiteralPath $coreDir) {
            $coreFiles = @(Get-ChildItem -LiteralPath $coreDir -File)
            $coreTotal = 0
            foreach ($file in $coreFiles) { $coreTotal += $file.Length }
            Write-Note ("core        : " + $coreFiles.Count + " files, " + (Get-SizeText $coreTotal) + " under " + $coreDir + " -> " + (Join-Path $backupDir $CoreFolder))
        } else {
            Write-Note ("core        : " + $coreDir + " (absent - nothing to back up, it will be created)")
        }
    }
    Write-Note ("manifest    : " + (Join-Path $backupDir 'cutover-manifest.json'))
    Write-Note ("rollback    : " + 'powershell -ExecutionPolicy Bypass -File ' + $PSCommandPath + ' -Rollback' + " -Backup `"$backupDir`"")

    Write-Head 'permissions & shortcuts (on Apply)'
    Write-Note ("grant RX : " + $InstallRoot + "  (Users: traverse only, NP)")
    Write-Note ("grant RX : " + (Join-Path $InstallRoot 'bin') + ", " + $appDir + ", " + (Join-Path $InstallRoot ('bin\' + $CoreFolder)) + "  (Users: OI)(CI)(RX)")
    Write-Note "locked   : data\, config\, backup\, logs\ and secret files keep SYSTEM + Administrators only"
    Write-Note ("shortcuts: common Start Menu + existing desktop LocalEgress.lnk -> GUI exe, RunAsAdmin")

    Write-Head 'after switching, verify'
    $verify = Join-Path $InstallRoot 'scripts\verify.ps1'
    if (Test-Path -LiteralPath $verify) {
        Write-Note ("powershell -ExecutionPolicy Bypass -File `"" + $verify + "`"")
        Write-Note 'expected: 10/10 PASS in normal mode, 11/11 with the hotspot up (hotspotCompat in status.json decides).'
    } else {
        Write-Note "verify.ps1 not found under $InstallRoot\scripts (the C# install ships it there)."
    }
    Write-Note ("status file : " + (Join-Path $InstallRoot 'data\status.json') + "  (leaseId/leasePhase/counters written by the Rust service)")
    if (-not $writable) {
        Write-Note ''
        Write-Note 'This was a preview. Nothing was created, copied or stopped.'
    }
}

function Invoke-Apply([string]$releaseDir, [string]$appDir, [string]$backupDir, [string]$coreDir, $coreRows) {
    if (-not (Test-Admin)) {
        throw 'Apply needs an elevated shell (Run as administrator). Nothing was changed.'
    }
    $rows = Get-ReleaseFiles $releaseDir
    $missing = @($rows | Where-Object { -not $_.Exists }) + @($coreRows | Where-Object { -not $_.Exists })
    if ($missing.Count -gt 0) {
        throw ('release folder is incomplete (' + (($missing | ForEach-Object { $_.Source }) -join ', ') + '); nothing was changed.')
    }
    if (-not (Test-Path -LiteralPath $appDir)) {
        throw "app dir not found: $appDir - this script switches an existing install, it does not create one."
    }
    if (Test-Path -LiteralPath $backupDir) {
        throw "backup folder already exists: $backupDir (choose another -Backup)"
    }

    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
    New-Item -ItemType Directory -Path $backupDir -Force | Out-Null

    # 1. Back up every file first. A backup that only covers what we think we replace is not a backup.
    Write-Head 'backup'
    $backedUp = @()
    foreach ($file in @(Get-ChildItem -LiteralPath $appDir -File)) {
        Copy-Item -LiteralPath $file.FullName -Destination (Join-Path $backupDir $file.Name) -Force
        $backedUp += $file.Name
        Write-Note ("saved " + $file.Name)
    }
    $installedVersion = Join-Path $InstallRoot 'VERSION'
    if (Test-Path -LiteralPath $installedVersion) {
        Copy-Item -LiteralPath $installedVersion -Destination (Join-Path $backupDir 'VERSION') -Force
        $backedUp += 'VERSION'
    }
    # The core folder is backed up the same way, into backup\clash-rs\, before anything is replaced. A
    # first B-plan install may find no core folder at all; every file that is there is still saved.
    $coreBackedUp = @()
    if ($coreRows.Count -gt 0 -and (Test-Path -LiteralPath $coreDir)) {
        $coreBackupDir = Join-Path $backupDir $CoreFolder
        New-Item -ItemType Directory -Path $coreBackupDir -Force | Out-Null
        foreach ($file in @(Get-ChildItem -LiteralPath $coreDir -File)) {
            Copy-Item -LiteralPath $file.FullName -Destination (Join-Path $coreBackupDir $file.Name) -Force
            $coreBackedUp += $file.Name
            Write-Note ("saved core " + $file.Name)
        }
    }

    $added = @()
    $replaced = @()
    foreach ($row in $rows) {
        $target = Join-Path $appDir $row.Target
        if (Test-Path -LiteralPath $target) { $replaced += $row.Target } else { $added += $row.Target }
    }
    $coreAdded = @()
    $coreReplaced = @()
    foreach ($row in $coreRows) {
        $target = Join-Path $coreDir $row.Target
        if (Test-Path -LiteralPath $target) { $coreReplaced += $row.Target } else { $coreAdded += $row.Target }
    }
    $retired = @($Retired | Where-Object { Test-Path -LiteralPath (Join-Path $appDir $_) })
    $manifest = [pscustomobject]@{
        stamp = $stamp
        release = $releaseDir
        installRoot = $InstallRoot
        serviceName = $ServiceName
        added = $added
        replaced = $replaced
        retired = $retired
        backedUp = $backedUp
        coreAdded = $coreAdded
        coreReplaced = $coreReplaced
        coreBackedUp = $coreBackedUp
    }
    $manifest | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $backupDir 'cutover-manifest.json') -Encoding UTF8
    Write-Note ("manifest written, " + $backedUp.Count + " files backed up")

    # 2. Stop the service, but only if it is there: a stopped or absent service is not a reason to abort.
    $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    if ($service -and $service.Status -eq 'Running') {
        Write-Head 'stop service'
        Stop-Service -Name $ServiceName -Force
        (Get-Service -Name $ServiceName).WaitForStatus('Stopped', [TimeSpan]::FromSeconds(20))
        Write-Note 'stopped'
    }

    # 3. Copy the three binaries and retire the C#-only files.
    Write-Head 'install'
    foreach ($row in $rows) {
        $target = Join-Path $appDir $row.Target
        Copy-Item -LiteralPath (Join-Path $releaseDir $row.Source) -Destination $target -Force
        Write-Note ("installed " + $row.Target)
    }
    foreach ($name in $retired) {
        Write-Note ("retired " + $name + " (still in the backup)")
        Remove-Item -LiteralPath (Join-Path $appDir $name) -Force
    }
    # 3a. B-plan core payload -> bin\clash-rs\. Created on first install; later switches replace in place.
    if ($coreRows.Count -gt 0) {
        if (-not (Test-Path -LiteralPath $coreDir)) {
            New-Item -ItemType Directory -Path $coreDir -Force | Out-Null
            Write-Note ("created " + $coreDir)
        }
        foreach ($row in $coreRows) {
            Copy-Item -LiteralPath (Join-Path (Join-Path $releaseDir $CoreFolder) $row.Source) -Destination (Join-Path $coreDir $row.Target) -Force
            Write-Note ("installed bin\" + $CoreFolder + "\" + $row.Target)
        }
    }

    # 3b. Add read/traverse ACEs for BUILTIN\Users on the paths an unelevated Explorer walks to
    # resolve the shortcut and read the icon. data\, config\, backup\, logs\ and the secret files
    # under them are deliberately left on the locked SYSTEM + Administrators only DACL.
    Grant-UserRead $InstallRoot '(NP)(RX)'
    Grant-UserRead (Join-Path $InstallRoot 'bin') '(OI)(CI)(RX)'
    Grant-UserRead $appDir '(OI)(CI)(RX)'

    # The three exes themselves must carry RX: a directory's (OI)(CI) inheritance does not reach a file that
    # was already copied in (or whose DACL was locked). The 2.2.6 cutover granted the directory but not the
    # exes, so the GUI still opened with "cannot access the specified device, path or file". Grant each exe
    # directly. data\, config\, backup\, logs\ and the secret files under them stay locked to SYSTEM + Admins.
    foreach ($binary in $Binaries) {
        Grant-UserRead (Join-Path $appDir $binary.Target) '(RX)'
    }
    if ($coreRows.Count -gt 0 -and (Test-Path -LiteralPath $coreDir)) {
        Grant-UserRead $coreDir '(OI)(CI)(RX)'
        foreach ($binary in $CoreBinaries) {
            Grant-UserRead (Join-Path $coreDir $binary.Target) '(RX)'
        }
    }

    # 3c. Repair the Start Menu and desktop shortcuts: direct to the GUI exe, RunAsAdmin, dropping the
    # stale link that ran the disabled scheduled task.
    Repair-InstallShortcuts -AppDir $appDir

    if (-not $KeepVersion) {
        $newVersion = Get-ReleaseVersion $releaseDir
        Set-Content -LiteralPath (Join-Path $InstallRoot 'VERSION') -Value $newVersion -Encoding ASCII
        Write-Note ("VERSION set to " + $newVersion)
    } else {
        Write-Note 'VERSION left alone (-KeepVersion)'
    }

    # 4. Bring the service back up (see Ensure-ServiceStarted): start it if it exists and is not already
    # Running/Starting, then poll explicitly for Running. A previously-stopped service is not left stopped
    # after the upgrade, and a timeout fails loudly with the log path instead of an empty success.
    Ensure-ServiceStarted

    Write-Head 'done'
    Write-Note ("backup   : " + $backupDir)
    Write-Note ("rollback : powershell -ExecutionPolicy Bypass -File `"" + $PSCommandPath + "`" -Rollback -Backup `"" + $backupDir + "`"")
    Write-Note ("status   : " + (Join-Path $InstallRoot 'data\status.json'))
}

function Invoke-Rollback([string]$backupDir, [string]$appDir) {
    if (-not (Test-Admin)) {
        throw 'Rollback needs an elevated shell (Run as administrator). Nothing was changed.'
    }
    if (-not $backupDir) {
        $root = Join-Path $InstallRoot 'backup'
        $candidates = @(Get-ChildItem -LiteralPath $root -Directory -Filter 'cutover-*' -ErrorAction SilentlyContinue |
            Sort-Object Name -Descending)
        if ($candidates.Count -eq 0) { throw "no cutover backup under $root; nothing to roll back" }
        $backupDir = $candidates[0].FullName
    }
    if (-not (Test-Path -LiteralPath $backupDir)) { throw "backup folder not found: $backupDir" }
    $manifestPath = Join-Path $backupDir 'cutover-manifest.json'
    if (-not (Test-Path -LiteralPath $manifestPath)) { throw "no cutover-manifest.json in $backupDir; refusing to guess what to restore" }
    $manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json

    Write-Head 'rollback'
    Write-Note ("from    : " + $backupDir)
    Write-Note ("switch  : " + $manifest.stamp + " -> " + $manifest.release)

    $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    if ($service -and $service.Status -eq 'Running') {
        Stop-Service -Name $ServiceName -Force
        (Get-Service -Name $ServiceName).WaitForStatus('Stopped', [TimeSpan]::FromSeconds(20))
        Write-Note 'service stopped'
    }

    foreach ($name in $manifest.backedUp) {
        if ($name -eq 'VERSION') { continue }
        Copy-Item -LiteralPath (Join-Path $backupDir $name) -Destination (Join-Path $appDir $name) -Force
        Write-Note ("restored " + $name)
    }
    foreach ($name in $manifest.added) {
        $path = Join-Path $appDir $name
        if (Test-Path -LiteralPath $path) {
            Remove-Item -LiteralPath $path -Force
            Write-Note ("removed " + $name + " (did not exist before the switch)")
        }
    }
    if (Test-Path -LiteralPath (Join-Path $backupDir 'VERSION')) {
        Copy-Item -LiteralPath (Join-Path $backupDir 'VERSION') -Destination (Join-Path $InstallRoot 'VERSION') -Force
        Write-Note 'restored VERSION'
    }

    # Core folder, when this switch touched it. Manifests written before the B plan have no core keys and
    # simply skip this block. Files added on first install are removed again; saved files are copied back.
    $manifestNames = @($manifest.PSObject.Properties | ForEach-Object { $_.Name })
    if ($manifestNames -contains 'coreAdded' -or $manifestNames -contains 'coreBackedUp') {
        $coreDir = Join-Path $InstallRoot ('bin\' + $CoreFolder)
        $coreBackupDir = Join-Path $backupDir $CoreFolder
        if (Test-Path -LiteralPath $coreBackupDir) {
            if (-not (Test-Path -LiteralPath $coreDir)) { New-Item -ItemType Directory -Path $coreDir -Force | Out-Null }
            foreach ($file in @(Get-ChildItem -LiteralPath $coreBackupDir -File)) {
                Copy-Item -LiteralPath $file.FullName -Destination (Join-Path $coreDir $file.Name) -Force
                Write-Note ("restored core " + $file.Name)
            }
        }
        if ($manifestNames -contains 'coreAdded') {
            foreach ($name in @($manifest.coreAdded)) {
                $path = Join-Path $coreDir $name
                if (Test-Path -LiteralPath $path) {
                    Remove-Item -LiteralPath $path -Force
                    Write-Note ("removed core " + $name + " (did not exist before the switch)")
                }
            }
        }
    }

    Ensure-ServiceStarted
    Write-Head 'done'
    Write-Note 'the C# build is in place again; the backup folder is kept for the record.'
}

# ---------------------------------------------------------------------------
# Entry
# ---------------------------------------------------------------------------
$appDir = Join-Path $InstallRoot ('bin\' + $AppDirName)
$coreDir = Join-Path $InstallRoot ('bin\' + $CoreFolder)

if ($Apply -and $Rollback) { throw '-Apply and -Rollback are mutually exclusive' }

if ($Rollback) {
    Invoke-Rollback -backupDir $Backup -appDir $appDir
    return
}

$releaseDir = Resolve-Release $Release
$coreRows = @(Get-CoreFiles $releaseDir)
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$backupDir = $Backup
if (-not $backupDir) { $backupDir = Join-Path $InstallRoot ('backup\cutover-' + $stamp) }

$mode = 'DryRun (read-only preview)'
if ($Apply) { $mode = 'Apply' }
Write-Host ''
Write-Host "LocalEgress cutover - $mode" -ForegroundColor Yellow
Write-Note ("shell      : PowerShell " + $PSVersionTable.PSVersion.ToString())
Write-Note ("elevated   : " + (Test-Admin))
Write-Note ("install    : $InstallRoot")
Write-Note ("app dir    : $appDir")
Write-Note ("core dir   : $coreDir")
Show-Current $appDir
Show-Plan -releaseDir $releaseDir -appDir $appDir -backupDir $backupDir -writable:$Apply -coreDir $coreDir -coreRows $coreRows

if ($Apply) {
    Invoke-Apply -releaseDir $releaseDir -appDir $appDir -backupDir $backupDir -coreDir $coreDir -coreRows $coreRows
}
