<#
.SYNOPSIS
Summarizes a VODKA / PedroVodka launcher.log: real FPS and frame times, hitches by cause, VRAM,
streaming backlog, CPU use by thread group, for a whole play session and for the F11 test runs.

.DESCRIPTION
A launcher.log holds every Play session since it was created. Each session is summarized from
its own lines:
  - FPS: the layer's 5-second lines (real frames, before frame generation), only from samples with
    at least 500 draws per frame so menus and loading screens do not count.
  - Frame times: median, 95th and 99th percentile (averaged over the 5-second windows) and the
    worst frame.
  - Hitches: frames over the layer's threshold, and which part of the frame was largest in each
    (thin_wait = CPU command-list translation, prep = preparing the frame, pso_wait = pipeline
    compilation, reflex, present...).
  - VRAM, streaming (PedroVodka "dstorage: backlog" lines) and CPU by thread group (PedroVodka
    "pedrovodka: cpu" lines, in logical cores busy).
With F11 marks (PedroVodka), the same summary is given for the time between the marks.

.EXAMPLE
.\pedrovodka\Analyze-Log.ps1 -List
.EXAMPLE
.\pedrovodka\Analyze-Log.ps1                      # last session of C:\PedroVodka's log
.EXAMPLE
.\pedrovodka\Analyze-Log.ps1 -Session 3 -CompareSession 5
.EXAMPLE
.\pedrovodka\Analyze-Log.ps1 -Compare "$env:APPDATA\app.skuza.vodka\logs\launcher.log"
#>
[CmdletBinding()]
param(
    [string]$Log,
    # 1-based session number in -Log; 0 = the last one.
    [int]$Session = 0,
    # Another log to compare with (its last session unless -CompareSession).
    [string]$Compare,
    # Session to compare with: in -Compare if given, else in -Log.
    [int]$CompareSession = 0,
    [switch]$List
)

$ErrorActionPreference = 'Stop'
$inv = [Globalization.CultureInfo]::InvariantCulture
$minDraws = 500
$causes = 'thin_wait_ms', 'prep_ms', 'pre_prep_ms', 'pso_wait_ms', 'reflex_ms', 'present_ms',
    'gpu_wait_ms', 'copies_ms', 'heapfeed_ms', 'frame_wait_ms', 'dlssfg_ms'
# Only these lines are measured; a quick test before the slower matches.
$interesting = New-Object regex ' fps, |times between presents|hitch: frame|card memory summary|dstorage: backlog|pedrovodka: cpu', 'Compiled'
$groups = 'title', 'translators', 'recorders', 'streaming', 'textures', 'pipelines', 'audio',
    'driver', 'layer', 'other'

function Resolve-Log([string]$Path) {
    if ($Path) { return (Resolve-Path -LiteralPath $Path).Path }
    foreach ($candidate in @('C:\PedroVodka\logs\launcher.log', (Join-Path $env:APPDATA 'app.skuza.vodka\logs\launcher.log'))) {
        if (Test-Path -LiteralPath $candidate) { return $candidate }
    }
    throw 'No launcher.log found. Pass -Log <file>.'
}

