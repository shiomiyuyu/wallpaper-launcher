# ビルド用スクリプト
# GNU 版 Rust に同梱の dlltool を見つけられるよう、PATH に足してから cargo build する。
# 使い方: pwsh -File build.ps1   (デバッグ版は -Debug を付ける)
param([switch]$Debug)

$env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' + [Environment]::GetEnvironmentVariable('Path', 'User')
$selfContained = Join-Path $env:USERPROFILE '.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained'
$env:Path = "$selfContained;$env:Path"

Set-Location $PSScriptRoot

# exe の中にこの PC のフォルダー名(ユーザー名など)が残らないよう、エラー表示用のパスを置き換える
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
$env:RUSTFLAGS = "--remap-path-prefix=$cargoHome=cargo --remap-path-prefix=$rustupHome=rustup --remap-path-prefix=$PSScriptRoot=wallpaper-launcher --remap-path-prefix=$env:USERPROFILE=home"

if ($Debug) { cargo build } else { cargo build --release }
exit $LASTEXITCODE
