# 「デスクトップが前面 → 窓を出す」流れを、クリックせずに再現して撮影する。
# デスクトップを前面にするだけで、デスクトップ上はクリックしない(アイコンを開かないため)。
# 使い方: pwsh -File tests\desktop-path-shot.ps1 -Out shot.png [-NoFix]
param([string]$Out = "$env:TEMP\wl-desktop-path.png", [switch]$NoFix)
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public struct RECT5 { public int L, T, R, B; }
public static class W5 {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT5 r);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte sc, uint f, IntPtr e);
}
'@
[W5]::SetProcessDPIAware() | Out-Null
$exe = Join-Path $PSScriptRoot '..\target\release\wallpaper-launcher.exe'
$env:WL_TEST_AUTOSHOW = '1'
if ($NoFix) { $env:WL_NOFIX = '1' } else { Remove-Item Env:WL_NOFIX -ErrorAction SilentlyContinue }
$log = "$env:TEMP\wl-desktop-path.log"
$p = Start-Process $exe -PassThru -WindowStyle Hidden -RedirectStandardOutput $log
Start-Sleep -Milliseconds 800
# デスクトップを前面にする(Shift を一度押して前面切り替えの制限をゆるめる)
$desk = [W5]::FindWindow('Progman', [NullString]::Value)
[W5]::keybd_event(0x10, 0, 0, [IntPtr]::Zero); [W5]::keybd_event(0x10, 0, 2, [IntPtr]::Zero)
[W5]::SetForegroundWindow($desk) | Out-Null
Start-Sleep -Milliseconds 1200
$h = [W5]::FindWindow('WallpaperLauncher', [NullString]::Value)
$r = New-Object RECT5; [W5]::GetWindowRect($h, [ref]$r) | Out-Null
$m = 80; $w = ($r.R - $r.L) + 2 * $m; $hh = ($r.B - $r.T) + 2 * $m
$bmp = New-Object Drawing.Bitmap $w, $hh; $g = [Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($r.L - $m, $r.T - $m, 0, 0, $bmp.Size); $bmp.Save($Out)
Stop-Process $p
Get-Content $log
