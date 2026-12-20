param([switch]$Once)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$cfg = Get-LEConfig

# Compatibility entry point for older scheduled tasks. TUN and route ownership now
# belong to the Windows service; this script must never start/kill mihomo itself.
$service = Get-Service -Name 'LocalEgress' -ErrorAction SilentlyContinue
if ($null -eq $service) {
    Write-LELog $cfg 'legacy watcher refused to run: LocalEgress Windows service is not installed' 'watcher'
    exit 1
}

try {
    if ($service.Status -ne 'Running' -and $service.Status -ne 'StartPending') {
        Start-Service -Name 'LocalEgress' -ErrorAction Stop
    }
    $service = Get-Service -Name 'LocalEgress'
    Write-LELog $cfg ("legacy watcher delegated TUN ownership to the Windows service (status=$($service.Status))") 'watcher'
}
catch {
    Write-LELog $cfg ("could not start the Windows service: " + $_.Exception.Message) 'watcher'
    throw
}
