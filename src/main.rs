//! 壁紙ランチャー
//!
//! デスクトップ(壁紙)をダブルクリックした時だけ、画面全体にランチャーを出す。
//! 窓は透明で、壁紙(動く壁紙も)はそのまま透けて見える。その上に薄い黒と文字・アイコンだけを重ねる。
//!
//! 誤作動を防ぐ仕組み:
//! - 一番前のウィンドウがデスクトップの時だけマウスを見る(ゲーム中などは見ない)
//! - カーソルの下がデスクトップの時だけ数える
//! - 画面全体のマウスを横取りするフック(WH_MOUSE_LL)は使わない。
//!   「前面のウィンドウが変わった」という通知(SetWinEventHook)だけを受け取る。
//!
//! 時間のかかる仕事(アプリ一覧・アイコンの読み込み)は裏の作業用スレッドで行い、
//! 終わったら窓にメッセージ(WM_APP_RESULT)で知らせて描き直す。

// コンソール(黒い画面)を出さない。ログを見たい時は、出力をファイルへ向けて起動する
// (例: Start-Process ... -RedirectStandardOutput log.txt)
#![windows_subsystem = "windows"]

mod apps;
mod config;
mod memory;
mod power;
mod shell;
mod stats;
mod switcher;
mod ui;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use apps::{App, Icon};
use config::{Bundle, Config, Web, is_folder};
use ui::{Block, Field, FolderView, Hit, MemView, Row, SettingsView, Tile, View, WebTile, WinTile};

/// マウスの状態を見る間隔(ミリ秒)。デスクトップが前面の時だけ動く。
const POLL_MS: u32 = 10;
const TIMER_POLL: usize = 1;
/// 時計と PC の状態を描き直す間隔(表示中だけ)
const TIMER_CLOCK: usize = 2;
/// アプリの長押しを待つタイマー
const TIMER_LONG: usize = 3;
/// 長押しとみなす時間(ミリ秒)
const LONG_MS: u32 = 400;
/// つかんだアプリを他のアプリに重ねたまま、これだけ待つとフォルダーを作る印が出る(ミリ秒)
const TIMER_MERGE: usize = 4;
const MERGE_MS: u32 = 450;
/// 並べ替えは、行き先の上でこれだけ止まってから動かす(ミリ秒)。
/// すぐ動かすと、別のアプリへ重ねに行く途中で相手がよけてしまい、フォルダーが作れないため
const TIMER_REORDER: usize = 5;
/// 開く時の動き(ふわっと浮き上がりながら現れる)。長さと、下からずらし始める量(DIP)
const TIMER_MOTION: usize = 6;
/// 見回り: 前面がデスクトップなのに見ていない時に気づく(0.25秒おき、前面を1回調べるだけ)。
/// パソコンを立ち上げた直後は、エクスプローラーより先に起動するので、
/// デスクトップが前面になっても「前面が変わった」通知が来ないことがある(推測)ため
const TIMER_WATCH: usize = 7;
const WATCH_MS: u32 = 250;
/// Alt+Tab: すぐ離した時はランチャーを出さずに直前の窓へ切り替える(Windows 標準と同じ)。
/// 押したままこれだけたったら出す(ミリ秒)
const TIMER_ALTSHOW: usize = 8;
const ALTSHOW_MS: u32 = 120;
/// Alt+Tab の途中、Alt を離した知らせを取りこぼしていないか見張る(ミリ秒)
const TIMER_ALTWATCH: usize = 9;
const ALTWATCH_MS: u32 = 50;
/// 閉じるように頼んだ窓が、閉じたかを見に行く間隔(ミリ秒)と回数
const TIMER_WINCLOSE: usize = 10;
const WINCLOSE_MS: u32 = 400;
const WINCLOSE_TRIES: u32 = 4;
const MOTION_MS: f32 = 220.0;
const MOTION_RISE: f32 = 28.0;
/// 閉じる動きの長さ(開くより少し短く)と、沈む量(DIP)
const CLOSE_MS: f32 = 160.0;
const CLOSE_SINK: f32 = 16.0;
const REORDER_MS: u32 = 250;
/// 押したまま、これ以上(DIP)動かしたら長押しを待たずにつかむ
const DRAG_START: f32 = 8.0;
/// 作業用スレッドから「結果が届いた」と知らせるメッセージ
const WM_APP_RESULT: u32 = WM_APP + 1;
/// 検索の結果として並べるアプリの数の上限
const MAX_RESULTS: usize = 16;

/// 作業用スレッドへの頼みごと
enum Req {
    Enumerate,
    Icon(String, u32),
    /// まとめて開く(アプリの id, Web の URL)
    Open(Vec<String>, Vec<String>),
}

/// 作業用スレッドからの結果
enum Resp {
    Apps(Vec<App>),
    Icon(String, u32, Option<Icon>),
}

/// 知らせのメッセージを送ったかどうか(届く前に何度も送らないため)
static WAKE: AtomicBool = AtomicBool::new(false);

/// これより明るい壁紙なら、色の自動で黒い文字にする(0〜1)
const BRIGHT_LUMA: f32 = 0.55;

struct SetState {
    tab: usize,
    scroll: f32,
    /// 色タブ: 何の色を変えているか(0 文字 / 1 幕 / 2 強調)と、色選びの位置(色相, 鮮やかさ, 明るさ)
    target: usize,
    hsv: (f32, f32, f32),
    /// セット タブ: 中身を変えているセットと、開いた時に入っていた物(一覧の先頭に出す)
    bundle: Option<usize>,
    chosen: Vec<String>,
}

/// メモリの内訳の箱の状態
struct MemState {
    totals: memory::Totals,
    rows: Vec<memory::Proc>,
    /// 「閉じる」を1回押したアプリ(もう一度押すと閉じる)
    armed: Option<String>,
}

impl MemState {
    fn read(armed: Option<String>) -> MemState {
        MemState { totals: memory::Totals::read(), rows: memory::top(6), armed }
    }
}

/// 配置の編集中の状態
#[derive(Default)]
struct EditState {
    /// つかんでいる塊、つかんだ所と塊の(真ん中, 上端)のずれ、つかむ前の置き場所(Esc で戻す)
    drag: Option<(Block, f32, f32, Option<(f32, f32)>)>,
    /// 真ん中の線に吸い付いている
    snap: bool,
}

/// 真ん中の線に吸い付く近さ(DIP)
const SNAP_DIP: f32 = 16.0;

impl SetState {
    fn new(tab: usize) -> SetState {
        SetState { tab, scroll: 0.0, target: 0, hsv: (0.0, 0.0, 1.0), bundle: None, chosen: Vec::new() }
    }
}

struct State {
    launcher: HWND,
    visible: bool,
    polling: bool,
    prev_down: bool,
    last_click: Option<(Instant, POINT)>,
    /// ランチャーをクリックで閉じた時刻(その押し下げを次のダブルクリックの1回目に数えないため)
    closed_by_click: Option<Instant>,
    stats: stats::Stats,
    config: Config,
    apps: Vec<App>,
    enumerating: bool,
    /// アイコン(アプリの id, ピクセルの大きさ)→ 画像。取れなかった物は None
    icons: HashMap<(String, u32), Option<Icon>>,
    requested: HashSet<(String, u32)>,
    worker: Option<Sender<Req>>,
    results: Option<Receiver<Resp>>,
    dpi: f32,
    // 入力
    focus: Field,
    search: String,
    set_query: String,
    web_name: String,
    web_url: String,
    bundle_name: String,
    mem: Option<MemState>,
    /// IME などから届いた UTF-16 の前半(サロゲートペアの片割れ)
    pending_high: Option<u16>,
    // 画面の状態
    power_open: bool,
    /// 確認待ちの電源の項目(もう一度押すと実行)
    power_armed: Option<usize>,
    settings: Option<SetState>,
    hover: Option<Hit>,
    // 前回描いた物(クリックの判定に使う)
    hits: Vec<(D2D_RECT_F, Hit)>,
    tile_ids: Vec<String>,
    web_idx: Vec<usize>,
    row_ids: Vec<String>,
    list_h: f32,
    /// アプリを押した所: (並びの位置, x, y)。離したら起動、長押しか動かしたら並べ替え
    press: Option<(usize, f32, f32)>,
    /// 並べ替え中: (つかんだアプリの id, 行き先の位置, マウスの x, y)
    drag: Option<(String, usize, f32, f32)>,
    /// 大きいフォルダーの中のアプリを押した時: フォルダーの中の何番目か
    press_sub: Option<usize>,
    /// 前回描いたアプリの場所: (場所全体, 重ねる先の四角, 並びの位置)。並べ替えの行き先とフォルダー作りに使う
    tile_rects: Vec<(D2D_RECT_F, D2D_RECT_F, usize)>,
    /// つかんだアプリを重ねている先: (並びの位置, 待ち終わったか)
    merge: Option<(usize, bool)>,
    /// 止まるのを待っている並べ替えの行き先
    reorder: Option<usize>,
    /// 開いているフォルダーの id と、その中に描いたアプリ・枠
    folder_open: Option<String>,
    folder_ids: Vec<String>,
    folder_box: D2D_RECT_F,
    /// フォルダーの中のアプリをつかんで、枠の外にいる(離すとフォルダーから出す)
    drag_out: bool,
    /// アプリの段のスクロール位置と、全部の段の数
    app_scroll: usize,
    app_rows: usize,
    /// ホイールの回した量のたまり(タッチパッドは少しずつ届くので、1目盛り分たまったら送る)
    wheel_acc: i32,
    /// 開いた時の下の画面を明るいと判断したか、と読んだ結果(色の自動に使う)
    bright: bool,
    under: ui::Under,
    /// 開く時の動きを始めた時刻と、ずらし始める量(ピクセル)
    motion: Option<(Instant, i32)>,
    motion_frames: u32,
    /// 閉じる動きの途中なら、始めた時刻・始めた濃さ・始めたずれ・閉じる理由
    closing: Option<(Instant, u8, i32, String)>,
    /// 色タブで、ドラッグしている所(色の四角・色相の帯・濃さの帯)と、その場所
    pick_drag: Option<Hit>,
    pick_rects: [D2D_RECT_F; 3],
    /// 開いているウィンドウ(開いた時に読む)と、選んでいる物
    wins: Vec<switcher::WinEntry>,
    win_sel: Option<usize>,
    /// 閉じるように頼んだ窓と、その題名・見に行った回数
    win_closing: Vec<(HWND, String, u32)>,
    /// Alt+Tab で操作中(Alt を離すと選んだ窓へ切り替える)と、まだランチャーを出していない(すぐ離せば直前の窓へ)
    alt_mode: bool,
    alt_pending: bool,
    /// 前回描いた縮小画面の場所(DIP)
    thumb_rects: Vec<(D2D_RECT_F, usize)>,
    /// 配置の編集中なら、その状態。前回描いた塊の場所と、画面の大きさ(DIP)
    edit: Option<EditState>,
    block_rects: Vec<(Block, D2D_RECT_F)>,
    screen_dip: (f32, f32),
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        launcher: HWND::default(),
        visible: false,
        polling: false,
        prev_down: false,
        last_click: None,
        closed_by_click: None,
        stats: stats::Stats::default(),
        config: Config::default(),
        apps: Vec::new(),
        enumerating: false,
        icons: HashMap::new(),
        requested: HashSet::new(),
        worker: None,
        results: None,
        dpi: 96.0,
        focus: Field::Main,
        search: String::new(),
        set_query: String::new(),
        web_name: String::new(),
        web_url: String::new(),
        bundle_name: String::new(),
        mem: None,
        pending_high: None,
        power_open: false,
        power_armed: None,
        settings: None,
        hover: None,
        hits: Vec::new(),
        tile_ids: Vec::new(),
        web_idx: Vec::new(),
        row_ids: Vec::new(),
        list_h: 0.0,
        press: None,
        drag: None,
        press_sub: None,
        tile_rects: Vec::new(),
        merge: None,
        reorder: None,
        folder_open: None,
        folder_ids: Vec::new(),
        folder_box: D2D_RECT_F { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 },
        drag_out: false,
        app_scroll: 0,
        app_rows: 0,
        wheel_acc: 0,
        bright: false,
        under: ui::Under::default(),
        motion: None,
        motion_frames: 0,
        closing: None,
        pick_drag: None,
        pick_rects: [D2D_RECT_F { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 }; 3],
        wins: Vec::new(),
        win_sel: None,
        win_closing: Vec::new(),
        alt_mode: false,
        alt_pending: false,
        thumb_rects: Vec::new(),
        edit: None,
        block_rects: Vec::new(),
        screen_dip: (0.0, 0.0),
    });
    static UI: RefCell<Option<ui::Ui>> = const { RefCell::new(None) };
}

/// 起動からの経過時間つきでログを出す
/// 常駐中(タスクから起動)は画面に出力が無いので、config.json の隣の log.txt にも書く。
/// 起動のたびに空にし、LOG_MAX 行たまったら log-old.txt へ回して新しく書き始める
/// (長く常駐しても最新の記録が残り、ファイルは 2 つ合わせて LOG_MAX×2 行まで)
const LOG_MAX: u32 = 400;
/// 裏のスレッドからも書けるよう、プロセスで1つ
static LOG_FILE: std::sync::Mutex<Option<(std::fs::File, u32)>> = std::sync::Mutex::new(None);
/// ログの時刻の起点(裏のスレッドからも読めるように)
static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn open_log_file() {
    if std::env::vars().any(|(k, _)| k.starts_with("WL_")) {
        return; // テストの起動は、常駐中のログを消さない
    }
    let p = config::path().with_file_name("log.txt");
    if let Ok(f) = std::fs::File::create(p) {
        *LOG_FILE.lock().unwrap() = Some((f, 0));
    }
}

