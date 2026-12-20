param([string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
$csc = 'C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$src = Join-Path $PSScriptRoot 'src'
$repoRoot = [IO.Path]::GetFullPath($PSScriptRoot).TrimEnd('\')
$liveOut = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot 'bin\app'))
$liveBuild = [string]::IsNullOrWhiteSpace($OutputDirectory)
if ($liveBuild) { $out = $liveOut }
else {
    $candidate = if ([IO.Path]::IsPathRooted($OutputDirectory)) { $OutputDirectory } else { Join-Path $PSScriptRoot $OutputDirectory }
    $out = [IO.Path]::GetFullPath($candidate)
    if (-not $out.StartsWith($repoRoot + '\', [StringComparison]::OrdinalIgnoreCase)) {
        throw 'OutputDirectory must stay inside the repository so the live installation cannot be overwritten by accident.'
    }
    if ([string]::Equals($out, $repoRoot, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'OutputDirectory cannot be the repository root.'
    }
    $liveBuild = [string]::Equals($out, $liveOut, [StringComparison]::OrdinalIgnoreCase)
}
New-Item -ItemType Directory -Path $out -Force | Out-Null

# The default output is the active workspace install and needs exclusive access.
# A separate OutputDirectory is used for release staging and never touches the live service/UI.
$serviceExists = $false
$prev = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
$q = if ($liveBuild) { & sc.exe query LocalEgress 2>&1 } else { @() }
$ErrorActionPreference = $prev
if ($liveBuild -and $LASTEXITCODE -eq 0) {
    $serviceExists = $true
    Write-Host 'stopping LocalEgress service for build...'
    & sc.exe stop LocalEgress 2>&1 | Out-Null
    for ($i = 0; $i -lt 20; $i++) {
        Start-Sleep -Seconds 1
        $ErrorActionPreference = 'Continue'
        $s = & sc.exe query LocalEgress 2>&1
        $text = ($s -join ' ')
        $ErrorActionPreference = $prev
        if ($text -match 'STOPPED' -or $text -match '1060') { break }
    }
}

# Tray also loads LocalEgress.Core.dll; stop it for the build and restart afterwards.
$trayWasRunning = $liveBuild -and [bool](Get-Process -Name 'LocalEgress.Tray' -ErrorAction SilentlyContinue)
if ($trayWasRunning) {
    Write-Host 'stopping LocalEgress tray for build...'
    Get-Process -Name 'LocalEgress.Tray' -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Seconds 1
}
$guiWasRunning = $liveBuild -and [bool](Get-Process -Name 'LocalEgress.Gui' -ErrorAction SilentlyContinue)
if ($guiWasRunning) {
    Write-Host 'stopping LocalEgress gui for build...'
    Get-Process -Name 'LocalEgress.Gui' -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Seconds 1
}

function Compile($target, $outFile, $sources, [string[]]$refs, [string[]]$extra) {
    $args = @('/nologo', "/target:$target", "/out:$outFile", '/optimize+')
    if ($extra) { foreach ($e in $extra) { $args += $e } }
    foreach ($r in $refs) { $args += "/r:$r" }
    foreach ($s in $sources) { $args += $s }
    & $csc @args 2>&1 | ForEach-Object { Write-Host "  $_" }
    if ($LASTEXITCODE -ne 0) { throw "compile failed: $outFile" }
    Write-Host ("  built {0} ({1:N0} KB)" -f (Split-Path $outFile -Leaf), ((Get-Item $outFile).Length / 1KB))
}

$net = 'C:\Windows\Microsoft.NET\Framework64\v4.0.30319'

Write-Host '== Core =='
Compile 'library' (Join-Path $out 'LocalEgress.Core.dll') @((Join-Path $src 'Core.cs')) @(
    (Join-Path $net 'System.dll'),
    (Join-Path $net 'System.Core.dll'),
    (Join-Path $net 'System.Web.Extensions.dll'),
    (Join-Path $net 'System.IO.Compression.dll'),
    (Join-Path $net 'System.IO.Compression.FileSystem.dll')
)

Write-Host '== Service =='
Compile 'exe' (Join-Path $out 'LocalEgress.Service.exe') @((Join-Path $src 'Service.cs')) @(
    (Join-Path $net 'System.dll'),
    (Join-Path $net 'System.Core.dll'),
    (Join-Path $out 'LocalEgress.Core.dll'),
    (Join-Path $net 'System.ServiceProcess.dll')
)

Write-Host '== CLI =='
Compile 'exe' (Join-Path $out 'LocalEgress.exe') @((Join-Path $src 'Cli.cs')) @(
    (Join-Path $net 'System.dll'),
    (Join-Path $net 'System.Core.dll'),
    (Join-Path $net 'System.Web.Extensions.dll'),
    (Join-Path $net 'System.Management.dll'),
    (Join-Path $net 'System.IO.Compression.dll'),
    (Join-Path $net 'System.IO.Compression.FileSystem.dll'),
    (Join-Path $out 'LocalEgress.Core.dll')
)

Write-Host '== Tray =='
Compile 'winexe' (Join-Path $out 'LocalEgress.Tray.exe') @((Join-Path $src 'Tray.cs')) @(
    (Join-Path $net 'System.dll'),
    (Join-Path $net 'System.Core.dll'),
    (Join-Path $net 'System.Web.Extensions.dll'),
    (Join-Path $net 'System.Windows.Forms.dll'),
    (Join-Path $net 'System.Drawing.dll'),
    (Join-Path $out 'LocalEgress.Core.dll')
)

Write-Host '== GUI =='
Compile 'winexe' (Join-Path $out 'LocalEgress.Gui.exe') @(
    (Join-Path $src 'Gui.cs'),
    (Join-Path $src 'NetKit.cs'),
    (Join-Path $src 'OverviewPanel.cs'),
    (Join-Path $src 'Theme.cs'),
    (Join-Path $src 'Pages.cs'),
    (Join-Path $src 'RoutingPage.cs'),
    (Join-Path $src 'UpstreamDiscovery.cs'),
    (Join-Path $src 'Safety.cs'),
    (Join-Path $src 'FloatingMeter.cs'),
    (Join-Path $src 'Quality.cs'),
    (Join-Path $src 'Checks.cs'),
    (Join-Path $src 'Talkers.cs')
) @(
    (Join-Path $net 'System.dll'),
    (Join-Path $net 'System.Core.dll'),
    (Join-Path $net 'System.Web.Extensions.dll'),
    (Join-Path $net 'System.Windows.Forms.dll'),
    (Join-Path $net 'System.Drawing.dll'),
    (Join-Path $out 'LocalEgress.Core.dll')
) @("/win32manifest:" + (Join-Path $src 'app.manifest'))
Copy-Item (Join-Path $src 'LocalEgress.Gui.exe.config') (Join-Path $out 'LocalEgress.Gui.exe.config') -Force

Write-Host ''
Write-Host ("build complete: {0}" -f $out)
Get-ChildItem $out -File | Select-Object Name, @{n = 'KB'; e = { [math]::Round($_.Length / 1KB, 0) } } | Format-Table -AutoSize

if ($liveBuild -and $serviceExists) {
    Write-Host 'starting LocalEgress service...'
    & sc.exe start LocalEgress 2>&1 | Out-Null
}
if ($liveBuild -and $trayWasRunning) {
    Write-Host 'starting LocalEgress tray...'
    Start-Process (Join-Path $out 'LocalEgress.Tray.exe') | Out-Null
}
if ($liveBuild -and $guiWasRunning) {
    Write-Host 'starting LocalEgress gui...'
    Start-Process (Join-Path $out 'LocalEgress.Gui.exe') -ArgumentList '--tray' | Out-Null
}
