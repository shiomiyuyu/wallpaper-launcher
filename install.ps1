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
Start-Sleep -Milliseconds 500
Copy-Item $src $bin -Force

# 設定は最初の1回だけ、今までの場所(target\release)から持ってくる。bin\ にもうあれば触らない
$cfg = Join-Path $bin 'config.json'
$old = Join-Path $root 'target\release\config.json'
if (-not (Test-Path $cfg) -and (Test-Path $old)) {
    Copy-Item $old $cfg
    Write-Output "設定を持ってきました: $old → $cfg"
}

$exe = Join-Path $bin 'wallpaper-launcher.exe'
Write-Output "置きました: $exe"
if (-not $NoStart) {
    Start-Process $exe
    Write-Output "起動しました"
}
