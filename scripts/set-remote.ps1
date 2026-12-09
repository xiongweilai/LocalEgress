param(
    [Parameter(Mandatory = $true)]
    [string]$Url
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

# Prefer GitHub Desktop's bundled git, then PATH.
$git = $null
$candidates = @()
$gh = Join-Path $env:LOCALAPPDATA 'GitHubDesktop'
if (Test-Path $gh) {
    $candidates += Get-ChildItem $gh -Recurse -Filter 'git.exe' -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -match '\\cmd\\git\.exe$' } |
        Sort-Object FullName -Descending
}
$cmd = Get-Command git.exe -ErrorAction SilentlyContinue
if ($cmd) { $candidates += $cmd }
if ($candidates.Count -gt 0) { $git = $candidates[0].FullName }
if (-not $git) { throw 'git not found. Install GitHub Desktop or Git for Windows first.' }

if (-not (Test-Path (Join-Path $root '.git'))) { throw "not a git repository: $root" }

Write-Host ("git: {0}" -f $git)
Write-Host ("repo: {0}" -f $root)

$existing = & $git remote 2>$null
if ($existing -contains 'origin') {
    & $git remote set-url origin $Url
    Write-Host "origin updated"
} else {
    & $git remote add origin $Url
    Write-Host "origin added"
}
& $git remote -v

Write-Host ''
Write-Host 'fetching origin...'
& $git fetch origin
if ($LASTEXITCODE -ne 0) { throw 'git fetch failed (check the URL and your GitHub login)' }

$refs = & $git ls-remote --heads origin main 2>$null
if (-not $refs) {
    Write-Host 'remote main is empty; pushing local main...'
    & $git push -u origin main
} else {
    Write-Host 'remote main has commits; merging (unrelated histories allowed)...'
    & $git fetch origin main
    & $git merge --allow-unrelated-histories origin/main -m 'merge remote initial commit'
    if ($LASTEXITCODE -ne 0) {
        Write-Host 'merge needs manual resolution. Files:'
        & $git status --short
        throw 'merge failed'
    }
    & $git push -u origin main
}
if ($LASTEXITCODE -ne 0) { throw 'push failed (authenticate in GitHub Desktop, then Push again)' }

Write-Host ''
& $git log --oneline -3
& $git status --short
Write-Host 'done. In GitHub Desktop: File -> Add Local Repository -> D:\LocalEgress'
