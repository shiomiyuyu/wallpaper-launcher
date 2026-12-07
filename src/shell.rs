//! デスクトップのアイコンとタスクバーの隠し方
//!
//! どちらも Windows 標準の切り替えを使う(設定は Windows 側に残るので、ランチャーを止めてもそのまま)。
//! - アイコン: デスクトップの右クリック → 表示 →「デスクトップ アイコンの表示」と同じ命令(0x7402)を送る
//! - タスクバー: 「タスクバーを自動的に隠す」(SHAppBarMessage の ABM_SETSTATE)
//! - 自動起動: タスク スケジューラの「ログオン時」に登録する(タスク名 WallpaperLauncher)。
//!   Run やスタートアップ フォルダーは、Windows がほかの常駐アプリを順に起動した後(実測でログオンから約23秒後)に
//!   回ってくるため遅い。タスク スケジューラはその列に並ばず、ログオンと同時に起動できる。
//!   古い登録方法(Run の値・スタートアップ フォルダーの「壁紙ランチャー.lnk」)も、あれば登録済みとみなし、
//!   切り替えた時に消す(二重に登録しないため)

use std::path::PathBuf;

use windows::Win32::Foundation::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// 「デスクトップ アイコンの表示」の切り替えの命令番号(エクスプローラーの右クリックメニューと同じ)
const TOGGLE_ICONS: usize = 0x7402;

/// アイコンを並べている窓(SHELLDLL_DefView)。Progman の下か、壁紙用の WorkerW の下にある
fn defview() -> Option<HWND> {
    unsafe {
        if let Ok(progman) = FindWindowW(w!("Progman"), None) {
            if let Ok(v) = FindWindowExW(progman, HWND::default(), w!("SHELLDLL_DefView"), None) {
                if !v.is_invalid() {
                    return Some(v);
                }
            }
        }
        let mut w = HWND::default();
        loop {
            w = FindWindowExW(HWND::default(), w, w!("WorkerW"), None).ok()?;
            if w.is_invalid() {
                return None;
            }
            if let Ok(v) = FindWindowExW(w, HWND::default(), w!("SHELLDLL_DefView"), None) {
                if !v.is_invalid() {
                    return Some(v);
                }
            }
        }
    }
}

/// デスクトップのアイコンが見えているか(分からなければ None)
pub fn icons_visible() -> Option<bool> {
    let v = defview()?;
    unsafe {
        let list = FindWindowExW(v, HWND::default(), w!("SysListView32"), None).ok()?;
        Some(IsWindowVisible(list).as_bool())
    }
}

/// デスクトップのアイコンを見せる・隠す
pub fn set_icons_visible(visible: bool) {
    if icons_visible() == Some(!visible) {
        if let Some(v) = defview() {
            unsafe {
                let _ = SendMessageW(v, WM_COMMAND, WPARAM(TOGGLE_ICONS), LPARAM(0));
            }
        }
    }
}

fn appbar() -> APPBARDATA {
    APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() }
}

/// タスクバーが「自動的に隠す」になっているか
pub fn taskbar_autohide() -> bool {
    let mut d = appbar();
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut d) as u32 & ABS_AUTOHIDE != 0 }
}

/// タスクバーの「自動的に隠す」を切り替える
pub fn set_taskbar_autohide(on: bool) {
    let mut d = appbar();
    unsafe {
        d.hWnd = FindWindowW(w!("Shell_TrayWnd"), None).unwrap_or_default();
        d.lParam = LPARAM((if on { ABS_AUTOHIDE } else { 0 } | ABS_ALWAYSONTOP) as isize);
        SHAppBarMessage(ABM_SETSTATE, &mut d);
    }
}

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_NAME: PCWSTR = w!("WallpaperLauncher");

/// 古い登録方法(register-startup.ps1)のショートカット
fn startup_link() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\Startup\壁紙ランチャー.lnk"))
}

/// タスク スケジューラに登録するタスクの名前
const TASK_NAME: &str = "WallpaperLauncher";

/// schtasks.exe を窓を出さずに動かし、成功したか返す
fn schtasks(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("schtasks.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// XML に入れる文字の置き換え
fn xml_escape(t: &str) -> String {
    t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// ログオン時に起動するタスクの中身。
/// 実行時間の上限なし(既定の 72 時間だと、つけっぱなしの PC で止められるため)、優先度は普通(既定の 7 は低め)、
/// 電池でも止めない、2つ目は起動しない。
fn task_xml(exe: &std::path::Path) -> String {
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
    let dir = exe.parent().map(|d| d.display().to_string()).unwrap_or_default();
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>壁紙をダブルクリックで開くランチャー(ログオン時に起動)</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{cmd}</Command><WorkingDirectory>{dir}</WorkingDirectory></Exec></Actions>
</Task>
"#,
        user = xml_escape(&user),
        cmd = xml_escape(&exe.display().to_string()),
        dir = xml_escape(&dir),
    )
}

fn task_exists() -> bool {
    schtasks(&["/Query", "/TN", TASK_NAME])
}

/// パソコンを立ち上げた時に起動するよう登録されているか
pub fn autostart_enabled() -> bool {
    let in_run = unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, RRF_RT_REG_SZ, None, None, None).is_ok() };
    task_exists() || in_run || startup_link().is_some_and(|p| p.exists())
}

/// 自動起動を登録する・やめる。登録できたか(やめる時は消せたか)を返す
pub fn set_autostart(on: bool) -> bool {
    // 古い登録は、どちらの場合も消す(タスクと二重に起動しないため)
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME);
    }
    if let Some(p) = startup_link() {
        let _ = std::fs::remove_file(p);
    }
    if !on {
        if task_exists() {
            return schtasks(&["/Delete", "/TN", TASK_NAME, "/F"]);
        }
        return true;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    // schtasks の /XML は UTF-16(BOM つき)のファイルを読む
    let xml = task_xml(&exe);
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(|u| u.to_le_bytes()));
    let tmp = std::env::temp_dir().join(format!("wallpaper-launcher-task-{}.xml", std::process::id()));
    if std::fs::write(&tmp, bytes).is_err() {
        return false;
    }
    let ok = schtasks(&["/Create", "/TN", TASK_NAME, "/XML", &tmp.display().to_string(), "/F"]);
    let _ = std::fs::remove_file(&tmp);
    ok
}
