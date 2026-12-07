//! 電源: ロック・スリープ・再起動・シャットダウン
//! (再起動とシャットダウンは、設定で確認を求める。確認するかどうかは main.rs と ⚙ の「画面」タブ)

use std::os::windows::process::CommandExt;
use std::process::Command;

use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::LockWorkStation;

/// 黒い画面(コンソール)を出さずに起動する指定
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn shutdown_exe(args: &[&str]) {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let exe = format!(r"{root}\System32\shutdown.exe");
    let _ = Command::new(exe).args(args).creation_flags(CREATE_NO_WINDOW).spawn();
}

/// POWER_ITEMS の番号で実行する
pub fn run(i: usize) {
    // テスト用: 実行せずに書くだけ(テストのクリックで本当に再起動しないように)
    if std::env::var("WL_TEST_POWER_DRY").is_ok() {
        println!("電源(試し・実行しない): {i}");
        return;
    }
    unsafe {
        match i {
            0 => {
                let _ = LockWorkStation();
            }
            1 => {
                let _ = SetSuspendState(false, false, false);
            }
            2 => shutdown_exe(&["/r", "/t", "0"]),
            3 => shutdown_exe(&["/s", "/t", "0"]),
            _ => {}
        }
    }
}
