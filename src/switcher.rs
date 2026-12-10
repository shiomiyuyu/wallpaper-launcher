//! ウィンドウの切り替え
//!
//! - 開いているウィンドウの一覧(Windows の Alt+Tab に出る物に近い選び方)と、題名・アイコン
//! - DWM の縮小画面(DwmRegisterThumbnail)。DWM がランチャーの窓の上に重ねて描くので、中身が動いたまま映る
//! - Alt+Tab の横取り(低水準キーボードフック)。フックは専用のスレッドで動かし、ランチャーの窓へ知らせるだけにする。
//!   処理が遅いと Windows に黙って外されるため(LowLevelKeyboardProc の説明)。キーの中身は記録も保存もしない。
//! - 選んだウィンドウを前に出す

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::apps::{Icon, icon_from_hicon};

/// フックからランチャーの窓への知らせ: Alt+Tab(wparam 0 = 次へ、1 = 前へ)・Alt を離した・Alt を押したまま Esc
pub const WM_APP_ALTTAB: u32 = WM_APP + 2;
pub const WM_APP_ALTUP: u32 = WM_APP + 3;
pub const WM_APP_ALTESC: u32 = WM_APP + 4;

/// 割り当ての無いキー。Alt だけを押して離したことになって、切り替え先のアプリのメニューが選ばれるのを防ぐ
const MASK_VK: u16 = 0xE8;
/// 自分で送ったキーの印
const MAGIC: usize = 0x574C_4154;

static TARGET: AtomicIsize = AtomicIsize::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static THREAD: AtomicU32 = AtomicU32::new(0);
/// フックを付け直す間隔(ミリ秒)
const REHOOK_MS: u32 = 5000;
/// 付け直した回数(ログ用)
static REHOOKS: AtomicU32 = AtomicU32::new(0);
/// フックが呼ばれた回数(ログ用。キーの中身は数えない)
static CALLS: AtomicU32 = AtomicU32::new(0);

pub struct WinEntry {
    pub hwnd: HWND,
    pub title: String,
    pub icon: Option<Icon>,
    pub iconic: bool,
    pub aspect: f32,
    /// 登録した縮小画面(DWM の番号)
    pub thumb: Option<isize>,
}

fn title_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Alt+Tab に出すべき窓か(見えている・道具窓でない・持ち主がいない・隠されていない・題名がある)
fn is_switchable(hwnd: HWND, me: HWND) -> bool {
    unsafe {
        if hwnd == me || !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if ex & WS_EX_TOOLWINDOW.0 != 0 {
            return false;
        }
        let owner = GetWindowLongPtrW(hwnd, GWLP_HWNDPARENT);
        if owner != 0 && ex & WS_EX_APPWINDOW.0 == 0 {
            return false;
        }
        // 他の仮想デスクトップの窓や、裏で止まっているストアアプリは「隠されている(cloaked)」
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut c_void, 4);
        if cloaked != 0 {
            return false;
        }
        GetWindowTextLengthW(hwnd) > 0
    }
}

struct Collect {
    me: HWND,
    out: Vec<HWND>,
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lp: LPARAM) -> BOOL {
    let c = unsafe { &mut *(lp.0 as *mut Collect) };
    if is_switchable(hwnd, c.me) {
        c.out.push(hwnd);
    }
    TRUE
}

/// 窓のアイコン(大きい物)。応答しない窓で止まらないよう、待つのは少しだけ
fn window_icon(hwnd: HWND) -> Option<Icon> {
    unsafe {
        let mut r = 0usize;
        let mut h = HICON::default();
        for kind in [ICON_BIG, ICON_SMALL2] {
            if SendMessageTimeoutW(hwnd, WM_GETICON, WPARAM(kind as usize), LPARAM(0), SMTO_ABORTIFHUNG | SMTO_BLOCK, 40, Some(&mut r)).0 != 0 && r != 0 {
                h = HICON(r as *mut c_void);
                break;
            }
        }
        if h.is_invalid() {
            let c = GetClassLongPtrW(hwnd, GCLP_HICON);
            if c != 0 {
                h = HICON(c as *mut c_void);
            }
        }
        if h.is_invalid() { None } else { icon_from_hicon(h) }
    }
}

