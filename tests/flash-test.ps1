# 「出た瞬間にグレーが見えるか」を数字で調べる。
# デスクトップを前面にして窓を自動で出し、窓の中央の色を約10msごとに読み取る。
# グレー(R=G=B 付近)なら単色、青みがあれば壁紙が透けている。
# 使い方: pwsh -File tests\flash-test.ps1 [-NoCloak]
param([switch]$NoCloak)
Add-Type @'
using System; using System.Runtime.InteropServices;
public struct RECT6 { public int L, T, R, B; }
public static class W6 {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT6 r);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte sc, uint f, IntPtr e);
  [DllImport("user32.dll")] public static extern IntPtr GetDC(IntPtr h);
  [DllImport("gdi32.dll")] public static extern uint GetPixel(IntPtr dc, int x, int y);
}
'@
[W6]::SetProcessDPIAware() | Out-Null
$exe = Join-Path $PSScriptRoot '..\target\release\wallpaper-launcher.exe'
$env:WL_TEST_AUTOSHOW = '1'
if ($NoCloak) { $env:WL_NOCLOAK = '1' } else { Remove-Item Env:WL_NOCLOAK -ErrorAction SilentlyContinue }
$p = Start-Process $exe -PassThru -WindowStyle Hidden -RedirectStandardOutput "$env:TEMP\wl-flash.log"
Start-Sleep -Milliseconds 800
$h = [W6]::FindWindow('WallpaperLauncher', [NullString]::Value)
$dc = [W6]::GetDC([IntPtr]::Zero)
[W6]::keybd_event(0x10, 0, 0, [IntPtr]::Zero); [W6]::keybd_event(0x10, 0, 2, [IntPtr]::Zero)
[W6]::SetForegroundWindow([W6]::FindWindow('Progman', [NullString]::Value)) | Out-Null
$sw = [Diagnostics.Stopwatch]::StartNew(); $samples = @()
while ($sw.ElapsedMilliseconds -lt 1500) {
    if ([W6]::IsWindowVisible($h)) {
        $r = New-Object RECT6; [W6]::GetWindowRect($h, [ref]$r) | Out-Null
        $c = [W6]::GetPixel($dc, [int](($r.L + $r.R) / 2), [int](($r.T + $r.B) / 2))
        $samples += [pscustomobject]@{ ms = $sw.ElapsedMilliseconds; R = $c -band 0xFF; G = ($c -shr 8) -band 0xFF; B = ($c -shr 16) -band 0xFF }
    }
    Start-Sleep -Milliseconds 10
}
Stop-Process $p
$gray = @($samples | Where-Object { [math]::Abs($_.B - $_.R) -lt 12 })
"サンプル {0} 個 / うちグレー(R≒B) {1} 個" -f $samples.Count, $gray.Count
$samples | Select-Object -First 6 | Format-Table -AutoSize
