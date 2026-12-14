<#
.SYNOPSIS
Sets up or updates the PedroVodka folder: a portable copy of the official VODKA folder with
its own save, settings and launcher configuration, running a vodka.exe built from this fork.

.DESCRIPTION
First run (the target folder does not exist):
  1. Copies the official VODKA folder (launcher, runtimes, shader-replace...) to -Target.
  2. Creates vodka-portable.txt, so the launcher there keeps its configuration, data and cache
     beside it instead of sharing the official ones in %APPDATA%\app.skuza.vodka.
  3. Copies the official data folder (saves and settings.ini) into it. The official save is
     never modified: PedroVodka plays on its own copy.
  4. Cache (shader and DirectStorage caches, ~19 GB): -Cache Copy duplicates it,
     -Cache Link points PedroVodka at the official one (no extra disk space, shared),
     -Cache Fresh starts empty (the first launch prepares shaders again).

With -Build, installs that vodka.exe (or the vodka.exe inside that folder, such as an extracted
GitHub Actions artifact) and keeps the previous one as vodka.exe.prev. -Rollback puts
vodka.exe.prev back.

.EXAMPLE
.\pedrovodka\Install-PedroVodka.ps1 -Build "$env:USERPROFILE\Downloads\pedrovodka-build"
.EXAMPLE
.\pedrovodka\Install-PedroVodka.ps1 -Rollback
#>
[CmdletBinding()]
param(
    [string]$Official = (Join-Path $env:USERPROFILE 'Downloads\vodka-win64'),
    [string]$Target = 'C:\PedroVodka',
    [string]$Build,
    [ValidateSet('Copy', 'Link', 'Fresh')]
    [string]$Cache = 'Copy',
    [switch]$Rollback
)

$ErrorActionPreference = 'Stop'
$officialData = Join-Path $env:APPDATA 'app.skuza.vodka'

function Assert-NotRunning {
    $running = Get-Process -Name vodka, vodka-launcher -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and $_.Path.StartsWith($Target, [StringComparison]::OrdinalIgnoreCase) }
    if ($running) { throw "Close PedroVodka first (running: $($running.Name -join ', '))." }
}

function Invoke-Robocopy([string]$From, [string]$To, [string[]]$Extra) {
    & robocopy $From $To /E /R:1 /W:1 /NFL /NDL /NJH /NP @Extra | Out-Host
    if ($LASTEXITCODE -ge 8) { throw "robocopy $From -> $To failed ($LASTEXITCODE)." }
    $global:LASTEXITCODE = 0
}

Assert-NotRunning

if (-not (Test-Path -LiteralPath $Target)) {
    if (-not (Test-Path -LiteralPath (Join-Path $Official 'vodka-launcher.exe'))) {
        throw "Official VODKA folder not found at '$Official'. Pass -Official <folder>."
    }
    Write-Host "Copying the official folder to $Target ..."
    # data/cache/launcher-config.json of a portable official install stay behind.
    Invoke-Robocopy $Official $Target @('/XD', (Join-Path $Official 'data'), (Join-Path $Official 'cache'),
        '/XF', 'launcher-config.json', 'launcher-window.json')
    Set-Content -LiteralPath (Join-Path $Target 'vodka-portable.txt') -Value 'PedroVodka: portable launcher configuration, data and cache live in this folder.'

    $dataFrom = Join-Path $officialData 'data'
    if (Test-Path -LiteralPath $dataFrom) {
        Write-Host 'Copying saves and settings (data) ...'
        Invoke-Robocopy $dataFrom (Join-Path $Target 'data') @('/XD', 'temp')
    } else {
        Write-Warning "No official data folder at '$dataFrom'; PedroVodka starts without a save."
        New-Item -ItemType Directory -Path (Join-Path $Target 'data') | Out-Null
    }

    $cacheFrom = Join-Path $officialData 'cache'
    $cacheTo = Join-Path $Target 'cache'
    switch ($Cache) {
        'Copy' {
            if (Test-Path -LiteralPath $cacheFrom) {
                $need = (Get-ChildItem -LiteralPath $cacheFrom -Recurse -File | Measure-Object Length -Sum).Sum
                $drive = Get-PSDrive -Name ([IO.Path]::GetPathRoot($Target).Substring(0, 1))
                if ($drive.Free -lt $need + 5GB) {
                    throw ("The cache needs {0:N1} GB and {1} has {2:N1} GB free. Run again with -Cache Link or -Cache Fresh." -f ($need / 1GB), $drive.Root, ($drive.Free / 1GB))
                }
                Write-Host ("Copying the cache ({0:N1} GB) ..." -f ($need / 1GB))
                Invoke-Robocopy $cacheFrom $cacheTo @()
            } else {
                New-Item -ItemType Directory -Path $cacheTo | Out-Null
            }
        }
        'Link' {
            if (-not (Test-Path -LiteralPath $cacheFrom)) { New-Item -ItemType Directory -Path $cacheFrom | Out-Null }
            New-Item -ItemType Junction -Path $cacheTo -Target $cacheFrom | Out-Null
            Write-Host "Cache shared with the official install ($cacheFrom)."
        }
        'Fresh' { New-Item -ItemType Directory -Path $cacheTo | Out-Null }
    }
    $shipped = Join-Path $Target 'vodka.exe'
    if (Test-Path -LiteralPath $shipped) { Copy-Item -LiteralPath $shipped (Join-Path $Target 'vodka.official.exe') }
    Write-Host "PedroVodka folder ready at $Target."
}

