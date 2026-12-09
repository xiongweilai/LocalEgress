param(
    [string]$FromLocal,
    [string]$Version = '1.19.34'
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$cfg = Get-LEConfig
$dest = Get-LEMihomoDir $cfg
New-Item -ItemType Directory -Path $dest -Force | Out-Null

if (-not $FromLocal) {
    throw "Download mode is not enabled in M0. Use: fetch-core.ps1 -FromLocal <dir containing mihomo.exe, wintun.dll, geoip.dat, geosite.dat>"
}
if (-not (Test-Path $FromLocal)) { throw "source not found: $FromLocal" }

$files = @('mihomo.exe', 'wintun.dll', 'geoip.dat', 'geosite.dat')
$optional = @('geoip.metadb')
$hashes = @()
foreach ($f in $files) {
    $src = Join-Path $FromLocal $f
    if (-not (Test-Path $src)) { throw "missing source file: $src" }
    Copy-Item -LiteralPath $src -Destination (Join-Path $dest $f) -Force
    $h = (Get-FileHash -LiteralPath (Join-Path $dest $f) -Algorithm SHA256).Hash
    $hashes += ("{0}  {1}" -f $h, $f)
    Write-Host ("  {0}  {1}" -f $f, $h)
}
foreach ($f in $optional) {
    $src = Join-Path $FromLocal $f
    if (Test-Path $src) {
        Copy-Item -LiteralPath $src -Destination (Join-Path $dest $f) -Force
        $h = (Get-FileHash -LiteralPath (Join-Path $dest $f) -Algorithm SHA256).Hash
        $hashes += ("{0}  {1}" -f $h, $f)
        Write-Host ("  {0}  {1} (optional)" -f $f, $h)
    }
}
[IO.File]::WriteAllText((Join-Path $dest 'SHA256SUMS.txt'), ($hashes -join "`r`n") + "`r`n", (New-Object Text.UTF8Encoding($false)))
Write-Host ("core installed to {0} (version requested: {1})" -f $dest, $Version)
