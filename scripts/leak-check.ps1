<#
.SYNOPSIS
  設定画面・ポップアップの開閉を繰り返し、GDI/USER オブジェクトとハンドルの増加を調べる（開発者向け）。

.DESCRIPTION
  2 つ目のインスタンス起動（`--settings` / 引数なし）で既存インスタンスに画面を開かせ、
  WM_CLOSE で閉じる。キー入力は送らない。
#>
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [int]$Cycles = 30
)

$ErrorActionPreference = 'Stop'
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class Lk {
  [DllImport("user32.dll")] public static extern uint GetGuiResources(IntPtr h, uint flags);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
}
"@

function Get-Counts($p) {
    $p.Refresh()
    [pscustomobject]@{ Gdi = [Lk]::GetGuiResources($p.Handle, 0); User = [Lk]::GetGuiResources($p.Handle, 1); Handles = $p.HandleCount; PrivateMB = [math]::Round($p.PrivateMemorySize64 / 1MB, 2) }
}

function Close-Window([string]$class) {
    $h = [Lk]::FindWindowW($class, [NullString]::Value)
    if ($h -ne [IntPtr]::Zero) { [void][Lk]::PostMessageW($h, 0x0010, [IntPtr]0, [IntPtr]0) }  # WM_CLOSE
}

if (Get-Process natuPulse -ErrorAction SilentlyContinue) { throw 'natuPulse が既に起動しています。' }
$exePath = (Resolve-Path $Exe).Path
$proc = Start-Process -FilePath $exePath -PassThru
Start-Sleep -Seconds 3

# 1 回目で遅延確保される資源（フォント・クラス登録など）を除くため、1 往復してから基準を取る。
Start-Process -FilePath $exePath -ArgumentList '--settings' -Wait; Start-Sleep -Milliseconds 800; Close-Window 'natuPulse.Settings'; Start-Sleep -Milliseconds 500
Start-Process -FilePath $exePath -Wait; Start-Sleep -Milliseconds 800; Close-Window 'natuPulse.Popup'; Start-Sleep -Milliseconds 500
$before = Get-Counts $proc

for ($i = 0; $i -lt $Cycles; $i++) {
    Start-Process -FilePath $exePath -ArgumentList '--settings' -Wait
    Start-Sleep -Milliseconds 600
    Close-Window 'natuPulse.Settings'
    Start-Sleep -Milliseconds 300
    Start-Process -FilePath $exePath -Wait
    Start-Sleep -Milliseconds 600
    Close-Window 'natuPulse.Popup'
    Start-Sleep -Milliseconds 300
}
Start-Sleep -Seconds 2
$after = Get-Counts $proc
"before: $before"
"after ($Cycles cycles): $after"
Stop-Process -Id $proc.Id
