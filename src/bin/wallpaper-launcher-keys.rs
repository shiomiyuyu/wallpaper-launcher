//! 壁紙ランチャーの「キーの見張り役」(管理者の権限で動かす小さな別プログラム)
//!
//! なぜ別にするか: 管理者で動いているゲームなどが前面にある時、ふつうの権限のランチャーには
//! キー入力が届かない(Windows の UIPI という仕組み)。そこで Alt+Tab を見る部分だけをここに分け、
//! 管理者で動かす。ランチャー本体はふつうの権限のまま。
//!
//! することは次だけ:
//! - Alt を押している間の Tab・Alt を離した・Esc を見て、ランチャーの窓へ知らせる(キーの中身は記録しない)
//! - ランチャーが動いていない時・ランチャーの設定でオフの時は、何もせずに Windows に任せる
//!
//! 使い方:
//!   wallpaper-launcher-keys.exe                  … 見張りを始める(ふつうはタスク スケジューラから起動)
//!   wallpaper-launcher-keys.exe --register on    … ログオン時に管理者で起動するタスクを登録して、今すぐ起動
//!   wallpaper-launcher-keys.exe --register off   … 動いている見張り役を止めて、タスクを消す
//!   (--register は管理者の権限で実行すること。ランチャーの ⚙ から押すと Windows の確認が出る)

#![windows_subsystem = "windows"]

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

// ランチャー本体(src/main.rs・src/switcher.rs)と同じ値にすること
const LAUNCHER_CLASS: PCWSTR = w!("WallpaperLauncher");
const KEYS_CLASS: PCWSTR = w!("WallpaperLauncherKeys");
const WM_APP_ALTTAB: u32 = WM_APP + 2;
const WM_APP_ALTUP: u32 = WM_APP + 3;
const WM_APP_ALTESC: u32 = WM_APP + 4;
const WM_APP_KEYS_HELLO: u32 = WM_APP + 5;
const WM_APP_KEYS_BYE: u32 = WM_APP + 6;
/// ランチャーから: 横取りする(wParam 1)・しない(0)
const WM_APP_KEYS_ENABLE: u32 = WM_APP + 20;
/// ランチャーから: Alt+Tab の途中を終わりにする
const WM_APP_KEYS_RESET: u32 = WM_APP + 21;
/// ランチャーから: 見張り役を終わる
const WM_APP_KEYS_QUIT: u32 = WM_APP + 22;

const TASK_NAME: &str = "WallpaperLauncherKeys";
/// 自分の送るキーの印(ランチャー本体と同じ)。自分で送った分は見ない
const MAGIC: usize = 0x574C_4154;
/// Alt を押したまま Tab の後に送る、どこにも割り当てのないキー(Alt を離した時にメニューが開かないように)
const MASK_VK: u16 = 0xE8;
/// フックを付け直す間隔(ミリ秒)。Windows は返事の遅れたフックを知らせずに外すため
const REHOOK_MS: u32 = 5000;
/// Alt を離したかを見る間隔(ミリ秒。Alt+Tab の途中だけ意味がある)
const ALT_WATCH_MS: u32 = 50;

static ENABLED: AtomicBool = AtomicBool::new(true);
static ACTIVE: AtomicBool = AtomicBool::new(false);

fn launcher() -> Option<HWND> {
    unsafe { FindWindowW(LAUNCHER_CLASS, None).ok() }
}

fn post(hwnd: HWND, msg: u32, wp: usize) {
    unsafe {
        let _ = PostMessageW(hwnd, msg, WPARAM(wp), LPARAM(0));
    }
}

