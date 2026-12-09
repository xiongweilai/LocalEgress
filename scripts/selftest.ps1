$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$cfg = Get-LEConfig
Write-Output ("root={0}" -f $cfg.paths.root)
Write-Output ("data={0}" -f $cfg.paths.data)
Write-Output ("upstream={0}:{1} type={2}" -f $cfg.upstream.host, $cfg.upstream.port, $cfg.upstream.type)
Write-Output ("preset={0} mode={1}" -f $cfg.rules.preset, $cfg.proxy_policy.mode)
$p = Render-LEMihomoConfig $cfg
Write-Output ("rendered={0}" -f $p)
$t = Test-LEMihomoConfig $cfg
Write-Output ("mihomo -t: {0}" -f $t.Ok)
Write-Output ("output: {0}" -f $t.Output)
