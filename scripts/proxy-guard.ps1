param([switch]$Once, [switch]$RestoreOnly)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')

$cfg = Get-LEConfig
$userSid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$mutex = New-Object System.Threading.Mutex($false, ('Global\LocalEgressProxyGuard-' + $userSid))
$mutexHeld = $false
try { $mutexHeld = $mutex.WaitOne(0) }
catch [System.Threading.AbandonedMutexException] { $mutexHeld = $true }
if (-not $mutexHeld) {
    $mutex.Dispose()
    if ($RestoreOnly) {
        $pendingLease = Join-Path $env:LOCALAPPDATA 'LocalEgress\proxy-lease.json'
        if (Test-Path -LiteralPath $pendingLease) { Write-Error 'another proxy guard owns a pending lease'; exit 1 }
    }
    exit 0
}

function Write-GuardLog($msg) { Write-LELog $cfg $msg 'guard' }

# ---------------------------------------------------------------------------
# Read-only publication of this guard's lease, for the GUI / diagnostic bundle.
# The guard never writes status.json (the service owns it) and never edits another
# owner's state: it only says who it is, which lease it holds, and which service
# lease it observed, so a mismatch between the two leases is visible instead of
# silently overwriting a snapshot.
# ---------------------------------------------------------------------------
$script:lastPublishedState = ''
$script:serviceLeaseId = ''
$script:serviceLeasePhase = ''
$script:leaseServiceLeaseId = ''      # service lease id observed when THIS guard lease became active
$script:guardLeaseMismatch = $false
$script:lastAction = 'started'
$script:lastError = ''
$script:conflicts = @()

function Get-GuardStatePath {
    return (Join-Path (Split-Path -Parent (Get-ProxyLeasePath)) 'proxy-guard.state.json')
}

function Add-GuardConflict([string]$text) {
    if ([string]::IsNullOrEmpty($text)) { return }
    foreach ($c in @($script:conflicts)) { if ($c -ceq $text) { return } }
    $script:conflicts = @($script:conflicts) + @($text)
}

function Publish-GuardState($lease) {
    try {
        $state = [ordered]@{
            version            = 1
            owner              = 'LocalEgress proxy-guard'
            pid                = $PID
            updatedAt          = (Get-Date).ToString('o')
            leaseId            = $(if ($lease) { [string]$lease.leaseId } else { '' })
            phase              = $(if ($lease) { [string]$lease.phase } else { '' })
            active             = $(if ($lease) { [bool]$lease.active } else { $false })
            serviceLeaseId     = $script:serviceLeaseId
            serviceLeasePhase  = $script:serviceLeasePhase
            serviceLeaseMismatch = [bool]$script:guardLeaseMismatch
            lastAction         = $script:lastAction
            lastError          = $script:lastError
            conflicts          = @($script:conflicts)
        }
        $json = ConvertTo-Json -InputObject $state -Depth 6
        if ($json -ceq $script:lastPublishedState) { return }
        $path = Get-GuardStatePath
        $tmp = "$path.tmp.$PID"
        [IO.File]::WriteAllText($tmp, $json, (New-Object Text.UTF8Encoding($false)))
        if (Test-Path -LiteralPath $path) {
            try { [IO.File]::Replace($tmp, $path, $null) }
            catch { [IO.File]::Copy($tmp, $path, $true); [IO.File]::Delete($tmp) }   # Replace() needs a non-empty backup on some hosts
        }
        else { [IO.File]::Move($tmp, $path) }
        $script:lastPublishedState = $json
    }
    catch { }
}

function Update-ServiceLease($statusJson) {
    if ($null -eq $statusJson) { return }
    $id = ''
    $phase = ''
    if ($null -ne $statusJson.leaseId) { $id = [string]$statusJson.leaseId }
    if ($null -ne $statusJson.leasePhase) { $phase = [string]$statusJson.leasePhase }
    if ($id) {
        $script:serviceLeaseId = $id
        $script:serviceLeasePhase = $phase
    }
}

function Get-ProxyLeasePath {
    if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) { throw 'LOCALAPPDATA is unavailable for the current user session' }
    $dir = Join-Path $env:LOCALAPPDATA 'LocalEgress'
    New-Item -ItemType Directory -Path $dir -Force | Out-Null
    return Join-Path $dir 'proxy-lease.json'
}

