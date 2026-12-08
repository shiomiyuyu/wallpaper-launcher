# 壁紙ランチャーを bin\ に置いて起動し直す(ビルドしたら毎回これを実行する)
#
# target\release はビルドのたびに作り直される場所なので、普段使う exe と設定(config.json)は bin\ に置く。
# 動いているランチャーは止めてから置き換える(動いている exe は上書きできないため)。
#
# 使い方: pwsh -File install.ps1 [-NoStart]
param([switch]$NoStart)

$root = $PSScriptRoot
$bin = Join-Path $root 'bin'
$src = Join-Path $root 'target\release\wallpaper-launcher.exe'
if (-not (Test-Path $src)) { Write-Output "先に build.ps1 でビルドしてください"; exit 1 }
New-Item -ItemType Directory -Force $bin | Out-Null

Get-Process wallpaper-launcher -ErrorAction SilentlyContinue | Stop-Process -Force

# 管理者で動くキーの見張り役(wallpaper-launcher-keys.exe)は、ふつうの権限からは止められないので、
# 見張り役の窓に「終わって」と知らせて止める。動いていたら、置き換えた後にタスクから起動し直す
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class WlKeys {
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr p, IntPtr a, string c, string w);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  public static IntPtr Find() { return FindWindowEx(new IntPtr(-3), IntPtr.Zero, "WallpaperLauncherKeys", null); }
}
'@
$keysWasRunning = $false
$h = [WlKeys]::Find()
if ($h -ne [IntPtr]::Zero) {
    $keysWasRunning = $true
    [WlKeys]::PostMessage($h, 0x8000 + 22, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    for ($i = 0; $i -lt 40 -and [WlKeys]::Find() -ne [IntPtr]::Zero; $i++) { Start-Sleep -Milliseconds 50 }
}
Start-Sleep -Milliseconds 500
Copy-Item $src $bin -Force
$keysSrc = Join-Path $root 'target\release\wallpaper-launcher-keys.exe'
if (Test-Path $keysSrc) { Copy-Item $keysSrc $bin -Force }

# 設定は最初の1回だけ、今までの場所(target\release)から持ってくる。bin\ にもうあれば触らない
$cfg = Join-Path $bin 'config.json'
$old = Join-Path $root 'target\release\config.json'
if (-not (Test-Path $cfg) -and (Test-Path $old)) {
    Copy-Item $old $cfg
    Write-Output "設定を持ってきました: $old → $cfg"
}

$exe = Join-Path $bin 'wallpaper-launcher.exe'
Write-Output "置きました: $exe"
if ($keysWasRunning) {
    schtasks /Run /TN WallpaperLauncherKeys | Out-Null
    Write-Output "キーの見張り役を起動し直しました"
}
if (-not $NoStart) {
    Start-Process $exe
    Write-Output "起動しました"
}
