# 画面の撮影テスト: exe を一時フォルダーへコピーし、見本の設定(config.json)で起動して撮る。
# 本物の config.json(exe の隣)には触らない。
# 使い方: pwsh -File tests\ui-shot.ps1 -Mode main|search|power|settings|web|color|colorpick|close|light|colorlight|screen|powerconfirm|powerquit|drag|many|folder|folderopen|merge [-Out 画像]
# many: 30個ピン留めして(4段)、ホイールで1段送った所を撮る
# light: 明るい壁紙と判断した時の見た目(色の自動)。color / colorlight: 設定の色タブ
# drag: 本物のマウスは動かさず、窓へ直接「押す→0.6秒待つ→動かす」を送ってつかんだ所を撮り、離して並びが保存されるか確かめる
param([string]$Mode = 'main', [string]$Out = "$env:TEMP\wl-ui-$Mode.png")
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public struct RECT { public int L, T, R, B; }
public static class US {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
}
'@
[US]::SetProcessDPIAware() | Out-Null
$dir = Join-Path $env:TEMP 'wl-test'
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item (Join-Path $PSScriptRoot '..\target\release\wallpaper-launcher.exe') $dir -Force
$exe = Join-Path $dir 'wallpaper-launcher.exe'

# 見本の設定: このPCのアプリ一覧の先頭から数個をピン留めにする。seen を空にしておくと「初めての起動」扱いになり、全部が既知(NEW なし)になる
# exe はコンソールを持たない(windows_subsystem)ので、& で呼ぶと終わりを待たない。ファイルへ出して終わるまで待つ
$env:WL_TEST_APPS = '1'
$appsOut = Join-Path $dir 'apps.txt'
Start-Process $exe -Wait -WindowStyle Hidden -RedirectStandardOutput $appsOut
Remove-Item Env:WL_TEST_APPS
$lines = Get-Content $appsOut -Encoding utf8
$ids = $lines | Where-Object { $_ -like '  *|*|*' } | ForEach-Object { ($_ -split ' \| ')[1].Trim() } | Select-Object -First $(if ($Mode -eq 'many') { 30 } elseif ($Mode -like 'folder*') { 15 } else { 6 })
$seen = @{}
$cfg = [ordered]@{
  pinned = @($ids)
  webs = @(@{ name = 'YouTube Studio'; url = 'https://studio.youtube.com' }, @{ name = 'Twitch'; url = 'https://www.twitch.tv' })
  seen = $seen
  launched = @()
}
if ($Mode -like 'folder*') {
  $cfg.pinned = @($ids[0], 'folder:1', $ids[1], 'folder:2', $ids[2], $ids[3], $ids[4], $ids[5])
  $cfg.folders = @{
    'folder:1' = @{ name = 'ツール'; apps = @($ids[6..9]); big = $false }
    'folder:2' = @{ name = 'ゲーム'; apps = @($ids[10..14]); big = $true }
  }
}
$cfg | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $dir 'config.json') -Encoding utf8

