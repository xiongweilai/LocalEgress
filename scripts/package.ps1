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

    B plan: `bin\clash-rs\` (fork core `LocalEgress-Engine.exe`, untouched A-plan `clash-rs-orig.exe`,
    `wintun.dll`, `LICENSE`) is copied verbatim into `clash-rs\` inside the release folder. cutover.ps1
    installs it to <InstallRoot>\bin\clash-rs\. Their hashes are listed in SHA256SUMS.txt as `clash-rs/<name>`.

.PARAMETER Version
    Version string for the release folder and its VERSION file. When omitted it is read from
    `[workspace.package] version` in the repo's Cargo.toml, so the manifest stays the single source of truth.

.PARAMETER SkipBuild
    Assemble from the binaries already in target\release (useful when only the manifest changed).

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\package.ps1
#>
[CmdletBinding()]
param(
    [string]$Version = '',
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($Version)) {
    $cargoToml = Get-Content -LiteralPath (Join-Path $repo 'Cargo.toml') -Raw
    if ($cargoToml -match '(?m)^\[workspace\.package\][\s\S]*?^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw 'Could not determine workspace version from Cargo.toml; pass -Version explicitly.'
    }
}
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

# B plan: the fork core ships in the same release, under `clash-rs\`. cutover.ps1 copies that folder to
# <InstallRoot>\bin\clash-rs\. `clash-rs-orig.exe` is the untouched A-plan binary kept for level-2 rollback.
$coreMap = @(
    @{ From = 'LocalEgress-Engine.exe'; Role = 'fork core (B plan)' },
    @{ From = 'clash-rs-orig.exe';      Role = 'untouched A-plan binary (level-2 rollback)' },
    @{ From = 'wintun.dll';             Role = 'Wintun 0.14.1 amd64' },
    @{ From = 'LICENSE';                Role = 'clash-rs Apache-2.0 license' }
)
$coreSource = Join-Path $repo 'bin\clash-rs'
$coreOut = Join-Path $out 'clash-rs'
New-Item -ItemType Directory -Path $coreOut | Out-Null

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
foreach ($entry in $coreMap) {
    $source = Join-Path $coreSource $entry.From
    if (-not (Test-Path -LiteralPath $source)) { throw "missing core payload: $source" }
    $destination = Join-Path $coreOut $entry.From
    Copy-Item -LiteralPath $source -Destination $destination -Force
    $item = Get-Item -LiteralPath $destination
    $hash = (Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash.ToLowerInvariant()
    $sums += ("{0}  clash-rs/{1}" -f $hash, $entry.From)
    Write-Host ("   {0,-24} {1,12:N0} bytes  {2}" -f ('clash-rs\' + $entry.From), $item.Length, $entry.Role)
}

# Nothing else goes in the folder: config, data and logs belong to the install, not the build.
Set-Content -LiteralPath (Join-Path $out 'VERSION') -Value $Version -Encoding ASCII
$sums | Set-Content -LiteralPath (Join-Path $out 'SHA256SUMS.txt') -Encoding ASCII

Write-Head 'done'
Write-Host "   folder : $out"
Write-Host "   version: $Version"
Write-Host ("   total  : {0:N0} bytes" -f ((Get-ChildItem -LiteralPath $out -File | Measure-Object -Property Length -Sum).Sum))