fn log(msg: &str) {
    use std::io::Write;
    let t = STARTED.get_or_init(Instant::now).elapsed().as_secs_f64();
    println!("[{t:8.3}] {msg}");
    if let Ok(mut l) = LOG_FILE.lock() {
        if let Some((f, n)) = l.as_mut() {
            if *n >= LOG_MAX {
                // いっぱいになったら古い方へ回す(前の log-old.txt は上書き)
                let p = config::path().with_file_name("log.txt");
                let old = p.with_file_name("log-old.txt");
                let _ = f.flush();
                let _ = std::fs::remove_file(&old);
                let _ = std::fs::rename(&p, &old);
                if let Ok(nf) = std::fs::File::create(&p) {
                    *f = nf;
                    *n = 0;
                }
            }
            if *n < LOG_MAX {
                let _ = writeln!(f, "[{t:8.3}] {msg}");
                *n += 1;
            }
        }
    }
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// そのウィンドウがデスクトップ(壁紙の面)に属しているか
fn is_desktop(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let name = class_name(root);
    name == "Progman" || name == "WorkerW"
}

fn left_button_down() -> bool {
    (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0
}

fn cursor_pos() -> POINT {
    let mut pt = POINT::default();
    let _ = unsafe { GetCursorPos(&mut pt) };
    pt
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

// ───────── 作業用スレッド ─────────

fn spawn_worker(hwnd: HWND) -> (Sender<Req>, Receiver<Resp>) {
    let (tx, rx) = channel::<Req>();
    let (rtx, rrx) = channel::<Resp>();
    let target = hwnd.0 as isize; // HWND はスレッドをまたいで渡せないので数で渡す
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        for req in rx {
            let resp = match req {
                Req::Open(ids, urls) => {
                    open_all(&ids, &urls);
                    continue;
                }
                Req::Enumerate => Resp::Apps(apps::enumerate().unwrap_or_default()),
                Req::Icon(id, px) => {
                    let icon = apps::icon(&id, px);
                    Resp::Icon(id, px, icon)
                }
            };
            if rtx.send(resp).is_err() {
                break;
            }
            if !WAKE.swap(true, Ordering::AcqRel) {
                unsafe {
                    let _ = PostMessageW(HWND(target as _), WM_APP_RESULT, WPARAM(0), LPARAM(0));
                }
            }
        }
    });
    (tx, rrx)
}

/// セットの中身を順に開く(作業用スレッドで動く)。もう窓が開いているアプリは飛ばす
fn open_all(ids: &[String], urls: &[String]) {
    let open = switcher::open_exes();
    let wait = || std::thread::sleep(std::time::Duration::from_millis(150));
    for id in ids {
        if apps::target_path(id).is_some_and(|p| open.contains(&p)) {
            log(&format!("セット: {id} はもう開いている"));
            continue;
        }
        let ok = apps::launch_wait(id);
        log(&format!("セット: 起動 {id}: {}", if ok { "成功" } else { "失敗" }));
        wait();
    }
    for url in urls {
        let ok = apps::open_url(url);
        log(&format!("セット: Web を開く {url}: {}", if ok { "成功" } else { "失敗" }));
        wait();
    }
}

fn send(req: Req) {
    STATE.with(|s| {
        if let Some(w) = &s.borrow().worker {
            let _ = w.send(req);
        }
    });
}

fn request_enumerate() {
    let go = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let go = !s.enumerating;
        s.enumerating = true;
        go
    });
    if go {
        send(Req::Enumerate);
    }
}

/// 足りないアイコンを頼む
fn request_icons(ids: &[String], px: u32) {
    let need: Vec<String> = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let mut need = Vec::new();
        for id in ids {
            let key = (id.clone(), px);
            if !s.icons.contains_key(&key) && !s.requested.contains(&key) {
                s.requested.insert(key);
                need.push(id.clone());
            }
        }
        need
    });
    for id in need {
        send(Req::Icon(id, px));
    }
}

fn main_px(dpi: f32) -> u32 {
    (ui::ICON * dpi / 96.0).round() as u32
}

fn row_px(dpi: f32) -> u32 {
    (ui::ROW_ICON * dpi / 96.0).round() as u32
}

/// 作業用スレッドの結果を受け取る
fn on_results(hwnd: HWND) {
    WAKE.store(false, Ordering::Release);
    let mut got_apps = false;
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(rx) = s.results.take() else { return };
        while let Ok(r) = rx.try_recv() {
            match r {
                Resp::Apps(list) => {
                    s.enumerating = false;
                    if !list.is_empty() {
                        if s.config.on_apps(&list) {
                            s.config.save();
                        }
                        s.apps = list;
                        got_apps = true;
                    }
                }
                Resp::Icon(id, px, icon) => {
                    s.requested.remove(&(id.clone(), px));
                    s.icons.insert((id, px), icon);
                }
            }
        }
        s.results = Some(rx);
    });
    if got_apps {
        log(&format!("アプリ一覧を読んだ({} 件)", STATE.with(|s| s.borrow().apps.len())));
        // 画面に並べるアプリのアイコンは先に取っておく(開いた時にすぐ出るように)
        let (pinned, dpi) = STATE.with(|s| {
            let s = s.borrow();
            (s.config.shown_apps(), s.dpi)
        });
        request_icons(&pinned, main_px(dpi));
    }
    if STATE.with(|s| s.borrow().visible) {
        redraw(hwnd);
    }
}

// ───────── ダブルクリックの検知 ─────────

fn start_polling() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if !s.polling {
            unsafe { SetTimer(s.launcher, TIMER_POLL, POLL_MS, None) };
            s.polling = true;
        }
        // 前面が切り替わった原因の1回目のクリックは、この通知より先に起きている。
        // 今ボタンが押されていれば、それを1回目として数える。
        // ただし、ランチャーを閉じるために押したクリックは数えない
        // (数えると、すぐ次のクリックでまた開いてしまう)。
        let down = left_button_down();
        let dbl_ms = unsafe { GetDoubleClickTime() } as u128;
        let just_closed = s.closed_by_click.is_some_and(|t| t.elapsed().as_millis() <= dbl_ms);
        s.prev_down = down;
        s.last_click = if down && !just_closed { Some((Instant::now(), cursor_pos())) } else { None };
    });
}

fn stop_polling() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.polling {
            let _ = unsafe { KillTimer(s.launcher, TIMER_POLL) };
            s.polling = false;
        }
        s.last_click = None;
    });
}

/// 前面のウィンドウが変わった時に Windows から呼ばれる
unsafe extern "system" fn on_foreground(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    // 表示中に前面がほかへ移ったら、必ず隠す
    // (WM_ACTIVATE の「非アクティブ」が届かないことがあったため)
    let launcher = STATE.with(|s| s.borrow().launcher);
    if hwnd != launcher && unsafe { IsWindowVisible(launcher).as_bool() } {
        hide_launcher(launcher, "前面が移った");
    }
    if hwnd != launcher && is_elevated(hwnd) {
        // 管理者で動いている窓(一部のゲームなど)。Alt+Tab が届くかを後で調べられるように残す
        let (calls, rehooks) = switcher::hook_stats();
        log(&format!("前面: {}(管理者で動いている)/ キーの見張り {} 回・付け直し {} 回", class_name(hwnd), calls, rehooks));
    }
    if is_desktop(hwnd) {
        log("前面: デスクトップ → マウスを見始める");
        start_polling();
    } else {
        let was = STATE.with(|s| s.borrow().polling);
        if was {
            log(&format!("前面: {} → マウスを見るのをやめる", class_name(hwnd)));
        }
        stop_polling();
    }
}

/// 管理者で動く見張り役を登録する・やめる。Windows の確認(UAC)が出るので、終わるまで裏のスレッドで待つ。
/// 見張り役が動き始めると WM_APP_KEYS_HELLO が届き、そこで切り替わる
fn register_admin_keys(hwnd: HWND, on: bool) {
    let exe = std::env::current_exe().unwrap_or_default().with_file_name(switcher::KEYS_EXE);
    if !exe.exists() {
        log(&format!("管理者の見張り役: {} が exe の隣に無い", switcher::KEYS_EXE));
        return;
    }
    let target = hwnd.0 as isize;
    std::thread::spawn(move || {
        use windows::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
        let file: Vec<u16> = exe.display().to_string().encode_utf16().chain([0]).collect();
        let params: Vec<u16> = format!("--register {}", if on { "on" } else { "off" }).encode_utf16().chain([0]).collect();
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(params.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        let started = unsafe { ShellExecuteExW(&mut info) }.is_ok();
        let mut code = u32::MAX;
        if started && !info.hProcess.is_invalid() {
            unsafe {
                WaitForSingleObject(info.hProcess, INFINITE);
                let _ = GetExitCodeProcess(info.hProcess, &mut code);
                let _ = CloseHandle(info.hProcess);
            }
        }
        log(&format!(
            "管理者の見張り役を{}: {}",
            if on { "登録" } else { "解除" },
            if !started { "やめた(確認で「いいえ」か、起動できなかった)".to_string() } else if code == 0 { "できた".to_string() } else { format!("失敗(終了コード {code})") }
        ));
        unsafe {
            let _ = PostMessageW(HWND(target as _), WM_APP_RESULT, WPARAM(0), LPARAM(0));
        }
    });
}

/// その窓のプロセスが管理者の権限で動いているか(調べられない時は false)
fn is_elevated(hwnd: HWND) -> bool {
    use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
    use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return false;
        }
        let Ok(proc) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut token = HANDLE::default();
        let ok = OpenProcessToken(proc, TOKEN_QUERY, &mut token).is_ok();
        let mut elev = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let got = ok
            && GetTokenInformation(
                token,
                TokenElevation,
                Some(&mut elev as *mut _ as _),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            )
            .is_ok();
        if ok {
            let _ = CloseHandle(token);
        }
        let _ = CloseHandle(proc);
        got && elev.TokenIsElevated != 0
    }
}

/// マウスを見る(デスクトップが前面の時だけ呼ばれる)
fn poll() {
    // 念のため、前面がまだデスクトップか確かめる
    let fg = unsafe { GetForegroundWindow() };
    if !is_desktop(fg) {
        log(&format!("前面が {} に変わっていた → マウスを見るのをやめる", if fg.is_invalid() { "なし".to_string() } else { class_name(fg) }));
        stop_polling();
        return;
    }
    let down = left_button_down();
    let rising = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let r = down && !s.prev_down;
        s.prev_down = down;
        r
    });
    if !rising {
        return;
    }
    let pt = cursor_pos();
    let under = unsafe { WindowFromPoint(pt) };
    if !is_desktop(under) {
        log(&format!("クリック: 下が {} なので数えない", class_name(under)));
        STATE.with(|s| s.borrow_mut().last_click = None);
        return;
    }
    let now = Instant::now();
    let dbl_ms = unsafe { GetDoubleClickTime() } as u128;
    let cx = unsafe { GetSystemMetrics(SM_CXDOUBLECLK) };
    let cy = unsafe { GetSystemMetrics(SM_CYDOUBLECLK) };
    let is_double = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let hit = match s.last_click {
            Some((t, p)) => {
                now.duration_since(t).as_millis() <= dbl_ms && (pt.x - p.x).abs() <= cx / 2 && (pt.y - p.y).abs() <= cy / 2
            }
            None => false,
        };
        s.last_click = if hit { None } else { Some((now, pt)) };
        hit
    });
    if is_double {
        show_launcher(pt, now);
    }
}

// ───────── 表示と非表示 ─────────

/// カーソルのある画面全体にランチャーを出す
fn show_launcher(pt: POINT, clicked_at: Instant) {
    let hwnd = STATE.with(|s| s.borrow().launcher);
    // 閉じる動きの途中なら、先に閉じ切ってから開き直す
    if STATE.with(|s| s.borrow().closing.is_some()) {
        finish_hide(hwnd, "開き直し");
    }
    // 開いているウィンドウを読む(Alt+Tab で開く時は、押した時に読んだ物を使う)
    if !STATE.with(|s| s.borrow().alt_mode) {
        load_wins(hwnd, None);
    }
    unsafe {
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut info);
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let dpi = dpi_x as f32;
        let rc = info.rcMonitor;
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);

        // 0. 色を自動にしている時は、開く直前の画面(窓はまだ隠れている)の明るさを測る
        let auto = STATE.with(|s| s.borrow().config.theme.auto);
        let under = if auto {
            let t = Instant::now();
            let u = ui::read_under(rc);
            log(&format!("下の画面: 明るさ {:.2} 平均 #{:06X} 色み {:?}({:.1} ms)", u.luma, u.avg, u.hue.map(|h| h.round()), ms(t)));
            u
        } else {
            ui::Under::default()
        };
        // 撮影テスト用: 明るい画面と判断させる
        let bright = match std::env::var("WL_TEST_BRIGHT") {
            Ok(b) => b == "1",
            Err(_) => under.luma > BRIGHT_LUMA,
        };
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.bright = bright;
            s.under = under;
        });

        // 1. 透明な画像に描いて窓に渡してから、見せる(描く前の中身が一瞬出ないように)
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, rc.left, rc.top, w, h, SWP_NOACTIVATE);
        let t = Instant::now();
        let prepared = UI.with(|u| {
            let mut u = u.borrow_mut();
            // 描く部品は表示のたびに作り、隠したら全部捨てる(常駐中のメモリを小さく保つため)
            if u.is_none() {
                *u = Some(ui::Ui::new()?);
            }
            u.as_mut().unwrap().prepare(hwnd, POINT { x: rc.left, y: rc.top }, w as u32, h as u32, dpi)
        });
        if let Err(e) = prepared {
            log(&format!("描く準備に失敗: {e:?}"));
        }
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.visible = true;
            s.dpi = dpi;
            s.search.clear();
            s.pending_high = None;
            s.focus = Field::Main;
            s.stats.update();
            // 撮影テスト用: 設定画面・電源の項目・検索を開いた状態で出す
            if let Ok(t) = std::env::var("WL_TEST_SETTINGS") {
                s.settings = Some(SetState::new(t.parse().unwrap_or(0)));
                s.focus = if t == "1" { Field::WebName } else { Field::SetSearch };
                sync_pick(&mut s);
            }
            if std::env::var("WL_TEST_POWER").is_ok() {
                s.power_open = true;
            }
            if let Ok(q) = std::env::var("WL_TEST_SEARCH") {
                s.search = q;
            }
            if let Ok(f) = std::env::var("WL_TEST_FOLDER") {
                s.folder_open = Some(f);
            }
        });
        // 開く時の動き: 透明・少し下 から始める(Windows の「アニメーション効果」がオフなら動かさない)
        let rise = if animations_on() { (MOTION_RISE * dpi / 96.0).round() as i32 } else { 0 };
        if rise > 0 {
            UI.with(|u| {
                if let Some(ui) = u.borrow_mut().as_mut() {
                    ui.set_motion(0, rise);
                }
            });
        }
        redraw(hwnd);
        let t_draw = ms(t);
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        if rise > 0 {
            STATE.with(|s| s.borrow_mut().motion = Some((Instant::now(), rise)));
            SetTimer(hwnd, TIMER_MOTION, 10, None);
        }

        // 2. 前に出す。他のプロセスが前面の時は SetForegroundWindow が断られることがあるので、
        //    前面のスレッドに一時的につないでから前に出す。
        let fg = GetForegroundWindow();
        let fg_thread = GetWindowThreadProcessId(fg, None);
        let me = GetCurrentThreadId();
        let attached = fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
        if attached {
            let _ = AttachThreadInput(me, fg_thread, false);
        }
        SetTimer(hwnd, TIMER_CLOCK, 1000, None);
        let _ = DwmFlush(); // 画面に反映されるまで待つ(時間を測るため)
        log(&format!(
            "表示 {}x{} dpi{}: 描画 {:.1} ms / クリックから画面反映まで {:.1} ms",
            w,
            h,
            dpi,
            t_draw,
            ms(clicked_at)
        ));
    }
    // 新しく入れたアプリに気づけるよう、開くたびに一覧を読み直す(裏で)
    request_enumerate();
}

