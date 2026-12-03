# WACOS_FORK_UPDATER_V1
# -Verificar writes fork and upstream status to -Saida. Upstream is advisory.
# -Diagnostico verifies and extracts an eligible fork package without installing it.
param(
    [switch]$Verificar,
    [switch]$Diagnostico,
    [string]$Saida = '',
    [string]$Bin = '',
    [string]$VersaoEsperada = ''
)
$ErrorActionPreference = 'Stop'
$fork = 'SilyNoMeta/WacOS'
$upstream = 'renzyxx/WacOS'
$api = 'https://api.github.com/repos'
$installBin = Join-Path $env:LOCALAPPDATA 'Programs\WacOS\bin'
if (-not $Bin) { $Bin = $installBin }
$vf = Join-Path $Bin 'versao.txt'
$out = New-Object System.Collections.Generic.List[string]
$headers = @{ 'User-Agent' = 'WacOS-atualizador'; Accept = 'application/vnd.github+json' }
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

function Write-Field($name, $value) {
    $out.Add("$name=$(([string]$value) -replace '[\r\n]+', ' ')")
}

function Get-GitHub($path) {
    Invoke-RestMethod -Headers $headers -Uri "$api/$path" -TimeoutSec 15
}

function Get-HttpStatus($errorRecord) {
    if ($errorRecord.Exception.Response) { return [int]$errorRecord.Exception.Response.StatusCode }
    return 0
}

function Get-TagCommit($repository, $tag) {
    $ref = [uri]::EscapeDataString($tag)
    $object = (Get-GitHub "$repository/git/ref/tags/$ref").object
    for ($depth = 0; $object.type -eq 'tag' -and $depth -lt 8; $depth++) {
        $object = (Get-GitHub "$repository/git/tags/$($object.sha)").object
    }
    if ($object.type -ne 'commit' -or $object.sha -notmatch '^[0-9a-f]{40}$') {
        throw "GitHub did not resolve $repository release $tag to a commit."
    }
    return $object.sha
}

function Read-Build($path) {
    if (Test-Path -LiteralPath $path -PathType Leaf) { Get-Content -LiteralPath $path -Encoding utf8 }
}

function Get-ForkRelease {
    $latest = ''
    $comparable = $false
    # Search published releases, including past releases when the newest has no installable asset.
    for ($page = 1; ; $page++) {
        $releases = @(Get-GitHub "$fork/releases?per_page=30&page=$page")
        foreach ($rel in $releases) {
            $tag = $rel.tag_name
            if ($rel.draft -or $rel.prerelease -or $tag -notmatch '^[A-Za-z0-9][A-Za-z0-9._-]*$') { continue }
            $asset = $rel.assets | Where-Object {
                $_.name -match '^WacOS-(?:Unica|[0-9]{4}-[0-9]{2}-[0-9]{2})\.zip$' -and
                    $_.digest -match '^sha256:[0-9a-f]{64}$' -and
                    $_.browser_download_url -eq "https://github.com/$fork/releases/download/$tag/$($_.name)"
            } | Select-Object -First 1
            if (-not $asset) { continue }

            # Release target_commitish can refer to a branch that has moved.
            # Compare the resolved release tag against the fork's current develop history.
            $sha = Get-TagCommit $fork $tag
            $history = Get-GitHub "$fork/compare/${sha}...develop"
            if ($history.status -notin @('ahead', 'identical')) { continue }
            if (-not $latest) { $latest = $tag }
            if ($installedSha -notmatch '^[0-9a-f]{7,40}$') {
                throw 'The installed build has no commit metadata for a safe update.'
            }
            if ($sha.StartsWith($installedSha, [StringComparison]::OrdinalIgnoreCase)) {
                $comparable = $true
                continue
            }
            $comparison = Get-GitHub "$fork/compare/${installedSha}...$sha"
            if ($comparison.status -in @('identical', 'behind')) { $comparable = $true }
            if ($comparison.status -eq 'ahead') {
                if ($installedVersion -eq $tag) { throw "Fork release $tag has moved since it was installed." }
                return @{ Status = 'available'; Latest = $tag; Release = $rel; Asset = $asset; Sha = $sha; Comparison = $comparison }
            }
        }
        if ($releases.Count -lt 30) { break }
    }
    if ($latest -and -not $comparable) {
        throw 'No packaged fork release could be compared with the installed build.'
    }
    return @{ Status = $(if ($latest) { 'current' } else { 'none' }); Latest = $latest }
}

