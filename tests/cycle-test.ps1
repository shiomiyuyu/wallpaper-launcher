# 速さとメモリの計測: 表示と非表示を N 回くり返し、各回の時間と、隠した後のメモリを出す。
# 使い方: pwsh -File tests\cycle-test.ps1 [-N 5]
param([int]$N = 5)
$exe = Join-Path $PSScriptRoot '..\target\release\wallpaper-launcher.exe'
$env:WL_TEST_CYCLE = "$N"
$log = "$env:TEMP\wl-cycle.log"
$p = Start-Process $exe -PassThru -WindowStyle Hidden -RedirectStandardOutput $log
# 終わるまで待つ(1回 0.6 秒 + 余裕)
$deadline = (Get-Date).AddSeconds($N * 1 + 10)
while ((Get-Date) -lt $deadline -and -not (Select-String -Path $log -Pattern '計測の繰り返しが終わった' -Quiet -ErrorAction SilentlyContinue)) { Start-Sleep -Milliseconds 200 }
# 描画部品は隠してから数秒後に解放されるので、それを待つ
Start-Sleep -Seconds 6
$p.Refresh()
Write-Output ("隠した後: 作業セット {0:N1} MB / プライベート {1:N1} MB" -f ($p.WorkingSet64/1MB), ($p.PrivateMemorySize64/1MB))
Stop-Process $p
Get-Content $log
