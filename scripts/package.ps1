<#
.SYNOPSIS
    Build the Rust build in release mode and assemble dist\release-<version>.

.DESCRIPTION
    Two things have to be true before a binary is shipped, and both are checked here rather than trusted:

    * the front end is built first, because the desktop binary embeds `ui\dist` at compile time;
    * the three executables are renamed to the names the service registration, the Start menu and
      `verify.ps1` already use - `LocalEgress.exe`, `LocalEgress.Service.exe`, `LocalEgress.Gui.exe`. Cargo
      cannot produce a dot in a binary name, so the rename happens during assembly.

    The release folder also gets a VERSION file and SHA256SUMS.txt, so a switch can be verified after the
    fact without rebuilding anything.

.PARAMETER Version
    Version string for the release folder and its VERSION file. Default 2.2.11 (the workspace version).

.PARAMETER SkipBuild
    Assemble from the binaries already in target\release (useful when only the manifest changed).

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\package.ps1
#>
[CmdletBinding()]
param(
    [string]$Version = '2.2.11',
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$ui = Join-Path $repo 'ui'
$target = Join-Path $repo 'target\release'
$out = Join-Path $repo ('dist\release-' + $Version)

function Write-Head([string]$text) {
    Write-Host ''
    Write-Host "== $text" -ForegroundColor Cyan
}

function Invoke-Step([string]$what, [string]$exe, [string[]]$arguments, [string]$workingDirectory) {
    Write-Head $what
    Push-Location $workingDirectory
    try {
        & $exe @arguments
        if ($LASTEXITCODE -ne 0) { throw "$what failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
}

if (-not $SkipBuild) {
    Invoke-Step 'frontend (tsc + vite)' 'npm' @('run', 'build') $ui
    Invoke-Step 'cargo build --workspace --release' 'cargo' @('build', '--workspace', '--release') $repo
}

$map = @(
    @{ From = 'LocalEgress.exe';        To = 'LocalEgress.exe';        Role = 'CLI / installer helper' },
    @{ From = 'LocalEgress_Service.exe'; To = 'LocalEgress.Service.exe'; Role = 'service (SCM entry)' },
    @{ From = 'LocalEgress_Gui.exe';     To = 'LocalEgress.Gui.exe';     Role = 'desktop UI' }
)

Write-Head 'assemble'
if (Test-Path -LiteralPath $out) { Remove-Item -LiteralPath $out -Recurse -Force }
New-Item -ItemType Directory -Path $out | Out-Null

$sums = @()
foreach ($entry in $map) {
    $source = Join-Path $target $entry.From
    if (-not (Test-Path -LiteralPath $source)) { throw "missing release binary: $source" }
    $destination = Join-Path $out $entry.To
    Copy-Item -LiteralPath $source -Destination $destination -Force
    $item = Get-Item -LiteralPath $destination
    $hash = (Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash.ToLowerInvariant()
    $sums += ("{0}  {1}" -f $hash, $entry.To)
    Write-Host ("   {0,-24} {1,12:N0} bytes  {2}" -f $entry.To, $item.Length, $entry.Role)
}

# Nothing else goes in the folder: config, data and logs belong to the install, not the build.
Set-Content -LiteralPath (Join-Path $out 'VERSION') -Value $Version -Encoding ASCII
$sums | Set-Content -LiteralPath (Join-Path $out 'SHA256SUMS.txt') -Encoding ASCII

Write-Head 'done'
Write-Host "   folder : $out"
Write-Host "   version: $Version"
Write-Host ("   total  : {0:N0} bytes" -f ((Get-ChildItem -LiteralPath $out -File | Measure-Object -Property Length -Sum).Sum))
