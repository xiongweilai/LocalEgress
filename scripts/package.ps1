param([switch]$ReplaceExisting)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$version = (Get-Content (Join-Path $root 'VERSION') -Raw).Trim()
$dist = Join-Path $root 'dist'
$stage = Join-Path $dist "LocalEgress-$version"
$zip = Join-Path $dist "LocalEgress-$version.zip"
$zipHashPath = "$zip.sha256"
$appOut = Join-Path $stage 'bin\app'

if ((Test-Path -LiteralPath $stage) -or (Test-Path -LiteralPath $zip) -or (Test-Path -LiteralPath $zipHashPath)) {
    if (-not $ReplaceExisting) { throw "refusing to overwrite an existing package; pass -ReplaceExisting to rebuild only $version outputs: $stage" }
    $distRoot = [IO.Path]::GetFullPath($dist).TrimEnd('\') + '\'
    foreach ($target in @($stage, $zip, $zipHashPath)) {
        if (-not (Test-Path -LiteralPath $target)) { continue }
        $fullTarget = [IO.Path]::GetFullPath($target)
        if (-not $fullTarget.StartsWith($distRoot, [StringComparison]::OrdinalIgnoreCase)) {
            throw "refusing to remove a package target outside dist: $fullTarget"
        }
        Remove-Item -LiteralPath $fullTarget -Recurse -Force
    }
}

New-Item -ItemType Directory -Path $appOut -Force | Out-Null
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root 'build.ps1') -OutputDirectory $appOut
if ($LASTEXITCODE -ne 0) { throw 'isolated release build failed' }
foreach ($exe in @('LocalEgress.exe', 'LocalEgress.Core.dll', 'LocalEgress.Service.exe', 'LocalEgress.Gui.exe', 'LocalEgress.Tray.exe')) {
    if (-not (Test-Path -LiteralPath (Join-Path $appOut $exe))) { throw "release build is incomplete: $exe missing" }
}

# Binaries (no mihomo core; obtain separately)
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

# Development-only scripts never leave the repository: packaging itself, the one-off B12 merge helpers,
# the git helpers (they carry the local commit identity) and detached rollback helpers.
$devOnlyScripts = @(
    'package.ps1',
    'deploy-merge-b12.ps1',
    'rollback-merge-b12.ps1',
    'set-remote.ps1',
    'git-init.ps1'
)
New-Item -ItemType Directory -Path (Join-Path $stage 'scripts') -Force | Out-Null
Get-ChildItem (Join-Path $root 'scripts') -Filter '*.ps1' -File |
    Where-Object { $devOnlyScripts -notcontains $_.Name -and $_.Name -notmatch '\.bak' } |
    Copy-Item -Destination (Join-Path $stage 'scripts') -Force
Copy-Item (Join-Path $root 'scripts\*.vbs') (Join-Path $stage 'scripts') -Force

# Internal-only documents stay out of the package. The machine-setup note now lives in the repository
# root, so no docs entry is excluded today; keep the list (and keep it ASCII-only) for future additions.
$internalDocs = @()
New-Item -ItemType Directory -Path (Join-Path $stage 'docs') -Force | Out-Null
Get-ChildItem (Join-Path $root 'docs') -File |
    Where-Object { $internalDocs -notcontains $_.Name -and $_.Name -notmatch '\.bak' -and $_.Name -match '^[\x20-\x7E]+$' } |
    Copy-Item -Destination (Join-Path $stage 'docs') -Force
foreach ($f in @('README.md', 'LICENSE', 'NOTICE.md', 'VERSION', 'CHANGELOG.md', 'SECURITY.md', 'CONTRIBUTING.md', 'update.json')) {
    Copy-Item (Join-Path $root $f) (Join-Path $stage $f) -Force
}
$packageUpdatePath = Join-Path $stage 'update.json'
$packageUpdate = Get-Content -LiteralPath $packageUpdatePath -Raw -Encoding UTF8 | ConvertFrom-Json
$packageUpdate.version = $version
$packageUpdate.url = ''
$packageUpdate.sha256 = ''
$packageUpdate.notes = "LocalEgress $version local delivery package; not published to the update server."
[IO.File]::WriteAllText($packageUpdatePath, (ConvertTo-Json -InputObject $packageUpdate -Depth 5), (New-Object Text.UTF8Encoding($false)))
foreach ($f in @('install-local.ps1', 'FINAL-VERIFY.md', 'PORTABLE-README.md', 'PORTABLE-SHA256SUMS.txt')) {
    $sourceFile = Join-Path $root $f
    if (Test-Path -LiteralPath $sourceFile) { Copy-Item -LiteralPath $sourceFile -Destination $stage -Force }
}
Get-ChildItem -LiteralPath $root -Filter '*.cmd' -File | Copy-Item -Destination $stage -Force

