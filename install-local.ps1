param(
    [switch]$DryRun,
    [switch]$NoInstall,
    [switch]$NoPrompt,
    [string]$Target = (Join-Path $env:ProgramData 'LocalEgress')
)

$ErrorActionPreference = 'Stop'
$source = $PSScriptRoot
$svcName = 'LocalEgress'
$logPath = Join-Path $env:TEMP 'LocalEgress-install.log'

$script:backupDir = $null
$script:targetExisted = $false
$script:removeTargetOnRollback = $false
$script:rollbackArmed = $false
$script:oldServiceWasRunning = $false
$script:oldServicePath = ''
$script:serviceInstalled = $false

function Test-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    $p = New-Object Security.Principal.WindowsPrincipal($id)
    return $p.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Write-Log([string]$m) {
    $line = "$(Get-Date -Format o) $m"
    Write-Host $line
    try { Add-Content -LiteralPath $logPath -Value $line -Encoding UTF8 } catch { }
}

function Test-LocalPort([int]$port) {
    $c = New-Object Net.Sockets.TcpClient
    try {
        $ar = $c.BeginConnect('127.0.0.1', $port, $null, $null)
        if (-not $ar.AsyncWaitHandle.WaitOne(400)) { return $false }
        $c.EndConnect($ar)
        return $true
    } catch { return $false } finally { try { $c.Close() } catch { } }
}

function Get-TunAdapters {
    try {
        Get-NetAdapter -ErrorAction SilentlyContinue |
            Where-Object { $_.Status -eq 'Up' -and (
                $_.Name -match 'TAP|TUN|WireGuard|Wintun|Mihomo|Clash|sing-box|v2ray|OpenVPN|Tailscale|ZeroTier' -or
                $_.InterfaceDescription -match 'TAP|TUN|WireGuard|Wintun|Mihomo|Clash|sing-box|v2ray|OpenVPN|Tailscale|ZeroTier'
            ) -and $_.Name -notmatch 'LocalEgress' } |
            ForEach-Object { "{0}  ({1})" -f $_.Name, $_.InterfaceDescription }
    } catch { }
}

function Get-VpnProcesses {
    try {
        Get-Process -ErrorAction SilentlyContinue |
            Where-Object { $_.ProcessName -match 'clash|verge|v2ray|xray|sing-box|mihomo|nekoray|shadow|trojan|hysteria|warp|openvpn|wireguard|tailscale' } |
            Select-Object -ExpandProperty ProcessName -Unique
    } catch { }
}

function Show-Preflight {
    Add-Type -AssemblyName System.Windows.Forms -ErrorAction SilentlyContinue
    if (-not ('System.Windows.Forms.MessageBox' -as [type])) {
        Write-Log 'WARN: WinForms unavailable; preflight prompt skipped'
        return $true
    }
    $adapters = @(Get-TunAdapters)
    $procs = @(Get-VpnProcesses)
    $proxyText = 'unknown'
    try {
        $p = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings' -ErrorAction SilentlyContinue
        if ($p -and $p.ProxyEnable -eq 1) { $proxyText = 'ON ' + $p.ProxyServer }
        else { $proxyText = 'OFF' }
    } catch { }
    $aText = 'none detected (still verify inside the VPN client)'
    if ($adapters.Count -gt 0) { $aText = ($adapters -join "`r`n  ") }
    $pText = 'none detected'
    if ($procs.Count -gt 0) { $pText = ($procs -join ', ') }
    $text = @"
LocalEgress pre-install check

1) Start the target VPN client first and let it expose an HTTP/SOCKS5 port on this machine (127.0.0.1).
   The installer scans by itself; if nothing answers it lets you start the client and retry.

2) Turn off its TUN / global takeover / system proxy and keep only the local proxy port.
   Two TUNs fighting over the default route either break the network or block the takeover.

TUN/VPN adapters found:
  $aText

VPN processes found: $pText
System proxy: $proxyText

