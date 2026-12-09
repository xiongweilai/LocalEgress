param(
    [string]$Name = 'LocalEgress Dev',
    [string]$Email = 'dev@local.invalid'
)
$ErrorActionPreference = 'Stop'
if (-not (Get-Command git -ErrorAction SilentlyContinue)) {
    throw 'git not found. Install Git for Windows or GitHub Desktop, reopen the terminal, then run this script again.'
}
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
if (-not (Test-Path '.git')) {
    & git init | Out-Null
    Write-Host 'git repository initialized'
} else {
    Write-Host 'git repository already exists'
}
& git config user.name $Name
& git config user.email $Email
& git add -A
& git commit -m 'M0: configuration-driven portable package' | Out-Null
Write-Host ''
& git status --short
& git log --oneline -1
Write-Host ''
Write-Host 'Repository is ready. Add a remote later with: git remote add origin <url>'