# WL_TEST_POWER_DRY: 電源の項目を押しても実行しない(テストのクリックで本当に再起動しないように)
$env:WL_SHOW_ON_START = '1'; $env:WL_SHOW_DELAY = '2500'; $env:WL_TEST_POWER_DRY = '1'
switch ($Mode) {
  'search'   { $env:WL_TEST_SEARCH = 'co' }
  'power'    { $env:WL_TEST_POWER = '1' }
  'powerconfirm' { $env:WL_TEST_POWER = '1' }
  'powerquit' { $env:WL_TEST_POWER = '1' }
  'settings' { $env:WL_TEST_SETTINGS = '0' }
  'web'      { $env:WL_TEST_SETTINGS = '1' }
  'color'    { $env:WL_TEST_SETTINGS = '2' }
  'light'    { $env:WL_TEST_BRIGHT = '1' }
  'colorpick' { $env:WL_TEST_SETTINGS = '2' }
  'screen'   { $env:WL_TEST_SETTINGS = '3' }
  'colorlight' { $env:WL_TEST_SETTINGS = '2'; $env:WL_TEST_BRIGHT = '1' }
  'folderopen' { $env:WL_TEST_FOLDER = 'folder:2' }
}
$log = Join-Path $dir 'log.txt'
# 座標を決め打ちしているテストは、窓の段を出さない
if ($Mode -in 'drag','merge') { $env:WL_TEST_NOWINS = '1' }
$p = Start-Process $exe -PassThru -WindowStyle Hidden -RedirectStandardOutput $log
Start-Sleep -Milliseconds 4500
$h = [US]::FindWindow('WallpaperLauncher', [NullString]::Value)
$r = New-Object RECT; [US]::GetWindowRect($h, [ref]$r) | Out-Null
function Send-Mouse([uint32]$msg, [int]$x, [int]$y) { [US]::PostMessage($h, $msg, [IntPtr]1, [IntPtr](($y -shl 16) -bor $x)) | Out-Null }
if ($Mode -eq 'drag') {
  # 1920x1080・96dpi・ピン6個+Web2個の時の、アプリの中心(ui.rs の寸法から計算)
  $ty = 583 + 24; $tx = { param($i) 688 + 42 + $i * 92 }
  Send-Mouse 0x201 (& $tx 0) $ty              # 押す(1番目のアプリ)
  Start-Sleep -Milliseconds 600                # 長押し(0.4秒)を待つ
  Send-Mouse 0x200 (& $tx 2) ($ty + 10)        # 3番目の所へ動かす
  Send-Mouse 0x200 ((& $tx 3) + 10) ($ty + 5)  # 4番目の所へ動かす
  Start-Sleep -Milliseconds 300
}
if ($Mode -eq 'merge') {
  $ty = 583 + 24; $tx = { param($i) 688 + 42 + $i * 92 }
  Send-Mouse 0x201 (& $tx 0) $ty              # 押す(1番目)
  Start-Sleep -Milliseconds 600                # 長押し
  # 本物のマウスのように、3番目のアイコンまで 10 DIP ずつ・10ms おきに動かす(途中で並べ替えが起きないか確かめる)
  for ($x = (& $tx 0) + 10; $x -le (& $tx 2); $x += 10) { Send-Mouse 0x200 $x $ty; Start-Sleep -Milliseconds 10 }
  Send-Mouse 0x200 (& $tx 2) $ty               # 3番目のアイコンに重ねる
  Start-Sleep -Milliseconds 800                # 印が出るまで待つ
}
if ($Mode -eq 'colorpick') {
  # 1920x1080・96dpi の時の色タブの場所(撮影で確認した位置)。「文字」に桃色の見本を押し、続けて色の四角をドラッグ
  Send-Mouse 0x201 1190 505; Send-Mouse 0x202 1190 505
  Start-Sleep -Milliseconds 300
  # 色の四角を押す → 色相の帯の真ん中を押す(押したままにすると本物のマウスの動きも届くので、すぐ離す)
  Send-Mouse 0x201 900 450; Send-Mouse 0x202 900 450
  Start-Sleep -Milliseconds 200
  Send-Mouse 0x201 990 487; Send-Mouse 0x202 990 487
  # 期待: 文字 = 色相180・鮮やかさ0.73・明るさ0.72 ≒ #32B7B7、自動は切れる
  # 幕の濃さを 40% あたりへ
  Start-Sleep -Milliseconds 200
  Send-Mouse 0x201 1035 606; Send-Mouse 0x202 1035 606
  Start-Sleep -Milliseconds 400
}
if ($Mode -eq 'powerconfirm') {
  # 1920x1080・96dpi・ピン6個の時の「再起動」の場所(撮影で確認)。1回押すと「もう一度押すと再起動」になるだけのはず
  Send-Mouse 0x201 1135 798; Send-Mouse 0x202 1135 798
  Start-Sleep -Milliseconds 400
}
if ($Mode -eq 'powerquit') {
  # 「ランチャーを終了」を押す → 終わるはず(撮影は終わった後の画面になる)
  Send-Mouse 0x201 1150 853; Send-Mouse 0x202 1150 853
  Start-Sleep -Milliseconds 800
  Write-Output "終わった: $($p.HasExited)"
}
if ($Mode -eq 'close') {
  # Esc で閉じる → 0.08 秒後(動きの途中)を撮る。途中の Esc とクリックは無視されるはず
  [US]::PostMessage($h, 0x100, [IntPtr]0x1B, [IntPtr]0) | Out-Null
  Start-Sleep -Milliseconds 80
  [US]::PostMessage($h, 0x100, [IntPtr]0x1B, [IntPtr]0) | Out-Null
  Send-Mouse 0x201 960 540; Send-Mouse 0x202 960 540
}
if ($Mode -eq 'many') {
  # ホイールを手前へ1目盛り(下の段へ送る)。WM_MOUSEWHEEL の上位16ビットが回した量
  [US]::PostMessage($h, 0x20A, [IntPtr]((-120 -band 0xFFFF) -shl 16), [IntPtr]0) | Out-Null
  Start-Sleep -Milliseconds 300
}
$bmp = New-Object Drawing.Bitmap ($r.R - $r.L), ($r.B - $r.T); $g = [Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($r.L, $r.T, 0, 0, $bmp.Size); $bmp.Save($Out)
if ($Mode -in 'drag','merge') {
  $before = (Get-Content (Join-Path $dir 'config.json') -Raw | ConvertFrom-Json).pinned
  Send-Mouse 0x202 ((& $tx 3) + 10) ($ty + 5)  # 離す
  Start-Sleep -Milliseconds 500
  $after = (Get-Content (Join-Path $dir 'config.json') -Raw | ConvertFrom-Json).pinned
  Write-Output "前: $($before -join ' / ')"
  Write-Output "後: $($after -join ' / ')"
  $f = (Get-Content (Join-Path $dir 'config.json') -Raw | ConvertFrom-Json).folders
  Write-Output "フォルダー: $($f | ConvertTo-Json -Compress -Depth 4)"
}
if ($Mode -eq 'powerconfirm') {
  # 2回目: 試しモードなので実行はされず、ログに「電源(試し・実行しない): 2」が出るはず
  Send-Mouse 0x201 1135 798; Send-Mouse 0x202 1135 798
  Start-Sleep -Milliseconds 400
}
if ($Mode -eq 'colorpick') {
  $t = (Get-Content (Join-Path $dir 'config.json') -Raw | ConvertFrom-Json).theme
  Write-Output "色: auto=$($t.auto) text=#$('{0:X6}' -f [int]$t.text) veil=#$('{0:X6}' -f [int]$t.veil) 濃さ=$($t.veil_alpha) accent=#$('{0:X6}' -f [int]$t.accent)"
}
if ($Mode -eq 'close') {
  Start-Sleep -Milliseconds 400
  Write-Output "閉じた後に見えているか: $([US]::IsWindowVisible($h))"
}
if (-not $p.HasExited) { Stop-Process $p }
foreach ($v in 'WL_TEST_NOWINS','WL_SHOW_ON_START','WL_SHOW_DELAY','WL_TEST_SEARCH','WL_TEST_POWER','WL_TEST_SETTINGS','WL_TEST_FOLDER','WL_TEST_BRIGHT','WL_TEST_POWER_DRY') { Remove-Item "Env:$v" -ErrorAction SilentlyContinue }
Write-Output "→ $Out"
Get-Content $log