TUN/global/system proxy are off - continue with the install?
"@
    $r = [System.Windows.Forms.MessageBox]::Show($text, 'LocalEgress pre-install check',
        [System.Windows.Forms.MessageBoxButtons]::YesNo,
        [System.Windows.Forms.MessageBoxIcon]::Warning,
        [System.Windows.Forms.MessageBoxDefaultButton]::Button2)
    return ($r -eq [System.Windows.Forms.DialogResult]::Yes)
}

function Get-VersionRoot([string]$exePath) {
    if ([string]::IsNullOrWhiteSpace($exePath)) { return $null }
    try {
        $dir = [IO.DirectoryInfo]([IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($exePath)))
        for ($i = 0; $null -ne $dir -and $i -lt 6; $i++) {
            if (Test-Path -LiteralPath (Join-Path $dir.FullName 'VERSION')) { return $dir.FullName }
            $dir = $dir.Parent
        }
    } catch { }
    return $null
}

function Get-LocalEgressVersionConflicts {
    $currentVersion = (Get-Content -LiteralPath (Join-Path $source 'VERSION') -Raw -Encoding UTF8).Trim().Trim([char]0xFEFF)
    $targetApp = [IO.Path]::GetFullPath((Join-Path $Target 'bin\app')).TrimEnd('\')
    $rows = @()
    try {
        $processes = @(Get-CimInstance -ClassName Win32_Process -Filter "Name='LocalEgress.Gui.exe' OR Name='LocalEgress.Tray.exe'" -ErrorAction Stop)
    } catch {
        throw ('could not check running LocalEgress UI processes: ' + $_.Exception.Message)
    }
    foreach ($proc in $processes) {
        $path = [string]$proc.ExecutablePath
        $root = Get-VersionRoot $path
        $version = ''
        if ($root) {
            try { $version = (Get-Content -LiteralPath (Join-Path $root 'VERSION') -Raw -Encoding UTF8).Trim().Trim([char]0xFEFF) } catch { }
        }
        $isTargetProcess = -not [string]::IsNullOrWhiteSpace($path) -and
            ($path.StartsWith($targetApp + '\', [StringComparison]::OrdinalIgnoreCase) -or
             [string]::Equals([IO.Path]::GetFullPath($path), $targetApp, [StringComparison]::OrdinalIgnoreCase))
        if ($isTargetProcess -or [string]::IsNullOrWhiteSpace($path) -or [string]::IsNullOrWhiteSpace($version) -or $version -ne $currentVersion) {
            $label = if ($version) { $version } else { 'version unknown' }
            $rows += [pscustomobject]@{ Name = $proc.Name; Id = $proc.ProcessId; Version = $label; Path = $(if ($path) { $path } else { 'path unreadable' }) }
        }
    }
    return $rows
}

function Show-RetryPrompt {
    Add-Type -AssemblyName System.Windows.Forms -ErrorAction SilentlyContinue
    if (-not ('System.Windows.Forms.MessageBox' -as [type])) { return $false }
    $text = "No local HTTP/SOCKS5 proxy port answered.`r`n`r`nStart the VPN client and open its local proxy port, then press Retry.`r`n`r`nUsually that is:`r`n- Clash / Verge / Mihomo: turn on Mixed Port`r`n- v2rayN: enable the local SOCKS5 listener (often 10808)`r`n- sing-box: enable a mixed inbound (often 2080)`r`n- Shadowsocks: enable the local SOCKS5 port (often 1080)"
    $r = [System.Windows.Forms.MessageBox]::Show($text, 'LocalEgress - no upstream found',
        [System.Windows.Forms.MessageBoxButtons]::RetryCancel,
        [System.Windows.Forms.MessageBoxIcon]::Warning,
        [System.Windows.Forms.MessageBoxDefaultButton]::Button1)
    return ($r -eq [System.Windows.Forms.DialogResult]::Retry)
}

function Show-CandidatePicker($rows) {
    if ($rows.Count -eq 0) { return $null }
    if ($rows.Count -eq 1) {
        Add-Type -AssemblyName System.Windows.Forms -ErrorAction SilentlyContinue
        $r = $rows[0]
        $text = "Local proxy found:`r`n`r`n  $($r.type)  $($r.host):$($r.port)`r`n  exit IP: $($r.exit_ip)`r`n  process: $($r.process)`r`n`r`nUse this upstream?"
        if ('System.Windows.Forms.MessageBox' -as [type]) {
            $res = [System.Windows.Forms.MessageBox]::Show($text, 'LocalEgress - confirm the upstream',
                [System.Windows.Forms.MessageBoxButtons]::YesNo,
                [System.Windows.Forms.MessageBoxIcon]::Question,
                [System.Windows.Forms.MessageBoxDefaultButton]::Button1)
            if ($res -eq [System.Windows.Forms.DialogResult]::Yes) { return $r }
            return $null
        }
        return $r
    }

    Write-Host ''
    Write-Host 'Several local proxies answered; pick one:'
    for ($i = 0; $i -lt $rows.Count; $i++) {
        $r = $rows[$i]
        Write-Host ("  [{0}] {1} {2}:{3}  exit IP={4}  process={5}" -f ($i + 1), $r.type, $r.host, $r.port, $r.exit_ip, $r.process)
    }
    $sel = Read-Host 'Enter a number, or press Enter to cancel'
    $n = 0
    if ([int]::TryParse($sel, [ref]$n) -and $n -ge 1 -and $n -le $rows.Count) {
        return $rows[$n - 1]
    }
    return $null
}

function Set-StrictAcl([string]$path) {
    $sysSid = New-Object Security.Principal.SecurityIdentifier('S-1-5-18')
    $admSid = New-Object Security.Principal.SecurityIdentifier('S-1-5-32-544')
    $sys = $sysSid.Translate([Security.Principal.NTAccount])
    $admins = $admSid.Translate([Security.Principal.NTAccount])
    $items = @(Get-Item -LiteralPath $path -Force) + @(Get-ChildItem -LiteralPath $path -Recurse -Force)
    foreach ($item in $items) {
        $acl = Get-Acl -LiteralPath $item.FullName
        $acl.SetAccessRuleProtection($true, $false)
        foreach ($rule in @($acl.Access)) { [void]$acl.RemoveAccessRuleSpecific($rule) }
        $inherit = [Security.AccessControl.InheritanceFlags]::None
        if ($item.PSIsContainer) {
            $inherit = [Security.AccessControl.InheritanceFlags]::ContainerInherit -bor [Security.AccessControl.InheritanceFlags]::ObjectInherit
        }
        $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sys, 'FullControl', $inherit, 'None', 'Allow')))
        $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($admins, 'FullControl', $inherit, 'None', 'Allow')))
        $acl.SetOwner($admins)
        Set-Acl -LiteralPath $item.FullName -AclObject $acl
    }
    $bad = @()
    foreach ($item in $items) {
        foreach ($ace in (Get-Acl -LiteralPath $item.FullName).Access) {
            if ($ace.IdentityReference.Value -match 'Users|Authenticated Users|Everyone|CREATOR OWNER') { $bad += $item.FullName; break }
        }
    }
    if ($bad.Count -gt 0) { throw ('ACL still has non-admin principals: ' + ($bad -join '; ')) }
    Write-Log ("ACL locked: " + $path)
}

