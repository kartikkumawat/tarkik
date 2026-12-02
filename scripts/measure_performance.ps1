<#
.SYNOPSIS
    Tarkik Engine Empirical Performance & Baseline Measurement Harness
.DESCRIPTION
    Measures reproducible performance metrics across the 5 authoritative Tarkik workloads:
    1. Micro-Startup (tarkik --version) - Cold & Warm
    2. Single Crate Pipeline (tarkik crates/tarkik-explorer)
    3. Full Workspace Pipeline (tarkik .)
    4. Static Performance & Memory Audit (tarkik audit .)
    5. Explorer UI & Doc Export (tarkik ui . --no-open --export-md <PATH>)

    Captures:
    - Cold & Warm Wall-Clock Latencies (ms)
    - Latency Percentiles: P50, P95, P99, Min, Max, Mean
    - Peak Working Set (RSS) Memory (MB)
    - Total Processor Time (ms) and CPU Utilization (%)
    - Throughput: Lines/Second and Files/Second
    - Binary Executable Sizes (MB)
.EXAMPLE
    .\scripts\measure_performance.ps1 -Iterations 10
    .\scripts\measure_performance.ps1 -Release -Iterations 10 -Markdown
    .\scripts\measure_performance.ps1 -BinaryPath .\target\debug\tarkik.exe -JsonOut baseline.json
#>
[CmdletBinding()]
param(
    [string]$BinaryPath = "",
    [string]$RepoRoot = "",
    [ValidateRange(1, 1000)]
    [int]$Iterations = 10,
    [switch]$Release,
    [switch]$SkipCold,
    [switch]$Markdown,
    [string]$JsonOut = ""
)

$ErrorActionPreference = "Stop"

# 1. Resolve Repository Root
if (-not $RepoRoot) {
    if (Test-Path (Join-Path $PSScriptRoot "..\Cargo.toml")) {
        $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
    } else {
        $RepoRoot = (Get-Location).Path
    }
}
$RepoRoot = (Resolve-Path $RepoRoot).Path

# 2. Resolve Binary Executable
if (-not $BinaryPath) {
    if ($Release) {
        $Candidates = @(
            (Join-Path $RepoRoot "target\release\tarkik.exe"),
            (Join-Path $RepoRoot "target\x86_64-pc-windows-msvc\release\tarkik.exe")
        )
    } else {
        $Candidates = @(
            (Join-Path $RepoRoot "target\debug\tarkik.exe")
        )
    }
    foreach ($cand in $Candidates) {
        if (Test-Path $cand) {
            $BinaryPath = $cand
            break
        }
    }
}

if (-not (Test-Path $BinaryPath)) {
    throw "Target binary not found: '$BinaryPath'. Please compile the binary before running measurements (e.g. 'cargo build -p tarkik-cli')."
}

$BinaryInfo = Get-Item $BinaryPath
$BinarySizeMB = [math]::Round($BinaryInfo.Length / 1MB, 2)
$BinarySizeBytes = $BinaryInfo.Length

# 3. Introspect Hardware Context
$CpuInfo = Get-CimInstance Win32_Processor | Select-Object -First 1 Name, NumberOfCores, NumberOfLogicalProcessors
$TotalRamGB = [math]::Round(((Get-CimInstance Win32_OperatingSystem).TotalVisibleMemorySize / 1MB), 2)
$OsInfo = (Get-CimInstance Win32_OperatingSystem).Caption

# Helper: Compute Percentiles with Linear Interpolation
function Get-Percentile {
    param(
        [double[]]$SortedArray,
        [double]$Percentile
    )
    if (-not $SortedArray -or $SortedArray.Length -eq 0) { return 0.0 }
    if ($SortedArray.Length -eq 1) { return $SortedArray[0] }
    $rank = ($Percentile / 100.0) * ($SortedArray.Length - 1)
    $lower = [int][math]::Floor($rank)
    $upper = [int][math]::Ceiling($rank)
    $weight = $rank - $lower
    return [math]::Round(($SortedArray[$lower] * (1.0 - $weight)) + ($SortedArray[$upper] * $weight), 2)
}