/// Alt+Tab に出る窓と、その持ち主のプロセス番号
pub fn windows_with_pid() -> Vec<(HWND, u32)> {
    let mut c = Collect { me: HWND::default(), out: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut c as *mut Collect as isize));
    }
    c.out
        .into_iter()
        .map(|h| {
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
            (h, pid)
        })
        .collect()
}

/// 窓を開いているアプリの exe(小文字のパス)
pub fn open_exes() -> std::collections::HashSet<String> {
    let pids: std::collections::HashSet<u32> = windows_with_pid().into_iter().map(|(_, p)| p).collect();
    pids.into_iter()
        .filter_map(|pid| unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = [0u16; 1024];
            let mut n = buf.len() as u32;
            let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut n);
            let _ = CloseHandle(h);
            r.ok()?;
            Some(String::from_utf16_lossy(&buf[..n as usize]).to_lowercase())
        })
        .collect()
}

/// 開いているウィンドウを、前にある順に(先頭が一番前)
pub fn list(me: HWND) -> Vec<WinEntry> {
    let mut c = Collect { me, out: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut c as *mut Collect as isize));
    }
    c.out
        .into_iter()
        .map(|hwnd| {
            let iconic = unsafe { IsIconic(hwnd).as_bool() };
            // 縦横比: 最小化中は元の大きさ(元に戻した時の位置)で測る
            let mut rc = RECT::default();
            unsafe {
                if iconic {
                    let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                    if GetWindowPlacement(hwnd, &mut wp).is_ok() {
                        rc = wp.rcNormalPosition;
                    }
                } else if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut rc as *mut RECT as *mut c_void, size_of::<RECT>() as u32).is_err() {
                    let _ = GetWindowRect(hwnd, &mut rc);
                }
            }
            let (w, h) = ((rc.right - rc.left).max(1) as f32, (rc.bottom - rc.top).max(1) as f32);
            WinEntry { hwnd, title: title_of(hwnd), icon: window_icon(hwnd), iconic, aspect: w / h, thumb: None }
        })
        .collect()
}

/// 縮小画面を、ランチャーの窓の上の決めた場所(ピクセル。窓の中の位置)に出す。登録がまだなら登録する。
/// opacity は開く・閉じる動きに合わせる(縮小画面は DWM が描くので、ランチャーの濃さとは別に変える)
pub fn show_thumb(dest_wnd: HWND, e: &mut WinEntry, at: RECT, opacity: u8) {
    unsafe {
        if e.thumb.is_none() {
            match DwmRegisterThumbnail(dest_wnd, e.hwnd) {
                Ok(id) => e.thumb = Some(id),
                Err(_) => return,
            }
        }
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: at,
            opacity,
            fVisible: TRUE,
            fSourceClientAreaOnly: FALSE,
            ..Default::default()
        };
        let _ = DwmUpdateThumbnailProperties(e.thumb.unwrap(), &props);
    }
}

/// 縮小画面を見えなくする(登録は残す)
pub fn hide_thumb(e: &WinEntry) {
    if let Some(id) = e.thumb {
        let props = DWM_THUMBNAIL_PROPERTIES { dwFlags: DWM_TNP_VISIBLE, fVisible: FALSE, ..Default::default() };
        unsafe {
            let _ = DwmUpdateThumbnailProperties(id, &props);
        }
    }
}

/// 縮小画面の濃さだけ変える(開く・閉じる動きの途中)
pub fn set_thumb_opacity(e: &WinEntry, opacity: u8) {
    if let Some(id) = e.thumb {
        let props = DWM_THUMBNAIL_PROPERTIES { dwFlags: DWM_TNP_OPACITY, opacity, ..Default::default() };
        unsafe {
            let _ = DwmUpdateThumbnailProperties(id, &props);
        }
    }
}

pub fn release(list: &mut [WinEntry]) {
    for e in list {
        if let Some(id) = e.thumb.take() {
            unsafe {
                let _ = DwmUnregisterThumbnail(id);
            }
        }
    }
}