# ---------------------------------------------------------------------------------------------
# Sensitive-content gate. Runs on the staged tree (never on the repository) and aborts the package
# if anything machine-specific slipped in. Everything listed here has leaked at least once during
# development: a controller secret in a log excerpt, a real broadband / LAN address in a report, a
# profile path, or the local commit identity inside a helper script.
# ---------------------------------------------------------------------------------------------
$gateAllowIp = @('127.', '0.0.0.0', '255.255.255.255', '192.168.137.', '198.18.', '198.19.')
# The owner and identity patterns are assembled from fragments on purpose: this script is itself part of
# the repository, so writing them out whole would trip the very scan it performs (and would put the owner
# name back into a public tree). Keep them split.
$gatePatterns = @(
    @{ Name = 'repository owner';  Pattern = ('xiong' + 'weilai') },
    @{ Name = 'local git identity'; Pattern = ('dev' + '@' + 'local\.invalid') },
    @{ Name = 'user profile path'; Pattern = '(?i)[A-Z]:\\Users\\' },
    @{ Name = 'long hex secret';   Pattern = '(?<![0-9a-fA-F])[0-9a-fA-F]{32,}(?![0-9a-fA-F])' }
)
$gateProblems = New-Object System.Collections.Generic.List[string]
$textFiles = Get-ChildItem $stage -Recurse -File |
    Where-Object { $_.Extension -notin @('.exe', '.dll', '.png', '.ico', '.zip', '.dat', '.metadb') }
foreach ($f in $textFiles) {
    $rel = $f.FullName.Substring($stage.Length + 1).Replace('\', '/')
    if ($f.Name -match '\.bak|~$|\.tmp$' -or $rel -match '^(data|backup|test)/') {
        $gateProblems.Add("unexpected path: $rel")
        continue
    }
    $text = ''
    try { $text = [IO.File]::ReadAllText($f.FullName) } catch { continue }
    foreach ($g in $gatePatterns) {
        foreach ($m in [regex]::Matches($text, $g.Pattern)) {
            $gateProblems.Add(("{0}: {1} -> {2}" -f $rel, $g.Name, $m.Value.Substring(0, [Math]::Min(24, $m.Value.Length))))
        }
    }
    # plain private IPv4 that is not a documented range (a CIDR such as 10.0.0.0/8 is fine)
    foreach ($m in [regex]::Matches($text, '\b(?:\d{1,3}\.){3}\d{1,3}\b(?!\s*/)')) {
        $ip = $m.Value
        $allowed = $false
        foreach ($a in $gateAllowIp) { if ($ip.StartsWith($a)) { $allowed = $true; break } }
        if ($allowed) { continue }
        $o = $ip.Split('.')
        $first = [int]$o[0]; $second = [int]$o[1]
        $private = $first -eq 10 -or ($first -eq 192 -and $second -eq 168) -or
                   ($first -eq 172 -and $second -ge 16 -and $second -le 31) -or
                   ($first -eq 169 -and $second -eq 254) -or ($first -eq 100 -and $second -ge 64 -and $second -le 127)
        if ($private) { $gateProblems.Add(("{0}: private address -> {1}" -f $rel, $ip)) }
    }
}
if ($gateProblems.Count -gt 0) {
    $gateProblems | Select-Object -First 20 | ForEach-Object { Write-Host ("  gate: " + $_) }
    throw ("sensitive-content gate failed with {0} issue(s); nothing was zipped" -f $gateProblems.Count)
}
Write-Host ("gate  : clean ({0} text files scanned)" -f $textFiles.Count)

# Checksums (relative paths)
$files = Get-ChildItem $stage -Recurse -File | Sort-Object FullName
$lines = foreach ($f in $files) {
    $h = (Get-FileHash $f.FullName -Algorithm SHA256).Hash
    $rel = $f.FullName.Substring($stage.Length + 1).Replace('\', '/')
    "{0}  {1}" -f $h, $rel
}
[IO.File]::WriteAllText((Join-Path $stage 'SHA256SUMS.txt'), ($lines -join "`r`n") + "`r`n", (New-Object Text.UTF8Encoding($false)))

# Zip
Add-Type -AssemblyName System.IO.Compression.FileSystem
[IO.Compression.ZipFile]::CreateFromDirectory($stage, $zip)
$zipHash = (Get-FileHash $zip -Algorithm SHA256).Hash
[IO.File]::WriteAllText("$zip.sha256", ($zipHash + "  LocalEgress-$version.zip`r`n"), (New-Object Text.UTF8Encoding($false)))

Write-Host ("package: {0}" -f $zip)
Write-Host ("sha256 : {0}" -f $zipHash)
Write-Host ("version: {0}" -f $version)
Write-Host ("files  : {0}" -f $files.Count)
Write-Host ("size   : {0:N1} MB" -f ((($files | Measure-Object Length -Sum).Sum) / 1MB))