# Helper: Execute Single Benchmark Run with Non-Blocking Introspection
function Invoke-BenchmarkRun {
    param(
        [string]$Exe,
        [string]$Arguments,
        [string]$WorkDir
    )

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Exe
    $psi.Arguments = $Arguments
    $psi.WorkingDirectory = $WorkDir
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true

    $p = New-Object System.Diagnostics.Process
    $p.StartInfo = $psi

    try {
        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        $p.Start() | Out-Null

        $stdOutTask = $p.StandardOutput.ReadToEndAsync()
        $stdErrTask = $p.StandardError.ReadToEndAsync()

        $peakWs = 0
        $lastCpuMs = 0.0
        try {
            $p.Refresh()
            $peakWs = $p.WorkingSet64
            $lastCpuMs = $p.TotalProcessorTime.TotalMilliseconds
        } catch {}

        while (-not $p.HasExited) {
            try {
                $p.Refresh()
                $ws = $p.WorkingSet64
                if ($ws -gt $peakWs) { $peakWs = $ws }
                $pws = $p.PeakWorkingSet64
                if ($pws -gt $peakWs) { $peakWs = $pws }
                $lastCpuMs = $p.TotalProcessorTime.TotalMilliseconds
            } catch {}
            [System.Threading.Thread]::Sleep(2)
        }
        $p.WaitForExit()
        $sw.Stop()

        $stdout = $stdOutTask.Result
        $stderr = $stdErrTask.Result

        $cpuMs = try { $p.TotalProcessorTime.TotalMilliseconds } catch { $lastCpuMs }
        if ($cpuMs -le 0.0 -and $lastCpuMs -gt 0.0) { $cpuMs = $lastCpuMs }
        $exitCode = $p.ExitCode
    } finally {
        $p.Dispose()
    }

    if ($exitCode -ne 0) {
        throw "Benchmark process failed with exit code $exitCode.`nCommand: $Exe $Arguments`nSTDOUT:`n$stdout`nSTDERR:`n$stderr"
    }

    $wallClockMs = $sw.Elapsed.TotalMilliseconds
    $cpuPct = if ($wallClockMs -gt 0) { ($cpuMs / $wallClockMs) * 100.0 } else { 0.0 }
    $rssMB = [math]::Round($peakWs / 1MB, 2)

    return [PSCustomObject]@{
        WallClockMs = [math]::Round($wallClockMs, 2)
        CpuTimeMs   = [math]::Round($cpuMs, 2)
        CpuPercent  = [math]::Round($cpuPct, 1)
        PeakRSS_MB  = $rssMB
        ExitCode    = $exitCode
        Stdout      = $stdout
        Stderr      = $stderr
    }
}

# Define the 5 Authoritative Workloads
$Workloads = @(
    @{
        Id          = "micro_startup"
        Name        = "Micro-Startup"
        Command     = "--version"
        Description = "Cold and warm CLI initialization and runtime loading"
        ParseOutput = { param($out, $wallMs, [bool]$IsFinal = $false) return @{ LinesSec = 0; FilesSec = 0 } }
    },
    @{
        Id          = "single_crate"
        Name        = "Single Crate Pipeline"
        Command     = "crates/tarkik-explorer"
        Description = "5-phase analysis over single sub-crate (crates/tarkik-explorer)"
        ParseOutput = {
            param($out, $wallMs, [bool]$IsFinal = $false)
            $lines = 0; $files = 0
            if ($out -match 'Pipeline throughput:\s+([0-9.]+)\s+lines/sec\s+\(([0-9.]+)\s+files/sec\)') {
                $lines = [double]$Matches[1]
                $files = [double]$Matches[2]
            }
            return @{ LinesSec = $lines; FilesSec = $files }
        }
    },
    @{
        Id          = "full_workspace"
        Name        = "Full Workspace Pipeline"
        Command     = "."
        Description = "Full 5-phase workspace analysis over all 15 crates"
        ParseOutput = {
            param($out, $wallMs, [bool]$IsFinal = $false)
            $lines = 0; $files = 0
            if ($out -match 'Pipeline throughput:\s+([0-9.]+)\s+lines/sec\s+\(([0-9.]+)\s+files/sec\)') {
                $lines = [double]$Matches[1]
                $files = [double]$Matches[2]
            }
            return @{ LinesSec = $lines; FilesSec = $files }
        }
    },
    @{
        Id          = "static_audit"
        Name        = "Static Code Audit"
        Command     = "audit ."
        Description = "12-rule static performance, memory, and complexity audit"
        ParseOutput = {
            param($out, $wallMs, [bool]$IsFinal = $false)
            $lines = 0; $files = 0
            if ($out -match 'Analyzed\s+(\d+)\s+source files\s+\((\d+)\s+lines\)\s+in\s+([0-9.]+)ms') {
                $fCount = [double]$Matches[1]
                $lCount = [double]$Matches[2]
                $durMs = [double]$Matches[3]
                if ($durMs -gt 0) {
                    $lines = [math]::Round($lCount / ($durMs / 1000.0), 2)
                    $files = [math]::Round($fCount / ($durMs / 1000.0), 2)
                }
            }
            return @{ LinesSec = $lines; FilesSec = $files }
        }
    },
    @{
        Id          = "explorer_export"
        Name        = "Explorer UI & Doc Export"
        Command     = "ui . --no-open --export-md target/benchmark-export.md"
        Description = "Full repository scan, call-graph DP traversal, and doc export"
        ParseOutput = {
            param($out, $wallMs, [bool]$IsFinal = $false)
            $files = 0
            if ($out -match 'Coverage:\s+(\d+)\s+files') {
                $fCount = [double]$Matches[1]
                if ($wallMs -gt 0) {
                    $files = [math]::Round($fCount / ($wallMs / 1000.0), 2)
                }
            }
            if (-not $IsFinal) {
                $docPath = Join-Path $RepoRoot "target\benchmark-export.md"
                if (Test-Path $docPath) { Remove-Item $docPath -Force -ErrorAction SilentlyContinue }
            }
            return @{ LinesSec = 0; FilesSec = $files }
        }
    }
)

