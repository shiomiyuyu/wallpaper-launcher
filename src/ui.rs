//! 画面を描く(Direct2D + DirectWrite)
//!
//! 見本は design\minimal.html。座標はすべて DIP(96dpi 換算の大きさ)で書き、
//! 描く先に画面の dpi を設定して、実際のピクセルへは Direct2D に直させる。
//!
//! 窓は透明(レイヤードウィンドウ)。壁紙は動く壁紙も含めてそのまま透けて見え、
//! その上に薄い黒と文字・アイコンだけを重ねる。メモリ上の画像に描いて UpdateLayeredWindow で窓に渡す。
//!
//! 描いた物の場所は「当たり判定」(Hit)の一覧として返し、クリックやマウスの位置の判定に使う。

use std::ops::Range;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};
use windows::core::*;

use crate::apps::Icon;

const FONT: PCWSTR = w!("Segoe UI Variable Display");
const TEXT_FONT: PCWSTR = w!("Segoe UI Variable Text");
const ICON_FONT: PCWSTR = w!("Segoe Fluent Icons");

/// 縦の並び(DIP)。見本の CSS の値に合わせる。
const CLOCK_H: f32 = 128.0;
const DATE_GAP: f32 = 8.0;
const DATE_H: f32 = 26.0;
const SEARCH_TOP: f32 = 30.0;
const SEARCH_H: f32 = 40.0;
const SEARCH_BOTTOM: f32 = 34.0;
const SEARCH_W: f32 = 420.0;
const TILE_W: f32 = 92.0;
const TILE_H: f32 = 78.0;
const TILE_GAP_X: f32 = 8.0;
const TILE_GAP_Y: f32 = 10.0;
const TILES_PER_ROW: usize = 8;
/// アプリを見せる段数の上限(それより多い分はホイールで送る)
pub const MAX_ROWS: usize = 3;
pub const ICON: f32 = 48.0;
const APPS_MIN_H: f32 = 80.0;
const WEB_TOP: f32 = 26.0;
const WEB_H: f32 = 24.0;
/// セットのボタンの段
const BUNDLE_TOP: f32 = 24.0;
const BUNDLE_H: f32 = 32.0;
const BUNDLE_GAP: f32 = 10.0;
const FOOT_TOP: f32 = 34.0;
const FOOT_H: f32 = 24.0;
const FOOT_GAP: f32 = 22.0;
/// 開いているウィンドウの段: 縮小画面の高さ(画面が低い・数が多い時は縮める)、横長の比、マスの余白、マスの間、題名の高さ、段の下の間
const THUMB_H: f32 = 120.0;
const THUMB_MIN_H: f32 = 60.0;
const THUMB_RATIO: f32 = 1.6;
const WIN_PAD: f32 = 8.0;
const WIN_GAP: f32 = 16.0;
const WIN_TITLE_H: f32 = 22.0;
const WINS_BOTTOM: f32 = 26.0;
/// 設定画面
const BOX_W: f32 = 640.0;
pub const ROW_H: f32 = 44.0;
pub const ROW_ICON: f32 = 28.0;

pub const POWER_ITEMS: [&str; 5] = ["ロック", "スリープ", "再起動", "シャットダウン", "ランチャーを終了"];
/// 押す前に確認する電源の項目(再起動・シャットダウン)
pub fn power_needs_confirm(i: usize) -> bool {
    i == 2 || i == 3
}

/// クリックできる物
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    App(usize),
    /// アプリの段を上・下へ送る矢印
    AppsUp,
    AppsDown,
    Web(usize),
    /// まとめて開くセットのボタン
    Bundle(usize),
    /// PC の状態(押すとメモリの内訳)
    Mem,
    /// メモリの内訳: 外・中の何もない所・✕・アプリを閉じる
    MemOutside,
    MemBox,
    MemX,
    MemClose(usize),
    /// 設定のセット タブ: 新しい名前・追加・中身を変える・削除・一覧へ戻る・名前を変える
    BundleName,
    BundleAdd,
    BundleEdit(usize),
    BundleDel(usize),
    BundleBack,
    BundleRename,
    Gear,
    Power,
    PowerItem(usize),
    /// 設定画面の外(暗くした所)
    SetOutside,
    /// 設定画面の中の何もない所
    SetBox,
    SetClose,
    SetTab(usize),
    SetSearch,
    Toggle(usize),
    WebName,
    WebUrl,
    WebAdd,
    WebDel(usize),
    /// 開いたフォルダーの外(暗くした所)・中の何もない所・名前・中のアプリ
    FolderOutside,
    FolderBox,
    FolderName,
    FolderApp(usize),
    /// 開いたフォルダーの「大きさ」切り替え
    FolderSize,
    /// 大きいフォルダー(2x2)の中で直接押せるアプリ: (並びの位置, フォルダーの中の何番目)
    BigApp(usize, usize),
    /// 色タブ: 自動のスイッチ・何の色を変えるか(0 文字 / 1 幕 / 2 強調)・色の四角・色相の帯・幕の濃さ・色見本・元に戻す
    ThemeAuto,
    ThemeTint,
    ThemeTarget(usize),
    ThemeSV,
    ThemeHue,
    ThemeAlpha,
    ThemeSwatch(usize),
    ThemeReset,
    /// 画面タブ: デスクトップのアイコンを隠す・タスクバーを自動で隠す
    ShellIcons,
    ShellTaskbar,
    /// 画面タブ: パソコンを立ち上げた時に起動する・再起動とシャットダウンの前に確認する
    ShellAutostart,
    ShellConfirm,
    /// 画面タブ: Alt+Tab でランチャーを開く
    ShellAltTab,
    ShellAdminKeys,
    /// 開いているウィンドウ(縮小画面の段)
    Win(usize),
    /// 開いているウィンドウを閉じる ×(題名の右端)
    WinClose(usize),
    /// 検索欄
    Search,
    /// 画面タブ: 画面の並びを変える(配置の編集を始める)
    ShellLayout,
    /// 配置の編集中: 動かせる塊・上の帯・元に戻す・完了
    Block(Block),
    EditBar,
    EditReset,
    EditDone,
}

/// 画面の上で、ひとまとまりで動かせる塊(配置の編集で動かす単位)
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Block {
    Clock,
    Search,
    Wins,
    Apps,
    Web,
    Foot,
    Bundle,
}

impl Block {
    pub const ALL: [Block; 7] = [Block::Clock, Block::Search, Block::Wins, Block::Apps, Block::Web, Block::Foot, Block::Bundle];

    /// config.json に書く名前
    pub fn key(self) -> &'static str {
        match self {
            Block::Clock => "clock",
            Block::Search => "search",
            Block::Wins => "wins",
            Block::Apps => "apps",
            Block::Web => "web",
            Block::Foot => "foot",
            Block::Bundle => "bundle",
        }
    }

    /// 編集中に塊の上に出す名前
    fn label(self) -> &'static str {
        match self {
            Block::Clock => "時計",
            Block::Search => "検索",
            Block::Wins => "開いている窓",
            Block::Apps => "アプリ",
            Block::Web => "Web",
            Block::Foot => "状態と ⚙ ⏻",
            Block::Bundle => "セット",
        }
    }
}

impl Hit {
    /// 指の形のカーソルにする物か
    pub fn clickable(self) -> bool {
        !matches!(self, Hit::SetOutside | Hit::SetBox | Hit::FolderOutside | Hit::FolderBox | Hit::MemOutside | Hit::MemBox)
    }
}

/// 文字を入れる欄
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Field {
    Main,
    SetSearch,
    WebName,
    WebUrl,
    FolderName,
    /// 新しいセットの名前・今のセットの名前
    BundleName,
    BundleRename,
}

pub struct Tile<'a> {
    pub name: &'a str,
    pub icon: Option<&'a Icon>,
    pub new: bool,
    /// フォルダーなら、中のアプリのアイコン(小さいフォルダーは先頭4個、大きいフォルダーは先頭7個)
    pub minis: Option<Vec<Option<&'a Icon>>>,
    /// 大きいフォルダー(2x2 の場所を取る)
    pub big: bool,
}

/// 開いたフォルダー
pub struct FolderView<'a> {
    pub name: &'a str,
    pub apps: Vec<Tile<'a>>,
    /// 並べ替えでつかんでいるアプリ(apps の中の位置, マウスの x, y)
    pub ghost: Option<(usize, f32, f32)>,
    /// つかんだアプリがフォルダーの外にある(離すとフォルダーから出す)
    pub out: bool,
    /// 今の大きさ(2x2 か)
    pub big: bool,
}

pub struct WebTile<'a> {
    pub name: &'a str,
    pub url: &'a str,
}

pub struct Row<'a> {
    pub name: &'a str,
    pub icon: Option<&'a Icon>,
    pub new: bool,
    pub on: bool,
}

/// 実際に使う色(自動の時は決めた後の色)
#[derive(Clone, Copy)]
pub struct Palette {
    pub fg: u32,
    pub veil: u32,
    pub veil_alpha: f32,
    pub accent: u32,
}

/// 色タブの中身
pub struct ColorView {
    pub auto: bool,
    /// 自動の時に下の画面の色みを取り入れる設定か、と、今取り入れているか
    pub tint: bool,
    pub tinted: bool,
    /// 自動の時、今の下の画面を明るいと判断したか
    pub bright: bool,
    /// 何の色を変えているか(0 文字 / 1 幕 / 2 強調)
    pub target: usize,
    /// 色選びの位置(色相 0〜360, 鮮やかさ 0〜1, 明るさ 0〜1)
    pub hsv: (f32, f32, f32),
}

/// 色見本(すぐ選べる色)
pub const SWATCHES: [u32; 12] = [
    0xffffff, 0xd4d4d8, 0x71717a, 0x1c1c22, 0x000000, 0xfde68a, //
    0xf87171, 0xfb923c, 0x4ade80, 0x60a5fa, 0xa78bfa, 0xf472b6,
];

pub struct SettingsView<'a> {
    /// 0 = アプリ, 1 = Web, 2 = 色, 3 = 画面, 4 = セット
    pub tab: usize,
    pub query: &'a str,
    pub rows: Vec<Row<'a>>,
    pub scroll: f32,
    pub web_name: &'a str,
    pub web_url: &'a str,
    /// セット タブ: 新しい名前・一覧(名前, 中身の数)・中身を変えているセットの名前
    pub bundle_name: &'a str,
    pub bundles: Vec<(&'a str, String)>,
    pub bundle_edit: Option<&'a str>,
    pub color: ColorView,
    /// 画面タブ: (アイコンを隠しているか, タスクバーを自動で隠しているか)。Windows から読んだ今の状態
    pub screen: ScreenView,
}

/// 画面タブの中身(アイコン・タスクバー・自動起動は Windows から読んだ今の状態)
#[derive(Default)]
pub struct ScreenView {
    pub autostart: bool,
    pub icons_hidden: bool,
    pub autohide: bool,
    pub power_confirm: bool,
    pub alt_tab: bool,
    /// 管理者で動く見張り役が動いているか
    pub admin_keys: bool,
}

/// 開いているウィンドウ1つ(縮小画面そのものは DWM が窓の上に重ねて描く。ここでは枠・題名・最小化中の代わりの絵だけ)
pub struct WinTile<'a> {
    pub title: &'a str,
    pub icon: Option<&'a Icon>,
    /// 横 ÷ 縦(縮小画面を縦横比を保って収めるため)
    pub aspect: f32,
    /// 最小化中(DWM の縮小画面に中身が映らないので、アイコンで代わりにする)
    pub iconic: bool,
}

/// メモリの内訳の箱
pub struct MemView<'a> {
    pub totals: crate::memory::Totals,
    /// (名前, 使用量 GB, 閉じられる窓があるか, もう一度押すと閉じる)
    pub rows: Vec<(&'a str, f64, bool, bool)>,
}

pub struct View<'a> {
    pub search: &'a str,
    pub stats: &'a str,
    pub apps: Vec<Tile<'a>>,
    /// 縦の位置を決めるのに使う段の数(検索中に時計が上下に動かないよう、ピン留めの並びで固定する)
    pub layout_rows: usize,
    /// 画面に出す Web ピン(検索中は絞ったもの)
    pub webs: Vec<WebTile<'a>>,
    /// 設定の Web タブに並べる全部
    pub all_webs: Vec<WebTile<'a>>,
    /// アプリの場所に出す案内(ピン留めが無い時など)
    pub hint: Option<&'a str>,
    pub power_open: bool,
    /// 確認待ちの電源の項目(もう一度押すと実行)
    pub power_armed: Option<usize>,
    pub hover: Option<Hit>,
    pub focus: Field,
    pub settings: Option<SettingsView<'a>>,
    /// 並べ替えでつかんでいるアプリ: (apps の中の位置, マウスの x, y)。その位置は空けて、マウスの所に描く
    pub ghost: Option<(usize, f32, f32)>,
    /// アプリの段のスクロール位置(上から何段目から見せるか)
    pub app_scroll: usize,
    /// つかんだアプリを重ねて待っている先(離すとフォルダーになる)
    pub merge: Option<usize>,
    pub folder: Option<FolderView<'a>>,
    pub pal: Palette,
    /// 開いているウィンドウ(先頭が、開く直前に一番前にあった物)と、選んでいる物
    pub wins: Vec<WinTile<'a>>,
    pub win_sel: Option<usize>,
    /// 塊ごとの置き場所: (真ん中の x, 上端の y) を画面の幅・高さに対する割合で。None は既定(縦に積んだ並び)
    pub place: [Option<(f32, f32)>; 7],
    /// セットの名前・メモリの内訳・メモリが残り少ないか
    pub bundles: Vec<&'a str>,
    pub mem: Option<MemView<'a>>,
    pub mem_warn: bool,
    /// 配置の編集中か、つかんでいる塊、真ん中の線に吸い付いているか
    pub edit: bool,
    pub edit_drag: Option<Block>,
    pub edit_snap: bool,
}

