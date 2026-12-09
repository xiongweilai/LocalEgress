param([switch]$SkipBuild)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$version = (Get-Content (Join-Path $root 'VERSION') -Raw).Trim()
$dist = Join-Path $root 'dist'
$stage = Join-Path $dist "LocalEgress-$version"

if (-not $SkipBuild) {
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root 'build.ps1')
    if ($LASTEXITCODE -ne 0) { throw 'build failed' }
}

if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Path $stage -Force | Out-Null

# Binaries (no mihomo core; obtain separately)
New-Item -ItemType Directory -Path (Join-Path $stage 'bin\app') -Force | Out-Null
Copy-Item (Join-Path $root 'bin\app\*.exe') (Join-Path $stage 'bin\app') -Force
Copy-Item (Join-Path $root 'bin\app\*.dll') (Join-Path $stage 'bin\app') -Force
Copy-Item (Join-Path $root 'bin\app\*.config') (Join-Path $stage 'bin\app') -Force
New-Item -ItemType Directory -Path (Join-Path $stage 'bin\mihomo') -Force | Out-Null
@'
Put the mihomo core here before first run:

  mihomo.exe
  wintun.dll
  geoip.dat
  geosite.dat
  geoip.metadb   (optional)

On a machine that already has a verified core, run from the package root:

  powershell -NoProfile -ExecutionPolicy Bypass -File scripts\fetch-core.ps1 -FromLocal "D:\path\to\core"

LocalEgress does not bundle mihomo (GPL-3.0); see NOTICE.md.
'@ | Set-Content -LiteralPath (Join-Path $stage 'bin\mihomo\FETCH-CORE.txt') -Encoding UTF8

# Config / scripts / docs
# Ship the default config (direct_processes empty); never ship machine-specific config or .bak_* files.
New-Item -ItemType Directory -Path (Join-Path $stage 'config') -Force | Out-Null
Get-ChildItem (Join-Path $root 'config') -File |
    Where-Object { $_.Name -notmatch '\.bak_' -and $_.Name -ne 'localegress.json' -and $_.Name -ne 'localegress.default.json' } |
    Copy-Item -Destination (Join-Path $stage 'config') -Force
Copy-Item (Join-Path $root 'config\localegress.default.json') (Join-Path $stage 'config\localegress.json') -Force
New-Item -ItemType Directory -Path (Join-Path $stage 'scripts') -Force | Out-Null
Copy-Item (Join-Path $root 'scripts\*.ps1') (Join-Path $stage 'scripts') -Force
Copy-Item (Join-Path $root 'scripts\*.vbs') (Join-Path $stage 'scripts') -Force
Copy-Item (Join-Path $root 'docs') (Join-Path $stage 'docs') -Recurse -Force
foreach ($f in @('README.md', 'LICENSE', 'NOTICE.md', 'VERSION', 'CHANGELOG.md', 'SECURITY.md', 'CONTRIBUTING.md', 'update.json')) {
    Copy-Item (Join-Path $root $f) (Join-Path $stage $f) -Force
}

# Checksums (relative paths)
$files = Get-ChildItem $stage -Recurse -File | Sort-Object FullName
$lines = foreach ($f in $files) {
    $h = (Get-FileHash $f.FullName -Algorithm SHA256).Hash
    $rel = $f.FullName.Substring($stage.Length + 1).Replace('\', '/')
    "{0}  {1}" -f $h, $rel
}
[IO.File]::WriteAllText((Join-Path $stage 'SHA256SUMS.txt'), ($lines -join "`r`n") + "`r`n", (New-Object Text.UTF8Encoding($false)))

# Zip
$zip = Join-Path $dist "LocalEgress-$version.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Add-Type -AssemblyName System.IO.Compression.FileSystem
[IO.Compression.ZipFile]::CreateFromDirectory($stage, $zip)
$zipHash = (Get-FileHash $zip -Algorithm SHA256).Hash
[IO.File]::WriteAllText("$zip.sha256", ($zipHash + "  LocalEgress-$version.zip`r`n"), (New-Object Text.UTF8Encoding($false)))

Write-Host ("package: {0}" -f $zip)
Write-Host ("sha256 : {0}" -f $zipHash)
Write-Host ("files  : {0}" -f $files.Count)