/// 窓に「閉じて」と頼む(タイトルバーの × と同じ SC_CLOSE)。頼めたかを返す。
/// 管理者の権限で動く窓には、権限の低いこのランチャーからは送れない(UIPI)ので false になる
pub fn close_window(target: HWND) -> bool {
    unsafe { IsWindow(target).as_bool() && PostMessageW(target, WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0)).is_ok() }
}

/// 選んだ窓を前に出す。最小化中なら元に戻す。前に出せたかを返す
pub fn switch_to(target: HWND) -> bool {
    unsafe {
        if !IsWindow(target).as_bool() {
            return false;
        }
        if IsIconic(target).as_bool() {
            let _ = ShowWindow(target, SW_RESTORE);
        }
        let _ = SetForegroundWindow(target);
        if GetForegroundWindow() != target {
            // 断られた・まだ変わっていない時: 前面のスレッドに一時的につないでもう一度
            let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
            let me = GetCurrentThreadId();
            let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, TRUE).as_bool();
            let _ = BringWindowToTop(target);
            let _ = SetForegroundWindow(target);
            if attached {
                let _ = AttachThreadInput(me, fg_thread, FALSE);
            }
        }
        GetForegroundWindow() == target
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

fn post(msg: u32, wp: usize) {
    let hwnd = HWND(TARGET.load(Ordering::Relaxed) as *mut c_void);
    unsafe {
        let _ = PostMessageW(hwnd, msg, WPARAM(wp), LPARAM(0));
    }
}

/// 低水準キーボードフック。Alt+Tab・Alt を離した・Alt+Esc だけを見て、ランチャーの窓へ知らせる
unsafe extern "system" fn kbd_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        CALLS.fetch_add(1, Ordering::Relaxed);
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        if k.dwExtraInfo != MAGIC {
            let up = k.flags.0 & LLKHF_UP.0 != 0;
            let alt = k.flags.0 & LLKHF_ALTDOWN.0 != 0;
            let vk = k.vkCode as u16;
            if vk == VK_TAB.0 && alt {
                // Windows 標準の切り替え画面がもう出ている時(管理者の窓が前面で最初の Tab を見られなかった時)は、
                // 横取りせずに標準の画面に任せる(ランチャーと標準の画面が取り合って開いては閉じるのを防ぐ)
                if !ACTIVE.load(Ordering::Relaxed) && shell_switcher_in_front() {
                    return unsafe { CallNextHookEx(HHOOK::default(), code, wp, lp) };
                }
                if !up {
                    let shift = unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } < 0;
                    if !ACTIVE.swap(true, Ordering::Relaxed) {
                        send_mask_key();
                    }
                    post(WM_APP_ALTTAB, shift as usize);
                }
                return LRESULT(1); // Windows 標準の切り替え画面は出さない
            }
            if ACTIVE.load(Ordering::Relaxed) {
                if matches!(vk, v if v == VK_LMENU.0 || v == VK_RMENU.0 || v == VK_MENU.0) && up {
                    ACTIVE.store(false, Ordering::Relaxed);
                    post(WM_APP_ALTUP, 0);
                    // Alt を離したこと自体は通す(押しっぱなし扱いにならないように)
                } else if vk == VK_ESCAPE.0 {
                    if !up {
                        ACTIVE.store(false, Ordering::Relaxed);
                        post(WM_APP_ALTESC, 0);
                    }
                    return LRESULT(1);
                }
            }
        }
    }
    unsafe { CallNextHookEx(HHOOK::default(), code, wp, lp) }
}

/// 前面が Windows 標準の切り替え画面か
fn shell_switcher_in_front() -> bool {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(GetForegroundWindow(), &mut buf) };
    let c = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
    matches!(c.as_str(), "XamlExplorerHostIslandWindow" | "ForegroundStaging" | "MultitaskingViewFrame" | "TaskSwitcherWnd")
}

// ---- 管理者で動く見張り役(src/bin/wallpaper-launcher-keys.rs)とのやりとり ----
// 見張り役が動いている間は、ランチャー自身のフックは外し、見張り役からの知らせ(上の WM_APP_ALT*)を受ける。

