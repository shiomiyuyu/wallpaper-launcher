# すりガラスの見た目確認: 指定の方式で起動と同時に窓を出し、窓のまわりを撮影して終了する。
# 使い方: pwsh -File tests\glass-shot.ps1 -Mode frame -Out shot.png   (Mode: popup / frame / swca)
param([string]$Mode = 'frame', [string]$Out = "$env:TEMP\wl-glass-$Mode.png")
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public struct RECT { public int L, T, R, B; }
public static class GS {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
'@
[GS]::SetProcessDPIAware() | Out-Null
$exe = Join-Path $PSScriptRoot '..\target\release\wallpaper-launcher.exe'
$env:WL_GLASS = $Mode; $env:WL_SHOW_ON_START = '1'
$log = "$env:TEMP\wl-glass-$Mode.log"
$p = Start-Process $exe -PassThru -WindowStyle Hidden -RedirectStandardOutput $log
Start-Sleep -Milliseconds 1200
$h = [GS]::FindWindow('WallpaperLauncher', [NullString]::Value)
if ($h -eq [IntPtr]::Zero) { Write-Output '窓が見つからない'; Stop-Process $p; exit 1 }
$r = New-Object RECT; [GS]::GetWindowRect($h, [ref]$r) | Out-Null
$m = 60; $w = ($r.R - $r.L) + 2 * $m; $hh = ($r.B - $r.T) + 2 * $m
$bmp = New-Object Drawing.Bitmap $w, $hh; $g = [Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($r.L - $m, $r.T - $m, 0, 0, $bmp.Size); $bmp.Save($Out)
Stop-Process $p
Write-Output "方式 $Mode : 窓 ($($r.L),$($r.T))-($($r.R),$($r.B)) → $Out"
Get-Content $log