/// Windows の設定の「アニメーション効果」がオンか
fn animations_on() -> bool {
    let mut on = BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut BOOL as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    on.as_bool()
}

/// 開く時の動きを1こま進める(描き直さず、窓の濃さと位置だけ変える)
fn motion_step(hwnd: HWND) {
    if let Some((start, from_fade, from_shift, why)) = STATE.with(|s| s.borrow().closing.clone()) {
        let t = (start.elapsed().as_secs_f32() * 1000.0 / CLOSE_MS).min(1.0);
        // 最初はゆっくり、最後に速く消える
        let e = t * t;
        let sink = (CLOSE_SINK * STATE.with(|s| s.borrow().dpi) / 96.0).round();
        UI.with(|u| {
            if let Some(ui) = u.borrow_mut().as_mut() {
                ui.set_motion((from_fade as f32 * (1.0 - e)).round() as u8, from_shift + (sink * e).round() as i32);
                ui.present();
            }
        });
        thumbs_opacity();
        STATE.with(|s| s.borrow_mut().motion_frames += 1);
        if t >= 1.0 {
            let frames = STATE.with(|s| std::mem::take(&mut s.borrow_mut().motion_frames));
            log(&format!("閉じる動き: {frames} こま / {:.0} ms", ms(start)));
            finish_hide(hwnd, &why);
        }
        return;
    }
    let Some((start, rise)) = STATE.with(|s| s.borrow().motion) else {
        unsafe {
            let _ = KillTimer(hwnd, TIMER_MOTION);
        }
        return;
    };
    let t = (start.elapsed().as_secs_f32() * 1000.0 / MOTION_MS).min(1.0);
    STATE.with(|s| s.borrow_mut().motion_frames += 1);
    // 最初に速く、最後にゆっくり止まる
    let e = 1.0 - (1.0 - t).powi(3);
    UI.with(|u| {
        if let Some(ui) = u.borrow_mut().as_mut() {
            ui.set_motion((255.0 * e).round() as u8, (rise as f32 * (1.0 - e)).round() as i32);
            ui.present();
        }
    });
    thumbs_opacity();
    if t >= 1.0 {
        let frames = STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.motion = None;
            std::mem::take(&mut s.motion_frames)
        });
        log(&format!("開く動き: {frames} こま / {:.0} ms", ms(start)));
        unsafe {
            let _ = KillTimer(hwnd, TIMER_MOTION);
        }
    }
}

/// ランチャーを閉じる。アニメーション効果がオンなら、薄れながら少し沈んでから隠す。
/// 動いている間はクリックを下へ通し(WS_EX_TRANSPARENT)、キーも受けない。
fn hide_launcher(hwnd: HWND, why: &str) {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return;
        }
    }
    if STATE.with(|s| s.borrow().closing.is_some()) {
        return;
    }
    // 終了・描けない時・計測テストは、動かさずにすぐ隠す
    let quick = matches!(why, "終了" | "描く先が使えなくなった" | "計測") || !animations_on();
    let from = UI.with(|u| u.borrow().as_ref().map(|ui| ui.motion()));
    let Some((fade, shift)) = from.filter(|_| !quick) else {
        return finish_hide(hwnd, why);
    };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.motion = None;
        s.motion_frames = 0;
        s.closing = Some((Instant::now(), fade, shift, why.to_string()));
    });
    unsafe {
        let _ = KillTimer(hwnd, TIMER_CLOCK);
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_TRANSPARENT.0 as isize);
        SetTimer(hwnd, TIMER_MOTION, 10, None);
    }
}

/// 本当に隠して、表示中の状態を片付ける
fn finish_hide(hwnd: HWND, why: &str) {
    close_folder();
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex & !(WS_EX_TRANSPARENT.0 as isize));
        let _ = ShowWindow(hwnd, SW_HIDE);
        let _ = KillTimer(hwnd, TIMER_CLOCK);
        let _ = KillTimer(hwnd, TIMER_MOTION);
    }
    UI.with(|u| *u.borrow_mut() = None);
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.visible = false;
        s.motion = None;
        s.closing = None;
        s.settings = None;
        s.mem = None;
        s.power_open = false;
        s.power_armed = None;
        s.hover = None;
        s.focus = Field::Main;
        s.search.clear();
        s.set_query.clear();
        s.hits.clear();
        s.press = None;
        s.press_sub = None;
        s.drag = None;
        s.merge = None;
        s.reorder = None;
        s.drag_out = false;
        s.app_scroll = 0;
        s.wheel_acc = 0;
        switcher::release(&mut s.wins);
        s.wins.clear();
        s.win_sel = None;
        s.thumb_rects.clear();
        s.alt_mode = false;
        s.alt_pending = false;
        if s.edit.take().is_some() {
            s.config.save();
        }
        // アイコンは、画面に並べるアプリの物だけ残す(メモリを小さく保つため)
        let px = main_px(s.dpi);
        let keep: HashSet<String> = s.config.shown_apps().into_iter().collect();
        s.icons.retain(|(id, p), _| *p == px && keep.contains(id));
    });
    log(&format!("隠す({why})"));
}

// ───────── ウィンドウの切り替え ─────────

/// 開いているウィンドウを読み直す。sel は最初に選んでおく物
fn load_wins(hwnd: HWND, sel: Option<usize>) {
    // 撮影テスト用: 窓の段を出さない(座標を決め打ちしているテストのため)
    let list = if std::env::var("WL_TEST_NOWINS").is_ok() { Vec::new() } else { switcher::list(hwnd) };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        switcher::release(&mut s.wins);
        s.win_sel = sel.filter(|_| !list.is_empty()).map(|i| i.min(list.len() - 1));
        s.wins = list;
        s.thumb_rects.clear();
    });
}

/// 描いた場所に縮小画面を重ねる(上に箱が出ている時などは隠す)
fn sync_thumbs(hwnd: HWND) {
    let (fade, scale) = UI.with(|u| u.borrow().as_ref().map(|ui| (ui.motion().0, ui.dpi() / 96.0))).unwrap_or((255, 1.0));
    STATE.with(|st| {
        let mut guard = st.borrow_mut();
        let s: &mut State = &mut guard;
        let shown: HashMap<usize, D2D_RECT_F> = s.thumb_rects.iter().map(|(r, i)| (*i, *r)).collect();
        for (i, e) in s.wins.iter_mut().enumerate() {
            match shown.get(&i) {
                Some(r) => {
                    let px = RECT {
                        left: (r.left * scale).round() as i32,
                        top: (r.top * scale).round() as i32,
                        right: (r.right * scale).round() as i32,
                        bottom: (r.bottom * scale).round() as i32,
                    };
                    switcher::show_thumb(hwnd, e, px, fade);
                }
                None => switcher::hide_thumb(e),
            }
        }
    });
}

/// 開く・閉じる動きに合わせて、縮小画面の濃さを変える
fn thumbs_opacity() {
    let Some(fade) = UI.with(|u| u.borrow().as_ref().map(|ui| ui.motion().0)) else { return };
    STATE.with(|s| {
        for e in s.borrow().wins.iter() {
            switcher::set_thumb_opacity(e, fade);
        }
    });
}

/// 窓を選んで切り替える(ランチャーは閉じる)
fn choose_win(hwnd: HWND, i: usize, how: &str) {
    switcher::reset_active();
    let (target, title, shown) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.alt_mode = false;
        let shown = !std::mem::take(&mut s.alt_pending);
        let e = s.wins.get(i);
        (e.map(|e| e.hwnd), e.map(|e| e.title.clone()).unwrap_or_default(), shown)
    });
    unsafe {
        let _ = KillTimer(hwnd, TIMER_ALTSHOW);
        let _ = KillTimer(hwnd, TIMER_ALTWATCH);
    }
    if shown {
        hide_launcher(hwnd, "切り替え");
    } else {
        // ランチャーを出す前に離した: 読んだ一覧を片付けるだけ
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            switcher::release(&mut s.wins);
            s.wins.clear();
            s.win_sel = None;
        });
    }
    let Some(target) = target else { return };
    let t = Instant::now();
    let ok = switcher::switch_to(target);
    log(&format!("切り替え({how}): 「{title}」へ {}({:.1} ms)", if ok { "前に出た" } else { "前に出なかった" }, ms(t)));
}

/// 窓を閉じるように頼む(タイトルバーの × を押したのと同じ)。
/// 保存の確認を出すアプリもあるので、閉じたかどうかは少しずつ見に行って、閉じた物から一覧を読み直す
fn close_win(hwnd: HWND, i: usize, how: &str) {
    let Some((target, title)) = STATE.with(|s| s.borrow().wins.get(i).map(|e| (e.hwnd, e.title.clone()))) else { return };
    let ok = switcher::close_window(target);
    log(&format!("窓を閉じる({how}): 「{title}」{}", if ok { "に頼んだ" } else { "に頼めなかった(管理者の窓など)" }));
    if !ok {
        return;
    }
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.win_closing.retain(|(h, _, _)| *h != target);
        s.win_closing.push((target, title, 0));
    });
    unsafe {
        SetTimer(hwnd, TIMER_WINCLOSE, WINCLOSE_MS, None);
    }
}

/// 閉じるように頼んだ窓を見に行く。閉じた物があれば一覧を読み直す
fn check_closing(hwnd: HWND) {
    let (visible, list) = STATE.with(|s| {
        let s = s.borrow();
        (s.visible && s.closing.is_none(), s.win_closing.clone())
    });
    if !visible {
        STATE.with(|s| s.borrow_mut().win_closing.clear());
        unsafe {
            let _ = KillTimer(hwnd, TIMER_WINCLOSE);
        }
        return;
    }
    let mut gone = false;
    let mut left = Vec::new();
    for (h, title, n) in list {
        let open = unsafe { IsWindow(h).as_bool() && IsWindowVisible(h).as_bool() };
        if !open {
            gone = true;
        } else if n + 1 < WINCLOSE_TRIES {
            left.push((h, title, n + 1));
        } else {
            log(&format!("「{title}」はまだ開いている(保存の確認などが出ているかもしれない)"));
        }
    }
    if gone {
        let sel = STATE.with(|s| s.borrow().win_sel);
        load_wins(hwnd, sel);
        STATE.with(|s| s.borrow_mut().hover = None);
        redraw(hwnd);
    }
    let empty = left.is_empty();
    STATE.with(|s| s.borrow_mut().win_closing = left);
    if empty {
        unsafe {
            let _ = KillTimer(hwnd, TIMER_WINCLOSE);
        }
    }
}

/// Alt+Tab(back = Shift つき)。1回目は窓を読んで「直前の窓」を選び、少し待ってからランチャーを出す。
/// ランチャーが出ている時は選びを動かす
fn on_alttab(hwnd: HWND, back: bool) {
    if STATE.with(|s| s.borrow().closing.is_some()) {
        finish_hide(hwnd, "開き直し");
    }
    let (visible, active) = STATE.with(|s| {
        let s = s.borrow();
        (s.visible, s.alt_mode)
    });
    if !visible && !active {
        load_wins(hwnd, None);
        let fg = unsafe { GetForegroundWindow() };
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            let n = s.wins.len();
            // 先頭が今の前面の窓なら、2番目(直前の窓)を選ぶ。そうでなければ(デスクトップ・ゲームの全画面など)先頭
            let first_is_fg = s.wins.first().is_some_and(|e| e.hwnd == fg);
            s.win_sel = if n == 0 {
                None
            } else if back {
                Some(n - 1)
            } else if first_is_fg && n > 1 {
                Some(1)
            } else {
                Some(0)
            };
            s.alt_mode = true;
            s.alt_pending = true;
        });
        log(&format!(
            "Alt+Tab: 前面は {} / 窓 {} 個 / キーの見張り {} 回・付け直し {} 回",
            class_name(fg),
            STATE.with(|s| s.borrow().wins.len()),
            switcher::hook_stats().0,
            switcher::hook_stats().1
        ));
        unsafe {
            SetTimer(hwnd, TIMER_ALTSHOW, ALTSHOW_MS, None);
            SetTimer(hwnd, TIMER_ALTWATCH, ALTWATCH_MS, None);
        }
        return;
    }
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let n = s.wins.len();
        if n > 0 {
            s.win_sel = Some(match s.win_sel {
                None if back => n - 1,
                None => 0,
                Some(i) if back => (i + n - 1) % n,
                Some(i) => (i + 1) % n,
            });
        }
        s.alt_mode = true;
    });
    unsafe {
        SetTimer(hwnd, TIMER_ALTWATCH, ALTWATCH_MS, None);
    }
    if visible {
        redraw(hwnd);
    }
}

/// Alt を離した: 選んでいる窓へ切り替える
fn on_altup(hwnd: HWND) {
    let (active, sel) = STATE.with(|s| {
        let s = s.borrow();
        (s.alt_mode, s.win_sel)
    });
    if !active {
        return;
    }
    match sel {
        Some(i) => choose_win(hwnd, i, "Alt+Tab"),
        None => {
            // 窓が1つも無い: 出しているランチャーはそのまま(アプリを選べるように)
            STATE.with(|s| s.borrow_mut().alt_mode = false);
            if STATE.with(|s| std::mem::take(&mut s.borrow_mut().alt_pending)) {
                show_launcher(cursor_pos(), Instant::now());
            }
        }
    }
}

