# Local release-policy fixtures. No network requests or installer processes.
$ErrorActionPreference = 'Stop'
$root = Join-Path $env:TEMP ('wacos-release-fixture-' + [guid]::NewGuid().ToString('N'))
$fixture = Join-Path $root 'payload'
$fixtureBin = Join-Path $fixture 'bin'
$fixtureTools = Join-Path $fixture 'tools'
$testreport = Join-Path $root 'report.txt'
$testarchive = Join-Path $root 'fixture.zip'
$updater = Join-Path $PSScriptRoot 'atualizar-github.ps1'
$testforkSha = 'a' * 40
$testupstreamSha = 'b' * 40
$testinstalledSha = 'c' * 7
$testtag = 'develop-next'
$testdownload = "https://github.com/SilyNoMeta/WacOS/releases/download/$testtag/WacOS-Unica.zip"
$testdownloads = New-Object System.Collections.Generic.List[string]

function Invoke-RestMethod($Uri, $Headers, $TimeoutSec) {
    $path = ([uri]$Uri).PathAndQuery
    switch ($path) {
        '/repos/SilyNoMeta/WacOS/releases?per_page=30&page=1' {
            if ($testmode -eq 'fork-error') { throw 'Fixture fork error.' }
            if ($testmode -eq 'no-fork') { return }
            [pscustomobject]@{
                tag_name = 'source-only'
                body = 'INTEGRATED SOURCE NOTES'
            }
            [pscustomobject]@{
                tag_name = $testtag
                body = 'INTEGRATED RELEASE NOTES'
                assets = @(
                    [pscustomobject]@{
                        name = 'WacOS-Unica.zip'
                        digest = "sha256:$testhash"
                        browser_download_url = "https://github.com/renzyxx/WacOS/releases/download/$testtag/WacOS-Unica.zip"
                    },
                    [pscustomobject]@{
                        name = 'WacOS-Unica.zip'
                        digest = "sha256:$testhash"
                        browser_download_url = $testdownload
                    }
                )
            }
        }
        "/repos/SilyNoMeta/WacOS/git/ref/tags/$testtag" {
            @{ object = @{ type = 'commit'; sha = $testforkSha } }
        }
        "/repos/SilyNoMeta/WacOS/compare/${testforkSha}...develop" { @{ status = 'ahead' } }
        "/repos/SilyNoMeta/WacOS/compare/${testinstalledSha}...$testforkSha" {
            $status = switch ($testmode) { 'older' { 'behind' } 'diverged' { 'diverged' } default { 'ahead' } }
            @{ status = $status; commits = @(@{ commit = @{ message = "A new fork commit`nDetails" } }) }
        }
        '/repos/renzyxx/WacOS/releases/latest' {
            if ($testmode -eq 'upstream-error') { throw 'Fixture upstream error.' }
            @{ tag_name = 'build-66' }
        }
        '/repos/renzyxx/WacOS/git/ref/tags/build-66' {
            @{ object = @{ type = 'commit'; sha = $testupstreamSha } }
        }
        "/repos/SilyNoMeta/WacOS/compare/${testinstalledSha}...$testupstreamSha" {
            @{ status = $(if ($testmode -eq 'upstream-ahead') { 'diverged' } else { 'behind' }) }
        }
        default { throw "Unexpected API request $path" }
    }
}

function Invoke-WebRequest {
    param([switch]$UseBasicParsing, $Headers, $Uri, $OutFile, $TimeoutSec)
    if ($Uri -cne $testdownload) { throw "Unexpected download $Uri" }
    $testdownloads.Add($Uri)
    Copy-Item -LiteralPath $testarchive -Destination $OutFile
}

function Assert-Report([string[]]$expected) {
    $lines = @(Get-Content -LiteralPath $testreport)
    foreach ($line in $expected) {
        if ($line -cnotin $lines) { throw "Missing $line in report: $($lines -join ', ')" }
    }
    if ($testmode -ne 'up-to-date-upstream' -and $testmode -ne 'upstream-error' -and $testmode -ne 'upstream-ahead' -and
        ($lines | Where-Object { $_ -like 'novo=*' })) { throw 'Unexpected fork update.' }
    if ($lines | Where-Object { $_ -like 'commit=*INTEGRATED*' }) { throw 'Release notes leaked into missing commits.' }
}

try {
    New-Item -ItemType Directory -Path $fixtureBin, $fixtureTools | Out-Null
    Set-Content -LiteralPath (Join-Path $root 'versao.txt') @('develop-previous', $testinstalledSha, '2026-12-03')
    Set-Content -LiteralPath (Join-Path $fixtureBin 'versao.txt') @($testtag, $testforkSha, '2026-12-03')
    Set-Content -LiteralPath (Join-Path $fixtureBin 'WacOSShell.exe') 'Fixture'
    Set-Content -LiteralPath (Join-Path $fixture 'instalar.ps1') 'throw "Diagnostics must never call the installer."'
    Copy-Item -LiteralPath $updater -Destination $fixtureTools
    Compress-Archive -Path "$fixture\*" -DestinationPath $testarchive
    $testhash = (Get-FileHash -LiteralPath $testarchive).Hash
    $cases = @{
        'no-fork' = @('fork_status=none', 'upstream_status=current')
        'older' = @('fork_status=current', 'upstream_status=current')
        'diverged' = @('fork_status=error', 'upstream_status=current')
        'fork-error' = @('fork_status=error', 'upstream_status=current')
        'upstream-error' = @('fork_status=available', 'upstream_status=error')
        'upstream-ahead' = @('fork_status=available', 'upstream_status=available')
        'up-to-date-upstream' = @('fork_status=available', "novo=$testtag", 'upstream_status=current', 'commit=A new fork commit')
    }
    foreach ($testmode in $cases.Keys) {
        & $updater -Verificar -Bin $root -Saida $testreport
        Assert-Report $cases[$testmode]
    }
    if ($testdownloads.Count) { throw 'A release check tried to download a package.' }
    $testmode = 'up-to-date-upstream'
    & $updater -Diagnostico -Bin $root -Saida $testreport -VersaoEsperada $testtag
    Assert-Report @('package_verified=1')
    if ($LASTEXITCODE -ne 0 -or $testdownloads.Count -ne 1) { throw 'Fork diagnostics failed.' }
    Write-Host 'Fork update policy fixtures passed.'
} finally {
    # This directory and its descendants were generated solely for this test.
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}
