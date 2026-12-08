# 配布用の zip を作る(公開はしない。作るだけ)
# 使い方: pwsh -File package.ps1
# 出来る物: dist\wallpaper-launcher-<版>.zip(exe 2つ・README.txt・THIRD_PARTY_LICENSES.txt・LICENSE.txt)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

# 1. ビルド
pwsh -NoProfile -File build.ps1
if ($LASTEXITCODE -ne 0) { throw 'ビルドに失敗しました' }

# 2. 版の番号(Cargo.toml の version)
$ver = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value

# 3. 中身を集める(config.json は入れない。最初の起動で作られる)
$name = "wallpaper-launcher-$ver"
$stage = Join-Path 'dist' $name
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory $stage | Out-Null
Copy-Item 'target\release\wallpaper-launcher.exe', 'target\release\wallpaper-launcher-keys.exe' $stage
Copy-Item 'dist-files\README.txt', 'dist-files\THIRD_PARTY_LICENSES.txt', 'LICENSE.txt' $stage

# 4. zip にする
$zip = Join-Path 'dist' "$name.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path $stage -DestinationPath $zip
Write-Output "作りました: $zip"
Get-ChildItem $stage | Select-Object Name, Length | Format-Table -AutoSize | Out-String