/// Alt+Tab の途中をやめて、ランチャーを開いたままにする(文字を打てるように前面にする)
/// Delete で閉じる窓: ランチャーが出ていて、配置の編集・設定を開いておらず、窓を選んでいる時
fn delete_target() -> Option<usize> {
    STATE.with(|s| {
        let s = s.borrow();
        if s.visible && s.closing.is_none() && s.edit.is_none() && s.settings.is_none() && s.mem.is_none() { s.win_sel } else { None }
    })
}

fn pin_launcher(hwnd: HWND) {
    switcher::reset_active();
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.alt_mode = false;
        s.alt_pending = false;
    });
    unsafe {
        let _ = KillTimer(hwnd, TIMER_ALTSHOW);
        let _ = KillTimer(hwnd, TIMER_ALTWATCH);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
    }
    log("Alt+Tab の途中でクリック → ランチャーを固定");
}

/// Alt を押したまま Esc: 何もせずにやめる
fn on_altesc(hwnd: HWND) {
    let shown = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.alt_mode = false;
        !std::mem::take(&mut s.alt_pending)
    });
    unsafe {
        let _ = KillTimer(hwnd, TIMER_ALTSHOW);
        let _ = KillTimer(hwnd, TIMER_ALTWATCH);
    }
    if shown {
        hide_launcher(hwnd, "Alt+Esc");
    }
    log("Alt+Tab をやめた(Esc)");
}

// ───────── 描く ─────────

fn matches(name: &str, q: &str) -> bool {
    name.to_lowercase().contains(&q.to_lowercase())
}

fn icon_of<'a>(s: &'a State, id: &str, px: u32) -> Option<&'a Icon> {
    s.icons.get(&(id.to_string(), px)).and_then(|o| o.as_ref())
}

/// フォルダーの中のアプリのうち、今このPCにある物(並び順)
fn folder_apps(s: &State, fid: &str) -> Vec<String> {
    let have: HashSet<&str> = s.apps.iter().map(|a| a.id.as_str()).collect();
    s.config.folders.get(fid).map(|f| f.apps.iter().filter(|a| have.contains(a.as_str())).cloned().collect()).unwrap_or_default()
}

/// 並びの1個(アプリかフォルダー)を描く形にする。出せない物(一覧に無いアプリ・中身の無いフォルダー)は None
fn tile_of<'a>(s: &'a State, by_id: &HashMap<&'a str, &'a App>, id: &str, px: u32) -> Option<Tile<'a>> {
    if is_folder(id) {
        let f = s.config.folders.get(id)?;
        let known: Vec<&App> = f.apps.iter().filter_map(|a| by_id.get(a.as_str()).copied()).collect();
        if known.is_empty() {
            return None;
        }
        let n = if f.big { 7 } else { 4 };
        Some(Tile {
            name: &f.name,
            icon: None,
            new: known.iter().any(|a| s.config.is_new(&a.id)),
            minis: Some(known.iter().take(n).map(|a| icon_of(s, &a.id, px)).collect()),
            big: f.big,
        })
    } else {
        let a = by_id.get(id)?;
        Some(Tile {
            name: &a.name,
            icon: icon_of(s, &a.id, px),
            new: s.config.is_new(&a.id),
            minis: None,
            big: false,
        })
    }
}

/// その1個を描くのに要るアイコン(フォルダーなら中の先頭の数個)
fn icon_ids(s: &State, id: &str) -> Vec<String> {
    if is_folder(id) {
        let n = if s.config.folders.get(id).is_some_and(|f| f.big) { 7 } else { 4 };
        folder_apps(s, id).into_iter().take(n).collect()
    } else {
        vec![id.to_string()]
    }
}

/// 描き直す。描く先が壊れていたら(画面の設定が変わった等)隠す
fn redraw(hwnd: HWND) {
    let result = STATE.with(|st| {
        let guard = st.borrow();
        let s: &State = &guard;
        let (mpx, rpx) = (main_px(s.dpi), row_px(s.dpi));
        let by_id: HashMap<&str, &App> = s.apps.iter().map(|a| (a.id.as_str(), a)).collect();
        // 画面の並び(アプリとフォルダー)。一覧に無いアプリ・中身の無いフォルダーは出さない
        let entries: Vec<&str> = s.config.pinned.iter().map(|x| x.as_str()).filter(|id| tile_of(s, &by_id, id, mpx).is_some()).collect();
        let in_folder = s.folder_open.is_some();

        // 画面に並べる物: 検索していなければ並び、していれば全部のアプリから(画面に出ている物を先に)
        let q = s.search.trim();
        let mut ghost = None;
        let shown: Vec<String> = if q.is_empty() {
            // 並べ替え中は、つかんだ物を行き先へ動かした並びで見せる
            let mut v = entries.clone();
            if !in_folder {
                if let Some((id, target, gx, gy)) = &s.drag {
                    if let Some(from) = v.iter().position(|a| a == id) {
                        let a = v.remove(from);
                        let to = (*target).min(v.len());
                        v.insert(to, a);
                        ghost = Some((to, *gx, *gy));
                    }
                }
            }
            v.iter().map(|x| x.to_string()).collect()
        } else {
            let first: Vec<&App> = s.config.shown_apps().iter().filter_map(|id| by_id.get(id.as_str()).copied()).collect();
            let mut v: Vec<&App> = first.into_iter().filter(|a| matches(&a.name, q)).collect();
            v.extend(s.apps.iter().filter(|a| matches(&a.name, q) && !s.config.is_shown(&a.id)));
            // 名前が検索語で始まる物 → 単語の頭が合う物 → それ以外、の順(同じ組の中では画面に出ている物が先のまま)
            let ql = q.to_lowercase();
            v.sort_by_key(|a| {
                let n = a.name.to_lowercase();
                if n.starts_with(&ql) {
                    0
                } else if n.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&ql)) {
                    1
                } else {
                    2
                }
            });
            v.truncate(MAX_RESULTS);
            v.iter().map(|a| a.id.clone()).collect()
        };
        let tiles: Vec<Tile> = shown.iter().filter_map(|id| tile_of(s, &by_id, id, mpx)).collect();
        let mut need: Vec<String> = shown.iter().flat_map(|id| icon_ids(s, id)).collect();
        let layout_rows = ui::pack(&entries.iter().map(|id| s.config.folders.get(*id).is_some_and(|f| f.big)).collect::<Vec<_>>()).1;
        let web_idx: Vec<usize> = (0..s.config.webs.len()).filter(|&i| q.is_empty() || matches(&s.config.webs[i].name, q)).collect();
        let webs: Vec<WebTile> = web_idx.iter().map(|&i| WebTile { name: &s.config.webs[i].name, url: &s.config.webs[i].url }).collect();
        let all_webs: Vec<WebTile> = s.config.webs.iter().map(|w| WebTile { name: &w.name, url: &w.url }).collect();
        let hint = if !q.is_empty() {
            (tiles.is_empty() && webs.is_empty()).then_some("見つかりません")
        } else if s.apps.is_empty() {
            Some("アプリの一覧を読み込み中…")
        } else if entries.is_empty() {
            Some("⚙ からアプリを選ぶと、ここに並びます")
        } else {
            None
        };

        // 開いているフォルダー
        let mut folder_ids: Vec<String> = Vec::new();
        let folder = s.folder_open.as_ref().and_then(|fid| s.config.folders.get(fid)).map(|f| {
            let mut ids: Vec<&str> = f.apps.iter().map(|x| x.as_str()).filter(|a| by_id.contains_key(a)).collect();
            let mut fghost = None;
            if let Some((id, target, gx, gy)) = &s.drag {
                if let Some(from) = ids.iter().position(|a| a == id) {
                    let a = ids.remove(from);
                    let to = (*target).min(ids.len());
                    ids.insert(to, a);
                    fghost = Some((to, *gx, *gy));
                }
            }
            folder_ids = ids.iter().map(|x| x.to_string()).collect();
            FolderView {
                name: &f.name,
                apps: ids.iter().filter_map(|id| tile_of(s, &by_id, id, mpx)).collect(),
                ghost: fghost,
                out: s.drag_out,
                big: f.big,
            }
        });
        need.extend(folder_ids.iter().cloned());

        // 設定画面の一覧
        let mut row_ids = Vec::new();
        let settings = s.settings.as_ref().map(|ss| {
            let sq = s.set_query.trim();
            let list: Vec<&App> = s.apps.iter().filter(|a| sq.is_empty() || matches(&a.name, sq)).collect();
            let editing = ss.bundle.and_then(|i| s.config.bundles.get(i));
            let rows: Vec<Row> = if let Some(b) = editing {
                // セットの中身: Web ピンとアプリ。開いた時に入っていた物を先に
                let mut v: Vec<(String, Row)> = Vec::new();
                for w in s.config.webs.iter().filter(|w| sq.is_empty() || matches(&w.name, sq)) {
                    let id = format!("web:{}", w.url);
                    let on = b.has(&id);
                    v.push((id, Row { name: &w.name, icon: None, new: false, on }));
                }
                for a in &list {
                    v.push((a.id.clone(), Row { name: &a.name, icon: icon_of(s, &a.id, rpx), new: false, on: b.has(&a.id) }));
                }
                v.sort_by_key(|(id, _)| !ss.chosen.contains(id));
                let (ids, rows): (Vec<String>, Vec<Row>) = v.into_iter().unzip();
                row_ids = ids;
                rows
            } else {
                row_ids = list.iter().map(|a| a.id.clone()).collect();
                list.iter()
                    .map(|a| Row { name: &a.name, icon: icon_of(s, &a.id, rpx), new: s.config.is_new(&a.id), on: s.config.is_shown(&a.id) })
                    .collect()
            };
            SettingsView {
                tab: ss.tab,
                query: &s.set_query,
                rows,
                bundle_name: &s.bundle_name,
                bundles: s.config.bundles.iter().map(|b| (b.label(), format!("アプリ {}・Web {}", b.apps.len(), b.webs.len()))).collect(),
                bundle_edit: editing.map(|b| b.name.as_str()),
                scroll: ss.scroll,
                web_name: &s.web_name,
                web_url: &s.web_url,
                screen: if ss.tab == 3 {
                    ui::ScreenView {
                        autostart: shell::autostart_enabled(),
                        icons_hidden: shell::icons_visible() == Some(false),
                        autohide: shell::taskbar_autohide(),
                        power_confirm: !s.config.power_no_confirm,
                        alt_tab: !s.config.alt_tab_off,
                        admin_keys: switcher::helper().is_some(),
                    }
                } else {
                    ui::ScreenView::default()
                },
                color: ui::ColorView {
                    auto: s.config.theme.auto,
                    tint: s.config.theme.auto_tint,
                    tinted: tinted(s),
                    bright: s.bright,
                    target: ss.target,
                    hsv: ss.hsv,
                },
            }
        });
        let stats = s.stats.text();
        let view = View {
            search: &s.search,
            stats: &stats,
            apps: tiles,
            layout_rows,
            webs,
            all_webs,
            hint,
            power_open: s.power_open,
            power_armed: s.power_armed,
            hover: s.hover,
            focus: s.focus,
            settings,
            ghost,
            app_scroll: s.app_scroll,
            merge: s.merge.filter(|m| m.1).map(|m| m.0),
            folder,
            pal: palette(s),
            wins: s.wins.iter().map(|e| WinTile { title: &e.title, icon: e.icon.as_ref(), aspect: e.aspect, iconic: e.iconic }).collect(),
            win_sel: s.win_sel,
            place: Block::ALL.map(|b| s.config.place.get(b.key()).copied()),
            bundles: s.config.bundles.iter().map(|b| b.label()).collect(),
            mem: s.mem.as_ref().map(|m| MemView {
                totals: m.totals,
                rows: m.rows.iter().map(|p| (p.name.as_str(), p.gb, !p.windows.is_empty(), m.armed.as_deref() == Some(p.name.as_str()))).collect(),
            }),
            mem_warn: s.stats.mem_warn,
            edit: s.edit.is_some(),
            edit_drag: s.edit.as_ref().and_then(|e| e.drag.map(|d| d.0)),
            edit_snap: s.edit.as_ref().is_some_and(|e| e.snap),
        };
        UI.with(|u| u.borrow_mut().as_mut().map(|ui| (ui.draw(&view), ui.dpi()))).map(|(out, dpi)| (out, dpi, shown, web_idx, row_ids, folder_ids, need))
    });
    let Some((out, dpi, tile_ids, web_idx, row_ids, folder_ids, need)) = result else { return };
    if !out.ok {
        hide_launcher(hwnd, "描く先が使えなくなった");
        return;
    }
    // 見えている物のうち、アイコンがまだ無い物を頼む
    let rows_need: Vec<String> = row_ids
        .get(out.rows_drawn.clone())
        .map(|r| r.iter().filter(|id| !id.starts_with("web:")).cloned().collect())
        .unwrap_or_default();
    request_icons(&need, main_px(dpi));
    request_icons(&rows_need, row_px(dpi));
    move_ime(hwnd, out.caret, dpi);
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.tile_rects = if s.folder_open.is_some() { out.folder_tiles } else { out.tiles };
        s.hits = out.hits;
        s.tile_ids = tile_ids;
        s.folder_ids = folder_ids;
        s.folder_box = out.folder_box;
        s.web_idx = web_idx;
        s.row_ids = row_ids;
        s.list_h = out.list_h;
        s.app_rows = out.app_rows;
        s.app_scroll = s.app_scroll.min(out.app_rows.saturating_sub(ui::MAX_ROWS));
        s.pick_rects = out.pick;
        s.thumb_rects = out.thumbs;
        s.block_rects = out.blocks;
        s.screen_dip = out.screen;
    });
    sync_thumbs(hwnd);
}

// ───────── アプリの並べ替え(長押しでつかむ) ─────────

// ───────── 配置の編集(塊をドラッグで動かす) ─────────

/// 配置の編集を終える(場所は動かすたびに保存済み)
fn end_edit() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.edit.take().is_some() {
            s.config.save();
        }
    });
    unsafe {
        let _ = ReleaseCapture();
    }
    log("配置の編集を終えた");
}

