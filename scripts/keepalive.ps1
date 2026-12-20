$ErrorActionPreference = 'SilentlyContinue'
. (Join-Path $PSScriptRoot 'common.ps1')
$cfg = Get-LEConfig
$guard = Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" |
    Where-Object { $_.CommandLine -match 'proxy-guard\.ps1' }
if (-not $guard) {
    Start-Process -FilePath 'wscript.exe' -ArgumentList '//B', ('"' + (Join-Path $PSScriptRoot 'guard-hidden.vbs') + '"') -WindowStyle Hidden
    Write-LELog $cfg 'keepalive: guard missing, spawned' 'guard'
}