Write-Host "============================================================"
Write-Host " Tarkik Engine Empirical Performance Benchmark Harness"
Write-Host "============================================================"
Write-Host " Target Binary:   $BinaryPath ($BinarySizeMB MB)"
Write-Host " Host OS:         $OsInfo"
Write-Host " Host CPU:        $($CpuInfo.Name) ($($CpuInfo.NumberOfCores) Cores, $($CpuInfo.NumberOfLogicalProcessors) Logical)"
Write-Host " System Memory:   $TotalRamGB GB RAM"
Write-Host " Iterations:      $Iterations warm runs per workload"
Write-Host " Working Dir:     $RepoRoot"
Write-Host "============================================================`n"

$Results = @()

foreach ($wl in $Workloads) {
    Write-Host "[Benchmarking] $($wl.Name)..." -ForegroundColor Cyan
    
    # Cold Run
    $coldResult = $null
    if (-not $SkipCold) {
        $coldResult = Invoke-BenchmarkRun -Exe $BinaryPath -Arguments $wl.Command -WorkDir $RepoRoot
        if ($coldResult.ExitCode -ne 0) {
            throw "Cold run failed for $($wl.Name) with exit code $($coldResult.ExitCode)."
        }
        Write-Host "  -> Cold Run: $($coldResult.WallClockMs) ms | Peak RSS: $($coldResult.PeakRSS_MB) MB | CPU: $($coldResult.CpuPercent)%" -ForegroundColor DarkGray
    }

    # Warm Runs
    $warmRuns = @()
    for ($i = 1; $i -le $Iterations; $i++) {
        $isFinal = ($i -eq $Iterations)
        $res = Invoke-BenchmarkRun -Exe $BinaryPath -Arguments $wl.Command -WorkDir $RepoRoot
        if ($res.ExitCode -ne 0) {
            throw "Warm run $i for $($wl.Name) failed with exit code $($res.ExitCode)."
        }
        $throughput = & $wl.ParseOutput $res.Stdout $res.WallClockMs $isFinal
        $res | Add-Member -MemberType NoteProperty -Name "LinesSec" -Value $throughput.LinesSec
        $res | Add-Member -MemberType NoteProperty -Name "FilesSec" -Value $throughput.FilesSec
        $warmRuns += $res
        Write-Host "  -> Run $i/$Iterations : $($res.WallClockMs) ms | Peak RSS: $($res.PeakRSS_MB) MB | CPU: $($res.CpuPercent)%" -ForegroundColor DarkGray
    }

    # Aggregate Statistics
    $latencies = $warmRuns | ForEach-Object { [double]$_.WallClockMs } | Sort-Object
    $rssValues = $warmRuns | ForEach-Object { [double]$_.PeakRSS_MB } | Sort-Object
    $cpuPcts   = $warmRuns | ForEach-Object { [double]$_.CpuPercent } | Sort-Object
    $linesSec  = $warmRuns | ForEach-Object { [double]$_.LinesSec } | Where-Object { $_ -gt 0 }
    $filesSec  = $warmRuns | ForEach-Object { [double]$_.FilesSec } | Where-Object { $_ -gt 0 }

    $p50 = Get-Percentile -SortedArray $latencies -Percentile 50
    $p95 = Get-Percentile -SortedArray $latencies -Percentile 95
    $p99 = Get-Percentile -SortedArray $latencies -Percentile 99
    $minLat = $latencies[0]
    $maxLat = $latencies[-1]
    $meanLat = [math]::Round(($latencies | Measure-Object -Average).Average, 2)

    $peakRss = $rssValues[-1]
    $p50Rss  = Get-Percentile -SortedArray $rssValues -Percentile 50
    $peakCpu = $cpuPcts[-1]
    $p50Cpu  = Get-Percentile -SortedArray $cpuPcts -Percentile 50

    $avgLinesSec = if ($linesSec) { [math]::Round(($linesSec | Measure-Object -Average).Average, 1) } else { 0.0 }
    $avgFilesSec = if ($filesSec) { [math]::Round(($filesSec | Measure-Object -Average).Average, 1) } else { 0.0 }

    $wlSummary = [PSCustomObject]@{
        Id            = $wl.Id
        Workload      = $wl.Name
        Command       = "tarkik $($wl.Command)"
        ColdLatencyMs = if ($coldResult) { $coldResult.WallClockMs } else { 0.0 }
        ColdRSS_MB    = if ($coldResult) { $coldResult.PeakRSS_MB } else { 0.0 }
        P50LatencyMs  = $p50
        P95LatencyMs  = $p95
        P99LatencyMs  = $p99
        MinLatencyMs  = $minLat
        MaxLatencyMs  = $maxLat
        MeanLatencyMs = $meanLat
        PeakRSS_MB    = $peakRss
        P50RSS_MB     = $p50Rss
        AvgCpuPercent = $p50Cpu
        PeakCpuPercent= $peakCpu
        LinesPerSec   = $avgLinesSec
        FilesPerSec   = $avgFilesSec
    }
    $Results += $wlSummary
    Write-Host "  => Summary: P50=$p50 ms | P95=$p95 ms | Peak RSS=$peakRss MB | Avg CPU=$p50Cpu%" -ForegroundColor Green
}

