# パソコンを立ち上げた時に、壁紙ランチャーが自動で起動するようにする
# (タスク スケジューラの「ログオン時」に、タスク名 WallpaperLauncher で bin\wallpaper-launcher.exe を登録する)
#
# スタートアップ フォルダーや Run は、ほかの常駐アプリを順に起動した後に回ってくるので遅い(実測でログオンから約23秒後)。
# タスク スケジューラなら列に並ばず、ログオンと同時に起動する。前の登録(ショートカット・Run)は消して置き換える。
#
# 使い方(Claude アプリの中ではなく、スタートメニューから開いた PowerShell で実行する):
#   登録: powershell -ExecutionPolicy Bypass -File <このファイル>
#   解除: powershell -ExecutionPolicy Bypass -File <このファイル> -Remove
param([switch]$Remove)

$exe = Join-Path $PSScriptRoot 'bin\wallpaper-launcher.exe'
if (-not (Test-Path $exe)) { Write-Output "先に install.ps1 を実行してください($exe がありません)"; return }

$arg = if ($Remove) { 'off' } else { 'on' }
$p = Start-Process $exe -ArgumentList '--autostart', $arg -Wait -PassThru
if ($p.ExitCode -ne 0) { Write-Output "失敗しました(終了コード $($p.ExitCode))"; return }

if ($Remove) {
    Write-Output "自動起動をやめました"
} else {
    schtasks /Query /TN WallpaperLauncher /FO LIST | Select-String 'TaskName|Status|タスク名|状態'
    Write-Output "登録しました。次にパソコンを立ち上げた時から、ログオンと同時に起動します"
}