/// 見張り役から: 動き始めた(ランチャーは自分のフックを外す)
pub const WM_APP_KEYS_HELLO: u32 = WM_APP + 5;
/// 見張り役から: 終わった(ランチャーは自分のフックに戻す)
pub const WM_APP_KEYS_BYE: u32 = WM_APP + 6;
const WM_APP_KEYS_ENABLE: u32 = WM_APP + 20;
const WM_APP_KEYS_RESET: u32 = WM_APP + 21;
pub const KEYS_EXE: &str = "wallpaper-launcher-keys.exe";

/// 動いている見張り役の窓(画面に出ない、メッセージ用の窓)
pub fn helper() -> Option<HWND> {
    unsafe { FindWindowExW(HWND_MESSAGE, None, windows::core::w!("WallpaperLauncherKeys"), None).ok() }
}

/// 見張り役に、横取りする・しないを伝える
pub fn helper_enable(on: bool) {
    if let Some(h) = helper() {
        unsafe {
            let _ = PostMessageW(h, WM_APP_KEYS_ENABLE, WPARAM(on as usize), LPARAM(0));
        }
    }
}

/// Alt+Tab の横取りを始める(専用のスレッドでフックを付ける)。もう動いていれば何もしない
pub fn start_hook(target: HWND) {
    TARGET.store(target.0 as isize, Ordering::Relaxed);
    if THREAD.load(Ordering::Relaxed) != 0 {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || unsafe {
        let me = GetCurrentThreadId();
        // ゲームの読み込みなどで PC が重い時もフックの返事が遅れないよう、このスレッドだけ優先度を上げる
        // (フックはほぼ一瞬で返すので、ほかの処理の邪魔にはならない)
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        let instance = HINSTANCE(GetModuleHandleW(None).unwrap_or_default().0);
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kbd_proc), instance, 0);
        let ok = hook.is_ok();
        if ok {
            THREAD.store(me, Ordering::Relaxed);
        }
        let _ = tx.send(ok);
        let Ok(mut hook) = hook else { return };
        // フックは、返事が遅れると Windows が知らせなしに外してしまう(外れたかを知る方法も無い)。
        // そこで REHOOK_MS ごとに付け直す。Alt+Tab の途中は付け直さない
        let timer = SetTimer(None, 0, REHOOK_MS, None);
        // フックはこのスレッドのメッセージの受け取りの中で呼ばれる。WM_QUIT で終わる
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_TIMER && !ACTIVE.load(Ordering::Relaxed) {
                if let Ok(h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kbd_proc), instance, 0) {
                    let _ = UnhookWindowsHookEx(hook);
                    hook = h;
                    REHOOKS.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        let _ = KillTimer(None, timer);
        let _ = UnhookWindowsHookEx(hook);
        ACTIVE.store(false, Ordering::Relaxed);
    });
    let _ = rx.recv_timeout(std::time::Duration::from_secs(2));
}

/// Alt+Tab の横取りをやめる
pub fn stop_hook() {
    let t = THREAD.swap(0, Ordering::Relaxed);
    if t != 0 {
        unsafe {
            let _ = PostThreadMessageW(t, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn hook_running() -> bool {
    THREAD.load(Ordering::Relaxed) != 0
}

/// Alt を押したままか(知らせを取りこぼした時のための見張りに使う)
pub fn alt_down() -> bool {
    unsafe { GetAsyncKeyState(VK_MENU.0 as i32) < 0 }
}

/// Alt+Tab の途中を終わりにする(Alt を離したのに知らせが来なかった時など)
pub fn reset_active() {
    ACTIVE.store(false, Ordering::Relaxed);
    if let Some(h) = helper() {
        unsafe {
            let _ = PostMessageW(h, WM_APP_KEYS_RESET, WPARAM(0), LPARAM(0));
        }
    }
}

/// 見張りの様子(フックが呼ばれた回数, 付け直した回数)。不具合を調べるログ用
pub fn hook_stats() -> (u32, u32) {
    (CALLS.load(Ordering::Relaxed), REHOOKS.load(Ordering::Relaxed))
}
