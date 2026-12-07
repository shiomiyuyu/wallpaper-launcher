# 誤作動テスト: 自分で作ったテスト用ウィンドウの上でダブルクリックを送り、ランチャーが反応しないことを確かめる。
# デスクトップ(壁紙)の上ではクリックしない(アイコンを誤って開かないため)。
# 使い方: pwsh -File tests\misfire-test.ps1   (ランチャーを先に起動しておく)
Add-Type -AssemblyName System.Windows.Forms
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Mouse {
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, IntPtr e);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    public static void Click() { mouse_event(2, 0, 0, 0, IntPtr.Zero); mouse_event(4, 0, 0, 0, IntPtr.Zero); }
}
'@

function Wait-Ms($ms) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $ms) { [Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 5 }
}

function Test-DoubleClick($form, $label) {
    $form.Show(); $form.Activate() | Out-Null
    [Mouse]::SetForegroundWindow($form.Handle) | Out-Null
    Wait-Ms 400
    $cx = $form.Left + [int]($form.Width / 2); $cy = $form.Top + [int]($form.Height / 2)
    [Mouse]::SetCursorPos($cx, $cy) | Out-Null
    Wait-Ms 100
    [Mouse]::Click(); Wait-Ms 80; [Mouse]::Click()
    Wait-Ms 600
    Write-Output "送った: $label でダブルクリック ($cx, $cy)"
    $form.Close()
    Wait-Ms 300
}

$orig = [Windows.Forms.Cursor]::Position

# 1. 普通のウィンドウ
$f1 = New-Object Windows.Forms.Form
$f1.Text = '誤作動テスト(普通の窓)'; $f1.StartPosition = 'Manual'; $f1.Left = 200; $f1.Top = 200; $f1.Width = 500; $f1.Height = 300
Test-DoubleClick $f1 '普通の窓'

# 2. 全画面の窓(ゲームの代わり)
$f2 = New-Object Windows.Forms.Form
$f2.Text = '誤作動テスト(全画面)'; $f2.FormBorderStyle = 'None'; $f2.WindowState = 'Maximized'; $f2.TopMost = $true; $f2.BackColor = 'Black'
Test-DoubleClick $f2 '全画面の窓'

[Mouse]::SetCursorPos($orig.X, $orig.Y) | Out-Null
