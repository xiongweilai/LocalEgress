#Requires -Version 5.1
<#
.SYNOPSIS
    Remove LocalEgress from this machine and put the system back the way it was.

.DESCRIPTION
    One clean pass, no prompts except the elevation one:

      1. stop the `LocalEgress` service (this is what lets the service's own symmetrical exit run);
      2. delete the service registration (and wait until SCM agrees it is gone);
      3. stop any LocalEgress process still running from the install root;
      4. delete the firewall rules this product created - and only those. The rule name has to start
         with `LocalEgress-`, so rules from Windows, other VPNs or anything else in the same group are
         never touched;
      5. put the DNS policy back and delete its backup (`data\smhnr-backup.json`), honouring the "not
         ours to undo" flag the service wrote;
      6. remove a leftover `LocalEgress-TUN*` device node (ours by name; other TUNs are left alone);
      7. turn the system proxy off only when it still points at a loopback endpoint, and remove the
         logon task the desktop app may have registered;
      8. remove the Start menu / desktop shortcuts;
      9. with -RemoveFiles also delete the install root (config, data and logs included).

    Every step logs what it found and what it did; a step that fails does not stop the rest, and the
    exit code is 1 if any hard step failed.

.PARAMETER DryRun
    Print what would be done; change nothing.

.PARAMETER RemoveFiles
    Also delete the install directory. Without it, config, data and logs stay where they are.

.PARAMETER InstallRoot
    Where LocalEgress is installed. Defaults to `%ProgramData%\LocalEgress`.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\uninstall.ps1

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\uninstall.ps1 -DryRun
#>
[CmdletBinding()]
param(
    [switch]$DryRun,
    [switch]$RemoveFiles,
    [string]$InstallRoot = (Join-Path $env:ProgramData 'LocalEgress')
)

$ErrorActionPreference = 'Stop'
$ServiceName = 'LocalEgress'
$TaskName = 'LocalEgress-Gui-Autostart'
$DnsPolicyKey = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows NT\DNSClient'
$DnsPolicyValue = 'DisableSmartNameResolution'
$script:Failed = @()

function Write-Step([string]$text) { Write-Host ''; Write-Host "== $text" -ForegroundColor Cyan }
function Write-Ok([string]$text) { Write-Host "   ok   $text" }
function Write-Skip([string]$text) { Write-Host "   --   $text" -ForegroundColor DarkGray }
function Write-Warn2([string]$text) { Write-Host "   warn $text" -ForegroundColor Yellow }
function Write-Fail([string]$text) {
    Write-Host "   FAIL $text" -Red
    $script:Failed += $text
}

function Test-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    return (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not (Test-Admin) -and -not $DryRun) {
    Write-Host 'Requesting administrator privileges...'
    $arg = "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" -InstallRoot `"$InstallRoot`""
    if ($RemoveFiles) { $arg += ' -RemoveFiles' }
    try {
        $p = Start-Process -FilePath 'powershell.exe' -ArgumentList $arg -Verb RunAs -Wait -PassThru
        if ($p -and $null -ne $p.ExitCode) { exit $p.ExitCode }
        exit 0
    } catch {
        Write-Host ('Elevation cancelled or failed: ' + $_.Exception.Message)
        exit 1
    }
}

Write-Host "LocalEgress uninstall (DryRun=$DryRun, RemoveFiles=$RemoveFiles)"
Write-Host "install root: $InstallRoot"

# --- 1. stop the service ------------------------------------------------------
Write-Step 'stop service'
$svc = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if (-not $svc) {
    Write-Skip "service '$ServiceName' is not registered"
} elseif ($svc.Status -eq 'Stopped') {
    Write-Skip "service '$ServiceName' is already Stopped"
} elseif ($DryRun) {
    Write-Skip "service '$ServiceName' is $($svc.Status); would stop it"
} else {
    try {
        if ($svc.Status -ne 'StopPending') {
            & "$env:SystemRoot\System32\sc.exe" stop $ServiceName | Out-Null
        }
        $deadline = (Get-Date).AddSeconds(30)
        $state = ''
        while ((Get-Date) -lt $deadline) {
            Start-Sleep -Milliseconds 500
            $state = (& "$env:SystemRoot\System32\sc.exe" query $ServiceName 2>&1 | Select-String 'STATE') -join ' '
            if ($state -match 'STOPPED') { break }
        }
        if ($state -match 'STOPPED') { Write-Ok "service stopped" }
        else { Write-Fail "service did not stop in 30 s: $state" }
    } catch {
        Write-Fail ("stopping the service failed: " + $_.Exception.Message)
    }
}

# --- 2. delete the service registration --------------------------------------
Write-Step 'delete service registration'
if (-not (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue)) {
    Write-Skip "service '$ServiceName' is not registered"
} elseif ($DryRun) {
    Write-Skip "would delete service '$ServiceName'"
} else {
    try {
        & "$env:SystemRoot\System32\sc.exe" delete $ServiceName | Out-Null
        $deadline = (Get-Date).AddSeconds(20)
        $gone = $false
        while ((Get-Date) -lt $deadline) {
            Start-Sleep -Milliseconds 500
            if (-not (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue)) { $gone = $true; break }
        }
        if ($gone) { Write-Ok "service deleted from SCM" }
        else { Write-Fail 'service is still registered after sc delete (a handle may still be open)' }
    } catch {
        Write-Fail ("deleting the service failed: " + $_.Exception.Message)
    }
}

# --- 3. stop processes left running from the install root ---------------------
Write-Step 'stop LocalEgress processes'
$rootFull = [IO.Path]::GetFullPath($InstallRoot).TrimEnd('\') + '\'
$left = @()
try {
    $left = @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {
        $_.ExecutablePath -and $_.ExecutablePath.ToLowerInvariant().StartsWith($rootFull.ToLowerInvariant())
    })
} catch { }
if ($left.Count -eq 0) {
    Write-Skip 'no LocalEgress process is running'
} elseif ($DryRun) {
    $left | ForEach-Object { Write-Skip ("would stop pid {0} ({1})" -f $_.ProcessId, $_.Name) }
} else {
    foreach ($proc in $left) {
        try {
            Stop-Process -Id $proc.ProcessId -Force -ErrorAction Stop
            Write-Ok ("stopped pid {0} ({1})" -f $proc.ProcessId, $proc.Name)
        } catch {
            Write-Warn2 ("pid {0} ({1}) could not be stopped: {2}" -f $proc.ProcessId, $proc.Name, $_.Exception.Message)
        }
    }
}

# --- 4. firewall rules we created (by our exact names / group only) ------------
# Deliberately NOT a loose case-insensitive prefix match: Windows writes its own "Query User" popup-allow
# rules whose DisplayName is just the exe base name (e.g. `localegress-engine` for some old binary on
# disk). Those are system-generated, live outside our group, and must survive an uninstall. Ours are:
#   * `LocalEgress-Block-IPv6-Temp`      (v6.1.0 ipv6_guard, group LocalEgress)
#   * `LocalEgress-Hotspot-<port>`       (firewall.rs, group LocalEgress)
function Get-OwnFirewallRules {
    @(Get-NetFirewallRule -ErrorAction SilentlyContinue | Where-Object {
        ($_.Name -clike 'LocalEgress-Block-IPv6-Temp') -or
        ($_.Name -clike 'LocalEgress-Hotspot-*') -or
        ($_.Group -ceq 'LocalEgress')
    })
}

Write-Step 'remove LocalEgress firewall rules'
if ($DryRun) {
    try {
        $rules = @(Get-OwnFirewallRules)
        if ($rules.Count -eq 0) { Write-Skip 'no LocalEgress-owned firewall rule present' }
        $rules | ForEach-Object { Write-Skip ("would remove rule: {0}" -f $_.Name) }
    } catch { Write-Warn2 ("could not enumerate firewall rules: " + $_.Exception.Message) }
} else {
    try {
        $rules = @(Get-OwnFirewallRules)
        if ($rules.Count -eq 0) {
            Write-Skip 'no LocalEgress-owned firewall rule present'
        } else {
            foreach ($rule in $rules) {
                try {
                    Remove-NetFirewallRule -Name $rule.Name -ErrorAction Stop
                    Write-Ok ("removed rule: {0}" -f $rule.Name)
                } catch {
                    Write-Fail ("removing rule '{0}' failed: {1}" -f $rule.Name, $_.Exception.Message)
                }
            }
        }
    } catch {
        Write-Fail ("enumerating firewall rules failed: " + $_.Exception.Message)
    }
}

# --- 5. SMHNR (DisableSmartNameResolution) back to its prior state -------------
Write-Step 'restore DNS policy (SMHNR)'
$backupFile = Join-Path (Join-Path $InstallRoot 'data') 'smhnr-backup.json'
if (-not (Test-Path -LiteralPath $backupFile)) {
    Write-Skip 'no smhnr-backup.json: the service was not holding a DNS policy when it stopped'
} elseif ($DryRun) {
    Write-Skip "would restore from $backupFile and delete the backup"
} else {
    try {
        $b = [IO.File]::ReadAllText($backupFile, [Text.Encoding]::UTF8) | ConvertFrom-Json
        if (-not $b.owned) {
            Write-Skip 'policy was not ours to undo (owned=false); registry left untouched'
        } elseif ($b.existed) {
            if (-not (Test-Path -LiteralPath $DnsPolicyKey)) { New-Item -Path $DnsPolicyKey -Force | Out-Null }
            New-ItemProperty -LiteralPath $DnsPolicyKey -Name $DnsPolicyValue -Value ([int]$b.value) `
                -PropertyType DWord -Force | Out-Null
            Write-Ok ("policy value restored to {0}" -f $b.value)
        } else {
            Remove-ItemProperty -LiteralPath $DnsPolicyKey -Name $DnsPolicyValue -ErrorAction SilentlyContinue
            Write-Ok 'policy value removed (it did not exist before LocalEgress)'
        }
        Remove-Item -LiteralPath $backupFile -Force -ErrorAction Stop
    } catch {
        Write-Fail ("restoring the DNS policy failed: " + $_.Exception.Message)
    }
}
if (-not $DryRun) { & "$env:SystemRoot\System32\ipconfig.exe" /flushdns | Out-Null }

# --- 6. leftover LocalEgress-TUN device node ----------------------------------
Write-Step 'remove leftover LocalEgress-TUN device'
$leftover = @()
try {
    $leftover = @(Get-PnpDevice -Class Net -ErrorAction SilentlyContinue |
        Where-Object { $_.FriendlyName -like 'LocalEgress-TUN*' -or $_.InstanceId -like '*LocalEgress-TUN*' })
} catch { }
if ($leftover.Count -eq 0) {
    Write-Skip 'no LocalEgress-TUN device node present'
} elseif ($DryRun) {
    $leftover | ForEach-Object { Write-Skip ("would remove device: {0} ({1})" -f $_.FriendlyName, $_.InstanceId) }
} else {
    foreach ($dev in $leftover) {
        try {
            & "$env:SystemRoot\System32\pnputil.exe" /remove-device $dev.InstanceId | Out-Null
            Write-Ok ("device node removed: {0}" -f $dev.InstanceId)
        } catch {
            Write-Warn2 ("device {0} could not be removed: {1}" -f $dev.InstanceId, $_.Exception.Message)
        }
    }
}

# --- 7. system proxy (dead loopback only) + logon task -------------------------
# The service restores the system proxy itself when it stops in step 1. What can be left behind is a
# loopback proxy that nothing listens on any more (a crash, a killed process). A loopback endpoint that
# still answers may be the operator's own tool, so it is left alone - same rule the window's watchdog uses.
Write-Step 'restore system proxy and remove logon task'
function Test-EndpointAlive([string]$endpoint) {
    try {
        $parts = $endpoint.Split(':')
        $hostPart = $parts[0].Trim('[', ']')
        $port = if ($parts.Count -gt 1) { [int]$parts[1] } else { 80 }
        $client = New-Object Net.Sockets.TcpClient
        try {
            $ar = $client.BeginConnect($hostPart, $port, $null, $null)
            if (-not $ar.AsyncWaitHandle.WaitOne(400)) { return $false }
            $client.EndConnect($ar)
            return $true
        } catch { return $false } finally { try { $client.Close() } catch { } }
    } catch { return $false }
}

$inetKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings'
try {
    $inet = Get-ItemProperty -LiteralPath $inetKey -ErrorAction SilentlyContinue
    if (-not $inet -or [int]$inet.ProxyEnable -ne 1 -or -not $inet.ProxyServer) {
        Write-Skip 'system proxy is not enabled; nothing to restore'
    } else {
        $servers = @(([string]$inet.ProxyServer) -split ';' | ForEach-Object { ($_ -split '=')[-1].Trim() })
        $allLoopback = ($servers.Count -gt 0) -and (@($servers | Where-Object {
            $_ -match '^(127\.0\.0\.1|localhost|\[::1\]|::1)(:\d+)?$'
        }).Count -eq $servers.Count)
        $alive = @($servers | Where-Object { Test-EndpointAlive $_ }).Count -gt 0
        if (-not $allLoopback) {
            Write-Skip ("system proxy points outside loopback ({0}); left untouched" -f $inet.ProxyServer)
        } elseif ($alive) {
            Write-Skip ("loopback proxy {0} still answers; left as is (it may be another tool of yours)" -f $inet.ProxyServer)
        } elseif ($DryRun) {
            Write-Skip ("would disable dead loopback system proxy ({0})" -f $inet.ProxyServer)
        } else {
            Set-ItemProperty -LiteralPath $inetKey -Name ProxyEnable -Value 0 -Type DWord
            Write-Ok ("dead loopback system proxy disabled (was {0})" -f $inet.ProxyServer)
        }
    }
} catch {
    Write-Warn2 ("checking the system proxy failed: " + $_.Exception.Message)
}

if ((& "$env:SystemRoot\System32\schtasks.exe" /query /tn $TaskName 2>&1 | Out-String) -match 'LocalEgress') {
    if ($DryRun) {
        Write-Skip "would delete scheduled task '$TaskName'"
    } else {
        & "$env:SystemRoot\System32\schtasks.exe" /delete /tn $TaskName /f | Out-Null
        Write-Ok "scheduled task removed: $TaskName"
    }
} else {
    Write-Skip "no scheduled task '$TaskName'"
}

# --- 8. shortcuts -------------------------------------------------------------
Write-Step 'remove shortcuts'
$shortcutDirs = @(
    (Join-Path $env:PUBLIC 'Desktop'),
    (Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs')
)
if ($env:USERPROFILE) { $shortcutDirs += (Join-Path $env:USERPROFILE 'Desktop') }
$foundLinks = @()
foreach ($dir in $shortcutDirs) {
    $lnk = Join-Path $dir 'LocalEgress.lnk'
    if (Test-Path -LiteralPath $lnk) { $foundLinks += $lnk }
}
if ($foundLinks.Count -eq 0) {
    Write-Skip 'no LocalEgress shortcut present'
} elseif ($DryRun) {
    $foundLinks | ForEach-Object { Write-Skip ("would remove {0}" -f $_) }
} else {
    foreach ($lnk in $foundLinks) {
        try { Remove-Item -LiteralPath $lnk -Force -ErrorAction Stop; Write-Ok ("removed {0}" -f $lnk) }
        catch { Write-Warn2 ("could not remove {0}: {1}" -f $lnk, $_.Exception.Message) }
    }
}

# --- 9. install root ----------------------------------------------------------
Write-Step 'install root'
if (-not (Test-Path -LiteralPath $InstallRoot)) {
    Write-Skip "install root does not exist: $InstallRoot"
} elseif (-not $RemoveFiles) {
    Write-Skip "kept (config, data, logs): $InstallRoot  - pass -RemoveFiles to delete it"
} elseif ($DryRun) {
    Write-Skip "would delete $InstallRoot"
} else {
    try {
        Remove-Item -LiteralPath $InstallRoot -Recurse -Force -ErrorAction Stop
        Write-Ok "deleted $InstallRoot"
    } catch {
        Write-Fail ("deleting the install root failed: " + $_.Exception.Message)
    }
}

Write-Host ''
if ($script:Failed.Count -eq 0) {
    Write-Host 'uninstall done' -ForegroundColor Green
    exit 0
}
Write-Host ("uninstall finished with {0} problem(s):" -f $script:Failed.Count) -ForegroundColor Red
$script:Failed | ForEach-Object { Write-Host "  - $_" -ForegroundColor Red }
exit 1