fn edit_click(hwnd: HWND, hit: Option<Hit>, x: f32, y: f32) {
    match hit {
        Some(Hit::EditDone) => end_edit(),
        Some(Hit::EditReset) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.config.place.clear();
            s.config.save();
            log("配置を元に戻した");
        }),
        Some(Hit::Block(b)) => {
            STATE.with(|st| {
                let mut guard = st.borrow_mut();
                let s: &mut State = &mut guard;
                let Some(r) = s.block_rects.iter().find(|(k, _)| *k == b).map(|(_, r)| *r) else { return };
                let before = s.config.place.get(b.key()).copied();
                if let Some(e) = s.edit.as_mut() {
                    // つかんだ所と、塊の(真ん中, 上端)のずれ。動かしている間はこのずれを保つ
                    e.drag = Some((b, x - (r.left + r.right) / 2.0, y - r.top, before));
                }
            });
            unsafe { SetCapture(hwnd) };
        }
        _ => {}
    }
    redraw(hwnd);
}

/// つかんだ塊を動かす。置き場所は画面に対する割合で持つ(解像度が変わっても同じ辺りに出る)
fn edit_move(hwnd: HWND, x: f32, y: f32) {
    STATE.with(|st| {
        let mut guard = st.borrow_mut();
        let s: &mut State = &mut guard;
        let (w, h) = s.screen_dip;
        let Some(e) = s.edit.as_mut() else { return };
        let Some((b, dx, dy, _)) = e.drag else { return };
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let (bw, bh) = s.block_rects.iter().find(|(k, _)| *k == b).map(|(_, r)| (r.right - r.left, r.bottom - r.top)).unwrap_or((0.0, 0.0));
        let m = 8.0;
        let mut cx = (x - dx).clamp(m + bw / 2.0, (w - m - bw / 2.0).max(m + bw / 2.0));
        let top = (y - dy).clamp(m, (h - m - bh).max(m));
        e.snap = (cx - w / 2.0).abs() < SNAP_DIP;
        if e.snap {
            cx = w / 2.0;
        }
        s.config.place.insert(b.key().to_string(), (cx / w, top / h));
    });
    redraw(hwnd);
}

/// つかむ(並べ替えは、検索していない時だけ)
fn begin_drag(hwnd: HWND, x: f32, y: f32) {
    let started = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some((i, _, _)) = s.press.take() else { return false };
        s.press_sub = None;
        let in_folder = s.folder_open.is_some();
        if !in_folder && !s.search.is_empty() {
            return false;
        }
        let list = if in_folder { &s.folder_ids } else { &s.tile_ids };
        let Some(id) = list.get(i).cloned() else { return false };
        s.drag = Some((id, i, x, y));
        true
    });
    unsafe {
        let _ = KillTimer(hwnd, TIMER_LONG);
    }
    if started {
        log("並べ替え: つかんだ");
        redraw(hwnd);
    }
}

/// つかんだまま動かした。他のアプリのアイコンに重ねたら(少し待つと)フォルダーを作る印、
/// それ以外は一番近い場所を行き先にする(止まってから動かす)
fn drag_move(hwnd: HWND, x: f32, y: f32) {
    // タイマーをどうするか: Some(true) = 始める, Some(false) = 止める
    let (merge_t, reorder_t) = STATE.with(|st| {
        let mut guard = st.borrow_mut();
        let s: &mut State = &mut guard;
        let in_folder = s.folder_open.is_some();
        if in_folder {
            s.drag_out = !ui::contains(&s.folder_box, x, y);
        }
        let Some(d) = s.drag.as_mut() else { return (None, None) };
        d.2 = x;
        d.3 = y;
        let ghost_at = d.1;
        // フォルダーの中・フォルダーをつかんでいる時は、フォルダーを作らない。
        // 重ねたとみなす範囲は、アイコンより一回り広く(名前の所も少し含む)
        let over = if in_folder || is_folder(&d.0) {
            None
        } else {
            s.tile_rects
                .iter()
                .find(|(_, b, i)| *i != ghost_at && x >= b.left - 12.0 && x < b.right + 12.0 && y >= b.top - 10.0 && y < b.bottom + 14.0)
                .map(|t| t.2)
        };
        if let Some(j) = over {
            let reorder_t = s.reorder.take().map(|_| false);
            if s.merge.map(|m| m.0) != Some(j) {
                s.merge = Some((j, false));
                return (Some(true), reorder_t);
            }
            return (None, reorder_t);
        }
        let merge_t = s.merge.take().map(|_| false);
        let mut reorder_t = None;
        if !(in_folder && s.drag_out) {
            let dist = |r: &D2D_RECT_F| {
                let (cx, cy) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
                (cx - x).powi(2) + (cy - y).powi(2)
            };
            // 見えている段のアプリだけが候補(並びの中の位置で持つ)
            if let Some(best) = s.tile_rects.iter().min_by(|a, b| dist(&a.0).total_cmp(&dist(&b.0))).map(|t| t.2) {
                if best == d.1 {
                    reorder_t = s.reorder.take().map(|_| false);
                } else if s.reorder != Some(best) {
                    s.reorder = Some(best);
                    reorder_t = Some(true);
                }
            }
        }
        (merge_t, reorder_t)
    });
    unsafe {
        for (t, id, ms_) in [(merge_t, TIMER_MERGE, MERGE_MS), (reorder_t, TIMER_REORDER, REORDER_MS)] {
            match t {
                Some(true) => {
                    SetTimer(hwnd, id, ms_, None);
                }
                Some(false) => {
                    let _ = KillTimer(hwnd, id);
                }
                None => {}
            }
        }
    }
    redraw(hwnd);
}

/// 並びの中で at の物を to へ動かす
fn moved(mut order: Vec<String>, at: usize, to: Option<usize>) -> Vec<String> {
    if let Some(to) = to {
        if !order.is_empty() {
            let a = order.remove(at.min(order.len() - 1));
            order.insert(to.min(order.len()), a);
        }
    }
    order
}

/// 見た目の並びを保存する。並びに出ていない物(一覧に無いアプリなど)は後ろに残す
fn commit_order(s: &mut State, mut order: Vec<String>) {
    for id in &s.config.pinned {
        if !order.contains(id) {
            order.push(id.clone());
        }
    }
    s.config.pinned = order;
}

/// 離した: 並べ替え中なら確定して保存(フォルダー作り・フォルダーから出すも)、そうでなければ押した物を起動か開く
fn on_button_up(hwnd: HWND) {
    // 塊を動かし終えたら保存
    let dropped = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let d = s.edit.as_mut().and_then(|e| {
            e.snap = false;
            e.drag.take()
        });
        if let Some((b, ..)) = d {
            s.config.save();
            let at = s.config.place.get(b.key()).copied();
            log(&format!("塊を動かした: {} → {:?}", b.key(), at));
        }
        d.is_some()
    });
    if dropped {
        unsafe {
            let _ = ReleaseCapture();
        }
        return redraw(hwnd);
    }
    // 色選びのドラッグを終えたら保存(動かしている間は書かない)
    if STATE.with(|s| s.borrow_mut().pick_drag.take()).is_some() {
        unsafe {
            let _ = ReleaseCapture();
        }
        STATE.with(|s| s.borrow().config.save());
        return;
    }
    unsafe {
        let _ = KillTimer(hwnd, TIMER_LONG);
        let _ = KillTimer(hwnd, TIMER_MERGE);
        let _ = KillTimer(hwnd, TIMER_REORDER);
        let _ = ReleaseCapture();
    }
    let (press, sub, drag, merge, folder, out, reorder) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let out = std::mem::take(&mut s.drag_out);
        let reorder = s.reorder.take();
        (s.press.take(), s.press_sub.take(), s.drag.take(), s.merge.take(), s.folder_open.clone(), out, reorder)
    });
    if let Some((id, at, _, _)) = drag {
        let what = STATE.with(|st| {
            let mut guard = st.borrow_mut();
            let s: &mut State = &mut guard;
            let what = if let Some(fid) = &folder {
                let what = if out {
                    s.config.take_out(fid, &id);
                    "フォルダーから出した"
                } else {
                    // 止まるのを待っていた行き先があれば、そこへ
                    let mut order = moved(s.folder_ids.clone(), at, reorder);
                    if let Some(f) = s.config.folders.get_mut(fid) {
                        for a in &f.apps {
                            if !order.contains(a) {
                                order.push(a.clone());
                            }
                        }
                        f.apps = order;
                    }
                    "フォルダーの中を並べ替えた"
                };
                // 1個だけになってフォルダーが無くなったら閉じる
                if !s.config.folders.contains_key(fid) {
                    s.folder_open = None;
                    s.focus = Field::Main;
                }
                what
            } else if let Some((j, ready)) = merge {
                if ready {
                    if let Some(t) = s.tile_ids.get(j).cloned() {
                        s.config.merge(&id, &t);
                    }
                    "フォルダーにまとめた"
                } else {
                    // 待たずに離した: その場所へ並べ替え
                    let order = moved(s.tile_ids.clone(), at, Some(j));
                    commit_order(s, order);
                    "並べ替えた"
                }
            } else {
                // 止まるのを待っていた行き先があれば、そこへ
                let order = moved(s.tile_ids.clone(), at, reorder);
                commit_order(s, order);
                "並べ替えた"
            };
            s.config.save();
            what
        });
        log(&format!("並べ替え: {what}(保存した)"));
        redraw(hwnd);
        return;
    }
    let Some((i, _, _)) = press else { return };
    enum Act {
        Launch(String),
        Open(String),
    }
    let act = STATE.with(|s| {
        let s = s.borrow();
        if folder.is_some() {
            return s.folder_ids.get(i).cloned().map(Act::Launch);
        }
        let id = s.tile_ids.get(i).cloned()?;
        if let Some(k) = sub {
            folder_apps(&s, &id).get(k).cloned().map(Act::Launch)
        } else if is_folder(&id) {
            Some(Act::Open(id))
        } else {
            Some(Act::Launch(id))
        }
    });
    match act {
        Some(Act::Launch(id)) => launch_app(hwnd, &id),
        Some(Act::Open(id)) => {
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                s.folder_open = Some(id);
                s.focus = Field::Main;
                s.power_open = false;
            });
            redraw(hwnd);
        }
        None => {}
    }
}

/// フォルダーを閉じる(名前が空なら「フォルダー」に戻して保存)
fn close_folder() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(fid) = s.folder_open.take() {
            if let Some(f) = s.config.folders.get_mut(&fid) {
                let name = f.name.trim().to_string();
                f.name = if name.is_empty() { "フォルダー".into() } else { name };
            }
            s.config.save();
        }
        if s.focus == Field::FolderName {
            s.focus = Field::Main;
        }
    });
}

/// IME の変換中の文字を、文字を入れている欄の文字の終わりに出す
fn move_ime(hwnd: HWND, caret: (f32, f32), dpi: f32) {
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.is_invalid() {
            return;
        }
        let k = dpi / 96.0;
        let form = COMPOSITIONFORM {
            dwStyle: CFS_POINT,
            ptCurrentPos: POINT { x: (caret.0 * k) as i32, y: (caret.1 * k) as i32 },
            rcArea: RECT::default(),
        };
        let _ = ImmSetCompositionWindow(himc, &form);
        let _ = ImmReleaseContext(hwnd, himc);
    }
}

// ───────── 操作 ─────────

fn hit_at(x: f32, y: f32) -> Option<Hit> {
    STATE.with(|s| s.borrow().hits.iter().rev().find(|(r, _)| ui::contains(r, x, y)).map(|(_, h)| *h))
}

/// マウスの位置(窓の中のピクセル)を DIP にする
fn to_dip(lp: LPARAM) -> (f32, f32) {
    let x = (lp.0 & 0xFFFF) as i16 as f32;
    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32;
    let k = 96.0 / STATE.with(|s| s.borrow().dpi);
    (x * k, y * k)
}

fn launch_app(hwnd: HWND, id: &str) {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    let ok = apps::launch(id);
    log(&format!("起動 {id}: {}", if ok { "成功" } else { "失敗" }));
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.config.launched.insert(id.to_string()) {
            s.config.save();
        }
    });
    hide_launcher(hwnd, "アプリを起動");
}

/// セットをまとめて開く。今この PC に無いアプリと、消した Web ピンは飛ばす
fn open_bundle(hwnd: HWND, i: usize) {
    let found = STATE.with(|st| {
        let mut guard = st.borrow_mut();
        let s: &mut State = &mut guard;
        let b = s.config.bundles.get(i)?.clone();
        let ids: Vec<String> = b.apps.iter().filter(|id| s.apps.iter().any(|a| &a.id == *id)).cloned().collect();
        let urls: Vec<String> = b.webs.iter().filter(|u| s.config.webs.iter().any(|w| &w.url == *u)).cloned().collect();
        let before = s.config.launched.len();
        s.config.launched.extend(ids.iter().cloned());
        if s.config.launched.len() != before {
            s.config.save();
        }
        Some((b.label().to_string(), ids, urls))
    });
    let Some((name, ids, urls)) = found else { return };
    log(&format!("セット「{name}」: アプリ {}・Web {}", ids.len(), urls.len()));
    if ids.is_empty() && urls.is_empty() {
        // 空のセット: 中身を選ぶ画面を出す
        edit_bundle(i);
        return redraw(hwnd);
    }
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    send(Req::Open(ids, urls));
    hide_launcher(hwnd, "セットを開く");
}

/// 設定を開いて、セットの中身を選ぶ画面にする
fn edit_bundle(i: usize) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(b) = s.config.bundles.get(i).cloned() else { return };
        let mut ss = SetState::new(4);
        ss.bundle = Some(i);
        ss.chosen = b.apps.iter().cloned().chain(b.webs.iter().map(|u| format!("web:{u}"))).collect();
        s.settings = Some(ss);
        s.set_query.clear();
        s.focus = Field::SetSearch;
    });
}

/// 新しいセットを作って、中身を選ぶ画面へ
fn add_bundle() {
    let i = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let name = s.bundle_name.trim().to_string();
        if name.is_empty() {
            return None;
        }
        s.config.bundles.push(Bundle { name, ..Default::default() });
        s.config.save();
        s.bundle_name.clear();
        Some(s.config.bundles.len() - 1)
    });
    if let Some(i) = i {
        edit_bundle(i);
    }
}

/// セットの一覧へ戻る
fn bundle_back() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.settings = Some(SetState::new(4));
        s.set_query.clear();
        s.focus = Field::BundleName;
    });
}

