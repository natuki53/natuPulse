<#
.SYNOPSIS
  natuPulse の常駐時の資源使用量を計測する（開発者向け）。

.DESCRIPTION
  指定した natuPulse.exe を起動し、ウォームアップ後に一定時間、すべての natuPulse プロセスの
  CPU 時間・ワーキングセット・プライベートメモリ・ハンドル・GDI/USER オブジェクト数を記録する。
  計測結果を共有するときは、docs/PERFORMANCE.md を参考に計測条件を併記する。

.EXAMPLE
  ./scripts/measure.ps1 -Exe ./target/release/natuPulse.exe -Seconds 120
#>
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [int]$Seconds = 120,
    [int]$WarmupSeconds = 10,
    [int]$IntervalSeconds = 5
)

$ErrorActionPreference = 'Stop'
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class Gui {
  [DllImport("user32.dll")] public static extern uint GetGuiResources(IntPtr h, uint flags);
}
"@

if (Get-Process natuPulse -ErrorAction SilentlyContinue) {
    throw 'natuPulse が既に起動しています。終了してから実行してください。'
}

$exePath = (Resolve-Path $Exe).Path
$proc = Start-Process -FilePath $exePath -PassThru
Start-Sleep -Seconds $WarmupSeconds
$proc.Refresh()
$cpu0 = $proc.TotalProcessorTime
$t0 = Get-Date
$samples = @()
$cores = [Environment]::ProcessorCount
while (((Get-Date) - $t0).TotalSeconds -lt $Seconds) {
    Start-Sleep -Seconds $IntervalSeconds
    $all = Get-Process natuPulse -ErrorAction SilentlyContinue
    if (-not $all) { throw 'natuPulse が終了しました。' }
    $ws = ($all | Measure-Object WorkingSet64 -Sum).Sum
    $priv = ($all | Measure-Object PrivateMemorySize64 -Sum).Sum
    $handles = ($all | Measure-Object HandleCount -Sum).Sum
    $threads = ($all | ForEach-Object { $_.Threads.Count } | Measure-Object -Sum).Sum
    $gdi = 0; $usr = 0
    foreach ($p in $all) { $gdi += [Gui]::GetGuiResources($p.Handle, 0); $usr += [Gui]::GetGuiResources($p.Handle, 1) }
    $samples += [pscustomobject]@{
        Seconds   = [int]((Get-Date) - $t0).TotalSeconds
        Processes = @($all).Count
        WorkingMB = [math]::Round($ws / 1MB, 2)
        PrivateMB = [math]::Round($priv / 1MB, 2)
        Handles   = $handles
        Threads   = $threads
        Gdi       = $gdi
        User      = $usr
    }
}
$proc.Refresh()
$elapsed = ((Get-Date) - $t0).TotalSeconds
$cpuSec = ($proc.TotalProcessorTime - $cpu0).TotalSeconds
$samples | Format-Table -AutoSize | Out-String | Write-Output
[pscustomobject]@{
    Exe                    = $exePath
    ExeSizeKB              = [math]::Round((Get-Item $exePath).Length / 1KB)
    MeasuredSeconds        = [math]::Round($elapsed, 1)
    CpuSeconds             = [math]::Round($cpuSec, 3)
    CpuPercentOfOneCore    = [math]::Round($cpuSec / $elapsed * 100, 3)
    CpuPercentOfAllCores   = [math]::Round($cpuSec / $elapsed * 100 / $cores, 4)
    LogicalProcessors      = $cores
    MaxWorkingMB           = ($samples | Measure-Object WorkingMB -Maximum).Maximum
    MaxPrivateMB           = ($samples | Measure-Object PrivateMB -Maximum).Maximum
    FirstGdi               = $samples[0].Gdi
    LastGdi                = $samples[-1].Gdi
    FirstHandles           = $samples[0].Handles
    LastHandles            = $samples[-1].Handles
} | Format-List | Out-String | Write-Output
Stop-Process -Id $proc.Id