function Write-UpstreamStatus {
    Write-Field upstream_current $upstreamBuild
    try {
        try {
            $rel = Get-GitHub "$upstream/releases/latest"
        } catch {
            if ((Get-HttpStatus $_) -eq 404) {
                Write-Field upstream_status none
                return
            }
            throw
        }
        $tag = $rel.tag_name
        if (-not $tag) { throw 'GitHub returned no upstream release tag.' }
        $ref = [uri]::EscapeDataString($tag)
        Write-Field upstream_latest $tag
        Write-Field upstream_url "https://github.com/$upstream/releases/tag/$ref"
        $cmp = $null
        $sha = Get-TagCommit $upstream $tag
        if ($installedSha -match '^[0-9a-f]{7,40}$') {
            try {
                $cmp = Get-GitHub "$fork/compare/${installedSha}...$sha"
            } catch {
                if ((Get-HttpStatus $_) -notin @(404, 422)) { throw }
            }
        }
        if (-not $cmp -and $upstreamSha -match '^[0-9a-f]{40}$') {
            $cmp = Get-GitHub "$upstream/compare/${upstreamSha}...$sha"
        }
        if (-not $cmp) {
            Write-Field upstream_status unknown
        } else {
            if ($cmp.status -in @('ahead', 'diverged')) {
                Write-Field upstream_status available
            } elseif ($cmp.status -in @('behind', 'identical')) {
                Write-Field upstream_status current
            } else {
                throw 'GitHub could not compare the upstream release with the integrated commit.'
            }
        }
    } catch {
        Write-Field upstream_status error
        Write-Field upstream_error $_.Exception.Message
    }
}

$installedVersion = ''
$installedSha = ''
$upstreamSha = ''
$upstreamBuild = ''
$update = $null
$forkError = ''
try {
    $build = @(Read-Build $vf)
    if ($build.Count -gt 0) { $installedVersion = $build[0].Trim() }
    if ($build.Count -gt 1) { $installedSha = $build[1].Trim() }
    foreach ($line in ($build | Select-Object -Skip 3)) {
        if ($line -match '^upstream_commit=([0-9a-f]{40})$') { $upstreamSha = $Matches[1] }
        if ($line -match '^upstream_build=(.+)$') { $upstreamBuild = $Matches[1] }
    }
    $tokenFile = Join-Path $env:APPDATA 'Shell\github-token.txt'
    if (Test-Path -LiteralPath $tokenFile -PathType Leaf) {
        $token = (Get-Content -LiteralPath $tokenFile -TotalCount 1).Trim()
        if ($token) { $headers['Authorization'] = "Bearer $token" }
    }
    $update = Get-ForkRelease
} catch {
    $forkError = $_.Exception.Message
}
Write-Field atual $installedVersion
if ($update) {
    Write-Field fork_status $update.Status
    Write-Field fork_latest $update.Latest
    if ($update.Status -eq 'available') {
        Write-Field novo $update.Release.tag_name
        if ($update.Release.published_at -as [datetime]) {
            Write-Field data (([datetime]$update.Release.published_at).ToLocalTime().ToString('dd/MM/yyyy HH:mm'))
        }
        $messages = @($update.Comparison.commits | ForEach-Object { ($_.commit.message -split "`n")[0].Trim() } | Where-Object { $_ })
        [array]::Reverse($messages)
        foreach ($message in ($messages | Select-Object -First 40)) { Write-Field commit $message }
    }
} else {
    Write-Field fork_status error
    Write-Field erro $forkError
}
if ($Verificar) {
    Write-UpstreamStatus
    if ($Saida) { Set-Content -Encoding utf8 -LiteralPath $Saida -Value $out }
    return
}