function Save-ProxyLease($lease) {
    $path = Get-ProxyLeasePath
    $tmp = "$path.tmp.$PID"
    $json = ConvertTo-Json -InputObject $lease -Depth 10
    [IO.File]::WriteAllText($tmp, $json, (New-Object Text.UTF8Encoding($false)))
    if (Test-Path -LiteralPath $path) { [IO.File]::Replace($tmp, $path, $null) }
    else { [IO.File]::Move($tmp, $path) }
}

function Get-RegistrySnapshot($key, [string]$name) {
    if ($key.GetValueNames() -contains $name) {
        $kind = $key.GetValueKind($name).ToString()
        $value = $key.GetValue($name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        return [pscustomobject]@{ Exists = $true; Kind = $kind; Value = $value }
    }
    return [pscustomobject]@{ Exists = $false; Kind = ''; Value = $null }
}

function Get-ProxyState {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings', $false)
    if ($null -eq $key) { throw 'Internet Settings registry key is unavailable' }
    try {
        return [pscustomobject]@{
            Enable = Get-RegistrySnapshot $key 'ProxyEnable'
            Server = Get-RegistrySnapshot $key 'ProxyServer'
            Override = Get-RegistrySnapshot $key 'ProxyOverride'
        }
    }
    finally { $key.Close() }
}

function Test-SnapshotEqual($left, $right) {
    if ($null -eq $left -or $null -eq $right) { return ($null -eq $left -and $null -eq $right) }
    if ([bool]$left.Exists -ne [bool]$right.Exists) { return $false }
    if (-not $left.Exists) { return $true }
    if ([string]$left.Kind -cne [string]$right.Kind) { return $false }
    if ($left.Value -is [Array] -or $right.Value -is [Array]) {
        return ((ConvertTo-Json -InputObject @($left.Value) -Compress -Depth 5) -ceq (ConvertTo-Json -InputObject @($right.Value) -Compress -Depth 5))
    }
    return ([string]$left.Value -ceq [string]$right.Value)
}

function Test-ProxyStateEqual($left, $right) {
    if ($null -eq $left -or $null -eq $right) { return $false }
    foreach ($name in @('Enable', 'Server', 'Override')) {
        if (-not (Test-SnapshotEqual $left.$name $right.$name)) { return $false }
    }
    return $true
}

function Set-RegistrySnapshot([string]$name, $snapshot, $key) {
    if (-not $snapshot.Exists) {
        if ($key.GetValueNames() -contains $name) { $key.DeleteValue($name, $false) }
        return
    }
    $kind = [Enum]::Parse([Microsoft.Win32.RegistryValueKind], [string]$snapshot.Kind)
    $value = $snapshot.Value
    switch ($kind) {
        'DWord' { $value = [int]$snapshot.Value }
        'QWord' { $value = [long]$snapshot.Value }
        'String' { $value = [string]$snapshot.Value }
        'ExpandString' { $value = [string]$snapshot.Value }
        'MultiString' { $value = [string[]]@($snapshot.Value) }
        'Binary' { $value = [byte[]]@($snapshot.Value) }
    }
    $key.SetValue($name, $value, $kind)
}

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

function Save-CompletedLease($lease, [string]$phase) {
    $lease.phase = $phase
    $lease.completedAt = (Get-Date).ToString('o')
    $path = Join-Path (Split-Path -Parent (Get-ProxyLeasePath)) 'proxy-lease.last.json'
    $tmp = "$path.tmp.$PID"
    [IO.File]::WriteAllText($tmp, (ConvertTo-Json -InputObject $lease -Depth 10), (New-Object Text.UTF8Encoding($false)))
    if (Test-Path -LiteralPath $path) { [IO.File]::Replace($tmp, $path, $null) }
    else { [IO.File]::Move($tmp, $path) }
}

function Ensure-LegacyMigrationMarker($lease) {
    if (-not $lease.legacyMigrationChecked) { return }
    $marker = Join-Path (Split-Path -Parent (Get-ProxyLeasePath)) 'proxy-lease-legacy-migration.json'
    if (-not (Test-Path -LiteralPath $marker)) {
        [IO.File]::WriteAllText($marker, '{"version":1}', (New-Object Text.UTF8Encoding($false)))
    }
}

function Restore-ProxyLease {
    $path = Get-ProxyLeasePath
    if (-not (Test-Path -LiteralPath $path)) { return $true }
    $lease = $null
    try {
        $lease = [IO.File]::ReadAllText($path, [Text.Encoding]::UTF8) | ConvertFrom-Json
        if ($null -eq $lease -or $null -eq $lease.baseline) { throw 'proxy lease is incomplete' }
        Ensure-LegacyMigrationMarker $lease
        $phase = 'RESTORED'
        if ($lease.active) {
            $lease.phase = 'RESTORING'
            Save-ProxyLease $lease
            $current = Get-ProxyState
            $matchesOwnedState = $false
            foreach ($known in @($lease.ownedStates)) {
                if (Test-ProxyStateEqual $current $known) { $matchesOwnedState = $true; break }
            }
            if (-not $matchesOwnedState) {
                $phase = 'RESTORED_WITH_USER_CHANGE'
                Write-GuardLog 'proxy restore skipped: current settings differ from every state written by LocalEgress'
            }
            elseif ($cfg.proxy_policy.restore_on_exit) {
                Set-ManagedProxyValue $lease 'Server' $lease.baseline.Server
                Set-ManagedProxyValue $lease 'Override' $lease.baseline.Override
                Set-ManagedProxyValue $lease 'Enable' $lease.baseline.Enable
                Invoke-ProxyRefresh
                if ($cfg.governor.flush_dns) { & ipconfig.exe /flushdns 2>&1 | Out-Null }
                Write-GuardLog 'proxy lease restored to its per-session baseline'
            }
            else {
                $phase = 'RELEASED_BY_POLICY'
                Write-GuardLog 'proxy lease released without restoring by restore_on_exit=false'
            }
        }
        Save-CompletedLease $lease $phase
        Remove-Item -LiteralPath $path -Force
        $script:lastAction = "restored: $phase"
        $script:lastError = ''
        Publish-GuardState $lease
        return $true
    }
    catch {
        if ($lease) {
            $lease.phase = 'RECOVERY_REQUIRED'
            $lease.lastError = $_.Exception.Message
            try { Save-ProxyLease $lease } catch { }
            $script:lastAction = 'restore failed; journal retained'
            $script:lastError = $_.Exception.Message
            try { Publish-GuardState $lease } catch { }
        }
        Write-GuardLog ("proxy lease restore failed; journal retained: " + $_.Exception.Message)
        return $false
    }
}

function New-ProxyLease {
    $baseline = Get-ProxyState
    $userDir = Split-Path -Parent (Get-ProxyLeasePath)
    $migrationMarker = Join-Path $userDir 'proxy-lease-legacy-migration.json'
    $migrationChecked = -not (Test-Path -LiteralPath $migrationMarker)
    if ($migrationChecked) {
        $legacyPath = Join-Path $cfg.paths.data 'proxy-backup.json'
        if (Test-Path -LiteralPath $legacyPath) {
            try {
                $legacy = [IO.File]::ReadAllText($legacyPath, [Text.Encoding]::UTF8) | ConvertFrom-Json
                $baseline = [pscustomobject]@{
                    Enable = [pscustomobject]@{ Exists = $true; Kind = 'DWord'; Value = [int]$legacy.Enable }
                    Server = [pscustomobject]@{ Exists = $true; Kind = 'String'; Value = [string]$legacy.Server }
                    Override = [pscustomobject]@{ Exists = $true; Kind = 'String'; Value = [string]$legacy.Override }
                }
                Write-GuardLog 'migrated the legacy install-time proxy baseline into the first user lease'
            }
            catch { Write-GuardLog ("legacy proxy baseline unavailable; using current HKCU state: " + $_.Exception.Message) }
        }
    }
    $lease = [pscustomobject]@{
        version = 1
        leaseId = [guid]::NewGuid().ToString('N')
        phase = 'ACTIVE'
        startedAt = (Get-Date).ToString('o')
        legacyMigrationChecked = $migrationChecked
        baseline = $baseline
        active = $false
        ownedStates = @($baseline)
    }
    Save-ProxyLease $lease
    Ensure-LegacyMigrationMarker $lease
    Write-GuardLog ("proxy lease started id=" + $lease.leaseId)
    return $lease
}

function Add-OwnedProxyState($lease, $state) {
    foreach ($known in @($lease.ownedStates)) {
        if (Test-ProxyStateEqual $known $state) { return }
    }
    $lease.ownedStates = @($lease.ownedStates) + @($state)
}

function Set-ManagedProxyValue($lease, [string]$name, $snapshot) {
    $current = Get-ProxyState
    $matchesKnownState = $false
    foreach ($known in @($lease.ownedStates)) {
        if (Test-ProxyStateEqual $current $known) { $matchesKnownState = $true; break }
    }
    if (-not $matchesKnownState) { throw 'proxy settings changed outside LocalEgress during the lease' }
    $currentValue = $current.$name
    if (Test-SnapshotEqual $currentValue $snapshot) { return }

    $desired = [pscustomobject]@{ Enable = $current.Enable; Server = $current.Server; Override = $current.Override }
    $desired.$name = $snapshot
    $lease.active = $true
    Add-OwnedProxyState $lease $desired
    Save-ProxyLease $lease

    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings', $true)
    if ($null -eq $key) { throw 'Internet Settings registry key is unavailable for writing' }
    try { Set-RegistrySnapshot $name $snapshot $key }
    finally { $key.Close() }
    Invoke-ProxyRefresh
    if ($cfg.governor.flush_dns) { & ipconfig.exe /flushdns 2>&1 | Out-Null }
    Add-OwnedProxyState $lease (Get-ProxyState)
    Save-ProxyLease $lease
}

function Set-ProxyOff($lease) {
    $off = [pscustomobject]@{ Exists = $true; Kind = 'DWord'; Value = 0 }
    Set-ManagedProxyValue $lease 'Enable' $off
    $script:lastAction = 'proxy disabled (TUN healthy or upstream down)'
}

function Set-ProxyOn($lease) {
    $server = [pscustomobject]@{ Exists = $true; Kind = 'String'; Value = ("{0}:{1}" -f $cfg.upstream.host, $cfg.upstream.port) }
    $on = [pscustomobject]@{ Exists = $true; Kind = 'DWord'; Value = 1 }
    Set-ManagedProxyValue $lease 'Server' $server
    Set-ManagedProxyValue $lease 'Enable' $on
    $script:lastAction = 'proxy enabled for fallback'
}

function Test-LEServiceRunning {
    try { return (Get-Service -Name 'LocalEgress' -ErrorAction Stop).Status -ne 'Stopped' }
    catch {
        if ($_.FullyQualifiedErrorId -match 'NoServiceFoundForGivenName' -or $_.Exception.Message -match 'Cannot find any service|does not exist as an installed service') { return $false }
        Write-GuardLog ("service status unknown; preserving proxy lease: " + $_.Exception.Message)
        return $true
    }
}

Write-GuardLog "guard started (pid=$PID once=$Once restoreOnly=$RestoreOnly mode=$($cfg.proxy_policy.mode))"

try {
    if ($RestoreOnly) {
        if (-not (Restore-ProxyLease)) { throw 'proxy lease restoration failed' }
        Write-GuardLog 'restore-only request completed'
    }
    else {
        while ($true) {
            if (-not (Test-LEServiceRunning)) {
                [void](Restore-ProxyLease)
                if ($Once) { break }
                Start-Sleep -Milliseconds ([int]$cfg.governor.poll_ms)
                continue
            }

            $leasePath = Get-ProxyLeasePath
            if (-not (Test-Path -LiteralPath $leasePath)) { $lease = New-ProxyLease }
            else {
                try { $lease = [IO.File]::ReadAllText($leasePath, [Text.Encoding]::UTF8) | ConvertFrom-Json }
                catch {
                    Write-GuardLog ("proxy lease is unreadable; skipping registry changes: " + $_.Exception.Message)
                    if ($Once) { break }
                    Start-Sleep -Milliseconds ([int]$cfg.governor.poll_ms)
                    continue
                }
            }

            if ($null -eq $lease -or $null -eq $lease.baseline -or $null -eq $lease.ownedStates) {
                Write-GuardLog 'proxy lease is incomplete; skipping registry changes'
                if ($Once) { break }
                Start-Sleep -Milliseconds ([int]$cfg.governor.poll_ms)
                continue
            }
            Ensure-LegacyMigrationMarker $lease

            $healthIntervalSec = 60
            if ($cfg.governor -and [int]$cfg.governor.tun_health_interval_s -gt 0) { $healthIntervalSec = [int]$cfg.governor.tun_health_interval_s }
            $statusPath = Join-Path $cfg.paths.data 'status.json'
            $statusFresh = $false
            $alive = $false
            $tunOk = $false
            $stJson = $null
            if (Test-Path -LiteralPath $statusPath) {
                try {
                    $stItem = Get-Item -LiteralPath $statusPath -ErrorAction Stop
                    if (((Get-Date) - $stItem.LastWriteTime).TotalSeconds -le 15) {
                        $stJson = [IO.File]::ReadAllText($statusPath, [Text.Encoding]::UTF8) | ConvertFrom-Json
                        if ($null -ne $stJson -and $null -ne $stJson.upstream -and $null -ne $stJson.health) {
                            $alive = [bool]$stJson.upstream
                            $tunOk = [bool]$stJson.health
                            $statusFresh = $true
                        }
                    }
                } catch { }
            }
            Update-ServiceLease $stJson
            # A new service lease while this guard lease is still owning HKCU means two takeovers overlapped:
            # keep the user's registry state untouched, but say so instead of silently diverging.
            if ($lease.active -and $script:serviceLeaseId) {
                if (-not $script:leaseServiceLeaseId) { $script:leaseServiceLeaseId = $script:serviceLeaseId }
                elseif ($script:serviceLeaseId -ne $script:leaseServiceLeaseId -and -not $script:guardLeaseMismatch) {
                    $script:guardLeaseMismatch = $true
                    Add-GuardConflict ("service lease changed during this proxy lease (" + $script:leaseServiceLeaseId + " -> " + $script:serviceLeaseId + "); registry state kept")
                    Write-GuardLog ("CONFLICT: service lease changed " + $script:leaseServiceLeaseId + " -> " + $script:serviceLeaseId + "; keeping HKCU state")
                }
            }
            $meta = Get-LETunAdapter $cfg
            if (-not $statusFresh) {
                if (-not $script:LastFallbackProbe -or ((Get-Date) - $script:LastFallbackProbe).TotalSeconds -ge $healthIntervalSec) {
                    $script:LastFallbackProbe = Get-Date
                    $script:FallbackAlive = Test-LEUpstream $cfg
                    $script:FallbackTunOk = ($script:FallbackAlive -and [bool]$meta -and (Test-LEHealth $cfg))
                }
                $alive = [bool]$script:FallbackAlive
                $tunOk = [bool]$script:FallbackTunOk
            }
            $proxy = Get-ProxyState
            $expectedServer = "{0}:{1}" -f $cfg.upstream.host, $cfg.upstream.port
            $matchesLeaseState = $false
            foreach ($known in @($lease.ownedStates)) {
                if (Test-ProxyStateEqual $proxy $known) { $matchesLeaseState = $true; break }
            }

            if (-not $matchesLeaseState) {
                Write-GuardLog 'SKIP: user changed proxy state during this lease; leaving it untouched'
            }
            elseif ($cfg.proxy_policy.mode -eq 'respect-user' -and $proxy.Enable.Exists -and [int]$proxy.Enable.Value -eq 1 -and $proxy.Server.Exists -and [string]$proxy.Server.Value -ne $expectedServer) {
                Write-GuardLog ("SKIP: user manages proxy ($($proxy.Server.Value))")
            }
            elseif (-not $alive) {
                if ($proxy.Enable.Exists -and [int]$proxy.Enable.Value -eq 1) { Set-ProxyOff $lease; Write-GuardLog 'upstream down: proxy disabled' }
            }
            elseif ($meta -and $tunOk) {
                if ($proxy.Enable.Exists -and [int]$proxy.Enable.Value -eq 1) { Set-ProxyOff $lease; Write-GuardLog 'TUN healthy: proxy disabled (browser via TUN)' }
            }
            elseif (-not $proxy.Enable.Exists -or [int]$proxy.Enable.Value -eq 0) {
                Set-ProxyOn $lease
                Write-GuardLog 'TUN unavailable: proxy enabled for fallback'
            }

            Publish-GuardState $lease
            if ($Once) { break }
            Start-Sleep -Milliseconds ([int]$cfg.governor.poll_ms)
        }
    }
}
finally {
    Write-GuardLog 'guard exiting'
    try { $mutex.ReleaseMutex() } catch { }
    $mutex.Dispose()
}