pub struct DrawOut {
    pub ok: bool,
    pub hits: Vec<(D2D_RECT_F, Hit)>,
    /// 設定画面で実際に描いた行(アイコンを取りに行く範囲)
    pub rows_drawn: Range<usize>,
    /// 設定画面の一覧の見える高さ(スクロールの上限に使う)
    pub list_h: f32,
    /// 文字を入れている欄の、文字の終わり(IME の変換窓の位置。DIP)
    pub caret: (f32, f32),
    /// アプリの段の数(全部。スクロールの上限に使う)
    pub app_rows: usize,
    /// 開いたフォルダーの枠(外で離したらフォルダーから出す判定に使う)
    pub folder_box: D2D_RECT_F,
    /// 描いたアプリの場所: (場所全体, 重ねる先の四角, 並びの位置)。並べ替えとフォルダー作りに使う
    pub tiles: Vec<(D2D_RECT_F, D2D_RECT_F, usize)>,
    /// 開いたフォルダーの中のアプリの場所(同じ形)
    pub folder_tiles: Vec<(D2D_RECT_F, D2D_RECT_F, usize)>,
    /// 色タブの、色の四角・色相の帯・濃さの帯(ドラッグで色を決めるのに使う)
    pub pick: [D2D_RECT_F; 3],
    /// 縮小画面を重ねる場所(DIP)と、wins の何番目か。最小化中の物と、上に箱が出ている時は入れない
    pub thumbs: Vec<(D2D_RECT_F, usize)>,
    /// 描いた塊の場所(配置の編集でつかむ位置を決めるのに使う)
    pub blocks: Vec<(Block, D2D_RECT_F)>,
    /// 画面の大きさ(DIP)
    pub screen: (f32, f32),
}

/// 大きいフォルダーの箱の一辺(DIP)
const BIG_BOX: f32 = 128.0;

/// 並べ方: 1個分か 2x2(大きいフォルダー)を、左上から順に、入る一番手前の空きへ詰める。
/// 戻り値: 各アイテムの(段, 列)、段の数、使った列の数
pub fn pack(big: &[bool]) -> (Vec<(usize, usize)>, usize, usize) {
    let mut grid: Vec<[bool; TILES_PER_ROW]> = Vec::new();
    let mut pos = Vec::with_capacity(big.len());
    let (mut rows, mut cols) = (0, 0);
    for &b in big {
        let span = if b { 2 } else { 1 };
        let mut r = 0;
        'find: loop {
            while grid.len() < r + span {
                grid.push([false; TILES_PER_ROW]);
            }
            for c in 0..=TILES_PER_ROW - span {
                if (0..span).all(|dr| (0..span).all(|dc| !grid[r + dr][c + dc])) {
                    for dr in 0..span {
                        for dc in 0..span {
                            grid[r + dr][c + dc] = true;
                        }
                    }
                    pos.push((r, c));
                    rows = rows.max(r + span);
                    cols = cols.max(c + span);
                    break 'find;
                }
            }
            r += 1;
        }
    }
    (pos, rows, cols)
}

fn intersect(a: &D2D_RECT_F, b: &D2D_RECT_F) -> D2D_RECT_F {
    rect(a.left.max(b.left), a.top.max(b.top), a.right.min(b.right), a.bottom.min(b.bottom))
}

/// 描く先のメモリ上の画像(透明度つき)と、それを渡す窓
struct Surface {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    hwnd: HWND,
    origin: POINT,
    size: SIZE,
    /// 描いた画像の画素(B, G, R, A。乗算済みアルファ)
    bits: *const u8,
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp);
            let _ = DeleteDC(self.dc);
        }
    }
}

struct Formats {
    clock: IDWriteTextFormat,
    date: IDWriteTextFormat,
    small: IDWriteTextFormat,
    search: IDWriteTextFormat,
    icon: IDWriteTextFormat,
    icon_small: IDWriteTextFormat,
    label: IDWriteTextFormat,
    wtitle: IDWriteTextFormat,
    badge: IDWriteTextFormat,
    web: IDWriteTextFormat,
    tag: IDWriteTextFormat,
    initial: IDWriteTextFormat,
    title: IDWriteTextFormat,
    tab: IDWriteTextFormat,
    row: IDWriteTextFormat,
    hint: IDWriteTextFormat,
    url: IDWriteTextFormat,
    folder: IDWriteTextFormat,
}

pub struct Ui {
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    f: Formats,
    rt: Option<ID2D1RenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    surface: Option<Surface>,
    /// 画面の大きさ(DIP)
    size: (f32, f32),
    dpi: f32,
    pal: Palette,
    /// 開く時の動き: 窓全体の濃さ(0〜255)と、下へずらす量(ピクセル)
    fade: u8,
    shift: i32,
}

type Color = D2D1_COLOR_F;

fn color(r: f32, g: f32, b: f32, a: f32) -> Color {
    D2D1_COLOR_F { r, g, b, a }
}