$exe = Join-Path $Target 'vodka.exe'
$prev = Join-Path $Target 'vodka.exe.prev'

if ($Rollback) {
    if (-not (Test-Path -LiteralPath $prev)) { throw "No vodka.exe.prev in $Target to roll back to." }
    Move-Item -LiteralPath $prev -Destination $exe -Force
    Write-Host 'Rolled back to the previous vodka.exe.'
    return
}

if ($Build) {
    $source = if (Test-Path -LiteralPath $Build -PathType Container) { Join-Path $Build 'vodka.exe' } else { $Build }
    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { throw "vodka.exe not found at '$source'." }
    $info = Join-Path (Split-Path -Parent $source) 'PEDROVODKA-BUILD.txt'
    $installedInfo = Join-Path $Target 'PEDROVODKA-BUILD.txt'
    $epochOf = {
        param($File)
        if (Test-Path -LiteralPath $File) {
            $m = Select-String -LiteralPath $File -Pattern '^epoch\s+([0-9a-f]+)'
            if ($m) { return $m.Matches[0].Groups[1].Value }
        }
        return $null
    }
    $oldEpoch = & $epochOf $installedInfo
    $newEpoch = & $epochOf $info
    if ($newEpoch -and $oldEpoch -eq $newEpoch) {
        Write-Host 'Same pipeline epoch as the installed build: the game starts without the long pipeline pass.' -ForegroundColor Green
    } else {
        Write-Warning 'This build has a new pipeline epoch (or the installed one has none): the first start goes over every pipeline again (about 45 minutes). Later starts are quick.'
    }
    if (Test-Path -LiteralPath $info) {
        $expected = (Select-String -LiteralPath $info -Pattern '^sha256\s+([0-9a-f]{64})').Matches.Groups[1].Value
        $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $source).Hash.ToLowerInvariant()
        if ($expected -and $expected -ne $actual) { throw "SHA-256 mismatch: $source is $actual, PEDROVODKA-BUILD.txt says $expected." }
        Copy-Item -LiteralPath $info (Join-Path $Target 'PEDROVODKA-BUILD.txt') -Force
    }
    if (Test-Path -LiteralPath $exe) { Copy-Item -LiteralPath $exe $prev -Force }
    Copy-Item -LiteralPath $source $exe -Force
    Write-Host "Installed $source"
    if (Test-Path -LiteralPath $info) { Get-Content -LiteralPath $info | Write-Host }
}

Write-Host ''
Write-Host "Play: $(Join-Path $Target 'vodka-launcher.exe')  (set the game folder once; ignore update prompts)"