function Restart-OldService {
    if (-not $script:oldServiceWasRunning) { return }
    try {
        & sc.exe query $svcName *> $null
        if ($LASTEXITCODE -ne 0 -and $script:oldServicePath) {
            $p = $script:oldServicePath.Trim('"')
            & sc.exe create $svcName "binPath= `"$p`"" "start= auto" "DisplayName= LocalEgress Supervisor" 2>&1 | Out-Null
            & sc.exe failure $svcName reset= 86400 actions= restart/60000/restart/60000/restart/60000 2>&1 | Out-Null
        }
        & sc.exe start $svcName 2>&1 | Out-Null
        for ($i = 0; $i -lt 15; $i++) {
            Start-Sleep -Milliseconds 500
            $s = (& sc.exe query $svcName 2>&1 | Select-String 'STATE') -join ' '
            if ($s -match 'RUNNING') { break }
        }
        Write-Log 'old service restart attempted'
    } catch {
        Write-Log ('WARN: old service restart failed: ' + $_.Exception.Message)
    }
}

function Undo-Deploy {
    if (-not $script:rollbackArmed) { return }
    Write-Log 'ROLLBACK: restoring previous installation'
    try { & sc.exe stop $svcName 2>&1 | Out-Null } catch { }
    if ($script:serviceInstalled) {
        try { & sc.exe delete $svcName 2>&1 | Out-Null } catch { }
    }

    if ($script:removeTargetOnRollback -and (Test-Path -LiteralPath $Target)) {
        try { Remove-Item -LiteralPath $Target -Recurse -Force } catch { Write-Log ('WARN: remove failed target: ' + $_.Exception.Message) }
    }
    if ($script:backupDir -and (Test-Path -LiteralPath $script:backupDir)) {
        try { Move-Item -LiteralPath $script:backupDir -Destination $Target -Force } catch { Write-Log ('WARN: restore backup failed: ' + $_.Exception.Message) }
    }
    Restart-OldService
    $script:rollbackArmed = $false
}

function Fail([string]$m, [int]$code = 1) {
    Write-Log ("ERROR: " + $m)
    try { Undo-Deploy } catch { Write-Log ('WARN: rollback failed: ' + $_.Exception.Message) }
    exit $code
}

trap {
    Write-Log ("UNHANDLED: " + $_)
    try { Undo-Deploy } catch { }
    exit 1
}

# --- elevation -------------------------------------------------------------
if (-not (Test-Admin) -and -not $DryRun) {
    Write-Host 'Requesting administrator privileges...'
    $arg = "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`""
    if ($Target) { $arg += " -Target `"$Target`"" }
    if ($NoInstall) { $arg += ' -NoInstall' }
    if ($NoPrompt) { $arg += ' -NoPrompt' }
    try {
        $p = Start-Process -FilePath 'powershell.exe' -ArgumentList $arg -Verb RunAs -Wait -PassThru
        if ($p -and $null -ne $p.ExitCode) { exit $p.ExitCode }
        exit 0
    } catch {
        Write-Host ('Elevation cancelled or failed: ' + $_.Exception.Message)
        exit 1
    }
}

Write-Log "=== LocalEgress installer start (DryRun=$DryRun) ==="
Write-Log "source=$source"
Write-Log "target=$Target"

if (-not [Environment]::Is64BitOperatingSystem) { Fail '64-bit Windows is required' }
if (-not (Test-Path -LiteralPath (Join-Path $source 'bin\app\LocalEgress.exe'))) { Fail 'missing bin\app\LocalEgress.exe' }
if (-not (Test-Path -LiteralPath (Join-Path $source 'bin\mihomo\mihomo.exe'))) { Fail 'missing bin\mihomo\mihomo.exe' }
if (-not (Test-Path -LiteralPath (Join-Path $source 'config\localegress.json'))) { Fail 'missing config\localegress.json' }

$svcInfo = Get-CimInstance Win32_Service -Filter "Name='$svcName'" -ErrorAction SilentlyContinue
$serviceExists = [bool]$svcInfo
$script:oldServiceWasRunning = [bool]($svcInfo -and $svcInfo.State -eq 'Running')
$script:oldServicePath = if ($svcInfo) { [string]$svcInfo.PathName } else { '' }

if ($DryRun) {
    Write-Log "[dry-run] service exists=$serviceExists running=$($script:oldServiceWasRunning)"
    Write-Log '[dry-run] would: preflight -> stop service -> backup old dir -> copy -> auto-detect -> strict ACL -> install -> check RUNNING'
    Write-Log '[dry-run] no files or services changed'
    exit 0
}

if (-not $NoInstall) {
    $conflicts = @(Get-LocalEgressVersionConflicts)
    if ($conflicts.Count -gt 0) {
        $details = ($conflicts | ForEach-Object { "  $($_.Name) PID $($_.Id) - version $($_.Version) - $($_.Path)" }) -join "`r`n"
        $message = "An older or different LocalEgress build is still running. Quit it from the old tray menu, confirm its window and tray process are gone, then run this installer again.`r`n`r`n$details`r`n`r`nThe installer never force-kills the old process."
        Write-Log $message
        if (-not $NoPrompt) {
            Add-Type -AssemblyName System.Windows.Forms -ErrorAction SilentlyContinue
            if ('System.Windows.Forms.MessageBox' -as [type]) {
                [void][System.Windows.Forms.MessageBox]::Show($message, 'LocalEgress version conflict', [System.Windows.Forms.MessageBoxButtons]::OK, [System.Windows.Forms.MessageBoxIcon]::Warning)
            }
        }
        exit 3
    }
}

if (-not $NoInstall -and -not $NoPrompt) {
    if (-not (Show-Preflight)) {
        Write-Log 'cancelled at preflight prompt'
        exit 2
    }
}

# --- stop old service / target GUI ----------------------------------------
if ($serviceExists -and -not $NoInstall) {
    Write-Log 'stopping existing LocalEgress service...'
    $script:rollbackArmed = $true
    & sc.exe stop $svcName *> $null
    $deadline = (Get-Date).AddSeconds(30)
    $state = ''
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 500
        $state = (& sc.exe query $svcName 2>&1 | Select-String 'STATE') -join ' '
        if ($state -match 'STOPPED') { break }
    }
    if ($state -notmatch 'STOPPED') { Fail "service did not stop: $state" }
    Write-Log 'service stopped'
}

# --- backup old target -----------------------------------------------------
$targetCfg = Join-Path $Target 'config\localegress.json'
$backupCfg = $null
if (Test-Path -LiteralPath $targetCfg) {
    $backupCfg = Get-Content -LiteralPath $targetCfg -Raw -Encoding UTF8
    Write-Log 'existing config will be preserved'
}
$hadConfig = [bool]$backupCfg

if (-not $NoInstall) {
    $script:targetExisted = Test-Path -LiteralPath $Target
    if ($script:targetExisted) {
        $script:backupDir = "$Target.bak"
        if (Test-Path -LiteralPath $script:backupDir) {
            $oldBak = "$Target.bak." + (Get-Date -Format 'yyyyMMddHHmmss')
            try { Move-Item -LiteralPath $script:backupDir -Destination $oldBak -Force } catch { }
        }
        Write-Log 'backing up existing target...'
        Move-Item -LiteralPath $Target -Destination $script:backupDir -Force
        $script:removeTargetOnRollback = $true
        Write-Log ("backup: " + $script:backupDir)
    } else {
        $script:removeTargetOnRollback = $true
    }
}

New-Item -ItemType Directory -Path $Target -Force | Out-Null

# --- copy ------------------------------------------------------------------
if ($source.TrimEnd('\') -ne $Target.TrimEnd('\')) {
    Write-Log 'copying files to ProgramData...'
    $rc = & robocopy.exe $source $Target /E /R:0 /W:0 /XD data logs dist .git /NFL /NDL /NJH /NJS /NP
    if ($LASTEXITCODE -ge 8) { Fail "robocopy failed with $LASTEXITCODE" }
    Write-Log "copy done (robocopy=$LASTEXITCODE)"
} else {
    Write-Log 'source equals target; skip copy'
}

if ($script:backupDir -and (Test-Path -LiteralPath (Join-Path $script:backupDir 'data'))) {
    $rc = & robocopy.exe (Join-Path $script:backupDir 'data') (Join-Path $Target 'data') /E /R:0 /W:0 /NFL /NDL /NJH /NJS /NP
    if ($LASTEXITCODE -ge 8) { Fail "restore data failed with $LASTEXITCODE" }
    Write-Log 'existing data restored'
}

# --- config ----------------------------------------------------------------
$cfgText = $backupCfg
if (-not $cfgText) {
    if (-not (Test-Path -LiteralPath $targetCfg)) { Fail "missing $targetCfg" }
    $cfgText = Get-Content -LiteralPath $targetCfg -Raw -Encoding UTF8
}
$cfg = $null
try {
    $cfg = $cfgText | ConvertFrom-Json
    if (-not $cfg.paths) { $cfg | Add-Member -NotePropertyName paths -NotePropertyValue ([pscustomobject]@{}) -Force }
    $cfg.paths | Add-Member -NotePropertyName root -NotePropertyValue $Target -Force
    $cfg.paths | Add-Member -NotePropertyName data -NotePropertyValue (Join-Path $Target 'data') -Force
    Write-Log 'config paths pinned to ProgramData'
} catch {
    Write-Log ('WARN: config parse failed, using copied default: ' + $_.Exception.Message)
    $cfg = $null
}

# --- auto-detect upstream ---------------------------------------------------
$needDetect = $true
if ($hadConfig -and $cfg -and $cfg.upstream -and $cfg.upstream.port) {
    if (Test-LocalPort ([int]$cfg.upstream.port)) {
        $needDetect = $false
        Write-Log ("existing upstream port {0} is listening; keep it" -f $cfg.upstream.port)
    }
}

$best = $null
if ($needDetect) {
    $detector = Join-Path $Target 'scripts\detect-upstream.ps1'
    if (Test-Path -LiteralPath $detector) {
        for ($attempt = 1; $attempt -le 3; $attempt++) {
            Write-Log ("auto-detecting local HTTP/SOCKS5 upstream (attempt {0})..." -f $attempt)
            $rows = @()
            $detectedProcs = @()
            try {
                $json = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $detector -Json 2>$null
                foreach ($line in @($json)) {
                    if (-not $line) { continue }
                    try {
                        $r = $line | ConvertFrom-Json
                        if ($r -and $r.port) { $rows += $r }
                    } catch { }
                }
            } catch {
                Write-Log ('WARN: upstream detection failed: ' + $_.Exception.Message)
            }

            if ($rows.Count -gt 0) {
                if ($NoInstall -or $NoPrompt) { $best = $rows[0] }
                else { $best = Show-CandidatePicker $rows }
                if ($best) {
                    if ($best.process) { $detectedProcs = @([string]$best.process + '.exe') }
                    break
                }
            }
            if ($NoInstall -or $NoPrompt) { break }
            if (-not (Show-RetryPrompt)) { break }
        }
    } else {
        Write-Log 'WARN: detect-upstream.ps1 missing in target; skip detection'
    }
}

$confirmed = @()
if ($cfg -and $cfg.upstream -and $cfg.upstream.confirmed) { $confirmed = @($cfg.upstream.confirmed) }
if ($best) {
    if (-not $cfg) { $cfg = $cfgText | ConvertFrom-Json }
    if (-not $cfg.upstream) { $cfg | Add-Member -NotePropertyName upstream -NotePropertyValue ([pscustomobject]@{}) -Force }
    $cfg.upstream | Add-Member -NotePropertyName type -NotePropertyValue ([string]$best.type) -Force
    $cfg.upstream | Add-Member -NotePropertyName host -NotePropertyValue ([string]$best.host) -Force
    $cfg.upstream | Add-Member -NotePropertyName port -NotePropertyValue ([int]$best.port) -Force
    $key = ([string]$best.type).ToLowerInvariant() + '|' + [string]$best.host + ':' + [int]$best.port
    if ($confirmed -notcontains $key) { $confirmed += $key }
    Write-Log ("detected upstream: {0} {1}:{2} exit_ip={3}" -f $best.type, $best.host, $best.port, $best.exit_ip)
}

if ($cfg) {
    if (-not $cfg.upstream) { $cfg | Add-Member -NotePropertyName upstream -NotePropertyValue ([pscustomobject]@{}) -Force }
    if ($cfg.upstream.port) {
        $key = ([string]$cfg.upstream.type).ToLowerInvariant() + '|' + [string]$cfg.upstream.host + ':' + [int]$cfg.upstream.port
        if ($confirmed -notcontains $key) { $confirmed += $key }
    }
    $cfg.upstream | Add-Member -NotePropertyName confirmed -NotePropertyValue $confirmed -Force
    $cfg.upstream | Add-Member -NotePropertyName auto_detect -NotePropertyValue $true -Force
    if ($detectedProcs.Count -gt 0 -and $cfg.rules) {
        $dp = @($cfg.rules.direct_processes)
        foreach ($p in ($detectedProcs | Select-Object -Unique)) {
            if ($p -and ($dp -notcontains $p)) { $dp += $p }
        }
        $cfg.rules | Add-Member -NotePropertyName direct_processes -NotePropertyValue $dp -Force
        Write-Log ("direct_processes updated: " + ($dp -join ','))
    }
    $cfgText = $cfg | ConvertTo-Json -Depth 20
}
[IO.File]::WriteAllText($targetCfg, $cfgText, (New-Object Text.UTF8Encoding($false)))

if ($NoInstall) {
    Write-Log 'NoInstall: copy + config + detection done; service install skipped'
    exit 0
}

# --- strict ACL before service install -------------------------------------
New-Item -ItemType Directory -Path (Join-Path $Target 'data') -Force | Out-Null
Set-StrictAcl $Target

# --- install ---------------------------------------------------------------
$exe = Join-Path $Target 'bin\app\LocalEgress.exe'
Write-Log 'running install from ProgramData...'
$script:serviceInstalled = $true
& $exe install
if ($LASTEXITCODE -ne 0) { Fail "install failed with $LASTEXITCODE" }

$deadline = (Get-Date).AddSeconds(20)
$state = ''
while ((Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 700
    $state = (& sc.exe query $svcName 2>&1 | Select-String 'STATE') -join ' '
    if ($state -match 'RUNNING') { break }
}
Write-Log "service state: $state"
if ($state -notmatch 'RUNNING') { Fail 'service is not RUNNING after install' }

# --- shortcuts -------------------------------------------------------------
$gui = Join-Path $Target 'bin\app\LocalEgress.Gui.exe'
if (Test-Path -LiteralPath $gui) {
    try {
        $ws = New-Object -ComObject WScript.Shell
        foreach ($dir in @("$env:PUBLIC\Desktop", (Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs'))) {
            if (-not (Test-Path -LiteralPath $dir)) { continue }
            $lnk = $ws.CreateShortcut((Join-Path $dir 'LocalEgress.lnk'))
            $lnk.TargetPath = $gui
            $lnk.WorkingDirectory = Split-Path -Parent $gui
            $lnk.IconLocation = "$gui,0"
            $lnk.Description = 'LocalEgress - machine-wide egress control'
            $lnk.Save()
        }
        Write-Log 'shortcuts created (Public Desktop + Start Menu)'
    } catch {
        Write-Log ('WARN: shortcut creation failed: ' + $_.Exception.Message)
    }
}

if ($script:backupDir -and (Test-Path -LiteralPath $script:backupDir)) {
    try { Remove-Item -LiteralPath $script:backupDir -Recurse -Force; Write-Log 'backup removed after success' } catch { Write-Log 'WARN: backup cleanup failed' }
}
$script:rollbackArmed = $false
try { Copy-Item -LiteralPath $logPath -Destination (Join-Path $Target 'install-local.log') -Force } catch { }
Write-Log '=== install done; USB can be removed ==='
exit 0