$tmp = ''
$exitCode = 0
$mutex = $null
$locked = $false
try {
    if ($forkError) { throw $forkError }
    if ($update.Status -ne 'available') {
        if ($VersaoEsperada) { throw 'The selected fork release is no longer available as an update.' }
        Write-Host $(if ($update.Status -eq 'none') { 'The fork has no packaged release available.' } else { 'WacOS is up to date.' })
        return
    }
    $tag = $update.Release.tag_name
    if ($VersaoEsperada -and $tag -cne $VersaoEsperada) { throw 'The fork release changed. Check for updates again.' }
    if (-not $Diagnostico -and [IO.Path]::GetFullPath($Bin).TrimEnd('\') -ne $installBin) {
        throw 'The updater can only install into the WacOS installation directory.'
    }
    $tempRoot = (Resolve-Path -LiteralPath $env:TEMP).Path
    $tempPath = Join-Path $tempRoot ('wacos-atualizar-' + [Guid]::NewGuid().ToString('N'))
    $tmp = (New-Item -ItemType Directory -Path $tempPath).FullName
    $asset = $update.Asset
    $zip = Join-Path $tmp $asset.name
    Write-Host "Downloading $($asset.name)..."
    $ProgressPreference = 'SilentlyContinue'
    Invoke-WebRequest -UseBasicParsing -Headers @{ 'User-Agent' = 'WacOS-atualizador' } -Uri $asset.browser_download_url -OutFile $zip -TimeoutSec 600
    if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $asset.digest.Substring(7)) {
        throw 'The download does not match the SHA-256 published by GitHub.'
    }
    $package = Join-Path $tmp 'package'
    Expand-Archive -LiteralPath $zip -DestinationPath $package
    $installer = Join-Path $package 'instalar.ps1'
    $nextUpdater = Join-Path $package 'tools\atualizar-github.ps1'
    $packageVersion = @(Read-Build (Join-Path $package 'bin\versao.txt'))
    if ($packageVersion.Count -lt 2 -or $packageVersion[0].Trim() -cne $tag -or
        $packageVersion[1].Trim() -notmatch '^[0-9a-f]{7,40}$' -or
        -not $update.Sha.StartsWith($packageVersion[1].Trim(), [StringComparison]::OrdinalIgnoreCase) -or
        -not (Test-Path -LiteralPath $installer -PathType Leaf) -or
        -not (Select-String -LiteralPath $nextUpdater -SimpleMatch '# WACOS_FORK_UPDATER_V1' -Quiet -ErrorAction SilentlyContinue) -or
        -not (Test-Path -LiteralPath (Join-Path $package 'bin\WacOSShell.exe') -PathType Leaf)) {
        throw 'The downloaded package does not match the fork release.'
    }
    Write-Field package_verified 1
    if (-not $Diagnostico) {
        $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
        $mutex = New-Object Threading.Mutex($false, "Global\WacOS-ForkUpdate-$sid")
        try {
            $locked = $mutex.WaitOne(0)
        } catch [Threading.AbandonedMutexException] {
            $locked = $true
        }
        if (-not $locked) { throw 'Another WacOS update is already installing.' }
        if (((Read-Build $vf) -join "`n") -cne ($build -join "`n")) { throw 'The installed build changed. Check for updates again.' }
        & $installer -Atualizar -Silencioso
        $installed = @(Read-Build $vf)
        if ($installed.Count -lt 2 -or $installed[0].Trim() -cne $tag -or $installed[1].Trim() -ne $packageVersion[1].Trim()) {
            throw 'The installer did not apply the fork release.'
        }
        Write-Host "WacOS $tag installed."
    }
} catch {
    if (-not $forkError) { Write-Field erro $_.Exception.Message }
    Write-Host $_.Exception.Message
    $exitCode = 1
} finally {
    if ($locked) { $mutex.ReleaseMutex() }
    if ($mutex) { $mutex.Dispose() }
    # The temp directory was created above with a generated name under TEMP.
    if ($tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
    if ($Saida) { Set-Content -Encoding utf8 -LiteralPath $Saida -Value $out }
}
exit $exitCode