fn send_mask_key() {
    let mk = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(MASK_VK), wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: MAGIC } },
    };
    unsafe {
        SendInput(&[mk(KEYBD_EVENT_FLAGS(0)), mk(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32);
    }
}

/// 低水準キーボードフック。ランチャー本体の switcher.rs の kbd_proc と同じ動き
unsafe extern "system" fn kbd_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && ENABLED.load(Ordering::Relaxed) {
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        if k.dwExtraInfo != MAGIC {
            let up = k.flags.0 & LLKHF_UP.0 != 0;
            let alt = k.flags.0 & LLKHF_ALTDOWN.0 != 0;
            let vk = k.vkCode as u16;
            if vk == VK_TAB.0 && alt {
                // ランチャーが動いていなければ、Windows の切り替え画面に任せる
                if let Some(l) = launcher() {
                    if !up {
                        let shift = unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } < 0;
                        if !ACTIVE.swap(true, Ordering::Relaxed) {
                            send_mask_key();
                            // ランチャーが自分の窓を前に出せるように許す
                            unsafe {
                                let _ = AllowSetForegroundWindow(ASFW_ANY);
                            }
                        }
                        post(l, WM_APP_ALTTAB, shift as usize);
                    }
                    return LRESULT(1);
                }
            }
            if ACTIVE.load(Ordering::Relaxed) {
                if matches!(vk, v if v == VK_LMENU.0 || v == VK_RMENU.0 || v == VK_MENU.0) && up {
                    ACTIVE.store(false, Ordering::Relaxed);
                    if let Some(l) = launcher() {
                        post(l, WM_APP_ALTUP, 0);
                    }
                } else if vk == VK_ESCAPE.0 {
                    if !up {
                        ACTIVE.store(false, Ordering::Relaxed);
                        if let Some(l) = launcher() {
                            post(l, WM_APP_ALTESC, 0);
                        }
                    }
                    return LRESULT(1);
                }
            }
        }
    }
    unsafe { CallNextHookEx(HHOOK::default(), code, wp, lp) }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_APP_KEYS_ENABLE => {
            ENABLED.store(wp.0 != 0, Ordering::Relaxed);
            ACTIVE.store(false, Ordering::Relaxed);
            LRESULT(0)
        }
        WM_APP_KEYS_RESET => {
            ACTIVE.store(false, Ordering::Relaxed);
            LRESULT(0)
        }
        WM_APP_KEYS_QUIT => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn run() -> i32 {
    unsafe {
        // 二重に動かさない(もう見張り役の窓があれば終わる)
        if FindWindowExW(HWND_MESSAGE, None, KEYS_CLASS, None).is_ok() {
            return 0;
        }
        let instance = HINSTANCE(GetModuleHandleW(None).unwrap_or_default().0);
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: KEYS_CLASS, ..Default::default() };
        RegisterClassW(&wc);
        // 画面に出ない、メッセージを受けるだけの窓
        let Ok(hwnd) = CreateWindowExW(Default::default(), KEYS_CLASS, w!(""), Default::default(), 0, 0, 0, 0, HWND_MESSAGE, None, instance, None)
        else {
            return 1;
        };
        // 管理者のプロセスには、ふつうの権限のプロセスからのメッセージは既定で届かない。ランチャーからの3つだけ通す
        for m in [WM_APP_KEYS_ENABLE, WM_APP_KEYS_RESET, WM_APP_KEYS_QUIT] {
            let _ = ChangeWindowMessageFilterEx(hwnd, m, MSGFLT_ALLOW, None);
        }
        // PC が重い時もフックの返事が遅れないよう、優先度を上げる(フックはほぼ一瞬で返す)
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        let Ok(mut hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kbd_proc), instance, 0) else {
            return 1;
        };
        // ランチャーに「見張り役が動き始めた」と知らせる(ランチャーは自分のフックを外し、オン・オフを送ってくる)
        if let Some(l) = launcher() {
            post(l, WM_APP_KEYS_HELLO, hwnd.0 as usize);
        }
        let timer = SetTimer(None, 0, REHOOK_MS, None);
        // Alt を離した知らせを取りこぼした時の見張り。ふつうの権限のランチャーからは、管理者のゲームが前面の間
        // Alt の状態が読めない(押していても「離した」と読める)ので、ここで見る
        let alt_watch = SetTimer(None, 0, ALT_WATCH_MS, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.hwnd.is_invalid() && msg.message == WM_TIMER && msg.wParam.0 == alt_watch {
                if ACTIVE.load(Ordering::Relaxed) && GetAsyncKeyState(VK_MENU.0 as i32) >= 0 {
                    ACTIVE.store(false, Ordering::Relaxed);
                    if let Some(l) = launcher() {
                        post(l, WM_APP_ALTUP, 0);
                    }
                }
                continue;
            }
            if msg.hwnd.is_invalid() && msg.message == WM_TIMER {
                if !ACTIVE.load(Ordering::Relaxed) {
                    if let Ok(h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kbd_proc), instance, 0) {
                        let _ = UnhookWindowsHookEx(hook);
                        hook = h;
                    }
                }
                continue;
            }
            DispatchMessageW(&msg);
        }
        let _ = KillTimer(None, timer);
        let _ = KillTimer(None, alt_watch);
        let _ = UnhookWindowsHookEx(hook);
        let _ = DestroyWindow(hwnd);
        if let Some(l) = launcher() {
            post(l, WM_APP_KEYS_BYE, 0);
        }
        0
    }
}

// ---- タスクの登録 ----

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

fn xml_escape(t: &str) -> String {
    t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// ログオン時に、管理者の権限(HighestAvailable)で起動するタスク。
/// 管理者の権限で起動しても、タスクからなら毎回の確認は出ない(登録する時に1回だけ出る)
fn task_xml(exe: &std::path::Path) -> String {
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
    let dir = exe.parent().map(|d| d.display().to_string()).unwrap_or_default();
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>壁紙ランチャーのキーの見張り役(管理者で動くゲームの中でも Alt+Tab でランチャーを開くため)</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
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

fn register(on: bool) -> bool {
    // 動いている見張り役は、どちらの場合も一度止める(登録し直した exe で起動し直すため)
    unsafe {
        if let Ok(h) = FindWindowExW(HWND_MESSAGE, None, KEYS_CLASS, None) {
            let _ = PostMessageW(h, WM_APP_KEYS_QUIT, WPARAM(0), LPARAM(0));
            for _ in 0..20 {
                std::thread::sleep(std::time::Duration::from_millis(50));
                if FindWindowExW(HWND_MESSAGE, None, KEYS_CLASS, None).is_err() {
                    break;
                }
            }
        }
    }
    if !on {
        return !schtasks(&["/Query", "/TN", TASK_NAME]) || schtasks(&["/Delete", "/TN", TASK_NAME, "/F"]);
    }
    let exe = std::env::current_exe().unwrap_or_default();
    // schtasks の /XML は UTF-16(BOM つき)のファイルを読む
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(task_xml(&exe).encode_utf16().flat_map(|u| u.to_le_bytes()));
    let tmp = std::env::temp_dir().join(format!("wallpaper-launcher-keys-task-{}.xml", std::process::id()));
    if std::fs::write(&tmp, bytes).is_err() {
        return false;
    }
    let ok = schtasks(&["/Create", "/TN", TASK_NAME, "/XML", &tmp.display().to_string(), "/F"]);
    let _ = std::fs::remove_file(&tmp);
    ok && schtasks(&["/Run", "/TN", TASK_NAME])
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let code = match (args.get(1).map(String::as_str), args.get(2).map(String::as_str)) {
        (Some("--register"), Some(v)) => {
            if register(v == "on") {
                0
            } else {
                1
            }
        }
        _ => run(),
    };
    std::process::exit(code);
}
