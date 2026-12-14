<#
.SYNOPSIS
Zips PedroVodka's save and settings (data\7952987A without temp) into <Target>\save-backups,
keeping the newest -Keep backups. Run it before each test session.

.EXAMPLE
.\pedrovodka\Backup-Save.ps1
.EXAMPLE
.\pedrovodka\Backup-Save.ps1 -Restore latest
#>
[CmdletBinding()]
param(
    [string]$Target = 'C:\PedroVodka',
    [int]$Keep = 15,
    # A backup file name from save-backups, or 'latest'.
    [string]$Restore
)

$ErrorActionPreference = 'Stop'
$title = Join-Path $Target 'data\7952987A'
$backups = Join-Path $Target 'save-backups'
New-Item -ItemType Directory -Force -Path $backups | Out-Null

if (Get-Process -Name vodka -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and $_.Path.StartsWith($Target, [StringComparison]::OrdinalIgnoreCase) }) {
    throw 'Close the game first: a save written during the backup could be torn.'
}

if ($Restore) {
    $zip = if ($Restore -eq 'latest') {
        Get-ChildItem -LiteralPath $backups -Filter '*.zip' | Sort-Object Name -Descending | Select-Object -First 1
    } else {
        Get-Item -LiteralPath (Join-Path $backups $Restore)
    }
    if (-not $zip) { throw "No backup to restore in $backups." }
    # The current state is kept too, in case the restore was a mistake.
    if (Test-Path -LiteralPath $title) {
        $aside = "$title.before-restore-$(Get-Date -Format yyyyMMdd-HHmmss)"
        Move-Item -LiteralPath $title -Destination $aside
        Write-Host "Current save moved to $aside"
    }
    Expand-Archive -LiteralPath $zip.FullName -DestinationPath (Split-Path -Parent $title)
    Write-Host "Restored $($zip.Name)"
    return
}

if (-not (Test-Path -LiteralPath $title)) { throw "No save at $title." }
$stage = Join-Path $env:TEMP "pedrovodka-save-$PID"
Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
& robocopy $title (Join-Path $stage '7952987A') /E /XD temp /R:1 /W:1 /NFL /NDL /NJH /NJS /NP | Out-Null
if ($LASTEXITCODE -ge 8) { throw "robocopy failed ($LASTEXITCODE)." }
$zip = Join-Path $backups ("save-{0}.zip" -f (Get-Date -Format yyyyMMdd-HHmmss))
Compress-Archive -Path (Join-Path $stage '7952987A') -DestinationPath $zip
Remove-Item -LiteralPath $stage -Recurse -Force
Write-Host "Saved $zip"

Get-ChildItem -LiteralPath $backups -Filter 'save-*.zip' | Sort-Object Name -Descending |
    Select-Object -Skip $Keep | Remove-Item -Force