/// メモリの内訳の「閉じる」: 1回目は確認、2回目でそのアプリの窓を全部閉じるように頼む
fn mem_close(i: usize) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(m) = s.mem.as_mut() else { return };
        let Some(p) = m.rows.get(i) else { return };
        if m.armed.as_deref() != Some(p.name.as_str()) {
            m.armed = Some(p.name.clone());
            return;
        }
        let n = p.windows.iter().filter(|h| switcher::close_window(**h)).count();
        log(&format!("メモリの内訳から閉じる: {}({} 個の窓のうち {n} 個に頼んだ)", p.name, p.windows.len()));
        m.armed = None;
    });
}

fn open_web(hwnd: HWND, i: usize) {
    let url = STATE.with(|s| s.borrow().config.webs.get(i).map(|w| w.url.clone()));
    if let Some(url) = url {
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        }
        let ok = apps::open_url(&url);
        log(&format!("Web を開く {url}: {}", if ok { "成功" } else { "失敗" }));
    }
    hide_launcher(hwnd, "Web を開く");
}

// ───────── 色(⚙ の「色」タブ) ─────────

/// 開いている間に下の画面を読み直す(動く壁紙の色が変わっても追う)。1秒ごと。
/// 画面にはランチャー自身も写るので、自分が描いた分を差し引いて下の色を戻す(ui::Ui::read_under_live)。
/// ランチャーは撮影から外さない(配信や録画にも写るように。ユーザーの希望)
fn follow_under() {
    let (go, was) = STATE.with(|s| {
        let s = s.borrow();
        (s.visible && s.config.theme.auto && std::env::var("WL_TEST_BRIGHT").is_err(), s.bright)
    });
    if !go {
        return;
    }
    let t = Instant::now();
    let Some(u) = UI.with(|u| u.borrow().as_ref().and_then(|ui| ui.read_under_live())) else { return };
    // 境目の近くで行ったり来たりしないよう、切り替える明るさに幅を持たせる
    let bright = if was { u.luma > BRIGHT_LUMA - 0.04 } else { u.luma > BRIGHT_LUMA + 0.04 };
    if std::env::var("WL_TEST_FOLLOW").is_ok() {
        log(&format!("読み直し: 明るさ {:.2} 平均 #{:06X} 色み {:?}({:.1} ms)", u.luma, u.avg, u.hue.map(|h| h.round()), ms(t)));
    }
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.under = u;
        s.bright = bright;
    });
}

/// 実際に使う色(自動の時は壁紙の明るさで決めた色)
fn palette(s: &State) -> ui::Palette {
    let t = &s.config.theme;
    let (mut fg, veil) = t.resolved(s.bright);
    let mut accent = t.accent;
    if tinted(s) {
        if let Some(h) = s.under.hue {
            // 文字の後ろの色 = 下の画面の平均に幕を重ねた色。それと見分けやすい色を選ぶ
            let bg = ui::mix(s.under.avg, veil, t.veil_alpha.max(0.02));
            (fg, accent) = ui::tint_colors(h, bg, s.bright);
        }
    }
    ui::Palette { fg, veil, veil_alpha: t.veil_alpha, accent }
}

/// 下の画面の色みを取り入れているか(自動で、色みを取り入れる設定で、下の画面に色みがある)
fn tinted(s: &State) -> bool {
    let t = &s.config.theme;
    t.auto && t.auto_tint && s.under.hue.is_some()
}

/// 色選びの位置を、今変えている物の色に合わせる
fn sync_pick(s: &mut State) {
    let p = palette(s);
    if let Some(ss) = s.settings.as_mut() {
        ss.hsv = ui::rgb_to_hsv([p.fg, p.veil, p.accent][ss.target.min(2)]);
    }
}

/// 今変えている物(文字・幕・強調)に色を入れる。文字か幕を変えたら自動は切る
fn set_color(s: &mut State, c: u32) {
    let target = s.settings.as_ref().map_or(0, |ss| ss.target);
    let p = palette(s);
    let was_tinted = tinted(s);
    let t = &mut s.config.theme;
    if target < 2 && t.auto {
        // 自動で決めていた色を出発点にする(他の色が急に変わらないように)
        t.text = p.fg;
        t.veil = p.veil;
        t.accent = p.accent;
        t.auto = false;
    } else if target == 2 && was_tinted {
        // 強調を自分で選んだら、色みの取り入れは切る(文字と幕の自動は残す)
        t.auto_tint = false;
    }
    match target {
        0 => t.text = c,
        1 => t.veil = c,
        _ => t.accent = c,
    }
}

/// 色の四角・色相の帯・濃さの帯の、マウスの位置の値にする
fn pick_at(h: Hit, x: f32, y: f32) {
    STATE.with(|st| {
        let mut guard = st.borrow_mut();
        let s: &mut State = &mut guard;
        let [sq, hb, al] = s.pick_rects;
        let frac = |v: f32, a: f32, b: f32| if b > a { ((v - a) / (b - a)).clamp(0.0, 1.0) } else { 0.0 };
        if h == Hit::ThemeAlpha {
            s.config.theme.veil_alpha = (frac(x, al.left, al.right) * 0.8 * 100.0).round() / 100.0;
            return;
        }
        let Some(ss) = s.settings.as_mut() else { return };
        let (mut hue, mut sat, mut val) = ss.hsv;
        if h == Hit::ThemeSV {
            sat = frac(x, sq.left, sq.right);
            val = 1.0 - frac(y, sq.top, sq.bottom);
        } else {
            hue = frac(y, hb.top, hb.bottom) * 360.0;
        }
        ss.hsv = (hue, sat, val);
        set_color(s, ui::hsv_to_rgb(hue, sat, val));
    });
}

fn close_settings() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.settings = None;
        s.pick_drag = None;
        s.focus = Field::Main;
        s.set_query.clear();
        // 設定画面用の小さいアイコンは捨てる
        let px = main_px(s.dpi);
        s.icons.retain(|(_, p), _| *p == px);
    });
}

fn add_web() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let mut url = s.web_url.trim().to_string();
        if url.is_empty() {
            return;
        }
        if !url.contains("://") {
            url = format!("https://{url}");
        }
        let mut name = s.web_name.trim().to_string();
        if name.is_empty() {
            name = url.split("://").nth(1).unwrap_or(&url).split('/').next().unwrap_or(&url).to_string();
        }
        s.config.webs.push(Web { name, url });
        s.config.save();
        s.web_name.clear();
        s.web_url.clear();
        s.focus = Field::WebName;
    });
}

fn on_click(hwnd: HWND, x: f32, y: f32) {
    let hit = hit_at(x, y);
    if STATE.with(|s| s.borrow().edit.is_some()) {
        return edit_click(hwnd, hit, x, y);
    }
    // Alt+Tab で開いている時に、窓以外(検索欄・⚙・⏻・アプリなど)を押したら、ランチャーを固定する
    // (Alt を離しても切り替えず、閉じない)
    if hit.is_some_and(|h| !matches!(h, Hit::Win(_))) && STATE.with(|s| s.borrow().alt_mode) {
        pin_launcher(hwnd);
    }
    let power_was_open = STATE.with(|s| s.borrow().power_open);
    // 電源の項目を開いている時は、項目以外を押したら閉じるだけ
    if power_was_open && !matches!(hit, Some(Hit::PowerItem(_)) | Some(Hit::Power)) {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.power_open = false;
            s.power_armed = None;
        });
        if hit.is_none() {
            redraw(hwnd);
            return;
        }
    }
    match hit {
        None => {
            STATE.with(|s| s.borrow_mut().closed_by_click = Some(Instant::now()));
            hide_launcher(hwnd, "クリック");
            return;
        }
        Some(Hit::App(i)) | Some(Hit::FolderApp(i)) | Some(Hit::BigApp(i, _)) => {
            // 起動は離した時。押したままなら長押しで並べ替え
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                s.press = Some((i, x, y));
                s.press_sub = if let Some(Hit::BigApp(_, k)) = hit { Some(k) } else { None };
            });
            unsafe {
                SetTimer(hwnd, TIMER_LONG, LONG_MS, None);
                SetCapture(hwnd);
            }
            return;
        }
        Some(Hit::Web(i)) => {
            if let Some(j) = STATE.with(|s| s.borrow().web_idx.get(i).copied()) {
                open_web(hwnd, j);
            }
            return;
        }
        Some(Hit::PowerItem(i)) => {
            // 再起動とシャットダウンは、1回目は「もう一度押すと…」にするだけ(設定で確認しないこともできる)
            let wait = STATE.with(|s| {
                let mut s = s.borrow_mut();
                let need = ui::power_needs_confirm(i) && !s.config.power_no_confirm && s.power_armed != Some(i);
                s.power_armed = if need { Some(i) } else { None };
                need
            });
            if wait {
                redraw(hwnd);
                return;
            }
            if i == 4 {
                log("ランチャーを終了");
                hide_launcher(hwnd, "終了");
                unsafe { PostQuitMessage(0) };
                return;
            }
            hide_launcher(hwnd, ui::POWER_ITEMS[i]);
            log(&format!("電源: {}", ui::POWER_ITEMS[i]));
            power::run(i);
            return;
        }
        Some(Hit::Bundle(i)) => return open_bundle(hwnd, i),
        Some(Hit::Mem) => STATE.with(|s| s.borrow_mut().mem = Some(MemState::read(None))),
        Some(Hit::MemOutside) | Some(Hit::MemX) => STATE.with(|s| s.borrow_mut().mem = None),
        Some(Hit::MemBox) => STATE.with(|s| {
            if let Some(m) = s.borrow_mut().mem.as_mut() {
                m.armed = None;
            }
        }),
        Some(Hit::MemClose(i)) => mem_close(i),
        Some(Hit::BundleName) => STATE.with(|s| s.borrow_mut().focus = Field::BundleName),
        Some(Hit::BundleRename) => STATE.with(|s| s.borrow_mut().focus = Field::BundleRename),
        Some(Hit::BundleAdd) => add_bundle(),
        Some(Hit::BundleEdit(i)) => edit_bundle(i),
        Some(Hit::BundleBack) => bundle_back(),
        Some(Hit::BundleDel(i)) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            if i < s.config.bundles.len() {
                s.config.bundles.remove(i);
                s.config.save();
            }
        }),
        Some(Hit::AppsUp) => return scroll_apps(hwnd, -1),
        Some(Hit::AppsDown) => return scroll_apps(hwnd, 1),
        Some(Hit::Power) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.power_open = !power_was_open;
            s.power_armed = None;
        }),
        Some(Hit::Gear) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.settings = Some(SetState::new(0));
            s.focus = Field::SetSearch;
        }),
        Some(Hit::SetOutside) | Some(Hit::SetClose) => close_settings(),
        Some(Hit::ShellLayout) => {
            close_settings();
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                s.power_open = false;
                s.power_armed = None;
                s.hover = None;
                s.edit = Some(EditState::default());
            });
            log("配置の編集を始めた");
        }
        // 配置の編集中の物は edit_click で扱う
        Some(Hit::Block(_) | Hit::EditBar | Hit::EditReset | Hit::EditDone) => {}
        Some(Hit::SetBox) => {}
        Some(Hit::FolderOutside) => close_folder(),
        Some(Hit::FolderBox) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            if s.focus == Field::FolderName {
                s.focus = Field::Main;
                s.config.save();
            }
        }),
        Some(Hit::FolderName) => STATE.with(|s| s.borrow_mut().focus = Field::FolderName),
        Some(Hit::FolderSize) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            if let Some(fid) = s.folder_open.clone() {
                if let Some(f) = s.config.folders.get_mut(&fid) {
                    f.big = !f.big;
                }
                s.config.save();
            }
        }),
        Some(Hit::SetTab(t)) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            if let Some(ss) = s.settings.as_mut() {
                ss.tab = t;
                ss.bundle = None;
                ss.scroll = 0.0;
            }
            s.set_query.clear();
            s.focus = match t {
                0 => Field::SetSearch,
                1 => Field::WebName,
                4 => Field::BundleName,
                _ => Field::Main,
            };
            sync_pick(&mut s);
        }),
        Some(Hit::ThemeAuto) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.config.theme.auto = !s.config.theme.auto;
            s.config.save();
            sync_pick(&mut s);
        }),
        Some(Hit::ThemeTint) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.config.theme.auto_tint = !s.config.theme.auto_tint;
            s.config.save();
            sync_pick(&mut s);
        }),
        Some(Hit::ShellIcons) => {
            let hidden = shell::icons_visible() == Some(false);
            shell::set_icons_visible(hidden);
            log(&format!("デスクトップのアイコン: {}", if hidden { "見せる" } else { "隠す" }));
        }
        Some(Hit::ShellAutostart) => {
            let on = !shell::autostart_enabled();
            let ok = shell::set_autostart(on);
            log(&format!("パソコンを立ち上げた時に起動: {on}({})", if ok { "できた" } else { "失敗" }));
        }
        Some(Hit::Win(i)) => {
            choose_win(hwnd, i, "クリック");
            return;
        }
        Some(Hit::WinClose(i)) => {
            close_win(hwnd, i, "×");
            return;
        }
        Some(Hit::Search) => STATE.with(|s| s.borrow_mut().focus = Field::Main),
        Some(Hit::ShellAltTab) => {
            let on = STATE.with(|s| {
                let mut s = s.borrow_mut();
                s.config.alt_tab_off = !s.config.alt_tab_off;
                s.config.save();
                !s.config.alt_tab_off
            });
            if switcher::helper().is_some() {
                // 管理者の見張り役が動いている時は、そちらに伝える
                switcher::helper_enable(on);
            } else if on {
                switcher::start_hook(hwnd);
            } else {
                switcher::stop_hook();
            }
            log(&format!(
                "Alt+Tab でランチャーを開く: {on}(横取り {})",
                if switcher::helper().is_some() { "管理者の見張り役" } else if switcher::hook_running() { "動いている" } else { "止まっている" }
            ));
        }
        Some(Hit::ShellAdminKeys) => {
            if !STATE.with(|s| s.borrow().config.alt_tab_off) {
                register_admin_keys(hwnd, switcher::helper().is_none());
            }
        }
        Some(Hit::ShellConfirm) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.config.power_no_confirm = !s.config.power_no_confirm;
            s.config.save();
        }),
        Some(Hit::ShellTaskbar) => {
            let on = !shell::taskbar_autohide();
            shell::set_taskbar_autohide(on);
            log(&format!("タスクバーを自動で隠す: {on}"));
        }
        Some(Hit::ThemeTarget(i)) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            if let Some(ss) = s.settings.as_mut() {
                ss.target = i;
            }
            sync_pick(&mut s);
        }),
        Some(Hit::ThemeSwatch(k)) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            let c = ui::SWATCHES[k];
            set_color(&mut s, c);
            if let Some(ss) = s.settings.as_mut() {
                ss.hsv = ui::rgb_to_hsv(c);
            }
            s.config.save();
        }),
        Some(Hit::ThemeReset) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.config.theme = config::Theme::default();
            s.config.save();
            sync_pick(&mut s);
        }),
        Some(h @ (Hit::ThemeSV | Hit::ThemeHue | Hit::ThemeAlpha)) => {
            // 押した所の色にして、そのままドラッグで動かせるようにする
            STATE.with(|s| s.borrow_mut().pick_drag = Some(h));
            unsafe { SetCapture(hwnd) };
            pick_at(h, x, y);
        }
        Some(Hit::SetSearch) => STATE.with(|s| s.borrow_mut().focus = Field::SetSearch),
        Some(Hit::WebName) => STATE.with(|s| s.borrow_mut().focus = Field::WebName),
        Some(Hit::WebUrl) => STATE.with(|s| s.borrow_mut().focus = Field::WebUrl),
        Some(Hit::WebAdd) => add_web(),
        Some(Hit::WebDel(i)) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            if i < s.config.webs.len() {
                s.config.webs.remove(i);
                s.config.save();
            }
        }),
        Some(Hit::Toggle(i)) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            if let Some(id) = s.row_ids.get(i).cloned() {
                match s.settings.as_ref().and_then(|ss| ss.bundle) {
                    Some(b) => {
                        if let Some(b) = s.config.bundles.get_mut(b) {
                            b.toggle(&id);
                        }
                    }
                    None => s.config.toggle_pin(&id),
                }
                s.config.save();
            }
        }),
    }
    redraw(hwnd);
}