/// 0xRRGGBB から色を作る
fn hex(v: u32, a: f32) -> Color {
    color(((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0, a)
}

fn white(a: f32) -> Color {
    color(1.0, 1.0, 1.0, a)
}

/// 明るさ(0〜1。人の目の感じ方に近い重み)
pub fn luma(v: u32) -> f32 {
    let c = hex(v, 1.0);
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

/// その色の上に載せる文字の色(明るい色なら黒、暗い色なら白)
fn on_color(v: u32) -> Color {
    if luma(v) > 0.6 { hex(0x111114, 1.0) } else { white(1.0) }
}

/// 色相(0〜360)・鮮やかさ・明るさ(0〜1)→ 0xRRGGBB
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> u32 {
    let h = (h.rem_euclid(360.0)) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let to = |f: f32| ((f + m).clamp(0.0, 1.0) * 255.0).round() as u32;
    (to(r) << 16) | (to(g) << 8) | to(b)
}

/// 0xRRGGBB → (色相, 鮮やかさ, 明るさ)
pub fn rgb_to_hsv(v: u32) -> (f32, f32, f32) {
    let c = hex(v, 1.0);
    let max = c.r.max(c.g).max(c.b);
    let min = c.r.min(c.g).min(c.b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == c.r {
        60.0 * ((c.g - c.b) / d).rem_euclid(6.0)
    } else if max == c.g {
        60.0 * ((c.b - c.r) / d + 2.0)
    } else {
        60.0 * ((c.r - c.g) / d + 4.0)
    };
    (h, if max == 0.0 { 0.0 } else { d / max }, max)
}

/// ランチャーの下に見えている画面(開く直前)を読んだ結果
#[derive(Clone, Copy, Debug, Default)]
pub struct Under {
    /// 平均の明るさ(0〜1)
    pub luma: f32,
    /// 平均の色(0xRRGGBB)
    pub avg: u32,
    /// 一番多い色み(色相 0〜360)。ほぼ白黒の画面なら None
    pub hue: Option<f32>,
}

/// 画面の真ん中あたり(ランチャーの文字が載る所)を読む。
/// 開く直前の画面を 48×27 に縮めて撮り、平均の明るさ・平均の色・一番多い色みを出す(ほぼ一瞬)
pub fn read_under(rc: RECT) -> Under {
    const W: i32 = 48;
    const H: i32 = 27;
    let mut px_copy: Vec<u8> = Vec::new();
    unsafe {
        let screen = GetDC(HWND::default());
        let dc = CreateCompatibleDC(screen);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: W,
                biHeight: -H,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        if let Ok(bmp) = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            let old = SelectObject(dc, bmp);
            // HALFTONE: 縮める時に周りの色を混ぜる(平均に近くなる)
            SetStretchBltMode(dc, HALFTONE);
            let _ = SetBrushOrgEx(dc, 0, 0, None);
            let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
            let _ = StretchBlt(dc, 0, 0, W, H, screen, rc.left + w / 5, rc.top + h / 10, w * 3 / 5, h * 8 / 10, SRCCOPY);
            px_copy = std::slice::from_raw_parts(bits as *const u8, (W * H * 4) as usize).to_vec();
            SelectObject(dc, old);
            let _ = DeleteObject(bmp);
        }
        let _ = DeleteDC(dc);
        ReleaseDC(HWND::default(), screen);
    }
    analyze(&px_copy)
}

/// 画素(B, G, R, 未使用 の並び)から、明るさ・平均の色・一番多い色みを出す
fn analyze(px: &[u8]) -> Under {
    let n = (px.len() / 4).max(1) as f32;
    let (mut r, mut g, mut b, mut l) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    // 色相を 15 度ずつ 24 の箱に分け、鮮やかで明るい画素ほど重く数える
    let mut bins = [0.0f32; 24];
    let mut colorful = 0.0;
    for p in px.chunks_exact(4) {
        let (pb, pg, pr) = (p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0);
        r += pr;
        g += pg;
        b += pb;
        l += 0.2126 * pr + 0.7152 * pg + 0.0722 * pb;
        let v = ((p[2] as u32) << 16) | ((p[1] as u32) << 8) | p[0] as u32;
        let (h, sat, val) = rgb_to_hsv(v);
        if sat > 0.25 && val > 0.25 {
            let wgt = sat * val;
            bins[(h / 15.0) as usize % 24] += wgt;
            colorful += wgt;
        }
    }
    let to = |f: f32| ((f / n).clamp(0.0, 1.0) * 255.0).round() as u32;
    let avg = (to(r) << 16) | (to(g) << 8) | to(b);
    // 色のある所が少なすぎる(白黒・灰色の画面)なら色みは無し
    let hue = if colorful < n * 0.04 {
        None
    } else {
        let top = (0..24).max_by(|&a, &b| bins[a].total_cmp(&bins[b])).unwrap_or(0);
        // 一番多い箱と両隣の、重みつきの平均(角度なので円の上で平均する)
        let (mut x, mut y) = (0.0f32, 0.0f32);
        for d in [23, 0, 1] {
            let k = (top + d) % 24;
            let ang = ((k as f32 + 0.5) * 15.0).to_radians();
            x += bins[k] * ang.cos();
            y += bins[k] * ang.sin();
        }
        Some(y.atan2(x).to_degrees().rem_euclid(360.0))
    };
    Under { luma: l / n, avg, hue }
}

/// 色の「重なった明るさ」(sRGB を直線に直した、読みやすさの計算用の値)
fn rel_luminance(v: u32) -> f32 {
    let c = hex(v, 1.0);
    let lin = |x: f32| if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

/// 2つの色の見分けやすさ(1〜21。文字は 4.5 以上が読みやすい目安。Web の WCAG と同じ計算)
pub fn contrast(a: u32, b: u32) -> f32 {
    let (la, lb) = (rel_luminance(a), rel_luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// 2色を混ぜる(t = 0 で a、1 で b)
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let (ca, cb) = (hex(a, 1.0), hex(b, 1.0));
    let m = |x: f32, y: f32| ((x + (y - x) * t).clamp(0.0, 1.0) * 255.0).round() as u32;
    (m(ca.r, cb.r) << 16) | (m(ca.g, cb.g) << 8) | m(ca.b, cb.b)
}

/// 下の画面の色みから、読みやすい文字の色と強調の色を選ぶ。
/// bg: 文字の後ろの色(下の画面の平均に幕を重ねた色)、dark: 暗い文字にするか。
/// 文字は bg との見分けやすさ 4.5 以上、強調は 3 以上になる中で、一番色みの強いものを選ぶ
pub fn tint_colors(hue: f32, bg: u32, dark: bool) -> (u32, u32) {
    let pick = |sats: &[f32], vals: &[f32], need: f32, fallback: u32| -> u32 {
        for &s in sats {
            for &v in vals {
                let c = hsv_to_rgb(hue, s, v);
                if contrast(c, bg) >= need {
                    return c;
                }
            }
        }
        fallback
    };
    let light_v = [1.0, 0.95, 0.9];
    let dark_v = [0.32, 0.26, 0.2, 0.14, 0.08];
    if dark {
        let text = pick(&[0.6, 0.45, 0.3, 0.15], &dark_v, 4.5, 0x1c1c22);
        let accent = pick(&[0.75, 0.6], &[0.6, 0.5, 0.4, 0.3], 3.0, 0x2563eb);
        (text, accent)
    } else {
        let text = pick(&[0.22, 0.15, 0.08, 0.0], &light_v, 4.5, 0xffffff);
        let accent = pick(&[0.55, 0.45], &[1.0, 0.95], 3.0, 0x60a5fa);
        (text, accent)
    }
}

fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: l, top: t, right: r, bottom: b }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

pub fn contains(r: &D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// Web ピンの丸の色(名前から決める。見本の色)
fn web_color(name: &str) -> Color {
    const PALETTE: [u32; 8] = [0xff0033, 0x9146ff, 0x1fa463, 0x2563eb, 0xea7600, 0x0ea5e9, 0xdb2777, 0x64748b];
    let h = name.chars().fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(c as u32));
    hex(PALETTE[h as usize % PALETTE.len()], 1.0)
}

fn initial(name: &str) -> String {
    name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default()
}

impl Ui {
    pub fn new() -> Result<Ui> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            // center: 横を中央にそろえるか、v: 縦も中央にそろえるか、trim: はみ出したら「…」にするか
            let fmt = |font: PCWSTR, weight: DWRITE_FONT_WEIGHT, size: f32, center: bool, v: bool, trim: bool| -> Result<IDWriteTextFormat> {
                let f = dw.CreateTextFormat(font, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("ja-jp"))?;
                if center {
                    f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                }
                if v {
                    f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                }
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                if trim {
                    let sign = dw.CreateEllipsisTrimmingSign(&f)?;
                    let t = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                    f.SetTrimming(&t, &sign)?;
                }
                Ok(f)
            };
            use DWRITE_FONT_WEIGHT_BOLD as BOLD;
            use DWRITE_FONT_WEIGHT_MEDIUM as MEDIUM;
            use DWRITE_FONT_WEIGHT_SEMI_BOLD as SEMI;
            use DWRITE_FONT_WEIGHT_NORMAL as NORMAL;
            let f = Formats {
                clock: fmt(FONT, DWRITE_FONT_WEIGHT_EXTRA_LIGHT, 128.0, true, false, false)?,
                // 時計以外は、壁紙の上でも読めるよう大きめ・太め(ユーザー指摘「小さすぎ・細すぎ」で上げた)
                date: fmt(FONT, MEDIUM, 19.0, true, false, false)?,
                small: fmt(TEXT_FONT, MEDIUM, 14.0, false, true, false)?,
                search: fmt(TEXT_FONT, MEDIUM, 17.0, false, true, false)?,
                icon: fmt(ICON_FONT, NORMAL, 17.0, true, true, false)?,
                icon_small: fmt(ICON_FONT, NORMAL, 16.0, true, true, false)?,
                label: fmt(TEXT_FONT, MEDIUM, 14.0, true, true, true)?,
                wtitle: fmt(TEXT_FONT, MEDIUM, 13.5, false, true, true)?,
                badge: fmt(TEXT_FONT, BOLD, 10.0, true, true, false)?,
                web: fmt(TEXT_FONT, MEDIUM, 15.0, false, true, false)?,
                tag: fmt(TEXT_FONT, SEMI, 12.5, false, true, false)?,
                initial: fmt(TEXT_FONT, BOLD, 11.0, true, true, false)?,
                title: fmt(TEXT_FONT, SEMI, 18.0, false, true, false)?,
                tab: fmt(TEXT_FONT, MEDIUM, 14.0, true, true, false)?,
                row: fmt(TEXT_FONT, MEDIUM, 15.0, false, true, true)?,
                hint: fmt(TEXT_FONT, NORMAL, 13.0, false, true, false)?,
                url: fmt(TEXT_FONT, NORMAL, 13.0, false, true, true)?,
                folder: fmt(TEXT_FONT, SEMI, 19.0, true, true, true)?,
            };
            let pal = Palette { fg: 0xffffff, veil: 0, veil_alpha: 0.12, accent: 0x60a5fa };
            Ok(Ui { d2d, dw, f, rt: None, brush: None, surface: None, size: (0.0, 0.0), dpi: 96.0, pal, fade: 255, shift: 0 })
        }
    }

    /// 表示の準備: 画面と同じ大きさの透明な画像を作り、そこへ描けるようにする
    pub fn prepare(&mut self, hwnd: HWND, origin: POINT, px_w: u32, px_h: u32, dpi: f32) -> Result<()> {
        self.release();
        unsafe {
            let screen = GetDC(HWND::default());
            let dc = CreateCompatibleDC(screen);
            ReleaseDC(HWND::default(), screen);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: px_w as i32,
                    biHeight: -(px_h as i32), // 上から下の並び
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = match CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(b) => b,
                Err(e) => {
                    let _ = DeleteDC(dc);
                    return Err(e);
                }
            };
            let old = SelectObject(dc, bmp);
            // ここから先で失敗しても、Surface の Drop で片付く
            self.surface = Some(Surface { dc, bmp, old, hwnd, origin, size: SIZE { cx: px_w as i32, cy: px_h as i32 }, bits: bits as *const u8 });

            // 透明度つきで描くため、ソフトウェア描画 + 乗算済みアルファ
            // (GPU 描画は隠した後も 80 MB ほどメモリが残ったため使わない)
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: dpi,
                dpiY: dpi,
                usage: D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let dcrt = self.d2d.CreateDCRenderTarget(&props)?;
            dcrt.BindDC(dc, &RECT { left: 0, top: 0, right: px_w as i32, bottom: px_h as i32 })?;
            let rt: ID2D1RenderTarget = dcrt.cast()?;
            // 透明な所へ描く文字は ClearType(色にじみ方式)が使えないので、白黒の滑らかさにする
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            self.brush = Some(rt.CreateSolidColorBrush(&white(1.0), None)?);
            self.rt = Some(rt);
            self.dpi = dpi;
            self.size = (px_w as f32 * 96.0 / dpi, px_h as f32 * 96.0 / dpi);
        }
        Ok(())
    }

    /// 立ち上げ直後の1回目の表示が重い(実測 408ms、普段は 13ms)のを避けるための下ごしらえ。
    /// 小さな見えない画像に、使う書体すべてで日本語・数字・記号を1回描いて捨てる。
    /// 書体ファイルの読み込みと文字の形の用意が Windows 側に残るので、次に本番で描く時に速くなる。
    /// 描く部品はここで捨てる(常駐中のメモリは増やさない)。別のスレッドで呼んでよい
    pub fn warm_up() -> Result<()> {
        let mut ui = Ui::new()?;
        ui.prepare(HWND::default(), POINT::default(), 640, 360, 96.0)?;
        let sample = "12月7日(日) 21:05 検索 アプリ設定 色 画面 ABCabc 0123456789 … ・「」()";
        let f = &ui.f;
        let all = [
            &f.clock, &f.date, &f.small, &f.search, &f.label, &f.badge, &f.web, &f.tag, &f.initial, &f.title, &f.tab, &f.row, &f.hint,
            &f.url, &f.folder,
        ];
        let (rt, _) = ui.rt();
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
        }
        for fmt in all {
            ui.plain(sample, fmt, rect(0.0, 0.0, 640.0, 360.0), white(1.0));
        }
        // 記号の書体(検索・歯車・電源などの絵)
        let icons: String = ['\u{E721}', '\u{E713}', '\u{E7E8}', '\u{E711}', '\u{E76B}', '\u{E76C}'].iter().collect();
        ui.plain(&icons, &ui.f.icon, rect(0.0, 0.0, 640.0, 360.0), white(1.0));
        ui.plain(&icons, &ui.f.icon_small, rect(0.0, 0.0, 640.0, 360.0), white(1.0));
        unsafe {
            let _ = ui.rt().0.EndDraw(None, None);
        }
        ui.release();
        Ok(())
    }

    /// 開いている間に下の画面を読む。画面にはランチャー自身も写っているので、
    /// 写った色から「自分が描いた分」を差し引いて下の色を戻す(写った色 = 描いた色 + (1 - 描いた濃さ) × 下の色)。
    /// 自分がほぼ塗りつぶしている所(文字・箱)は戻せないので使わない。使える所が少なすぎる時は None
    pub fn read_under_live(&self) -> Option<Under> {
        const GX: i32 = 96;
        const GY: i32 = 54;
        let sf = self.surface.as_ref()?;
        let (w, h) = (sf.size.cx, sf.size.cy);
        // read_under と同じ範囲(横 20〜80%、縦 10〜90%)
        let (x0, y0, rw, rh) = (w / 5, h / 10, w * 3 / 5, h * 8 / 10);
        let mut cap: Vec<u8> = Vec::new();
        unsafe {
            let screen = GetDC(HWND::default());
            let dc = CreateCompatibleDC(screen);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: rw,
                    biHeight: -rh,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            if let Ok(bmp) = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                let old = SelectObject(dc, bmp);
                // 縮めずにそのまま写す(自分の画像と同じ場所の画素どうしで差し引くため)
                if BitBlt(dc, 0, 0, rw, rh, screen, sf.origin.x + x0, sf.origin.y + y0, SRCCOPY).is_ok() {
                    cap = std::slice::from_raw_parts(bits as *const u8, (rw * rh * 4) as usize).to_vec();
                }
                SelectObject(dc, old);
                let _ = DeleteObject(bmp);
            }
            let _ = DeleteDC(dc);
            ReleaseDC(HWND::default(), screen);
        }
        if cap.is_empty() || sf.bits.is_null() {
            return None;
        }
        let ours = unsafe { std::slice::from_raw_parts(sf.bits, (w * h * 4) as usize) };
        let mut px = Vec::with_capacity((GX * GY * 4) as usize);
        for j in 0..GY {
            for i in 0..GX {
                let (sx, sy) = (i * rw / GX + rw / (2 * GX), j * rh / GY + rh / (2 * GY));
                let c = &cap[((sy * rw + sx) * 4) as usize..][..4];
                let o = &ours[(((y0 + sy) * w + x0 + sx) * 4) as usize..][..4];
                let a = o[3] as f32 / 255.0;
                if a > 0.6 {
                    continue;
                }
                for k in 0..3 {
                    px.push(((c[k] as f32 - o[k] as f32) / (1.0 - a)).round().clamp(0.0, 255.0) as u8);
                }
                px.push(0);
            }
        }
        if px.len() / 4 < (GX * GY / 5) as usize {
            return None;
        }
        Some(analyze(&px))
    }

    /// 隠した時に呼ぶ。画像と描く先を手放してメモリを返す
    pub fn release(&mut self) {
        self.brush = None;
        self.rt = None;
        self.surface = None;
    }

    pub fn dpi(&self) -> f32 {
        self.dpi
    }

    /// 文字の色(設定の「文字」)
    fn fg(&self, a: f32) -> Color {
        hex(self.pal.fg, a)
    }

    /// 文字の影(文字が明るければ黒、暗ければ白)
    fn sh(&self, a: f32) -> Color {
        if luma(self.pal.fg) >= 0.5 { color(0.0, 0.0, 0.0, a) } else { color(1.0, 1.0, 1.0, a) }
    }

    /// 設定画面・フォルダーの箱の色(文字が明るければ暗い箱、暗ければ明るい箱)
    fn panel(&self, a: f32) -> Color {
        if luma(self.pal.fg) >= 0.5 { color(0.078, 0.086, 0.125, a) } else { color(0.965, 0.965, 0.975, a) }
    }

    fn acc(&self, a: f32) -> Color {
        hex(self.pal.accent, a)
    }

    /// 線形のグラデーションで四角を塗る(stops: (位置 0〜1, 色))
    fn fill_gradient(&self, r: D2D_RECT_F, from: (f32, f32), to: (f32, f32), stops: &[(f32, Color)]) {
        let rt = self.rt().0;
        let st: Vec<D2D1_GRADIENT_STOP> = stops.iter().map(|&(position, color)| D2D1_GRADIENT_STOP { position, color }).collect();
        unsafe {
            let Ok(coll) = rt.CreateGradientStopCollection(&st, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x: from.0, y: from.1 },
                endPoint: D2D_POINT_2F { x: to.0, y: to.1 },
            };
            if let Ok(b) = rt.CreateLinearGradientBrush(&props, None, &coll) {
                rt.FillRectangle(&r, &b);
            }
        }
    }

    fn stroke_circle(&self, cx: f32, cy: f32, r: f32, width: f32, c: Color) {
        let (rt, brush) = self.rt();
        unsafe {
            brush.SetColor(&c);
            rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx, y: cy }, radiusX: r, radiusY: r }, brush, width, None);
        }
    }

    /// 文字の幅を測る(DIP)
    fn measure(&self, s: &str, f: &IDWriteTextFormat) -> f32 {
        unsafe {
            let w = wide(s);
            match self.dw.CreateTextLayout(&w, f, 10000.0, 1000.0) {
                Ok(layout) => {
                    let mut m = DWRITE_TEXT_METRICS::default();
                    if layout.GetMetrics(&mut m).is_ok() { m.widthIncludingTrailingWhitespace } else { 0.0 }
                }
                Err(_) => 0.0,
            }
        }
    }

    fn rt(&self) -> (&ID2D1RenderTarget, &ID2D1SolidColorBrush) {
        (self.rt.as_ref().unwrap(), self.brush.as_ref().unwrap())
    }

    /// 文字を描く(影なし)
    fn plain(&self, s: &str, f: &IDWriteTextFormat, r: D2D_RECT_F, c: Color) {
        let (rt, brush) = self.rt();
        let w = wide(s);
        unsafe {
            brush.SetColor(&c);
            rt.DrawText(&w, f, &r, brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    /// 壁紙の上の文字。見本の text-shadow の代わりに、下へずらした薄い黒を先に描く
    fn text(&self, s: &str, f: &IDWriteTextFormat, r: D2D_RECT_F, a: f32) {
        self.plain(s, f, rect(r.left, r.top + 2.0, r.right, r.bottom + 2.0), self.sh(0.35 * a));
        self.plain(s, f, r, self.fg(a));
    }

    fn fill(&self, r: D2D_RECT_F, c: Color) {
        let (rt, brush) = self.rt();
        unsafe {
            brush.SetColor(&c);
            rt.FillRectangle(&r, brush);
        }
    }

    fn fill_round(&self, r: D2D_RECT_F, radius: f32, c: Color) {
        let (rt, brush) = self.rt();
        unsafe {
            brush.SetColor(&c);
            rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, brush);
        }
    }

    fn stroke_round(&self, r: D2D_RECT_F, radius: f32, c: Color) {
        let (rt, brush) = self.rt();
        unsafe {
            brush.SetColor(&c);
            rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, brush, 1.0, None);
        }
    }

    fn circle(&self, cx: f32, cy: f32, r: f32, c: Color) {
        let (rt, brush) = self.rt();
        unsafe {
            brush.SetColor(&c);
            rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx, y: cy }, radiusX: r, radiusY: r }, brush);
        }
    }

    fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: Color) {
        let (rt, brush) = self.rt();
        unsafe {
            brush.SetColor(&c);
            rt.DrawLine(D2D_POINT_2F { x: x0, y: y0 }, D2D_POINT_2F { x: x1, y: y1 }, brush, width, None);
        }
    }

    fn clip(&self, r: D2D_RECT_F) {
        unsafe { self.rt().0.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_ALIASED) };
    }

    fn unclip(&self) {
        unsafe { self.rt().0.PopAxisAlignedClip() };
    }

    /// アイコンを描く。まだ無ければ名前の頭文字の四角で代わりにする
    fn icon(&self, icon: Option<&Icon>, name: &str, r: D2D_RECT_F) {
        let rt = self.rt().0;
        if let Some(ic) = icon {
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let bmp = unsafe { rt.CreateBitmap(D2D_SIZE_U { width: ic.w, height: ic.h }, Some(ic.px.as_ptr() as _), ic.w * 4, &props) };
            if let Ok(bmp) = bmp {
                unsafe { rt.DrawBitmap(&bmp, Some(&r), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) };
                return;
            }
        }
        let size = r.right - r.left;
        self.fill_round(r, size * 0.25, self.fg(0.16));
        self.plain(&initial(name), &self.f.initial, r, self.fg(0.9));
    }

    /// アプリ1個(アイコン・名前・NEW 印)。x, y はタイルの左上
    fn tile(&self, tile: &Tile, tx: f32, ty: f32) {
        let ix = tx + (TILE_W - ICON) / 2.0;
        if let Some(minis) = &tile.minis {
            // フォルダー: 薄い四角の中に、中のアプリを 2x2 で小さく
            self.fill_round(rect(ix, ty, ix + ICON, ty + ICON), 12.0, self.fg(0.22));
            self.stroke_round(rect(ix, ty, ix + ICON, ty + ICON), 12.0, self.fg(0.25));
            const PAD: f32 = 5.0;
            let m = (ICON - PAD * 3.0) / 2.0;
            for (k, ic) in minis.iter().take(4).enumerate() {
                let mx = ix + PAD + (k % 2) as f32 * (m + PAD);
                let my = ty + PAD + (k / 2) as f32 * (m + PAD);
                self.icon(*ic, "", rect(mx, my, mx + m, my + m));
            }
        } else {
            self.icon(tile.icon, tile.name, rect(ix, ty, ix + ICON, ty + ICON));
        }
        self.text(tile.name, &self.f.label, rect(tx, ty + ICON + 6.0, tx + TILE_W, ty + TILE_H), 1.0);
        if tile.new {
            let bw = self.measure("NEW", &self.f.badge) + 10.0;
            let br = rect(tx + TILE_W - 14.0 - bw, ty - 4.0, tx + TILE_W - 14.0, ty + 9.0);
            self.fill_round(br, 6.5, self.acc(1.0));
            self.plain("NEW", &self.f.badge, br, on_color(self.pal.accent));
        }
    }

    /// 大きいフォルダー(2x2)。箱を4つに分け、3つは中のアプリを直接押せるように大きく、
    /// 右下は残りを小さく並べる(押すと開く)。中が4個ちょうどなら右下も直接押せる。
    /// 直接押せる所の四角と、フォルダーの中の何番目かを返す
    fn big_tile(&self, tile: &Tile, b: D2D_RECT_F, idx: usize, v: &View, cw: f32, tx: f32) -> Vec<(D2D_RECT_F, usize)> {
        let mut subs = Vec::new();
        self.fill_round(b, 22.0, self.fg(0.22));
        self.stroke_round(b, 22.0, self.fg(0.25));
        let minis = tile.minis.as_deref().unwrap_or(&[]);
        let n = minis.len();
        let q = BIG_BOX / 2.0;
        for k in 0..4 {
            let qr = rect(b.left + (k % 2) as f32 * q, b.top + (k / 2) as f32 * q, b.left + (k % 2 + 1) as f32 * q, b.top + (k / 2 + 1) as f32 * q);
            if k < 3 || n == 4 {
                let Some(ic) = minis.get(k) else { continue };
                if v.hover == Some(Hit::BigApp(idx, k)) {
                    self.fill_round(rect(qr.left + 4.0, qr.top + 4.0, qr.right - 4.0, qr.bottom - 4.0), 14.0, self.fg(0.14));
                }
                const S: f32 = 42.0;
                let (cx, cy) = ((qr.left + qr.right) / 2.0, (qr.top + qr.bottom) / 2.0);
                self.icon(*ic, "", rect(cx - S / 2.0, cy - S / 2.0, cx + S / 2.0, cy + S / 2.0));
                subs.push((qr, k));
            } else {
                // 残り(4個目から)を 2x2 で小さく
                const P: f32 = 9.0;
                let m = (q - P * 3.0) / 2.0;
                for (j, ic) in minis.iter().skip(3).take(4).enumerate() {
                    let mx = qr.left + P + (j % 2) as f32 * (m + P);
                    let my = qr.top + P + (j / 2) as f32 * (m + P);
                    self.icon(*ic, "", rect(mx, my, mx + m, my + m));
                }
            }
        }
        self.text(tile.name, &self.f.label, rect(tx, b.bottom + 6.0, tx + cw, b.bottom + 25.0), 1.0);
        if tile.new {
            let bw = self.measure("NEW", &self.f.badge) + 10.0;
            let br = rect(b.right - 6.0 - bw, b.top - 4.0, b.right - 6.0, b.top + 9.0);
            self.fill_round(br, 6.5, self.acc(1.0));
            self.plain("NEW", &self.f.badge, br, on_color(self.pal.accent));
        }
        subs
    }

    /// 文字を入れる欄の中身。長い時は終わりが見えるように左へずらす。文字の終わりの位置を返す
    fn input(&self, s: &str, placeholder: &str, f: &IDWriteTextFormat, r: D2D_RECT_F, focused: bool, shadow: bool) -> (f32, f32) {
        let avail = r.right - r.left - 2.0;
        if s.is_empty() {
            if shadow {
                self.text(placeholder, f, r, 0.75);
            } else {
                self.plain(placeholder, f, r, self.fg(0.45));
            }
            if focused {
                self.line(r.left, r.top + 4.0, r.left, r.bottom - 4.0, 1.0, self.fg(0.8));
            }
            return (r.left, r.top);
        }
        let tw = self.measure(s, f);
        let shift = (tw - avail).max(0.0);
        self.clip(r);
        let tr = rect(r.left - shift, r.top, r.left - shift + tw + 4.0, r.bottom);
        if shadow {
            self.text(s, f, tr, 1.0);
        } else {
            self.plain(s, f, tr, self.fg(0.95));
        }
        self.unclip();
        let cx = r.left - shift + tw + 1.0;
        if focused {
            self.line(cx, r.top + 4.0, cx, r.bottom - 4.0, 1.0, self.fg(0.9));
        }
        (cx, r.top)
    }

    /// 全部描く
    pub fn draw(&mut self, v: &View) -> DrawOut {
        let mut out = DrawOut {
            ok: true,
            hits: Vec::new(),
            rows_drawn: 0..0,
            list_h: 0.0,
            caret: (0.0, 0.0),
            app_rows: 0,
            folder_box: rect(0.0, 0.0, 0.0, 0.0),
            tiles: Vec::new(),
            folder_tiles: Vec::new(),
            pick: [rect(0.0, 0.0, 0.0, 0.0); 3],
            thumbs: Vec::new(),
            blocks: Vec::new(),
            screen: self.size,
        };
        self.pal = v.pal;
        let Some(rt) = self.rt.clone() else { return out };
        let (w, h) = self.size;
        let hov = |hit: Hit| v.hover == Some(hit);
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&color(0.0, 0.0, 0.0, 0.0)));
        }
        // 薄く暗くして文字を読みやすくする(見本の rgba(0,0,0,.12))。
        // 完全に透明な所はクリックが下の壁紙へ抜けてしまうので、この薄い黒は消さない
        // 幕の色と濃さは ⚙ の「色」で変えられる。濃さ 0 でも少しは残す
        let veil = hex(v.pal.veil, v.pal.veil_alpha.max(0.02));
        self.fill(rect(0.0, 0.0, w, h), veil);

        // アプリの場所の高さ。見せるのは MAX_ROWS 段まで(それより多い分はスクロール)
        let apps_h = |rows: usize| {
            let r = rows.min(MAX_ROWS);
            if r == 0 { APPS_MIN_H } else { (r as f32 * TILE_H + (r - 1) as f32 * TILE_GAP_Y).max(APPS_MIN_H) }
        };
        let web_h = if v.webs.is_empty() && v.all_webs.is_empty() { 0.0 } else { WEB_TOP + WEB_H };
        // セットのボタン: 横に並べ、入りきらなければ次の段へ
        let bundle_max = (w - 160.0).min(900.0);
        let mut bundle_pos: Vec<(f32, usize, f32)> = Vec::new(); // (段の中の x, 段, 幅)
        let mut bundle_lines: Vec<f32> = Vec::new(); // 段ごとの幅
        for name in &v.bundles {
            let bw = (self.measure(name, &self.f.web) + 52.0).min(260.0);
            match bundle_lines.last().copied() {
                Some(lw) if lw + BUNDLE_GAP + bw <= bundle_max => {
                    let n = bundle_lines.len() - 1;
                    bundle_pos.push((lw + BUNDLE_GAP, n, bw));
                    bundle_lines[n] = lw + BUNDLE_GAP + bw;
                }
                _ => {
                    bundle_lines.push(bw);
                    bundle_pos.push((0.0, bundle_lines.len() - 1, bw));
                }
            }
        }
        let bundle_block_h = bundle_lines.len() as f32 * (BUNDLE_H + BUNDLE_GAP) - BUNDLE_GAP;
        let bundle_h = if v.bundles.is_empty() { 0.0 } else { BUNDLE_TOP + bundle_block_h };
        let base = CLOCK_H + DATE_GAP + DATE_H + SEARCH_TOP + SEARCH_H + SEARCH_BOTTOM + apps_h(v.layout_rows) + bundle_h + web_h + FOOT_TOP + FOOT_H;
        // 窓の段の縮小画面の高さ: 画面の高さに収まるように、また数が多い時は横に収まるように縮める
        let n_wins = v.wins.len();
        let mut th = 0.0;
        if n_wins > 0 {
            let fixed = WIN_PAD * 2.0 + WIN_TITLE_H + WINS_BOTTOM;
            th = THUMB_H.min(h - 32.0 - base - fixed).max(THUMB_MIN_H);
            let avail = w - 120.0;
            let fit_w = (avail + WIN_GAP) / n_wins as f32 - WIN_GAP - WIN_PAD * 2.0;
            th = th.min(fit_w / THUMB_RATIO).max(THUMB_MIN_H);
        }
        let wins_h = if n_wins > 0 { th + WIN_PAD * 2.0 + WIN_TITLE_H + WINS_BOTTOM } else { 0.0 };
        let total = base + wins_h;
        let y0 = ((h - total) / 2.0).max(0.0);

        // 中身の大きさを先に測る(塊ごとの場所を決めるため)
        let t = unsafe { GetLocalTime() };
        let clock = format!("{}:{:02}", t.wHour, t.wMinute);
        const WD: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];
        let date = format!("{}月{}日({})", t.wMonth, t.wDay, WD[t.wDayOfWeek as usize % 7]);
        let clock_w = self.measure(&clock, &self.f.clock).max(self.measure(&date, &self.f.date)) + 8.0;

        let bigs: Vec<bool> = v.apps.iter().map(|t| t.big).collect();
        let (pos, rows, cols) = pack(&bigs);
        out.app_rows = rows;
        let grid_w = cols as f32 * TILE_W + cols.saturating_sub(1) as f32 * TILE_GAP_X;
        let hint_w = v.hint.map(|hn| self.measure(hn, &self.f.web) + 4.0).unwrap_or(0.0);
        let apps_w = grid_w.max(hint_w).max(TILE_W * 2.0);
        let apps_block_h = apps_h(rows.max(v.layout_rows));

        let (wins_n, wins_row_w, wins_ch) = self.wins_geom(v, th);

        let web_tag_w = self.measure("WEB", &self.f.tag);
        let web_widths: Vec<f32> = v.webs.iter().map(|wt| 27.0 + self.measure(wt.name, &self.f.web)).collect();
        // 「WEB」+ 間 + 項目(項目どうしの間も含む)
        let web_row_w = web_tag_w + web_widths.iter().map(|x| x + FOOT_GAP).sum::<f32>();

        let foot_items: [(&str, &IDWriteTextFormat, Option<Hit>); 4] = [
            (v.stats, &self.f.small, Some(Hit::Mem)),
            ("|", &self.f.small, None),
            ("\u{E713}", &self.f.icon_small, Some(Hit::Gear)),
            ("\u{E7E8}", &self.f.icon_small, Some(Hit::Power)),
        ];
        let foot_widths: Vec<f32> = foot_items.iter().map(|(s, f, _)| self.measure(s, f)).collect();
        let foot_row_w: f32 = foot_widths.iter().sum::<f32>() + FOOT_GAP * (foot_items.len() - 1) as f32;

        // 既定の場所: 縦に積んだ並び(真ん中そろえ)。動かした塊は、保存した割合の場所へ置く(画面の外へは出さない)
        let clock_t = y0;
        let search_t = clock_t + CLOCK_H + DATE_GAP + DATE_H + SEARCH_TOP;
        let wins_t = search_t + SEARCH_H + SEARCH_BOTTOM;
        let apps_t = wins_t + wins_h;
        let bundle_t = apps_t + apps_block_h + BUNDLE_TOP;
        let web_t = apps_t + apps_block_h + bundle_h + WEB_TOP;
        let foot_t = apps_t + apps_block_h + bundle_h + web_h + FOOT_TOP;
        let place = |b: Block, def_top: f32, bw: f32, bh: f32| -> D2D_RECT_F {
            match v.place[b as usize] {
                Some((fx, fy)) => {
                    let m = 8.0;
                    let left = (fx * w - bw / 2.0).clamp(m, (w - m - bw).max(m));
                    let top = (fy * h).clamp(m, (h - m - bh).max(m));
                    rect(left, top, left + bw, top + bh)
                }
                None => rect(w / 2.0 - bw / 2.0, def_top, w / 2.0 + bw / 2.0, def_top + bh),
            }
        };
        let mid = |r: &D2D_RECT_F| (r.left + r.right) / 2.0;
        let mut blocks: Vec<(Block, D2D_RECT_F)> = Vec::new();

        // 時計と日付
        let rc = place(Block::Clock, clock_t, clock_w, CLOCK_H + DATE_GAP + DATE_H);
        blocks.push((Block::Clock, rc));
        let (cx, y) = (mid(&rc), rc.top);
        // 見本は行の高さ = 文字の大きさ。DirectWrite は上に余白が付くので少し上げる
        self.text(&clock, &self.f.clock, rect(cx - w, y - 22.0, cx + w, y + CLOCK_H + 20.0), 1.0);
        let dy = y + CLOCK_H + DATE_GAP;
        self.text(&date, &self.f.date, rect(cx - w, dy, cx + w, dy + DATE_H), 0.95);

        // 検索欄(下線だけ)
        let rc = place(Block::Search, search_t, SEARCH_W + 16.0, SEARCH_H);
        blocks.push((Block::Search, rc));
        let y = rc.top;
        let sx = mid(&rc) - SEARCH_W / 2.0;
        self.line(sx, y + SEARCH_H - 0.5, sx + SEARCH_W, y + SEARCH_H - 0.5, 1.0, self.fg(0.55));
        let ty = y + 6.0;
        self.text("\u{E721}", &self.f.icon, rect(sx, ty, sx + 24.0, ty + 24.0), 0.9);
        let caret = self.input(v.search, "検索", &self.f.search, rect(sx + 30.0, ty, sx + SEARCH_W, ty + 24.0), v.focus == Field::Main, true);
        if v.focus == Field::Main {
            out.caret = caret;
        }
        out.hits.push((rect(sx - 8.0, y - 4.0, sx + SEARCH_W + 8.0, y + SEARCH_H + 4.0), Hit::Search));

        // 開いているウィンドウの段(縮小画面は DWM が後から窓の上に重ねる)
        if n_wins > 0 {
            let rc = place(Block::Wins, wins_t, wins_row_w, wins_ch);
            blocks.push((Block::Wins, rc));
            self.draw_wins(v, th, wins_n, rc.left, rc.top, &mut out);
        }

        // アプリ(左上から詰めて並べ、使った列の幅で中央にそろえる)
        let rc = place(Block::Apps, apps_t, apps_w, apps_block_h);
        blocks.push((Block::Apps, rc));
        let apps_top = rc.top;
        let acx = mid(&rc);
        if let Some(hint) = v.hint {
            self.text(hint, &self.f.web, rect(acx - hint_w / 2.0, apps_top, acx + hint_w / 2.0, apps_top + APPS_MIN_H / 2.0), 0.9);
        }
        let first_row = v.app_scroll.min(rows.saturating_sub(MAX_ROWS));
        let gx0 = acx - grid_w / 2.0;
        // 見せる段の外へはみ出す所(大きいフォルダーの半分など)は切る
        let area = rect(0.0, apps_top - 12.0, w, apps_top + apps_h(rows) + 2.0);
        self.clip(area);
        for (idx, tile) in v.apps.iter().enumerate() {
            let (r, c) = pos[idx];
            let span = if tile.big { 2 } else { 1 };
            if r + span <= first_row || r >= first_row + MAX_ROWS {
                continue;
            }
            let tx = gx0 + c as f32 * (TILE_W + TILE_GAP_X);
            let ry = apps_top + (r as f32 - first_row as f32) * (TILE_H + TILE_GAP_Y);
            let cw = span as f32 * TILE_W + (span - 1) as f32 * TILE_GAP_X;
            let ch = span as f32 * TILE_H + (span - 1) as f32 * TILE_GAP_Y;
            let cell = rect(tx, ry - 6.0, tx + cw, ry + ch);
            let drop = if tile.big {
                let bx = tx + (cw - BIG_BOX) / 2.0;
                rect(bx, ry, bx + BIG_BOX, ry + BIG_BOX)
            } else {
                let ix = tx + (TILE_W - ICON) / 2.0;
                rect(ix, ry, ix + ICON, ry + ICON)
            };
            let mut subs = Vec::new();
            if v.ghost.is_some_and(|g| g.0 == idx) {
                // つかんでいるアプリの行き先: 薄い枠だけ描いて空けておく
                let radius = if tile.big { 22.0 } else { 12.0 };
                self.fill_round(drop, radius, self.fg(0.10));
                self.stroke_round(drop, radius, self.fg(0.35));
            } else {
                if v.merge == Some(idx) {
                    // 重ねて待っている先: 一回り大きい薄い四角(離すとフォルダーになる印)
                    let d = rect(drop.left - 8.0, drop.top - 8.0, drop.right + 8.0, drop.bottom + 8.0);
                    self.fill_round(d, 16.0, self.fg(0.30));
                }
                if tile.big {
                    subs = self.big_tile(tile, drop, idx, v, cw, tx);
                } else {
                    let lift = if v.ghost.is_none() && hov(Hit::App(idx)) { 4.0 } else { 0.0 };
                    self.tile(tile, tx, ry - lift);
                }
            }
            let vis = intersect(&cell, &area);
            if vis.bottom > vis.top {
                out.hits.push((vis, Hit::App(idx)));
                for (sr, k) in subs {
                    let sv = intersect(&sr, &area);
                    if sv.bottom > sv.top {
                        out.hits.push((sv, Hit::BigApp(idx, k)));
                    }
                }
                out.tiles.push((cell, drop, idx));
            }
        }
        self.unclip();
        // 続きがある時は、右側に ︿ ﹀ を出す(押しても送れる)
        if rows > MAX_ROWS {
            let ax = acx + (TILES_PER_ROW as f32 * (TILE_W + TILE_GAP_X)) / 2.0 + 8.0;
            let bottom = apps_top + apps_h(rows);
            let page = format!("{}/{}", first_row + 1, rows - MAX_ROWS + 1);
            self.text(&page, &self.f.tag, rect(ax, (apps_top + bottom) / 2.0 - 10.0, ax + 40.0, (apps_top + bottom) / 2.0 + 10.0), 0.75);
            for (hit, glyph, top, on) in [
                (Hit::AppsUp, "\u{E70E}", apps_top, first_row > 0),
                (Hit::AppsDown, "\u{E70D}", bottom - 24.0, first_row + MAX_ROWS < rows),
            ] {
                if on {
                    let r = rect(ax - 4.0, top, ax + 24.0, top + 24.0);
                    self.text(glyph, &self.f.icon_small, r, if hov(hit) { 1.0 } else { 0.8 });
                    out.hits.push((r, hit));
                }
            }
        }
        // つかんでいるアプリは、マウスの所に少し浮かせて描く
        if let Some((gi, gx, gy)) = v.ghost {
            if let Some(tile) = v.apps.get(gi) {
                self.tile(tile, gx - TILE_W / 2.0, gy - ICON / 2.0 - 6.0);
            }
        }

        // セットのボタン
        if !v.bundles.is_empty() {
            let bw = bundle_lines.iter().fold(0.0f32, |a, b| a.max(*b));
            let rc = place(Block::Bundle, bundle_t, bw, bundle_block_h);
            blocks.push((Block::Bundle, rc));
            for (i, (name, (dx, line, iw))) in v.bundles.iter().zip(&bundle_pos).enumerate() {
                let x = mid(&rc) - bundle_lines[*line] / 2.0 + dx;
                let y = rc.top + *line as f32 * (BUNDLE_H + BUNDLE_GAP);
                let r = rect(x, y, x + iw, y + BUNDLE_H);
                let on = hov(Hit::Bundle(i));
                self.fill_round(r, BUNDLE_H / 2.0, self.fg(if on { 0.28 } else { 0.14 }));
                self.stroke_round(r, BUNDLE_H / 2.0, self.fg(if on { 0.70 } else { 0.35 }));
                self.text("\u{E768}", &self.f.icon_small, rect(x + 10.0, y, x + 30.0, y + BUNDLE_H), 0.95);
                let nr = rect(x + 36.0, y, x + iw - 12.0, y + BUNDLE_H);
                self.clip(nr);
                self.text(name, &self.f.web, nr, 1.0);
                self.unclip();
                out.hits.push((r, Hit::Bundle(i)));
            }
        }

        // Web の行(検索で全部外れた時も、場所はそのまま取っておく)
        if web_h > 0.0 {
            let rc = place(Block::Web, web_t, web_row_w.max(80.0), WEB_H);
            blocks.push((Block::Web, rc));
            let y = rc.top;
            if !v.webs.is_empty() {
                let mut x = mid(&rc) - web_row_w / 2.0;
                self.text("WEB", &self.f.tag, rect(x, y, x + web_tag_w + 2.0, y + WEB_H), 0.75);
                x += web_tag_w + FOOT_GAP;
                for (i, (wt, iw)) in v.webs.iter().zip(&web_widths).enumerate() {
                    let a = if hov(Hit::Web(i)) { 1.0 } else { 0.9 };
                    self.circle(x + 10.0, y + WEB_H / 2.0, 10.0, web_color(wt.name));
                    self.plain(&initial(wt.name), &self.f.initial, rect(x, y, x + 20.0, y + WEB_H), white(1.0));
                    self.text(wt.name, &self.f.web, rect(x + 27.0, y, x + iw + 2.0, y + WEB_H), a);
                    if hov(Hit::Web(i)) {
                        self.line(x + 27.0, y + WEB_H, x + iw, y + WEB_H, 1.0, self.fg(0.75));
                    }
                    out.hits.push((rect(x - 4.0, y - 4.0, x + iw + 4.0, y + WEB_H + 4.0), Hit::Web(i)));
                    x += iw + FOOT_GAP;
                }
            }
        }

        // 下の行: PCの状態 | ⚙ ⏻
        let rc = place(Block::Foot, foot_t, foot_row_w, FOOT_H);
        blocks.push((Block::Foot, rc));
        let y = rc.top;
        let mut x = mid(&rc) - foot_row_w / 2.0;
        let mut power_rect = rect(0.0, 0.0, 0.0, 0.0);
        for ((s, f, hit), iw) in foot_items.iter().zip(&foot_widths) {
            let a = match hit {
                Some(hh) if hov(*hh) || (*hh == Hit::Power && v.power_open) => 1.0,
                _ => 0.9,
            };
            let r = rect(x, y, x + iw + 2.0, y + FOOT_H);
            if *hit == Some(Hit::Mem) && v.mem_warn {
                // メモリが残り少ない: 赤い札にして目立たせる
                self.fill_round(rect(r.left - 10.0, r.top - 4.0, r.right + 10.0, r.bottom + 4.0), 8.0, color(0.80, 0.16, 0.16, 0.95));
                self.plain(s, f, r, white(1.0));
            } else {
                self.text(s, f, r, a);
            }
            if let Some(hh) = hit {
                out.hits.push((rect(r.left - 8.0, r.top - 6.0, r.right + 8.0, r.bottom + 6.0), *hh));
                if *hh == Hit::Power {
                    power_rect = r;
                }
            }
            x += iw + FOOT_GAP;
        }
        // 電源の項目: ⏻ の右に縦並び、⏻ の高さから下へ
        if v.power_open {
            let items_w = POWER_ITEMS.iter().map(|n| self.measure(&format!("もう一度押すと{n}"), &self.f.small)).fold(0.0, f32::max) + 16.0;
            let items_h = POWER_ITEMS.len() as f32 * (FOOT_H + 4.0) + 8.0;
            let px = if power_rect.right + 16.0 + items_w > w { power_rect.left - 16.0 - items_w } else { power_rect.right + 16.0 };
            let mut py = if power_rect.top + items_h > h { (power_rect.bottom - items_h).max(8.0) } else { power_rect.top };
            for (i, name) in POWER_ITEMS.iter().enumerate() {
                if i == 4 {
                    // 「ランチャーを終了」は電源とは別物なので、少し離す
                    py += 8.0;
                }
                let armed = v.power_armed == Some(i);
                let label = if armed { format!("もう一度押すと{name}") } else { name.to_string() };
                let iw = self.measure(&label, &self.f.small);
                if armed {
                    self.fill_round(rect(px - 6.0, py - 2.0, px + iw + 8.0, py + FOOT_H + 2.0), 6.0, self.acc(1.0));
                    self.plain(&label, &self.f.small, rect(px, py, px + iw + 2.0, py + FOOT_H), on_color(self.pal.accent));
                } else {
                    let a = if hov(Hit::PowerItem(i)) { 1.0 } else { 0.9 };
                    self.text(&label, &self.f.small, rect(px, py, px + iw + 2.0, py + FOOT_H), a);
                }
                out.hits.push((rect(px - 6.0, py - 2.0, px + iw + 8.0, py + FOOT_H + 2.0), Hit::PowerItem(i)));
                py += FOOT_H + 4.0;
            }
        }

        if v.edit {
            self.draw_edit(v, &blocks, &mut out);
        }
        out.blocks = blocks;
        if let Some(fv) = &v.folder {
            self.draw_folder(fv, v, &mut out);
        }
        if let Some(sv) = &v.settings {
            self.draw_settings(sv, v, &mut out);
        }
        if let Some(mv) = &v.mem {
            self.draw_mem(mv, v, &mut out);
        }

        unsafe {
            if let Err(e) = rt.EndDraw(None, None) {
                if e.code() == D2DERR_RECREATE_TARGET {
                    out.ok = false;
                    return out;
                }
            }
        }
        self.present();
        out
    }

    /// 開く時の動きの途中の値(濃さ 0〜255、下へずらす量 ピクセル)
    /// 今の濃さと位置のずれ(閉じる動きをここから始めるため)
    pub fn motion(&self) -> (u8, i32) {
        (self.fade, self.shift)
    }

    pub fn set_motion(&mut self, fade: u8, shift: i32) {
        self.fade = fade;
        self.shift = shift;
    }

    /// 描いてある画像を、今の濃さと位置で窓に渡す(描き直さない)
    pub fn present(&self) {
        let Some(sf) = &self.surface else { return };
        let src = POINT { x: 0, y: 0 };
        let at = POINT { x: sf.origin.x, y: sf.origin.y + self.shift };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: self.fade, AlphaFormat: AC_SRC_ALPHA as u8 };
        unsafe {
            let _ = UpdateLayeredWindow(sf.hwnd, HDC::default(), Some(&at), Some(&sf.size), sf.dc, Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
        }
    }

    /// 開いているウィンドウの段。1列で中央にそろえ、入りきらない分は省いて「+n」を出す
    /// 窓の段の大きさ: (並べる数, 段の幅, マスの高さ)
    fn wins_geom(&self, v: &View, th: f32) -> (usize, f32, f32) {
        let w = self.size.0;
        let cw = th * THUMB_RATIO + WIN_PAD * 2.0;
        let ch = th + WIN_PAD * 2.0 + WIN_TITLE_H;
        let per = (((w - 120.0 + WIN_GAP) / (cw + WIN_GAP)).floor() as usize).max(1);
        let n = v.wins.len().min(per);
        let row_w = n as f32 * cw + n.saturating_sub(1) as f32 * WIN_GAP;
        (n, row_w, ch)
    }

    fn draw_wins(&self, v: &View, th: f32, n: usize, x0: f32, y: f32, out: &mut DrawOut) {
        let tw = th * THUMB_RATIO;
        let cw = tw + WIN_PAD * 2.0;
        let ch = th + WIN_PAD * 2.0 + WIN_TITLE_H;
        let row_w = n as f32 * cw + n.saturating_sub(1) as f32 * WIN_GAP;
        // 縮小画面の上に別の箱(設定・フォルダー)が出ている時は、縮小画面を出さない(箱の上に重なってしまうため)
        let covered = v.settings.is_some() || v.folder.is_some() || v.mem.is_some();
        for (i, wt) in v.wins.iter().take(n).enumerate() {
            let cx = x0 + i as f32 * (cw + WIN_GAP);
            let cell = rect(cx, y, cx + cw, y + ch);
            let sel = v.win_sel == Some(i);
            if sel {
                self.fill_round(cell, 12.0, self.fg(0.22));
                self.stroke_round(cell, 12.0, self.fg(0.70));
            } else if v.hover == Some(Hit::Win(i)) || v.hover == Some(Hit::WinClose(i)) {
                self.fill_round(cell, 12.0, self.fg(0.12));
            }
            // 縮小画面の場所(縦横比を保ってマスに収める)
            let a = wt.aspect.clamp(0.3, 4.0);
            let (dw, dh) = if a > THUMB_RATIO { (tw, tw / a) } else { (th * a, th) };
            let (tx, ty) = (cx + WIN_PAD + (tw - dw) / 2.0, y + WIN_PAD + (th - dh) / 2.0);
            let dest = rect(tx, ty, tx + dw, ty + dh);
            if wt.iconic || covered {
                // 最小化中: 薄い箱の真ん中にアイコン(縮小画面に中身が映らないため)
                let bx = rect(cx + WIN_PAD, y + WIN_PAD, cx + WIN_PAD + tw, y + WIN_PAD + th);
                self.fill_round(bx, 8.0, self.fg(0.10));
                self.stroke_round(bx, 8.0, self.fg(0.30));
                let s = (th * 0.4).min(48.0);
                let (mx, my) = ((bx.left + bx.right) / 2.0, (bx.top + bx.bottom) / 2.0);
                self.icon(wt.icon, wt.title, rect(mx - s / 2.0, my - s / 2.0, mx + s / 2.0, my + s / 2.0));
            } else {
                out.thumbs.push((dest, i));
            }
            // 題名(アイコン + 文字。長い物は「…」)
            let ty2 = y + WIN_PAD + th + 4.0;
            let ix = cx + WIN_PAD;
            self.icon(wt.icon, wt.title, rect(ix, ty2 + 2.0, ix + 16.0, ty2 + 18.0));
            // 閉じる ×: 指を乗せている時と選んでいる時だけ、題名の右端に出す。
            // 縮小画面の上は DWM が上から描いて隠れてしまうので、題名の行に置く
            let hov_x = v.hover == Some(Hit::WinClose(i));
            let show_x = sel || hov_x || v.hover == Some(Hit::Win(i));
            let right = cx + cw - WIN_PAD;
            let text_r = if show_x { right - 26.0 } else { right };
            self.text(wt.title, &self.f.wtitle, rect(ix + 22.0, ty2, text_r, ty2 + 20.0), 1.0);
            out.hits.push((cell, Hit::Win(i)));
            if show_x {
                let (xc, yc) = (right - 10.0, ty2 + 10.0);
                if hov_x {
                    self.circle(xc, yc, 10.0, color(0.85, 0.20, 0.20, 0.95));
                }
                let k = 4.0;
                let c = if hov_x { white(1.0) } else { self.fg(0.85) };
                self.line(xc - k, yc - k, xc + k, yc + k, 1.6, c);
                self.line(xc - k, yc + k, xc + k, yc - k, 1.6, c);
                // 後に積んだ物が先に当たる(hit_at は逆順に探す)
                out.hits.push((rect(xc - 12.0, yc - 12.0, xc + 12.0, yc + 12.0), Hit::WinClose(i)));
            }
        }
        if v.wins.len() > n {
            let more = format!("+{}", v.wins.len() - n);
            let mx = x0 + row_w + 10.0;
            self.text(&more, &self.f.tag, rect(mx, y, mx + 40.0, y + ch), 0.8);
        }
    }

    /// 配置の編集: 塊ごとに枠と名前を出し、上に説明と「元に戻す」「完了」の帯を出す。
    /// 押せる物は塊と帯だけにする(アプリを押しても起動しない)
    fn draw_edit(&self, v: &View, blocks: &[(Block, D2D_RECT_F)], out: &mut DrawOut) {
        let (w, h) = self.size;
        let hov = |hit: Hit| v.hover == Some(hit);
        out.hits.clear();
        if v.edit_snap {
            self.line(w / 2.0, 0.0, w / 2.0, h, 1.0, self.acc(0.9));
        }
        for (b, r) in blocks {
            let r2 = rect(r.left - 10.0, r.top - 10.0, r.right + 10.0, r.bottom + 10.0);
            let held = v.edit_drag == Some(*b);
            let a = if held { 0.16 } else if hov(Hit::Block(*b)) { 0.10 } else { 0.05 };
            self.fill_round(r2, 12.0, self.fg(a));
            self.stroke_round(r2, 12.0, if held { self.acc(1.0) } else { self.fg(0.55) });
            let label = b.label();
            let lw = self.measure(label, &self.f.tag) + 4.0;
            // 名前の札は枠の上。画面の上端に付けた時は枠の下に出す
            let ly = if r2.top - 24.0 < 4.0 { r2.bottom + 2.0 } else { r2.top - 24.0 };
            let lr = rect(r2.left, ly, r2.left + lw + 16.0, ly + 22.0);
            self.fill_round(lr, 6.0, if held { self.acc(1.0) } else { self.panel(0.85) });
            let c = if held { on_color(self.pal.accent) } else { self.fg(0.95) };
            self.plain(label, &self.f.tag, rect(lr.left + 8.0, lr.top, lr.left + 8.0 + lw, lr.bottom), c);
            out.hits.push((r2, Hit::Block(*b)));
            out.hits.push((lr, Hit::Block(*b)));
        }
        // 上の帯
        let msg = "動かしたい所をドラッグ。真ん中に近づけると吸い付きます";
        let mw = self.measure(msg, &self.f.small) + 4.0;
        let rw = self.measure("元に戻す", &self.f.tab) + 28.0;
        let dw = self.measure("完了", &self.f.tab) + 36.0;
        let total = mw + 20.0 + rw + 8.0 + dw;
        let (bx, by) = ((w - total) / 2.0 - 16.0, 16.0);
        let bar = rect(bx, by, bx + total + 32.0, by + 48.0);
        self.fill_round(bar, 12.0, self.panel(0.94));
        self.stroke_round(bar, 12.0, self.fg(0.12));
        out.hits.push((bar, Hit::EditBar));
        let mut x = bx + 16.0;
        self.plain(msg, &self.f.small, rect(x, by, x + mw, by + 48.0), self.fg(0.9));
        x += mw + 20.0;
        let reset = rect(x, by + 10.0, x + rw, by + 38.0);
        self.fill_round(reset, 6.0, self.fg(if hov(Hit::EditReset) { 0.20 } else { 0.10 }));
        self.plain("元に戻す", &self.f.tab, reset, self.fg(0.95));
        out.hits.push((reset, Hit::EditReset));
        x += rw + 8.0;
        let done = rect(x, by + 10.0, x + dw, by + 38.0);
        self.fill_round(done, 6.0, self.acc(if hov(Hit::EditDone) { 0.8 } else { 1.0 }));
        self.plain("完了", &self.f.tab, done, on_color(self.pal.accent));
        out.hits.push((done, Hit::EditDone));
    }

    /// 開いたフォルダー: 真ん中に箱を出し、名前(押すと変えられる)と中のアプリを4列で並べる
    fn draw_folder(&self, fv: &FolderView, v: &View, out: &mut DrawOut) {
        const COLS: usize = 4;
        const PAD: f32 = 24.0;
        const HEAD: f32 = 60.0;
        let (w, h) = self.size;
        let hov = |hit: Hit| v.hover == Some(hit);
        self.fill(rect(0.0, 0.0, w, h), color(0.0, 0.0, 0.0, 0.25));
        out.hits.push((rect(0.0, 0.0, w, h), Hit::FolderOutside));

        let rows = fv.apps.len().max(1).div_ceil(COLS);
        let bw = COLS as f32 * TILE_W + (COLS - 1) as f32 * TILE_GAP_X + PAD * 2.0;
        let bh = HEAD + rows as f32 * TILE_H + (rows - 1) as f32 * TILE_GAP_Y + PAD;
        let (bx, by) = ((w - bw) / 2.0, (h - bh) / 2.0);
        let bbox = rect(bx, by, bx + bw, by + bh);
        self.fill_round(bbox, 18.0, self.panel(0.80));
        self.stroke_round(bbox, 18.0, if fv.out { self.acc(1.0) } else { self.fg(0.12) });
        out.hits.push((bbox, Hit::FolderBox));
        out.folder_box = bbox;

        // 名前。押すと書き換えられる
        // 右上: 大きさの切り替え(1x1 ⇔ 2x2)
        let label = if fv.big { "1×1 にする" } else { "2×2 にする" };
        let sw = self.measure(label, &self.f.tab) + 20.0;
        let sr = rect(bx + bw - PAD - sw, by + 18.0, bx + bw - PAD, by + 44.0);
        self.fill_round(sr, 6.0, self.fg(if hov(Hit::FolderSize) { 0.20 } else { 0.10 }));
        self.plain(label, &self.f.tab, sr, self.fg(0.9));
        out.hits.push((sr, Hit::FolderSize));
        let nr = rect(bx + PAD + sw + 8.0, by + 16.0, bx + bw - PAD - sw - 8.0, by + 16.0 + 30.0);
        if v.focus == Field::FolderName {
            self.fill_round(nr, 6.0, self.fg(0.08));
            self.stroke_round(nr, 6.0, self.acc(1.0));
            out.caret = self.input(fv.name, "名前", &self.f.title, rect(nr.left + 10.0, nr.top + 3.0, nr.right - 10.0, nr.bottom - 3.0), true, false);
        } else {
            if hov(Hit::FolderName) {
                self.fill_round(nr, 6.0, self.fg(0.06));
            }
            self.plain(fv.name, &self.f.folder, nr, self.fg(0.95));
        }
        out.hits.push((nr, Hit::FolderName));

        for (i, tile) in fv.apps.iter().enumerate() {
            let tx = bx + PAD + (i % COLS) as f32 * (TILE_W + TILE_GAP_X);
            let ty = by + HEAD + (i / COLS) as f32 * (TILE_H + TILE_GAP_Y) + 4.0;
            if fv.ghost.is_some_and(|g| g.0 == i) {
                let ix = tx + (TILE_W - ICON) / 2.0;
                self.fill_round(rect(ix, ty, ix + ICON, ty + ICON), 12.0, self.fg(0.10));
                self.stroke_round(rect(ix, ty, ix + ICON, ty + ICON), 12.0, self.fg(0.35));
            } else {
                let lift = if fv.ghost.is_none() && hov(Hit::FolderApp(i)) { 4.0 } else { 0.0 };
                self.tile(tile, tx, ty - lift);
            }
            let cell = rect(tx, ty - 6.0, tx + TILE_W, ty + TILE_H);
            out.hits.push((cell, Hit::FolderApp(i)));
            out.folder_tiles.push((cell, cell, i));
        }
        if fv.out {
            let msg = "離すとフォルダーから出します";
            let tw = self.measure(msg, &self.f.hint) + 4.0;
            self.text(msg, &self.f.hint, rect((w - tw) / 2.0, by + bh + 10.0, (w + tw) / 2.0, by + bh + 30.0), 0.9);
        }
        if let Some((gi, gx, gy)) = fv.ghost {
            if let Some(tile) = fv.apps.get(gi) {
                self.tile(tile, gx - TILE_W / 2.0, gy - ICON / 2.0 - 6.0);
            }
        }
    }

    /// 設定画面(⚙)。アプリ タブ: 全部のアプリから画面に出す物を選ぶ。Web タブ: 名前と URL の追加・削除
    fn draw_settings(&self, sv: &SettingsView, v: &View, out: &mut DrawOut) {
        let (w, h) = self.size;
        let hov = |hit: Hit| v.hover == Some(hit);
        let accent = self.acc(1.0);
        // 色タブでは後ろを暗くしない(変えた色が後ろの画面でどう見えるか確かめながら選べるように)
        if sv.tab != 2 {
            self.fill(rect(0.0, 0.0, w, h), color(0.0, 0.0, 0.0, 0.25));
        }
        out.hits.push((rect(0.0, 0.0, w, h), Hit::SetOutside));

        let bh = (h * 0.76).min(600.0);
        let (bx, by) = ((w - BOX_W) / 2.0, (h - bh) / 2.0);
        let bright = bx + BOX_W;
        let bbox = rect(bx, by, bright, by + bh);
        self.fill_round(bbox, 14.0, self.panel(0.94));
        self.stroke_round(bbox, 14.0, self.fg(0.12));
        out.hits.push((bbox, Hit::SetBox));

        // 見出し: 設定 …… アプリ Web ✕
        let hy = by + 14.0;
        self.plain("設定", &self.f.title, rect(bx + 18.0, hy, bx + 120.0, hy + 28.0), self.fg(1.0));
        let close = rect(bright - 18.0 - 28.0, hy, bright - 18.0, hy + 28.0);
        self.plain("\u{E711}", &self.f.icon_small, close, self.fg(if hov(Hit::SetClose) { 1.0 } else { 0.7 }));
        out.hits.push((close, Hit::SetClose));
        let mut rx = close.left - 6.0;
        for (i, name) in [(0, "アプリ"), (1, "Web"), (4, "セット"), (2, "色"), (3, "画面")].into_iter().rev() {
            let tw = self.measure(name, &self.f.tab) + 24.0;
            let r = rect(rx - tw, hy + 1.0, rx, hy + 27.0);
            if sv.tab == i {
                self.fill_round(r, 6.0, self.fg(0.14));
            }
            let a = if sv.tab == i || hov(Hit::SetTab(i)) { 1.0 } else { 0.7 };
            self.plain(name, &self.f.tab, r, self.fg(a));
            out.hits.push((r, Hit::SetTab(i)));
            rx -= tw + 6.0;
        }
        let mut cy = hy + 28.0 + 12.0;
        let (lx, lr) = (bx + 18.0, bright - 18.0);

        if sv.tab == 0 {
            self.draw_set_search(sv, v, out, lx, lr, cy);
            cy += 36.0 + 6.0;
            self.plain(
                "オンにしたアプリが画面に並びます。新しく入れたアプリも自動でこの一覧に出ます。",
                &self.f.hint,
                rect(lx, cy, lr, cy + 20.0),
                self.fg(0.75),
            );
            cy += 24.0;

            self.draw_rows(sv, v, out, rect(bx + 10.0, cy, bright - 10.0, by + bh - 10.0));
        } else if sv.tab == 2 {
            self.draw_colors(&sv.color, v, out, lx, lr, cy);
        } else if sv.tab == 4 {
            self.draw_bundles(sv, v, out, lx, lr, cy, by + bh - 10.0);
        } else if sv.tab == 3 {
            // 画面タブ: Windows 標準の切り替え(ランチャーを止めてもそのまま残る)
            let sc = &sv.screen;
            for (label, on, hit) in [
                ("パソコンを立ち上げた時に、ランチャーも起動する", sc.autostart, Hit::ShellAutostart),
                ("デスクトップのアイコンを隠す", sc.icons_hidden, Hit::ShellIcons),
                ("タスクバーを自動で隠す(画面の一番下にマウスを持っていくと出ます)", sc.autohide, Hit::ShellTaskbar),
                ("再起動とシャットダウンは、もう一度押して確かめてから実行する", sc.power_confirm, Hit::ShellConfirm),
                ("Alt+Tab で、Windows の切り替え画面の代わりにランチャーを開く", sc.alt_tab, Hit::ShellAltTab),
                ("管理者で動くゲームの中でも Alt+Tab でランチャーを開く(オン・オフの時に Windows の確認が出ます)", sc.admin_keys, Hit::ShellAdminKeys),
            ] {
                let row = rect(lx - 8.0, cy, lr + 8.0, cy + 36.0);
                // 管理者のゲーム用は、Alt+Tab がオンの時だけ意味がある
                let enabled = hit != Hit::ShellAdminKeys || sc.alt_tab;
                self.switch_row(label, on, enabled, row, hit, v, out);
                cy += 38.0;
            }
            // 画面の並びを変える(押すと設定を閉じて、配置の編集に入る)
            let row = rect(lx - 8.0, cy, lr + 8.0, cy + 36.0);
            if hov(Hit::ShellLayout) {
                self.fill_round(row, 6.0, self.fg(0.06));
            }
            self.plain("時計・検索・アプリなどの場所を、ドラッグで自由に動かす", &self.f.row, rect(lx, row.top, lr - 90.0, row.bottom), self.fg(0.95));
            let mid = (row.top + row.bottom) / 2.0;
            let b = rect(lr - 72.0, mid - 13.0, lr, mid + 13.0);
            self.fill_round(b, 6.0, self.acc(if hov(Hit::ShellLayout) { 0.8 } else { 1.0 }));
            self.plain("動かす", &self.f.tab, b, on_color(self.pal.accent));
            out.hits.push((row, Hit::ShellLayout));
            cy += 38.0;
            cy += 6.0;
            for line in [
                "アイコンとタスクバーは Windows の標準の切り替えです。ランチャーを止めても、そのまま残ります。",
                "使うのをやめる時は、先にこの3つ(起動・アイコン・タスクバー)をオフにしてください。",
                "ランチャーを終わらせるには ⏻ →「ランチャーを終了」。",
            ] {
                self.plain(line, &self.f.hint, rect(lx, cy, lr, cy + 20.0), self.fg(0.75));
                cy += 22.0;
            }
        } else {
            // 追加の欄: 名前・URL・追加
            let ih = 32.0;
            let add = rect(lr - 64.0, cy, lr, cy + ih);
            let name = rect(lx, cy, lx + 170.0, cy + ih);
            let url = rect(name.right + 8.0, cy, add.left - 8.0, cy + ih);
            for (r, s, ph, field, hit) in [
                (name, sv.web_name, "名前(例: YouTube Studio)", Field::WebName, Hit::WebName),
                (url, sv.web_url, "https://...", Field::WebUrl, Hit::WebUrl),
            ] {
                let focused = v.focus == field;
                self.fill_round(r, 6.0, self.fg(0.06));
                self.stroke_round(r, 6.0, if focused { accent } else { self.fg(0.15) });
                let c = self.input(s, ph, &self.f.row, rect(r.left + 10.0, r.top + 4.0, r.right - 8.0, r.bottom - 4.0), focused, false);
                if focused {
                    out.caret = c;
                }
                out.hits.push((r, hit));
            }
            self.fill_round(add, 6.0, self.acc(if hov(Hit::WebAdd) { 0.8 } else { 1.0 }));
            self.plain("追加", &self.f.tab, add, on_color(self.pal.accent));
            out.hits.push((add, Hit::WebAdd));
            cy += ih + 6.0;
            self.plain("名前と URL を入れて「追加」(Enter でも可)。Tab で欄を移れます。", &self.f.hint, rect(lx, cy, lr, cy + 20.0), self.fg(0.75));
            cy += 26.0;

            for (i, wt) in v.all_webs.iter().enumerate() {
                let top = cy + i as f32 * ROW_H;
                if top + ROW_H > by + bh - 10.0 {
                    break;
                }
                let mid = top + ROW_H / 2.0;
                let x0 = lx;
                self.circle(x0 + 10.0, mid, 10.0, web_color(wt.name));
                self.plain(&initial(wt.name), &self.f.initial, rect(x0, mid - 10.0, x0 + 20.0, mid + 10.0), white(1.0));
                let del_w = self.measure("削除", &self.f.tab) + 12.0;
                let del = rect(lr - del_w, mid - 12.0, lr, mid + 12.0);
                self.plain("削除", &self.f.tab, del, self.fg(if hov(Hit::WebDel(i)) { 1.0 } else { 0.6 }));
                out.hits.push((del, Hit::WebDel(i)));
                let nw = self.measure(wt.name, &self.f.row).min(200.0);
                self.plain(wt.name, &self.f.row, rect(x0 + 32.0, top, x0 + 32.0 + nw + 2.0, top + ROW_H), self.fg(0.95));
                self.plain(wt.url, &self.f.url, rect(x0 + 32.0 + nw + 14.0, top, del.left - 10.0, top + ROW_H), self.fg(0.5));
            }
            if v.all_webs.is_empty() {
                self.plain("まだありません。", &self.f.hint, rect(lx, cy, lr, cy + ROW_H), self.fg(0.75));
            }
        }
    }

    /// 設定の検索欄
    fn draw_set_search(&self, sv: &SettingsView, v: &View, out: &mut DrawOut, lx: f32, lr: f32, cy: f32) {
        let accent = self.acc(1.0);
        // 検索欄
        let sr = rect(lx, cy, lr, cy + 36.0);
        self.fill_round(sr, 8.0, self.fg(0.08));
        self.line(sr.left + 4.0, sr.bottom - 1.0, sr.right - 4.0, sr.bottom - 1.0, 2.0, accent);
        self.plain("\u{E721}", &self.f.icon, rect(sr.left + 6.0, sr.top, sr.left + 30.0, sr.bottom), self.fg(0.8));
        let c = self.input(
            sv.query,
            "インストールされているアプリを検索",
            &self.f.search,
            rect(sr.left + 34.0, sr.top + 6.0, sr.right - 10.0, sr.bottom - 6.0),
            v.focus == Field::SetSearch,
            false,
        );
        if v.focus == Field::SetSearch {
            out.caret = c;
        }
        out.hits.push((sr, Hit::SetSearch));
    }

    /// 設定の、スイッチ付きの一覧(スクロールする)
    fn draw_rows(&self, sv: &SettingsView, v: &View, out: &mut DrawOut, list: D2D_RECT_F) {
        let hov = |hit: Hit| v.hover == Some(hit);
        let accent = self.acc(1.0);
        // 一覧(スクロールする)
        out.list_h = list.bottom - list.top;
        self.clip(list);
        let first = ((sv.scroll / ROW_H).floor().max(0.0) as usize).min(sv.rows.len());
        let last = (((sv.scroll + out.list_h) / ROW_H).ceil() as usize).min(sv.rows.len());
        out.rows_drawn = first..last.max(first);
        for i in out.rows_drawn.clone() {
            let row = &sv.rows[i];
            let top = list.top - sv.scroll + i as f32 * ROW_H;
            let r = rect(list.left, top, list.right, top + ROW_H);
            if hov(Hit::Toggle(i)) {
                self.fill_round(rect(r.left, r.top + 1.0, r.right, r.bottom - 1.0), 6.0, self.fg(0.06));
            }
            let x0 = r.left + 8.0;
            let mid = top + ROW_H / 2.0;
            self.icon(row.icon, row.name, rect(x0, mid - ROW_ICON / 2.0, x0 + ROW_ICON, mid + ROW_ICON / 2.0));
            // 右端: スイッチ
            let tr = rect(r.right - 8.0 - 34.0, mid - 9.0, r.right - 8.0, mid + 9.0);
            self.fill_round(tr, 9.0, if row.on { accent } else { self.fg(0.18) });
            self.circle(if row.on { tr.right - 9.0 } else { tr.left + 9.0 }, mid, 6.0, white(1.0));
            let mut name_r = tr.left - 12.0;
            if row.new {
                let bw = self.measure("NEW", &self.f.badge) + 10.0;
                let br = rect(name_r - bw, mid - 6.5, name_r, mid + 6.5);
                self.fill_round(br, 6.5, accent);
                self.plain("NEW", &self.f.badge, br, on_color(self.pal.accent));
                name_r = br.left - 8.0;
            }
            self.plain(row.name, &self.f.row, rect(x0 + ROW_ICON + 12.0, top, name_r, top + ROW_H), self.fg(0.95));
            // 一覧の外にはみ出た部分は押せないようにする
            let vis = rect(r.left, r.top.max(list.top), r.right, r.bottom.min(list.bottom));
            if vis.bottom > vis.top {
                out.hits.push((vis, Hit::Toggle(i)));
            }
        }
        if sv.rows.is_empty() {
            self.plain(
                "見つかりません(一覧を読み込み中のこともあります)",
                &self.f.hint,
                rect(list.left + 8.0, list.top, list.right, list.top + ROW_H),
                self.fg(0.75),
            );
        }
        self.unclip();
    }

    /// 設定の、文字を入れる欄
    fn set_field(&self, v: &View, out: &mut DrawOut, r: D2D_RECT_F, s: &str, ph: &str, field: Field, hit: Hit) {
        let focused = v.focus == field;
        self.fill_round(r, 6.0, self.fg(0.06));
        self.stroke_round(r, 6.0, if focused { self.acc(1.0) } else { self.fg(0.15) });
        let c = self.input(s, ph, &self.f.row, rect(r.left + 10.0, r.top + 4.0, r.right - 8.0, r.bottom - 4.0), focused, false);
        if focused {
            out.caret = c;
        }
        out.hits.push((r, hit));
    }

    /// 設定のセット タブ
    #[allow(clippy::too_many_arguments)]
    fn draw_bundles(&self, sv: &SettingsView, v: &View, out: &mut DrawOut, lx: f32, lr: f32, mut cy: f32, bottom: f32) {
        let hov = |hit: Hit| v.hover == Some(hit);
        let ih = 32.0;
        if let Some(name) = sv.bundle_edit {
            // 1つのセットの中身を選ぶ
            let back = rect(lx, cy, lx + 92.0, cy + ih);
            self.fill_round(back, 6.0, self.fg(if hov(Hit::BundleBack) { 0.20 } else { 0.10 }));
            self.plain("← 一覧へ", &self.f.tab, back, self.fg(0.95));
            out.hits.push((back, Hit::BundleBack));
            self.set_field(v, out, rect(back.right + 8.0, cy, lr, cy + ih), name, "セットの名前", Field::BundleRename, Hit::BundleRename);
            cy += ih + 8.0;
            self.draw_set_search(sv, v, out, lx, lr, cy);
            cy += 42.0;
            let msg = "オンにした物を、ボタン1つでまとめて開きます。自動で保存されます。";
            self.plain(msg, &self.f.hint, rect(lx, cy, lr, cy + 20.0), self.fg(0.75));
            cy += 24.0;
            self.draw_rows(sv, v, out, rect(lx - 8.0, cy, lr + 8.0, bottom));
            return;
        }
        let add = rect(lr - 64.0, cy, lr, cy + ih);
        let name_r = rect(lx, cy, add.left - 8.0, cy + ih);
        self.set_field(v, out, name_r, sv.bundle_name, "新しいセットの名前(例: ゲーム)", Field::BundleName, Hit::BundleName);
        self.fill_round(add, 6.0, self.acc(if hov(Hit::BundleAdd) { 0.8 } else { 1.0 }));
        self.plain("追加", &self.f.tab, add, on_color(self.pal.accent));
        out.hits.push((add, Hit::BundleAdd));
        cy += ih + 6.0;
        let msg = "いくつものアプリと Web を、ボタン1つでまとめて開けます。";
        self.plain(msg, &self.f.hint, rect(lx, cy, lr, cy + 20.0), self.fg(0.75));
        cy += 26.0;
        for (i, (name, sum)) in sv.bundles.iter().enumerate() {
            let top = cy + i as f32 * ROW_H;
            if top + ROW_H > bottom {
                break;
            }
            let mid = top + ROW_H / 2.0;
            let mut x = lr;
            for (label, hit) in [("削除", Hit::BundleDel(i)), ("中身を変える", Hit::BundleEdit(i))] {
                let bw = self.measure(label, &self.f.tab) + 16.0;
                let r = rect(x - bw, mid - 13.0, x, mid + 13.0);
                self.plain(label, &self.f.tab, r, self.fg(if hov(hit) { 1.0 } else { 0.65 }));
                out.hits.push((r, hit));
                x -= bw + 4.0;
            }
            let nw = self.measure(name, &self.f.row).min(260.0);
            self.plain(name, &self.f.row, rect(lx, top, lx + nw + 2.0, top + ROW_H), self.fg(0.95));
            self.plain(sum, &self.f.url, rect(lx + nw + 14.0, top, x - 6.0, top + ROW_H), self.fg(0.5));
        }
        if sv.bundles.is_empty() {
            self.plain("まだありません。", &self.f.hint, rect(lx, cy, lr, cy + ROW_H), self.fg(0.75));
        }
    }

    /// メモリの内訳の箱
    fn draw_mem(&self, mv: &MemView, v: &View, out: &mut DrawOut) {
        const W: f32 = 520.0;
        const PAD: f32 = 22.0;
        const ROW: f32 = 38.0;
        let (w, h) = self.size;
        let hov = |hit: Hit| v.hover == Some(hit);
        let red = color(0.90, 0.25, 0.25, 1.0);
        self.fill(rect(0.0, 0.0, w, h), color(0.0, 0.0, 0.0, 0.25));
        out.hits.push((rect(0.0, 0.0, w, h), Hit::MemOutside));
        let t = &mv.totals;
        let bh = PAD + 32.0 + 26.0 + 16.0 + 24.0 + 34.0 + mv.rows.len() as f32 * ROW + 28.0 + PAD - 4.0;
        let (x0, y0) = ((w - W) / 2.0, ((h - bh) / 2.0).max(8.0));
        let b = rect(x0, y0, x0 + W, y0 + bh);
        self.fill_round(b, 14.0, self.panel(0.96));
        self.stroke_round(b, 14.0, self.fg(0.12));
        out.hits.push((b, Hit::MemBox));
        let (lx, lr) = (x0 + PAD, x0 + W - PAD);
        let mut y = y0 + PAD - 4.0;
        self.plain("メモリ", &self.f.title, rect(lx, y, lr, y + 28.0), self.fg(1.0));
        let close = rect(lr - 28.0, y, lr, y + 28.0);
        self.plain("\u{E711}", &self.f.icon_small, close, self.fg(if hov(Hit::MemX) { 1.0 } else { 0.7 }));
        out.hits.push((close, Hit::MemX));
        y += 36.0;
        // 実メモリの使用量と帯(タスクマネージャーと同じ数え方)
        let s = format!("使用中 {:.1} / {:.1} GB({:.0}%)", t.phys, t.phys_total, t.ratio() * 100.0);
        self.plain(&s, &self.f.row, rect(lx, y, lr, y + 22.0), self.fg(0.95));
        y += 26.0;
        self.fill_round(rect(lx, y, lr, y + 8.0), 4.0, self.fg(0.15));
        let fill = (lr - lx) * (t.ratio() as f32).clamp(0.02, 1.0);
        self.fill_round(rect(lx, y, lx + fill, y + 8.0), 4.0, if t.full() { red } else { self.acc(1.0) });
        y += 16.0;
        let tail = if t.can_grow() { "足りなければ Windows が上限を広げます" } else { "この上限は広がりません" };
        let msg = format!("アプリの予約 {:.1} / {:.1} GB({tail})", t.commit, t.limit);
        self.plain(&msg, &self.f.hint, rect(lx, y, lr, y + 20.0), self.fg(0.7));
        y += 24.0;
        let reason = t.reason();
        let warn = reason.is_some();
        let k = reason.unwrap_or_else(|| format!("うち Windows の内部(ドライバなど)は {:.1} GB", t.kernel));
        self.plain(&k, &self.f.hint, rect(lx, y, lr, y + 20.0), if warn { red } else { self.fg(0.7) });
        y += 34.0;
        for (i, (name, gb, can, armed)) in mv.rows.iter().enumerate() {
            let mid = y + ROW / 2.0;
            let label = if *armed { "もう一度押すと閉じる" } else if *can { "閉じる" } else { "窓なし" };
            let bw = self.measure(label, &self.f.tab) + 20.0;
            let r = rect(lr - bw, mid - 13.0, lr, mid + 13.0);
            if *armed && *can {
                self.fill_round(r, 6.0, red);
                self.plain(label, &self.f.tab, r, white(1.0));
            } else {
                if *can {
                    self.fill_round(r, 6.0, self.fg(if hov(Hit::MemClose(i)) { 0.22 } else { 0.10 }));
                }
                self.plain(label, &self.f.tab, r, self.fg(if *can { 0.95 } else { 0.4 }));
            }
            if *can {
                out.hits.push((r, Hit::MemClose(i)));
            }
            let gx = lr - 250.0;
            self.plain(&format!("{gb:.1} GB"), &self.f.row, rect(gx, y, gx + 80.0, y + ROW), self.fg(0.85));
            self.plain(name, &self.f.row, rect(lx, y, gx - 10.0, y + ROW), self.fg(0.95));
            y += ROW;
        }
        let msg = "「閉じる」は窓の × と同じです。保存の確認が出ることがあります。";
        self.plain(msg, &self.f.hint, rect(lx, y + 6.0, lr, y + 26.0), self.fg(0.6));
    }

    /// テスト用: 描いた画像を、灰色の背景に重ねて BMP で書き出す(画面には何も出さない)
    pub fn dump(&self, path: &str) {
        let Some(sf) = &self.surface else { return };
        let (w, h) = (sf.size.cx as usize, sf.size.cy as usize);
        let mut px = unsafe { std::slice::from_raw_parts(sf.bits, w * h * 4) }.to_vec();
        for p in px.chunks_exact_mut(4) {
            for c in 0..3 {
                p[c] = (p[c] as u32 + 90 * (255 - p[3] as u32) / 255).min(255) as u8;
            }
            p[3] = 255;
        }
        let mut f: Vec<u8> = Vec::with_capacity(54 + px.len());
        f.extend(b"BM");
        f.extend((54 + px.len() as u32).to_le_bytes());
        f.extend([0u8; 4]);
        f.extend(54u32.to_le_bytes());
        f.extend(40u32.to_le_bytes());
        f.extend((w as i32).to_le_bytes());
        f.extend((-(h as i32)).to_le_bytes());
        f.extend([1u8, 0, 32, 0]);
        f.extend([0u8; 24]);
        f.extend(px);
        let _ = std::fs::write(path, f);
    }

    /// スイッチの行(on: 入っているか、enabled: 押せるか)
    #[allow(clippy::too_many_arguments)]
    fn switch_row(&self, label: &str, on: bool, enabled: bool, row: D2D_RECT_F, hit: Hit, v: &View, out: &mut DrawOut) {
        let a = if enabled { 1.0 } else { 0.4 };
        if enabled && v.hover == Some(hit) {
            self.fill_round(row, 6.0, self.fg(0.06));
        }
        let (lx, lr) = (row.left + 8.0, row.right - 8.0);
        self.plain(label, &self.f.row, rect(lx, row.top, lr - 50.0, row.bottom), self.fg(0.95 * a));
        let mid = (row.top + row.bottom) / 2.0;
        let tr = rect(lr - 34.0, mid - 9.0, lr, mid + 9.0);
        self.fill_round(tr, 9.0, if on { self.acc(a) } else { self.fg(0.18 * a) });
        self.circle(if on { tr.right - 9.0 } else { tr.left + 9.0 }, mid, 6.0, white(a));
        if enabled {
            out.hits.push((row, hit));
        }
    }

    /// 色タブ: 自動のスイッチ、何の色を変えるか、色の四角と色相の帯、色見本、幕の濃さ、元に戻す
    fn draw_colors(&self, cv: &ColorView, v: &View, out: &mut DrawOut, lx: f32, lr: f32, mut cy: f32) {
        let hov = |hit: Hit| v.hover == Some(hit);
        let accent = self.acc(1.0);

        // 自動のスイッチ
        let row = rect(lx - 8.0, cy, lr + 8.0, cy + 36.0);
        if hov(Hit::ThemeAuto) {
            self.fill_round(row, 6.0, self.fg(0.06));
        }
        self.switch_row("下の画面の明るさに合わせて、文字と幕の色を自動で決める", cv.auto, true, row, Hit::ThemeAuto, v, out);
        cy += 38.0;
        // 色みの取り入れ(自動の時だけ使う)
        let row = rect(lx - 8.0, cy, lr + 8.0, cy + 36.0);
        self.switch_row("下の画面の色みも取り入れる(文字に色を付け、強調の色も選ぶ)", cv.tint, cv.auto, row, Hit::ThemeTint, v, out);
        cy += 38.0;
        let note = if cv.auto {
            match (cv.tinted, cv.bright) {
                (true, true) => "下の画面は明るいので、その色みの暗い文字にしています。文字か幕の色を選ぶと自動は切れます。",
                (true, false) => "下の画面は暗いので、その色みの明るい文字にしています。文字か幕の色を選ぶと自動は切れます。",
                (false, true) => "下の画面は明るいので、黒い文字にしています。文字か幕の色を選ぶと自動は切れます。",
                (false, false) => "下の画面は暗いので、白い文字にしています。文字か幕の色を選ぶと自動は切れます。",
            }
        } else {
            "四角と帯をドラッグして色を選びます。変えた色はすぐ後ろの画面に出ます。"
        };
        self.plain(note, &self.f.hint, rect(lx, cy, lr, cy + 20.0), self.fg(0.75));
        cy += 28.0;

        // 何の色を変えるか
        let colors = [v.pal.fg, v.pal.veil, v.pal.accent];
        let mut x = lx;
        for (i, name) in ["文字", "幕", "強調"].iter().enumerate() {
            let tw = self.measure(name, &self.f.tab) + 46.0;
            let r = rect(x, cy, x + tw, cy + 30.0);
            if cv.target == i {
                self.fill_round(r, 8.0, self.fg(0.14));
                self.stroke_round(r, 8.0, accent);
            } else if hov(Hit::ThemeTarget(i)) {
                self.fill_round(r, 8.0, self.fg(0.07));
            }
            self.circle(r.left + 17.0, cy + 15.0, 8.0, hex(colors[i], 1.0));
            self.stroke_circle(r.left + 17.0, cy + 15.0, 8.0, 1.0, self.fg(0.4));
            self.plain(name, &self.f.tab, rect(r.left + 30.0, cy, r.right - 6.0, cy + 30.0), self.fg(0.95));
            out.hits.push((r, Hit::ThemeTarget(i)));
            x = r.right + 8.0;
        }
        cy += 42.0;

        // 色の四角(横: 鮮やかさ、縦: 明るさ)と色相の帯
        let (h, s, val) = cv.hsv;
        const PH: f32 = 170.0;
        let sq = rect(lx, cy, lx + 250.0, cy + PH);
        let pure = hex(hsv_to_rgb(h, 1.0, 1.0), 1.0);
        self.fill(sq, pure);
        self.fill_gradient(sq, (sq.left, 0.0), (sq.right, 0.0), &[(0.0, white(1.0)), (1.0, white(0.0))]);
        self.fill_gradient(sq, (0.0, sq.top), (0.0, sq.bottom), &[(0.0, color(0.0, 0.0, 0.0, 0.0)), (1.0, color(0.0, 0.0, 0.0, 1.0))]);
        self.stroke_round(sq, 2.0, self.fg(0.25));
        let (mx, my) = (sq.left + s * (sq.right - sq.left), sq.top + (1.0 - val) * PH);
        self.stroke_circle(mx, my, 7.0, 2.5, color(0.0, 0.0, 0.0, 0.6));
        self.stroke_circle(mx, my, 7.0, 1.5, white(1.0));
        out.hits.push((sq, Hit::ThemeSV));
        out.pick[0] = sq;

        let hb = rect(sq.right + 12.0, cy, sq.right + 34.0, cy + PH);
        let stops: Vec<(f32, Color)> = (0..=6).map(|k| (k as f32 / 6.0, hex(hsv_to_rgb(k as f32 * 60.0, 1.0, 1.0), 1.0))).collect();
        self.fill_gradient(hb, (0.0, hb.top), (0.0, hb.bottom), &stops);
        self.stroke_round(hb, 2.0, self.fg(0.25));
        let hy = hb.top + h / 360.0 * PH;
        self.fill_round(rect(hb.left - 3.0, hy - 3.0, hb.right + 3.0, hy + 3.0), 2.0, white(1.0));
        self.stroke_round(rect(hb.left - 3.0, hy - 3.0, hb.right + 3.0, hy + 3.0), 2.0, color(0.0, 0.0, 0.0, 0.6));
        out.hits.push((hb, Hit::ThemeHue));
        out.pick[1] = hb;

        // 右: 今の色と色見本
        let rx = hb.right + 20.0;
        let cur = colors[cv.target];
        let pr = rect(rx, cy, lr, cy + 44.0);
        self.fill_round(pr, 8.0, hex(cur, 1.0));
        self.stroke_round(pr, 8.0, self.fg(0.3));
        self.plain(&format!("#{cur:06X}"), &self.f.tab, pr, on_color(cur));
        let sy = cy + 60.0;
        const D: f32 = 22.0;
        let gap = ((lr - rx) - D * 6.0) / 5.0;
        for (k, &c) in SWATCHES.iter().enumerate() {
            let x = rx + (k % 6) as f32 * (D + gap);
            let y = sy + (k / 6) as f32 * (D + 10.0);
            let (cx, cyy) = (x + D / 2.0, y + D / 2.0);
            self.circle(cx, cyy, D / 2.0, hex(c, 1.0));
            self.stroke_circle(cx, cyy, D / 2.0, 1.0, self.fg(if hov(Hit::ThemeSwatch(k)) { 0.9 } else { 0.3 }));
            out.hits.push((rect(x - 2.0, y - 2.0, x + D + 2.0, y + D + 2.0), Hit::ThemeSwatch(k)));
        }
        cy += PH + 22.0;

        // 幕の濃さ
        let pct = (v.pal.veil_alpha * 100.0).round();
        self.plain(&format!("幕の濃さ  {pct}%"), &self.f.row, rect(lx, cy, lx + 140.0, cy + 24.0), self.fg(0.95));
        let track = rect(lx + 150.0, cy + 9.0, lr, cy + 15.0);
        self.fill_round(track, 3.0, self.fg(0.18));
        let t = (v.pal.veil_alpha / 0.8).clamp(0.0, 1.0);
        let kx = track.left + t * (track.right - track.left);
        self.fill_round(rect(track.left, track.top, kx, track.bottom), 3.0, accent);
        self.circle(kx, cy + 12.0, 8.0, white(1.0));
        self.stroke_circle(kx, cy + 12.0, 8.0, 1.0, color(0.0, 0.0, 0.0, 0.3));
        let hit = rect(track.left - 8.0, cy, track.right + 8.0, cy + 24.0);
        out.hits.push((hit, Hit::ThemeAlpha));
        out.pick[2] = rect(track.left, cy, track.right, cy + 24.0);
        cy += 40.0;

        // 元に戻す
        let label = "元の色に戻す";
        let bw = self.measure(label, &self.f.tab) + 24.0;
        let br = rect(lx, cy, lx + bw, cy + 30.0);
        self.fill_round(br, 6.0, self.fg(if hov(Hit::ThemeReset) { 0.18 } else { 0.10 }));
        self.plain(label, &self.f.tab, br, self.fg(0.9));
        out.hits.push((br, Hit::ThemeReset));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 単色の画素(B, G, R, 未使用)を n 個
    fn px(v: u32, n: usize) -> Vec<u8> {
        std::iter::repeat([(v & 255) as u8, ((v >> 8) & 255) as u8, ((v >> 16) & 255) as u8, 0]).take(n).flatten().collect()
    }

    #[test]
    fn 色みを読む() {
        // 青っぽい画面 → 色相は青(220度前後)
        let u = analyze(&px(0x3060c0, 100));
        assert!((u.hue.unwrap() - 220.0).abs() < 15.0, "{u:?}");
        // 灰色 → 色みなし
        assert!(analyze(&px(0x808080, 100)).hue.is_none());
        // 赤と少しの緑 → 赤が勝つ(0度付近。円なので 350〜10)
        let mut v = px(0xd02020, 80);
        v.extend(px(0x20c020, 20));
        let h = analyze(&v).hue.unwrap();
        assert!(!(15.0..345.0).contains(&h), "{h}");
    }

    #[test]
    fn 選んだ色は読みやすい() {
        for hue in (0..360).step_by(30) {
            for (bg, dark) in [(0xf0f0f0, true), (0xd8e4ff, true), (0x101018, false), (0x404858, false)] {
                let (t, a) = tint_colors(hue as f32, bg, dark);
                assert!(contrast(t, bg) >= 4.5, "文字 hue{hue} bg#{bg:06X} → #{t:06X} {}", contrast(t, bg));
                assert!(contrast(a, bg) >= 3.0, "強調 hue{hue} bg#{bg:06X} → #{a:06X} {}", contrast(a, bg));
            }
        }
    }
}