function Get-Sessions([string]$Path) {
    $sessions = New-Object System.Collections.Generic.List[object]
    $current = $null
    # The launcher keeps its log open while the game runs: share it for reading.
    $stream = New-Object IO.FileStream($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, ([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
    $reader = New-Object IO.StreamReader($stream, [Text.Encoding]::UTF8)
    $all = New-Object System.Collections.Generic.List[string]
    try { while ($null -ne ($l = $reader.ReadLine())) { $all.Add($l) } } finally { $reader.Dispose() }
    foreach ($line in $all) {
        if ($line.StartsWith('[launcher] Play ') -and $line -notmatch '^\[launcher\] Play (finished|stopped|ended)') {
            $current = New-Object System.Collections.Generic.List[string]
            $sessions.Add($current)
        } elseif ($null -ne $current) {
            $current.Add($line)
        }
    }
    return ,$sessions
}

function Get-Time([string]$Line) {
    if ($Line -match '(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?)Z') {
        return [datetime]::Parse($Matches[1], $inv, [Globalization.DateTimeStyles]::AssumeUniversal -bor [Globalization.DateTimeStyles]::AdjustToUniversal)
    }
    return $null
}

function Get-Field([string]$Line, [string]$Name) {
    $m = [regex]::Match($Line, "(?<![\w])$Name=(-?[\d.]+)")
    if ($m.Success) { return [double]::Parse($m.Groups[1].Value, $inv) }
    return $null
}

function New-Bucket {
    @{
        Fps = New-Object System.Collections.Generic.List[double]
        Median = New-Object System.Collections.Generic.List[double]
        P95 = New-Object System.Collections.Generic.List[double]
        P99 = New-Object System.Collections.Generic.List[double]
        Worst = 0.0
        Hitches = 0
        Cause = @{}
        CauseMs = @{}
        Card = $null; Budget = $null; Level = 0
        Reads = 0; Burst = 0; Waits = 0; PeakQueued = 0; PeakStaged = 0; Staging = $null; Backlog = 0
        Timed = 0; WaitMsSum = 0.0; WaitMax = 0.0; SlowWaits = 0; RunMsSum = 0.0; RunMax = 0.0
        DiskReads = 0; DiskMb = 0; DiskMsSum = 0.0; DiskMax = 0.0; BusySum = 0.0
        AheadReads = 0; AheadMb = 0; AheadMsSum = 0.0; AheadDropped = 0; AheadLines = 0
        LockLines = 0; LockMs = 0.0; LockMax = 0.0; Checks = 0; CheckWaitMs = 0.0; CheckHeldMs = 0.0; CheckHeldMax = 0.0; CheckQueuedSum = 0.0
        Boosts = 0; BoostedReads = 0
        Cpu = @{}; CpuLines = 0
        Seconds = 0.0
    }
}

function Add-Line($Bucket, [string]$Line) {
    if ($Line -match 'larp_gpu::host: ([\d.]+) fps, [\d.]+ ms/frame.*?(\d+) draws/frame') {
        if ([int]$Matches[2] -ge $minDraws) { $Bucket.Fps.Add([double]::Parse($Matches[1], $inv)) }
    } elseif ($Line -match 'times between presents over \d+ frames: .*?median ([\d.]+), 95th percentile ([\d.]+), 99th ([\d.]+), longest ([\d.]+)') {
        $Bucket.Median.Add([double]::Parse($Matches[1], $inv))
        $Bucket.P95.Add([double]::Parse($Matches[2], $inv))
        $Bucket.P99.Add([double]::Parse($Matches[3], $inv))
        $Bucket.Worst = [math]::Max($Bucket.Worst, [double]::Parse($Matches[4], $inv))
    } elseif ($Line -match 'hitch: frame interval exceeded') {
        $Bucket.Hitches++
        $top = $null; $topMs = -1.0
        foreach ($cause in $causes) {
            $ms = Get-Field $Line $cause
            if ($null -eq $ms) { continue }
            $Bucket.CauseMs[$cause] = [double]$Bucket.CauseMs[$cause] + $ms
            if ($ms -gt $topMs) { $top = $cause; $topMs = $ms }
        }
        if ($top) { $Bucket.Cause[$top] = [int]$Bucket.Cause[$top] + 1 }
    } elseif ($Line -match 'card memory summary') {
        $Bucket.Card = Get-Field $Line 'card_mb'
        $Bucket.Budget = Get-Field $Line 'budget_mb'
        $level = Get-Field $Line 'level'
        if ($null -ne $level) { $Bucket.Level = [math]::Max($Bucket.Level, $level) }
    } elseif ($Line -match 'dstorage: backlog') {
        $Bucket.Backlog++
        $Bucket.Reads += [double](Get-Field $Line 'reads')
        $Bucket.Burst += [double](Get-Field $Line 'burst_reads')
        $Bucket.Waits += [double](Get-Field $Line 'staging_waits')
        $Bucket.PeakQueued = [math]::Max($Bucket.PeakQueued, [double](Get-Field $Line 'peak_queued'))
        $Bucket.PeakStaged = [math]::Max($Bucket.PeakStaged, [double](Get-Field $Line 'peak_staged_mb'))
        $Bucket.Staging = Get-Field $Line 'staging_mb'
        $waitAvg = Get-Field $Line 'wait_avg_ms'
        if ($null -ne $waitAvg) {
            $reads = [double](Get-Field $Line 'reads')
            $diskReads = [double](Get-Field $Line 'disk_reads')
            $Bucket.Timed++
            $Bucket.WaitMsSum += $waitAvg * $reads
            $Bucket.WaitMax = [math]::Max($Bucket.WaitMax, [double](Get-Field $Line 'wait_max_ms'))
            $Bucket.SlowWaits += [double](Get-Field $Line 'waits_over_100ms')
            $Bucket.RunMsSum += [double](Get-Field $Line 'run_avg_ms') * $reads
            $Bucket.RunMax = [math]::Max($Bucket.RunMax, [double](Get-Field $Line 'run_max_ms'))
            $Bucket.DiskReads += $diskReads
            $Bucket.DiskMb += [double](Get-Field $Line 'disk_mb')
            $Bucket.DiskMsSum += [double](Get-Field $Line 'disk_avg_ms') * $diskReads
            $Bucket.DiskMax = [math]::Max($Bucket.DiskMax, [double](Get-Field $Line 'disk_max_ms'))
            $Bucket.BusySum += [double](Get-Field $Line 'busy_pct')
        }
        $aheadReads = Get-Field $Line 'ahead_reads'
        if ($null -ne $aheadReads) {
            $Bucket.AheadLines++
            $Bucket.AheadReads += $aheadReads
            $Bucket.AheadMb += [double](Get-Field $Line 'ahead_mb')
            $Bucket.AheadMsSum += [double](Get-Field $Line 'ahead_avg_ms') * $aheadReads
            $Bucket.AheadDropped += [double](Get-Field $Line 'ahead_dropped')
        }
        $lockMs = Get-Field $Line 'lock_wait_ms'
        if ($null -ne $lockMs) {
            $checks = [double](Get-Field $Line 'checks')
            $Bucket.LockLines++
            $Bucket.LockMs += $lockMs
            $Bucket.LockMax = [math]::Max($Bucket.LockMax, [double](Get-Field $Line 'lock_wait_max_ms'))
            $Bucket.Checks += $checks
            $Bucket.CheckWaitMs += [double](Get-Field $Line 'check_wait_ms')
            $Bucket.CheckHeldMs += [double](Get-Field $Line 'check_held_ms')
            $Bucket.CheckHeldMax = [math]::Max($Bucket.CheckHeldMax, [double](Get-Field $Line 'check_held_max_ms'))
            $Bucket.CheckQueuedSum += [double](Get-Field $Line 'check_queued_avg') * $checks
            $Bucket.Boosts += [double](Get-Field $Line 'boosts')
            $Bucket.BoostedReads += [double](Get-Field $Line 'boosted_reads')
        }
    } elseif ($Line -match 'pedrovodka: cpu') {
        $Bucket.CpuLines++
        foreach ($name in @('cores') + $groups) {
            $value = Get-Field $Line $name
            if ($null -ne $value) { $Bucket.Cpu[$name] = [double]$Bucket.Cpu[$name] + $value }
        }
    }
}

function Get-Average($List) {
    if ($List.Count -eq 0) { return $null }
    return ($List | Measure-Object -Average).Average
}

function Format-Number($Value, [string]$Format = '0.0') {
    if ($null -eq $Value) { return '-' }
    return ([double]$Value).ToString($Format, $inv)
}

function Measure-Session($Lines) {
    $all = New-Bucket
    $bench = New-Bucket
    $windows = New-Object System.Collections.Generic.List[object]
    $open = $null
    $first = $null; $last = $null
    $build = '-'; $settings = '-'
    for ($i = 0; $i -lt $Lines.Count -and -not $first; $i++) { $first = Get-Time $Lines[$i] }
    for ($i = $Lines.Count - 1; $i -ge 0 -and -not $last; $i--) { $last = Get-Time $Lines[$i] }
    foreach ($line in $Lines) {
        if ($line.Contains('VODKA-BUILD-ID:') -and $line -match 'VODKA-BUILD-ID:([0-9a-z]+-\d+)') { $build = $Matches[1] }
        elseif ($line.Contains('options set: ') -and $line -match 'options set: (.+)$') { $settings = $Matches[1] }
        elseif ($line.Contains('pedrovodka: bench ')) {
            $t = Get-Time $line
            if (-not $t) { continue }
            if ($line.Contains('bench start')) { $open = $t }
            elseif ($open) { $windows.Add(@($open, $t)); $open = $null }
        }
    }
    if ($open -and $last) { $windows.Add(@($open, $last)) }
    foreach ($line in $Lines) {
        if (-not $interesting.IsMatch($line)) { continue }
        Add-Line $all $line
        if ($windows.Count -gt 0) {
            $t = Get-Time $line
            if ($t) {
                foreach ($w in $windows) {
                    if ($t -ge $w[0] -and $t -le $w[1]) { Add-Line $bench $line; break }
                }
            }
        }
    }
    if ($first -and $last) { $all.Seconds = ($last - $first).TotalSeconds }
    foreach ($w in $windows) { $bench.Seconds += ($w[1] - $w[0]).TotalSeconds }
    return @{ All = $all; Bench = $bench; Runs = $windows.Count; Build = $build; Settings = $settings; Start = $first }
}

function Get-Rows($Bucket) {
    $rows = [ordered]@{}
    $minutes = [math]::Max($Bucket.Seconds / 60.0, 1e-9)
    $rows['Duracao (min)'] = Format-Number ($Bucket.Seconds / 60.0)
    $rows['FPS real (media, sem menus)'] = Format-Number (Get-Average $Bucket.Fps)
    $sorted = @($Bucket.Fps | Sort-Object)
    $rows['FPS real (pior 5%)'] = if ($sorted.Count) { Format-Number $sorted[[int][math]::Floor(($sorted.Count - 1) * 0.05)] } else { '-' }
    $rows['Frame mediano (ms)'] = Format-Number (Get-Average $Bucket.Median)
    $rows['Frame p95 (ms)'] = Format-Number (Get-Average $Bucket.P95)
    $rows['Frame p99 (ms)'] = Format-Number (Get-Average $Bucket.P99)
    $rows['Pior frame (ms)'] = Format-Number $Bucket.Worst
    $rows['Hitches'] = "$($Bucket.Hitches) ($(Format-Number ($Bucket.Hitches / $minutes)) /min)"
    $top = $Bucket.Cause.GetEnumerator() | Sort-Object Value -Descending | Select-Object -First 3
    $rows['Hitches: maior parte'] = if ($top) { ($top | ForEach-Object { '{0} {1}' -f ($_.Key -replace '_ms$', ''), $_.Value }) -join ', ' } else { '-' }
    $ms = $Bucket.CauseMs.GetEnumerator() | Sort-Object Value -Descending | Select-Object -First 3
    $rows['Hitches: ms somados'] = if ($ms) { ($ms | ForEach-Object { '{0} {1}' -f ($_.Key -replace '_ms$', ''), (Format-Number $_.Value '0') }) -join ', ' } else { '-' }
    $rows['VRAM (MB usado/orcamento)'] = if ($null -ne $Bucket.Card) { '{0} / {1}, nivel max {2}' -f (Format-Number $Bucket.Card '0'), (Format-Number $Bucket.Budget '0'), $Bucket.Level } else { '-' }
    if ($Bucket.Backlog -gt 0) {
        $rows['Streaming: leituras (extras)'] = '{0} ({1})' -f (Format-Number $Bucket.Reads '0'), (Format-Number $Bucket.Burst '0')
        $rows['Streaming: esperas por buffer'] = Format-Number $Bucket.Waits '0'
        $rows['Streaming: pico fila / buffer'] = '{0} leituras / {1} de {2} MB' -f (Format-Number $Bucket.PeakQueued '0'), (Format-Number $Bucket.PeakStaged '0'), (Format-Number $Bucket.Staging '0')
        if ($Bucket.Timed -gt 0) {
            $reads = [math]::Max($Bucket.Reads, 1)
            $rows['Streaming: espera na fila (ms)'] = 'media {0}, max {1}, acima de 100 ms: {2}' -f (Format-Number ($Bucket.WaitMsSum / $reads) '0.00'), (Format-Number $Bucket.WaitMax), (Format-Number $Bucket.SlowWaits '0')
            $rows['Streaming: execucao (ms)'] = 'media {0}, max {1}; leitores ocupados {2}%' -f (Format-Number ($Bucket.RunMsSum / $reads) '0.00'), (Format-Number $Bucket.RunMax), (Format-Number ($Bucket.BusySum / $Bucket.Timed) '0')
            $rows['Streaming: disco (SSD)'] = '{0} leituras, {1} MB; media {2} ms, max {3} ms' -f (Format-Number $Bucket.DiskReads '0'), (Format-Number $Bucket.DiskMb '0'), (Format-Number ($Bucket.DiskMsSum / [math]::Max($Bucket.DiskReads, 1)) '0.00'), (Format-Number $Bucket.DiskMax)
        }
        if ($Bucket.LockLines -gt 0) {
            $seconds = [math]::Max($Bucket.LockLines * 10.0, 1.0)
            $rows['Streaming: espera pela trava'] = '{0} ms por segundo (leitores somados), max {1} ms' -f (Format-Number ($Bucket.LockMs / $seconds) '0.0'), (Format-Number $Bucket.LockMax)
            $rows['Streaming: conferencias da memoria'] = '{0}/s; seguram a trava {1} ms por segundo, max {2} ms; fila media {3}' -f (Format-Number ($Bucket.Checks / $seconds) '0'), (Format-Number ($Bucket.CheckHeldMs / $seconds) '0.0'), (Format-Number $Bucket.CheckHeldMax), (Format-Number ($Bucket.CheckQueuedSum / [math]::Max($Bucket.Checks, 1)) '0')
            $rows['Streaming: prioridade adaptativa'] = '{0} subidas, {1} leituras com prioridade alta' -f (Format-Number $Bucket.Boosts '0'), (Format-Number $Bucket.BoostedReads '0')
        }
        if ($Bucket.AheadLines -gt 0) {
            $rows['Streaming: leitura antecipada'] = '{0} leituras, {1} MB; media {2} ms; descartadas {3}' -f (Format-Number $Bucket.AheadReads '0'), (Format-Number $Bucket.AheadMb '0'), (Format-Number ($Bucket.AheadMsSum / [math]::Max($Bucket.AheadReads, 1)) '0.00'), (Format-Number $Bucket.AheadDropped '0')
        }
    } else {
        $rows['Streaming'] = '- (sem linhas dstorage: backlog)'
    }
    if ($Bucket.CpuLines -gt 0) {
        $avg = @{}
        foreach ($k in $Bucket.Cpu.Keys) { $avg[$k] = $Bucket.Cpu[$k] / $Bucket.CpuLines }
        $rows['CPU total (nucleos)'] = Format-Number $avg['cores'] '0.00'
        $busy = $groups | Where-Object { $avg[$_] -ge 0.05 } | Sort-Object { -$avg[$_] }
        $rows['CPU por grupo'] = ($busy | ForEach-Object { '{0} {1}' -f $_, (Format-Number $avg[$_] '0.00') }) -join ', '
    } else {
        $rows['CPU'] = '- (sem linhas pedrovodka: cpu)'
    }
    return $rows
}

function Select-Session($Sessions, [int]$Number, [string]$Path) {
    if ($Sessions.Count -eq 0) { throw "No Play sessions in $Path." }
    $index = if ($Number -le 0) { $Sessions.Count - 1 } else { $Number - 1 }
    if ($index -ge $Sessions.Count) { throw "$Path has $($Sessions.Count) sessions; there is no session $Number." }
    return @{ Number = $index + 1; Lines = $Sessions[$index] }
}

$logPath = Resolve-Log $Log
$sessions = Get-Sessions $logPath

if ($List) {
    Write-Host "Log: $logPath"
    $n = 0
    foreach ($s in $sessions) {
        $n++
        $m = Measure-Session $s
        $fps = Format-Number (Get-Average $m.All.Fps)
        $start = if ($m.Start) { $m.Start.ToLocalTime().ToString('yyyy-MM-dd HH:mm', $inv) } else { '-' }
        '{0,3}  {1}  {2,6} min  fps {3,5}  build {4}  marcas F11: {5}' -f $n, $start, (Format-Number ($m.All.Seconds / 60)), $fps, $m.Build, $m.Runs
    }
    return
}

$a = Select-Session $sessions $Session $logPath
$ma = Measure-Session $a.Lines
$compareWith = $null
if ($Compare -or $CompareSession -ne 0) {
    $bPath = if ($Compare) { Resolve-Log $Compare } else { $logPath }
    $bSessions = if ($Compare) { Get-Sessions $bPath } else { $sessions }
    $b = Select-Session $bSessions $CompareSession $bPath
    $compareWith = @{ Path = $bPath; Number = $b.Number; M = (Measure-Session $b.Lines) }
}

function Write-Summary([string]$Title, $BucketA, $BucketB) {
    Write-Host ''
    Write-Host "== $Title ==" -ForegroundColor Cyan
    $rowsA = Get-Rows $BucketA
    if ($null -eq $BucketB) {
        $rowsA.GetEnumerator() | ForEach-Object { [pscustomobject]@{ Metrica = $_.Key; Valor = $_.Value } } | Format-Table -AutoSize | Out-String -Width 400 | Out-Host
    } else {
        $rowsB = Get-Rows $BucketB
        $rowsA.Keys + @($rowsB.Keys | Where-Object { -not $rowsA.Contains($_) }) | ForEach-Object {
            [pscustomobject]@{ Metrica = $_; A = $rowsA[$_]; B = $rowsB[$_] }
        } | Format-Table -AutoSize | Out-String -Width 400 | Out-Host
    }
}

Write-Host "A: $logPath, sessao $($a.Number) de $($sessions.Count), build $($ma.Build)"
Write-Host "   $($ma.Settings)"
if ($compareWith) {
    Write-Host "B: $($compareWith.Path), sessao $($compareWith.Number), build $($compareWith.M.Build)"
    Write-Host "   $($compareWith.M.Settings)"
}
Write-Summary 'Sessao inteira' $ma.All $(if ($compareWith) { $compareWith.M.All })
if ($ma.Runs -gt 0 -or ($compareWith -and $compareWith.M.Runs -gt 0)) {
    Write-Summary "Entre as marcas F11 (A: $($ma.Runs) teste(s)$(if ($compareWith) { ", B: $($compareWith.M.Runs)" }))" $ma.Bench $(if ($compareWith) { $compareWith.M.Bench })
}
