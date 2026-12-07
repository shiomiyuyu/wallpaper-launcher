# 全画面版の確認: 起動と同時にランチャーを出し、画面を撮影し、メモリを測って終了する。
# 使い方: pwsh -File tests\show-shot.ps1 [-Out shot.png] [-Blur 4]
param([string]$Out = "$env:TEMP\wl-show.png", [string]$Blur = '')
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public struct RECT { public int L, T, R, B; }
public static class SS {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
'@
[SS]::SetProcessDPIAware() | Out-Null
$exe = Join-Path $PSScriptRoot '..\target\release\wallpaper-launcher.exe'
$env:WL_SHOW_ON_START = '1'
if ($Blur) { $env:WL_BLUR = $Blur }
$log = "$env:TEMP\wl-show.log"
$p = Start-Process $exe -PassThru -WindowStyle Hidden -RedirectStandardOutput $log
Start-Sleep -Milliseconds 1500
$h = [SS]::FindWindow('WallpaperLauncher', [NullString]::Value)
if ($h -eq [IntPtr]::Zero) { Write-Output '窓が見つからない'; Stop-Process $p; exit 1 }
$r = New-Object RECT; [SS]::GetWindowRect($h, [ref]$r) | Out-Null
$w = $r.R - $r.L; $hh = $r.B - $r.T
$bmp = New-Object Drawing.Bitmap $w, $hh; $g = [Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($r.L, $r.T, 0, 0, $bmp.Size); $bmp.Save($Out)
$p.Refresh()
Write-Output ("表示中: 作業セット {0:N1} MB / プライベート {1:N1} MB / 見えている {2}" -f ($p.WorkingSet64/1MB), ($p.PrivateMemorySize64/1MB), [SS]::IsWindowVisible($h))
Stop-Process $p
Start-Sleep -Milliseconds 300
Write-Output "窓 ($($r.L),$($r.T))-($($r.R),$($r.B)) → $Out"
Get-Content $log
