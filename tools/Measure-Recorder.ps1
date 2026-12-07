param(
    [int]$Seconds = 60,
    [string]$Label = "measure"
)

$ErrorActionPreference = "Stop"

$targets = [ordered]@{
    "LoL Recorder"     = @("LeagueRecord.exe")
    "Insights Capture" = @("Insights Capture.exe")
}

$cores = (Get-CimInstance Win32_ComputerSystem).NumberOfLogicalProcessors
$interval = 2
$outFile = Join-Path $env:USERPROFILE "Downloads\recorder-measure.csv"

function Get-TreeIds {
    param($processes, [string[]]$rootNames)
    $byId = @{}
    $children = @{}
    foreach ($p in $processes) {
        $byId[[int]$p.ProcessId] = $p
        $parent = [int]$p.ParentProcessId
        if (-not $children.ContainsKey($parent)) {
            $children[$parent] = New-Object System.Collections.Generic.List[int]
        }
        $children[$parent].Add([int]$p.ProcessId)
    }
    $ids = New-Object System.Collections.Generic.HashSet[int]
    $queue = New-Object System.Collections.Generic.Queue[int]
    foreach ($p in $processes) {
        if ($rootNames -contains $p.Name) {
            if ($ids.Add([int]$p.ProcessId)) { $queue.Enqueue([int]$p.ProcessId) }
        }
    }
    while ($queue.Count -gt 0) {
        $id = $queue.Dequeue()
        if (-not $children.ContainsKey($id)) { continue }
        foreach ($child in $children[$id]) {
            $childProcess = $byId[$child]
            $parentProcess = $byId[$id]
            if ($childProcess.CreationDate -lt $parentProcess.CreationDate) { continue }
            if ($ids.Add($child)) { $queue.Enqueue($child) }
        }
    }
    return , $ids
}

function Get-Sample {
    $processes = @(Get-CimInstance Win32_Process -Property Name, ProcessId, ParentProcessId, WorkingSetSize, PrivatePageCount, KernelModeTime, UserModeTime, CreationDate)
    $gpu = @{}
    try {
        foreach ($engine in Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine) {
            if ($engine.Name -match '^pid_(\d+)_.*engtype_(.+)$') {
                $key = "$($Matches[1])|$($Matches[2])"
                if (-not $gpu.ContainsKey($key)) { $gpu[$key] = 0.0 }
                $gpu[$key] += [double]$engine.UtilizationPercentage
            }
        }
    }
    catch {
    }
    [pscustomobject]@{ Time = Get-Date; Processes = $processes; Gpu = $gpu }
}

$stats = [ordered]@{}
foreach ($name in $targets.Keys) {
    $stats[$name] = [pscustomobject]@{
        Cpu       = New-Object System.Collections.Generic.List[double]
        WorkingMb = New-Object System.Collections.Generic.List[double]
        PrivateMb = New-Object System.Collections.Generic.List[double]
        Gpu3d     = New-Object System.Collections.Generic.List[double]
        Encode    = New-Object System.Collections.Generic.List[double]
        Processes = 0
    }
}

Write-Host "$Seconds 秒間、2秒ごとに測定します（ラベル: $Label）..."
$previous = Get-Sample
$end = (Get-Date).AddSeconds($Seconds)
while ((Get-Date) -lt $end) {
    Start-Sleep -Seconds $interval
    $current = Get-Sample
    $elapsed = ($current.Time - $previous.Time).TotalSeconds
    $previousCpu = @{}
    foreach ($p in $previous.Processes) {
        $previousCpu[[int]$p.ProcessId] = [double]$p.KernelModeTime + [double]$p.UserModeTime
    }

    foreach ($name in $targets.Keys) {
        $ids = Get-TreeIds $current.Processes $targets[$name]
        if ($ids.Count -eq 0) { continue }
        $cpuTicks = 0.0
        $working = 0.0
        $private = 0.0
        foreach ($p in $current.Processes) {
            $id = [int]$p.ProcessId
            if (-not $ids.Contains($id)) { continue }
            $working += [double]$p.WorkingSetSize
            $private += [double]$p.PrivatePageCount
            if ($previousCpu.ContainsKey($id)) {
                $cpuTicks += ([double]$p.KernelModeTime + [double]$p.UserModeTime) - $previousCpu[$id]
            }
        }
        $gpu3d = 0.0
        $encode = 0.0
        foreach ($key in $current.Gpu.Keys) {
            $parts = $key.Split('|')
            if (-not $ids.Contains([int]$parts[0])) { continue }
            if ($parts[1] -like '3D*') { $gpu3d += $current.Gpu[$key] }
            elseif ($parts[1] -like 'VideoEncode*') { $encode += $current.Gpu[$key] }
        }
        $s = $stats[$name]
        $s.Cpu.Add([math]::Max(0, $cpuTicks / 1e7 / $elapsed / $cores * 100))
        $s.WorkingMb.Add($working / 1MB)
        $s.PrivateMb.Add($private / 1MB)
        $s.Gpu3d.Add($gpu3d)
        $s.Encode.Add($encode)
        $s.Processes = [math]::Max($s.Processes, $ids.Count)
    }
    $previous = $current
}

function Get-Average($list) {
    if ($list.Count -eq 0) { return $null }
    return [math]::Round(($list | Measure-Object -Average).Average, 1)
}

function Get-Max($list) {
    if ($list.Count -eq 0) { return $null }
    return [math]::Round(($list | Measure-Object -Maximum).Maximum, 1)
}

$timestamp = Get-Date -Format "yyyy-MM-dd HH:mm:ss"
$rows = foreach ($name in $stats.Keys) {
    $s = $stats[$name]
    $running = $s.Cpu.Count -gt 0
    $state = "起動していない"
    if ($running) { $state = "起動中" }
    [pscustomobject]@{
        "日時"               = $timestamp
        "ラベル"             = $Label
        "アプリ"             = $name
        "状態"               = $state
        "プロセス数"         = $s.Processes
        "CPU平均(%)"         = Get-Average $s.Cpu
        "CPU最大(%)"         = Get-Max $s.Cpu
        "メモリ平均(MB)"     = Get-Average $s.WorkingMb
        "メモリ最大(MB)"     = Get-Max $s.WorkingMb
        "専用メモリ平均(MB)" = Get-Average $s.PrivateMb
        "GPU 3D平均(%)"      = Get-Average $s.Gpu3d
        "GPUエンコード平均(%)" = Get-Average $s.Encode
    }
}

$rows | Format-Table -AutoSize
$rows | Export-Csv -Path $outFile -Append -NoTypeInformation -Encoding UTF8
Write-Host "結果を $outFile に追記しました。"