fn on_mouse_move(hwnd: HWND, x: f32, y: f32) {
    if STATE.with(|s| s.borrow().edit.as_ref().is_some_and(|e| e.drag.is_some())) {
        return edit_move(hwnd, x, y);
    }
    if let Some(h) = STATE.with(|s| s.borrow().pick_drag) {
        pick_at(h, x, y);
        return redraw(hwnd);
    }
    let (press, dragging) = STATE.with(|s| {
        let s = s.borrow();
        (s.press, s.drag.is_some())
    });
    if dragging {
        return drag_move(hwnd, x, y);
    }
    if let Some((_, px, py)) = press {
        if (x - px).hypot(y - py) > DRAG_START {
            begin_drag(hwnd, x, y);
            return drag_move(hwnd, x, y);
        }
        return;
    }
    let hit = hit_at(x, y);
    let changed = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let changed = s.hover != hit;
        s.hover = hit;
        changed
    });
    if changed {
        redraw(hwnd);
    }
}

/// アプリの段を送る(+1 で下へ)
fn scroll_apps(hwnd: HWND, step: i32) {
    let changed = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let max = s.app_rows.saturating_sub(ui::MAX_ROWS) as i32;
        let next = (s.app_scroll as i32 + step).clamp(0, max) as usize;
        let changed = next != s.app_scroll;
        s.app_scroll = next;
        changed
    });
    if changed {
        // 並べ替え中なら、送った先の段で行き先を選び直す
        let d = STATE.with(|s| s.borrow().drag.as_ref().map(|d| (d.2, d.3)));
        redraw(hwnd);
        if let Some((x, y)) = d {
            drag_move(hwnd, x, y);
        }
    }
}

fn on_wheel(hwnd: HWND, delta: i16) {
    if STATE.with(|s| s.borrow().folder_open.is_some() || s.borrow().mem.is_some()) {
        return;
    }
    // 設定画面を開いていなければ、アプリの段を送る
    if STATE.with(|s| s.borrow().settings.is_none()) {
        let steps = STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.wheel_acc += delta as i32;
            let steps = s.wheel_acc / 120;
            s.wheel_acc -= steps * 120;
            steps
        });
        if steps != 0 {
            scroll_apps(hwnd, -steps); // ホイールを奥へ回す(正の値)と上へ
        }
        return;
    }
    let changed = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let max = (s.row_ids.len() as f32 * ui::ROW_H - s.list_h).max(0.0);
        let Some(ss) = s.settings.as_mut() else { return false };
        if ss.tab != 0 && ss.bundle.is_none() {
            return false;
        }
        let next = (ss.scroll - delta as f32 / 120.0 * ui::ROW_H * 3.0).clamp(0.0, max);
        let changed = next != ss.scroll;
        ss.scroll = next;
        changed
    });
    if changed {
        redraw(hwnd);
    }
}

/// 文字を入れている欄の文字列を書き換える
fn with_field<R>(f: impl FnOnce(&mut String) -> R) -> R {
    STATE.with(|st| {
        let mut guard = st.borrow_mut();
        let s: &mut State = &mut guard;
        let target = match s.focus {
            Field::Main => &mut s.search,
            Field::SetSearch => &mut s.set_query,
            Field::WebName => &mut s.web_name,
            Field::WebUrl => &mut s.web_url,
            Field::BundleName => &mut s.bundle_name,
            Field::BundleRename => match s.settings.as_ref().and_then(|ss| ss.bundle).and_then(|i| s.config.bundles.get_mut(i)) {
                Some(b) => &mut b.name,
                None => &mut s.bundle_name,
            },
            Field::FolderName => {
                let fid = s.folder_open.clone().unwrap_or_default();
                match s.config.folders.get_mut(&fid) {
                    Some(fo) => &mut fo.name,
                    None => &mut s.search,
                }
            }
        };
        f(target)
    })
}

/// クリップボードの文字を読む
fn clipboard_text(hwnd: HWND) -> Option<String> {
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        OpenClipboard(hwnd).ok()?;
        let text = GetClipboardData(CF_UNICODETEXT).ok().and_then(|h| {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            let mut n = 0;
            while *p.add(n) != 0 {
                n += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(g);
            Some(s)
        });
        let _ = CloseClipboard();
        text
    }
}

fn on_enter(hwnd: HWND) {
    let focus = STATE.with(|s| s.borrow().focus);
    match focus {
        Field::Main => {
            let (app, web) = STATE.with(|s| {
                let s = s.borrow();
                (s.tile_ids.first().cloned(), s.web_idx.first().copied())
            });
            if let Some(id) = app {
                launch_app(hwnd, &id);
            } else if let Some(i) = web {
                open_web(hwnd, i);
            }
        }
        Field::WebName => {
            STATE.with(|s| s.borrow_mut().focus = Field::WebUrl);
            redraw(hwnd);
        }
        Field::WebUrl => {
            add_web();
            redraw(hwnd);
        }
        Field::FolderName => {
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                s.focus = Field::Main;
                s.config.save();
            });
            redraw(hwnd);
        }
        Field::BundleName => {
            add_bundle();
            redraw(hwnd);
        }
        Field::BundleRename => {
            STATE.with(|s| s.borrow_mut().focus = Field::SetSearch);
            redraw(hwnd);
        }
        Field::SetSearch => {}
    }
}

/// 文字が入力された(IME で確定した文字もここに来る)
fn on_char(hwnd: HWND, unit: u16) {
    // フォルダーを開いている時は、名前を書き換えている時だけ文字を受ける。設定の色タブでは受けない
    if STATE.with(|s| {
        let s = s.borrow();
        (s.folder_open.is_some() && s.focus != Field::FolderName) || s.settings.as_ref().is_some_and(|ss| matches!(ss.tab, 2 | 3)) || s.mem.is_some()
    }) {
        return;
    }
    match unit {
        0x0D => return on_enter(hwnd),
        0x09 => {
            // Tab: Web の名前 ↔ URL
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                s.focus = match s.focus {
                    Field::WebName => Field::WebUrl,
                    Field::WebUrl => Field::WebName,
                    f => f,
                };
            });
        }
        0x16 => {
            // Ctrl+V: 貼り付け(改行は除く)
            if let Some(t) = clipboard_text(hwnd) {
                let t: String = t.chars().filter(|c| !c.is_control()).collect();
                with_field(|f| f.push_str(&t));
            }
        }
        0x08 => {
            with_field(|f| {
                f.pop();
            });
        }
        0xD800..=0xDBFF => {
            STATE.with(|s| s.borrow_mut().pending_high = Some(unit));
            return;
        }
        0xDC00..=0xDFFF => {
            let high = STATE.with(|s| s.borrow_mut().pending_high.take());
            match high {
                Some(h) => {
                    let c = String::from_utf16_lossy(&[h, unit]);
                    with_field(|f| f.push_str(&c));
                }
                None => return,
            }
        }
        u if u < 0x20 || u == 0x7F => return, // その他の制御文字は文字として入れない
        u => {
            if let Some(c) = char::from_u32(u as u32) {
                with_field(|f| f.push(c));
            }
        }
    }
    // 検索が変わったら一覧を先頭へ
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.focus == Field::Main {
            s.app_scroll = 0;
        }
        if s.focus == Field::BundleRename {
            s.config.save();
        }
        if s.focus == Field::SetSearch {
            if let Some(ss) = s.settings.as_mut() {
                ss.scroll = 0.0;
            }
        }
    });
    redraw(hwnd);
}

