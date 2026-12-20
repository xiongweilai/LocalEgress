# Offline self-test for LocalEgress Phase 2 fixes (no live service changes)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'common.ps1')

$cfg = Get-LEConfig
$mihomoExe = Get-LEMihomoExe $cfg
$mihomoDir = Get-LEMihomoDir $cfg
$genCfg = Get-LEGeneratedConfig $cfg
$backup = $null
if (Test-Path -LiteralPath $genCfg) {
    $backup = "$genCfg.selftest.bak"
    Copy-Item -LiteralPath $genCfg -Destination $backup -Force
}

function Assert-True($cond, $msg) {
    if (-not $cond) { throw "FAIL: $msg" }
    Write-Host "PASS: $msg"
}

try {
    # Case 1: cn-direct without xray / node IP
    $out1 = Render-LEMihomoConfig $cfg @()
    $txt1 = [IO.File]::ReadAllText($out1, [Text.Encoding]::UTF8)
    Assert-True ($txt1 -match 'find-process-mode:\s*strict') 'find-process-mode: strict present'
    Assert-True ($txt1 -match 'route-exclude-address:') 'route-exclude-address present'
    Assert-True ($txt1 -match 'ipv6:\s*false') 'ipv6 disabled'
    Assert-True ($txt1 -match 'GEOSITE,cn,DIRECT') 'cn-direct independent of xray'
    $idxProc = $txt1.IndexOf('PROCESS-NAME,xray.exe,DIRECT')
    $idxQuic = $txt1.IndexOf('AND,((NETWORK,UDP),(DST-PORT,443)),REJECT')
    $idxGoogle = $txt1.IndexOf('DOMAIN-SUFFIX,googleapis.com,PROXY')
    $idxGeoCn = $txt1.IndexOf('GEOIP,CN,DIRECT,no-resolve')
    Assert-True ($idxProc -ge 0 -and $idxQuic -gt $idxProc) 'Layer 1 PROCESS-NAME precedes Layer 2 QUIC REJECT'
    Assert-True ($idxGoogle -gt $idxQuic -and $idxGeoCn -gt $idxGoogle) 'Layer 3 Google/Gemini pinned before GEOIP,CN'
    if (Test-Path -LiteralPath $mihomoExe) {
        $chk1 = & $mihomoExe -t -d $mihomoDir -f $out1 2>&1
        Assert-True ($LASTEXITCODE -eq 0) ("mihomo -t (no node IP): " + ($chk1 -join ' '))
    }

    # Case 2: With dynamic node IPv4 /32 exclusion
    $sampleNodeCidr = '203.0.113.10/32'
    $out2 = Render-LEMihomoConfig $cfg @($sampleNodeCidr)
    $txt2 = [IO.File]::ReadAllText($out2, [Text.Encoding]::UTF8)
    Assert-True ($txt2 -match ([regex]::Escape("- $sampleNodeCidr"))) 'dynamic node CIDR in route-exclude-address'
    $idxNodeRule = $txt2.IndexOf("IP-CIDR,$sampleNodeCidr,DIRECT,no-resolve")
    $idxQuic2 = $txt2.IndexOf('AND,((NETWORK,UDP),(DST-PORT,443)),REJECT')
    Assert-True ($idxNodeRule -ge 0 -and $idxQuic2 -gt $idxNodeRule) 'dynamic node IP-CIDR precedes QUIC REJECT'
    if (Test-Path -LiteralPath $mihomoExe) {
        $chk2 = & $mihomoExe -t -d $mihomoDir -f $out2 2>&1
        Assert-True ($LASTEXITCODE -eq 0) ("mihomo -t (with node CIDR): " + ($chk2 -join ' '))
    }

    Write-Host 'ALL SELFTESTS PASSED'
}
finally {
    if ($backup -and (Test-Path -LiteralPath $backup)) {
        Move-Item -LiteralPath $backup -Destination $genCfg -Force
    }
}
