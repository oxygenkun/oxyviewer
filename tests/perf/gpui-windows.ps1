# One observer per replay. Keep the process handle open across exit so a
# recycled PID cannot contribute CPU times or GPU counters to this run.
param([int]$ViewerId, [long]$SpawnedByMs, [int]$IntervalMs)
$ErrorActionPreference = 'Stop'
$viewer = [Diagnostics.Process]::GetProcessById($ViewerId)
try {
    $null = $viewer.Handle
    $start = [DateTimeOffset]$viewer.StartTime
    if ($start.ToUnixTimeMilliseconds() -gt $SpawnedByMs) { exit 1 }
    $nextGpu = 0
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (!$viewer.HasExited) {
        $viewer.Refresh()
        $sample = @{
            elapsedMs = [long]([DateTimeOffset]::Now - $start).TotalMilliseconds
            bytes = $viewer.WorkingSet64
            peakWorkingSet = $viewer.PeakWorkingSet64
            user = $viewer.UserProcessorTime.TotalSeconds
            kernel = $viewer.PrivilegedProcessorTime.TotalSeconds
        }
        if ($viewer.HasExited) { break }
        [Console]::WriteLine(($sample | ConvertTo-Json -Compress))

        # Query serially, at most once a second. Keep adapters separate.
        if ($clock.ElapsedMilliseconds -ge $nextGpu) {
            $gpu = $null
            try {
                $gpu = @(Get-CimInstance -ClassName Win32_PerfRawData_GPUPerformanceCounters_GPUProcessMemory -Filter "Name LIKE 'pid_${ViewerId}_%'" -OperationTimeoutSec 1 |
                    Where-Object { $_.Name.StartsWith("pid_${ViewerId}_") } |
                    Select-Object Name,DedicatedUsage,SharedUsage)
            } catch {
                # This provider is optional, including on headless machines.
            }
            if ($viewer.HasExited) { break }
            $row = @{ elapsedMs = [long]([DateTimeOffset]::Now - $start).TotalMilliseconds; gpu = $gpu }
            [Console]::WriteLine(($row | ConvertTo-Json -Compress -Depth 3))
            $nextGpu = $clock.ElapsedMilliseconds + 1000
        }
        if ($viewer.WaitForExit($IntervalMs)) { break }
    }
    $times = @{
        wall = ($viewer.ExitTime - $viewer.StartTime).TotalSeconds
        user = $viewer.UserProcessorTime.TotalSeconds
        kernel = $viewer.PrivilegedProcessorTime.TotalSeconds
    }
    [Console]::WriteLine((@{ seconds = $times } | ConvertTo-Json -Compress))
} finally {
    $viewer.Dispose()
}