fn on_escape(hwnd: HWND) {
    // 配置の編集中: つかんでいれば元の場所に戻す。つかんでいなければ編集を終える
    if STATE.with(|s| s.borrow().edit.is_some()) {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            let drag = s.edit.as_mut().and_then(|e| {
                e.snap = false;
                e.drag.take()
            });
            match drag {
                Some((b, _, _, before)) => match before {
                    Some(p) => {
                        s.config.place.insert(b.key().to_string(), p);
                    }
                    None => {
                        s.config.place.remove(b.key());
                    }
                },
                None => {
                    s.edit = None;
                    s.config.save();
                }
            }
        });
        unsafe {
            let _ = ReleaseCapture();
        }
        return redraw(hwnd);
    }
    // 並べ替え中なら、やめて元の並びに戻す
    let was_dragging = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.press = None;
        s.merge = None;
        s.reorder = None;
        s.drag_out = false;
        s.drag.take().is_some()
    });
    if was_dragging {
        unsafe {
            let _ = KillTimer(hwnd, TIMER_MERGE);
            let _ = KillTimer(hwnd, TIMER_REORDER);
            let _ = ReleaseCapture();
        }
        return redraw(hwnd);
    }
    enum Act {
        Mem,
        BundleBack,
        Settings,
        Rename,
        Folder,
        Power,
        Clear,
        Hide,
    }
    let act = STATE.with(|s| {
        let s = s.borrow();
        if s.mem.is_some() {
            Act::Mem
        } else if s.settings.as_ref().is_some_and(|ss| ss.bundle.is_some()) {
            Act::BundleBack
        } else if s.settings.is_some() {
            Act::Settings
        } else if s.focus == Field::FolderName {
            Act::Rename
        } else if s.folder_open.is_some() {
            Act::Folder
        } else if s.power_open {
            Act::Power
        } else if !s.search.is_empty() {
            Act::Clear
        } else {
            Act::Hide
        }
    });
    match act {
        Act::Mem => STATE.with(|s| s.borrow_mut().mem = None),
        Act::BundleBack => bundle_back(),
        Act::Settings => close_settings(),
        Act::Rename => STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.focus = Field::Main;
            s.config.save();
        }),
        Act::Folder => close_folder(),
        Act::Power => STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.power_open = false;
            s.power_armed = None;
        }),
        Act::Clear => STATE.with(|s| s.borrow_mut().search.clear()),
        Act::Hide => return hide_launcher(hwnd, "Esc"),
    }
    redraw(hwnd);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // 閉じる動きの途中は、キーとマウスを受けない
    let input = (WM_KEYFIRST..=WM_KEYLAST).contains(&msg) || (WM_MOUSEFIRST..=WM_MOUSELAST).contains(&msg);
    if input && STATE.with(|s| s.borrow().closing.is_some()) {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    match msg {
        WM_TIMER if wp.0 == TIMER_POLL => {
            poll();
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_WATCH => {
            let (polling, visible) = STATE.with(|s| {
                let s = s.borrow();
                (s.polling, s.visible)
            });
            if !polling && !visible {
                let fg = unsafe { GetForegroundWindow() };
                if is_desktop(fg) {
                    log(&format!("見回り: 前面が {} なのに見ていなかった → マウスを見始める", class_name(fg)));
                    start_polling();
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_MOTION => {
            motion_step(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_CLOCK => {
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                s.stats.update();
                if let Some(m) = s.mem.take() {
                    s.mem = Some(MemState::read(m.armed));
                }
            });
            follow_under();
            redraw(hwnd);
            LRESULT(0)
        }
        WM_APP_RESULT => {
            on_results(hwnd);
            LRESULT(0)
        }
        switcher::WM_APP_ALTTAB => {
            on_alttab(hwnd, wp.0 == 1);
            LRESULT(0)
        }
        switcher::WM_APP_KEYS_HELLO => {
            // 管理者の見張り役が動き始めた: 自分のフックは外して、オン・オフを伝える
            switcher::stop_hook();
            switcher::helper_enable(!STATE.with(|s| s.borrow().config.alt_tab_off));
            log("管理者の見張り役が動き始めた → Alt+Tab はそちらで受ける");
            redraw(hwnd);
            LRESULT(0)
        }
        switcher::WM_APP_KEYS_BYE => {
            if !STATE.with(|s| s.borrow().config.alt_tab_off) {
                switcher::start_hook(hwnd);
            }
            log(&format!("管理者の見張り役が終わった → 自分のフックに戻す({})", if switcher::hook_running() { "動いている" } else { "止まっている" }));
            redraw(hwnd);
            LRESULT(0)
        }
        switcher::WM_APP_ALTUP => {
            on_altup(hwnd);
            LRESULT(0)
        }
        switcher::WM_APP_ALTESC => {
            on_altesc(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_ALTSHOW => {
            unsafe {
                let _ = KillTimer(hwnd, TIMER_ALTSHOW);
            }
            let pending = STATE.with(|s| std::mem::take(&mut s.borrow_mut().alt_pending));
            if pending {
                show_launcher(cursor_pos(), Instant::now());
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_ALTWATCH => {
            if !STATE.with(|s| s.borrow().alt_mode) {
                unsafe {
                    let _ = KillTimer(hwnd, TIMER_ALTWATCH);
                }
            } else if switcher::helper().is_none() && !switcher::alt_down() {
                // 管理者の見張り役が動いている時は、この見張りはそちらがする
                // (管理者のゲームが前面の間は、ここからは Alt を押していても「離した」と読めてしまうため)
                log("Alt を離した知らせが来なかったので、見張りで気づいた");
                switcher::reset_active();
                on_altup(hwnd);
            }
            LRESULT(0)
        }
        // 透明な窓の中身は UpdateLayeredWindow で渡すので、WM_PAINT では描かない
        // (ValidateRect だと WM_PAINT が止まらず届き続けたことがあったので、正式な BeginPaint/EndPaint で受ける)
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        // Alt を離した時にメニューの操作に入らない(Alt+Tab の後に、次のキーが吸われないように)
        WM_SYSCOMMAND if (wp.0 & 0xFFF0) as u32 == SC_KEYMENU => LRESULT(0),
        WM_LBUTTONDOWN => {
            let (x, y) = to_dip(lp);
            on_click(hwnd, x, y);
            LRESULT(0)
        }
        // ホイールのボタン(真ん中)で縮小画面を押すと、その窓を閉じる(ブラウザのタブと同じ)
        WM_MBUTTONDOWN => {
            let (x, y) = to_dip(lp);
            let editing = STATE.with(|s| s.borrow().edit.is_some());
            if let (false, Some(Hit::Win(i) | Hit::WinClose(i))) = (editing, hit_at(x, y)) {
                if STATE.with(|s| s.borrow().alt_mode) {
                    pin_launcher(hwnd);
                }
                close_win(hwnd, i, "真ん中ボタン");
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_WINCLOSE => {
            check_closing(hwnd);
            LRESULT(0)
        }
        // Delete: 選んでいる窓を閉じる(Alt を押したままでも届くよう WM_SYSKEYDOWN も受ける)
        WM_KEYDOWN | WM_SYSKEYDOWN if wp.0 as u16 == VK_DELETE.0 && delete_target().is_some() => {
            if let Some(i) = delete_target() {
                close_win(hwnd, i, "Delete");
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            if STATE.with(|s| s.borrow().edit.is_some()) {
                end_edit();
                redraw(hwnd);
            } else if STATE.with(|s| s.borrow_mut().mem.take().is_some()) {
                redraw(hwnd);
            } else if STATE.with(|s| s.borrow().settings.is_some()) {
                close_settings();
                redraw(hwnd);
            } else {
                STATE.with(|s| s.borrow_mut().closed_by_click = Some(Instant::now()));
                hide_launcher(hwnd, "右クリック");
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            on_button_up(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_REORDER => {
            unsafe {
                let _ = KillTimer(hwnd, TIMER_REORDER);
            }
            // 止まったので、待っていた行き先へ動かす
            STATE.with(|st| {
                let mut guard = st.borrow_mut();
                let s: &mut State = &mut guard;
                if let (Some(to), Some(d)) = (s.reorder.take(), s.drag.as_mut()) {
                    d.1 = to;
                }
            });
            redraw(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_MERGE => {
            unsafe {
                let _ = KillTimer(hwnd, TIMER_MERGE);
            }
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                if let Some(m) = s.merge.as_mut() {
                    m.1 = true;
                }
            });
            redraw(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_LONG => {
            let p = STATE.with(|s| s.borrow().press);
            if let Some((_, x, y)) = p {
                begin_drag(hwnd, x, y);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = to_dip(lp);
            on_mouse_move(hwnd, x, y);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            on_wheel(hwnd, ((wp.0 >> 16) & 0xFFFF) as u16 as i16);
            LRESULT(0)
        }
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
            let (hand, dragging) = STATE.with(|s| {
                let s = s.borrow();
                let block = s.edit.is_some() && matches!(s.hover, Some(Hit::Block(_)));
                (s.hover.is_some_and(|h| h.clickable()), s.drag.is_some() || block || s.edit.as_ref().is_some_and(|e| e.drag.is_some()))
            });
            let cur = if dragging {
                IDC_SIZEALL
            } else if hand {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            unsafe { SetCursor(LoadCursorW(None, cur).unwrap_or_default()) };
            LRESULT(1)
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                // どの窓に前面を取られたか(立ち上げ直後に開いた直後に消えた件を調べるため)
                let other = HWND(lp.0 as _);
                if !other.is_invalid() {
                    log(&format!("前面を取った窓: {}", class_name(other)));
                }
                hide_launcher(hwnd, "他を触った");
            }
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
            on_escape(hwnd);
            LRESULT(0)
        }
        WM_CHAR => {
            on_char(hwnd, wp.0 as u16);
            LRESULT(0)
        }
        // 大きさと位置は自分で画面に合わせるので、dpi が変わった時の自動の変更は受けない
        WM_DPICHANGED => LRESULT(0),
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn main() -> Result<()> {
    STARTED.get_or_init(Instant::now);
    // 自動起動の登録・解除だけして終わる(register-startup.ps1 から使う): --autostart on|off
    // 終了コード 0 = できた、1 = 失敗
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--autostart") {
        let on = args.get(2).map(String::as_str) != Some("off");
        std::process::exit(if shell::set_autostart(on) { 0 } else { 1 });
    }
    // 確認用: デスクトップのアイコンとタスクバーの状態を見る・変える(status / hide / show)。変えたら終わる
    if let Ok(cmd) = std::env::var("WL_TEST_SHELL") {
        match cmd.as_str() {
            "hide" => {
                shell::set_icons_visible(false);
                shell::set_taskbar_autohide(true);
            }
            "show" => {
                shell::set_icons_visible(true);
                shell::set_taskbar_autohide(false);
            }
            _ => {}
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        println!("アイコンが見えている: {:?} / タスクバーを自動で隠す: {} / 自動起動: {}", shell::icons_visible(), shell::taskbar_autohide(), shell::autostart_enabled());
        return Ok(());
    }
    unsafe {
        // アプリの起動(ShellExecuteEx)に COM が要る
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    // 計測用: アプリ一覧とアイコンの取得時間を測って終わる
    if std::env::var("WL_TEST_APPS").as_deref() == Ok("1") {
        let t = Instant::now();
        let list = apps::enumerate()?;
        println!("アプリ {} 件 / {:.1} ms", list.len(), ms(t));
        // 全部の名前と id を出す(アイコンの時間は先頭の8個だけ測る)
        for (i, a) in list.iter().enumerate() {
            if i < 8 {
                let t = Instant::now();
                let ic = apps::icon(&a.id, 48);
                println!("  {} | {} | アイコン {:?} {:.1} ms", a.name, a.id, ic.map(|i| (i.w, i.h)), ms(t));
            } else {
                println!("  {} | {} | -", a.name, a.id);
            }
        }
        return Ok(());
    }
    // 二重起動を防ぐ: すでに動いていたら何もせずに終わる(2つ動くと、ランチャーが2枚出てしまう)。
    // 撮影・計測のテスト(WL_ で始まる環境変数を付けて起動)は、常駐中でも動かせるように除く
    if !std::env::vars().any(|(k, _)| k.starts_with("WL_")) {
        unsafe {
            let m = CreateMutexW(None, false, w!(r"Local\WallpaperLauncher.Single"));
            if m.is_ok() && GetLastError() == ERROR_ALREADY_EXISTS {
                println!("すでに動いているので終わります");
                return Ok(());
            }
            // m は終わるまで持っておく(閉じると印が消える)。そのまま手放さない
            std::mem::forget(m);
        }
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(None)?;
        let class = w!("WallpaperLauncher");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
            class,
            w!("壁紙ランチャー"),
            WS_POPUP,
            0,
            0,
            100,
            100,
            None,
            None,
            HINSTANCE(instance.0),
            None,
        )?;
        // アイコンを先に取っておく大きさは、主の画面の拡大率に合わせる
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let _ = GetDpiForMonitor(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let (tx, rx) = spawn_worker(hwnd);
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.launcher = hwnd;
            s.dpi = dpi_x as f32;
            s.config = Config::load();
            s.worker = Some(tx);
            s.results = Some(rx);
            s.stats.update(); // CPU は前回との差で測るので、最初に1回測っておく
        });
        request_enumerate();

        let hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        open_log_file();
        log("起動しました。壁紙をダブルクリックするとランチャーが出ます(終了は ⏻ →「ランチャーを終了」)");
        {
            let fg = GetForegroundWindow();
            log(&format!(
                "Windows が立ち上がってから {:.1} 秒 / 今の前面: {} / エクスプローラーのデスクトップ: {}",
                windows::Win32::System::SystemInformation::GetTickCount64() as f64 / 1000.0,
                if fg.is_invalid() { "なし".to_string() } else { class_name(fg) },
                if FindWindowW(w!("Progman"), None).is_ok() { "ある" } else { "まだ無い" }
            ));
        }
        SetTimer(hwnd, TIMER_WATCH, WATCH_MS, None);
        // Alt+Tab の横取り(設定でオフにできる)。テストの起動では、常駐中のランチャーとぶつからないよう付けない
        let test_run = std::env::vars().any(|(k, _)| k.starts_with("WL_")) && std::env::var("WL_TEST_ALTTAB").is_err();
        if !test_run && switcher::helper().is_some() {
            // 管理者の見張り役が先に動いていた: そちらに任せる
            switcher::helper_enable(!STATE.with(|s| s.borrow().config.alt_tab_off));
            log("Alt+Tab の横取り: 管理者の見張り役に任せる");
        } else if !test_run && !STATE.with(|s| s.borrow().config.alt_tab_off) {
            switcher::start_hook(hwnd);
            log(&format!("Alt+Tab の横取り: {}", if switcher::hook_running() { "始めた" } else { "始められなかった" }));
        }
        // 1回目の表示を速くする下ごしらえ(裏のスレッドで書体を読み込んでおく)
        std::thread::spawn(|| {
            let t = Instant::now();
            let r = ui::Ui::warm_up();
            log(&format!("下ごしらえ: {} {:.0} ms", if r.is_ok() { "できた" } else { "失敗" }, t.elapsed().as_secs_f64() * 1000.0));
        });

        // 起動した時点ですでにデスクトップが前面なら、見始める
        if is_desktop(GetForegroundWindow()) {
            start_polling();
        }

        // テスト用: 画面には何も出さずに描いて、画像に書き出して終わる(WL_TEST_DUMP=画像のパス, WL_TEST_VIEW=main|mem|warn|list|edit)
        if let Ok(path) = std::env::var("WL_TEST_DUMP") {
            let pump = |ms_wait: u64| {
                let end = Instant::now() + std::time::Duration::from_millis(ms_wait);
                let mut msg = MSG::default();
                while Instant::now() < end {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            };
            pump(2500);
            let mut u = ui::Ui::new()?;
            u.prepare(hwnd, POINT::default(), 1920, 1080, 96.0)?;
            UI.with(|x| *x.borrow_mut() = Some(u));
            STATE.with(|s| s.borrow_mut().dpi = 96.0);
            match std::env::var("WL_TEST_VIEW").as_deref() {
                Ok("mem") => STATE.with(|s| {
                    let mut m = MemState::read(None);
                    // WL_TEST_MEM=full|grow|phys|etw|kernel: その警告が出る数字にする
                    match std::env::var("WL_TEST_MEM").as_deref() {
                        Ok("full") => {
                            m.totals.commit = m.totals.limit * 0.9;
                            m.totals.cap = m.totals.limit;
                        }
                        // 予約は多いが、まだ広げられる(赤くならないはず)
                        Ok("grow") => m.totals.commit = m.totals.limit * 0.95,
                        Ok("phys") => m.totals.phys = m.totals.phys_total * 0.95,
                        Ok("etw") => m.totals.etw = 12.3,
                        Ok("kernel") => m.totals.kernel = 12.3,
                        _ => {}
                    }
                    // 内部の種類別の量が読めているかも確かめる(FMfn はファイルの名前で、いつも 0 より多い)
                    log(&format!("メモリ: {:?} / FMfn {:.3} GB", m.totals, memory::pool_gb(&[b"FMfn"])));
                    m.armed = m.rows.iter().find(|p| !p.windows.is_empty()).map(|p| p.name.clone());
                    s.borrow_mut().mem = Some(m);
                }),
                Ok("warn") => STATE.with(|s| s.borrow_mut().stats.mem_warn = true),
                Ok("list") => bundle_back(),
                Ok("edit") => edit_bundle(0),
                _ => {}
            }
            redraw(hwnd);
            pump(1500);
            redraw(hwnd);
            UI.with(|x| {
                if let Some(u) = x.borrow().as_ref() {
                    u.dump(&path);
                }
            });
            UI.with(|x| x.borrow_mut().take());
            return Ok(());
        }
        if std::env::var("WL_SHOW_ON_START").as_deref() == Ok("1") {
            // 撮影テスト用: 一覧とアイコンが読み終わるのを少し待ってから出す
            if let Ok(ms_wait) = std::env::var("WL_SHOW_DELAY").map(|v| v.parse::<u64>().unwrap_or(0)) {
                let end = Instant::now() + std::time::Duration::from_millis(ms_wait);
                let mut msg = MSG::default();
                while Instant::now() < end {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            show_launcher(cursor_pos(), Instant::now());
        }
        // 計測用: 表示と非表示を N 回くり返す(2回目以降の速さと、隠した後のメモリを見る)
        if let Some(n) = std::env::var("WL_TEST_CYCLE").ok().and_then(|v| v.parse::<u32>().ok()) {
            for _ in 0..n {
                show_launcher(cursor_pos(), Instant::now());
                std::thread::sleep(std::time::Duration::from_millis(300));
                hide_launcher(hwnd, "計測");
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
            log("計測の繰り返しが終わった");
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWinEvent(hook);
        switcher::stop_hook();
        // 描く道具は、スレッドの片付けに任せず先に手放す(任せると終了時に異常終了することがあった)
        UI.with(|x| x.borrow_mut().take());
    }
    Ok(())
}