Write-Host "`n============================================================"
Write-Host " EMPIRICAL MEASUREMENT RESULTS TABLE"
Write-Host "============================================================"
$Results | Format-Table Workload, ColdLatencyMs, P50LatencyMs, P95LatencyMs, P99LatencyMs, PeakRSS_MB, AvgCpuPercent, LinesPerSec -AutoSize

if ($Markdown) {
    Write-Host "`n### Markdown Table for docs/performance-baseline.md:`n"
    Write-Host "| Workload | Command | Cold Latency | Warm P50 | Warm P95 | Warm P99 | Peak RSS | Avg CPU | Throughput |"
    Write-Host "| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |"
    foreach ($r in $Results) {
        $thru = if ($r.LinesPerSec -gt 0) { "$($r.LinesPerSec) lines/s" } elseif ($r.FilesPerSec -gt 0) { "$($r.FilesPerSec) files/s" } else { "N/A" }
        Write-Host "| **$($r.Workload)** | ``$($r.Command)`` | **$($r.ColdLatencyMs) ms** | **$($r.P50LatencyMs) ms** | $($r.P95LatencyMs) ms | $($r.P99LatencyMs) ms | **$($r.PeakRSS_MB) MB** | $($r.AvgCpuPercent)% | $thru |"
    }
}

if ($JsonOut) {
    $outPayload = @{
        Metadata = @{
            Timestamp = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
            BinaryPath = $BinaryPath
            BinarySizeMB = $BinarySizeMB
            BinarySizeBytes = $BinarySizeBytes
            HostCpu = $CpuInfo.Name
            CpuCores = $CpuInfo.NumberOfCores
            LogicalProcessors = $CpuInfo.NumberOfLogicalProcessors
            TotalRamGB = $TotalRamGB
            Os = $OsInfo
            Iterations = $Iterations
        }
        Workloads = $Results
    }
    $jsonContent = $outPayload | ConvertTo-Json -Depth 5
    Set-Content -Path $JsonOut -Value $jsonContent -Encoding UTF8
    Write-Host "`nSaved benchmark JSON to: $JsonOut"
}
