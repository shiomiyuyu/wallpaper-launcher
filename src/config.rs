//! 設定の保存(exe と同じフォルダーの config.json)
//!
//! AppData ではなく exe の隣に置く(Claude から起動した時に AppData への書き込みが別の場所へ隔離されるため)。

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::apps::App;

/// NEW 印を付けておく日数
const NEW_DAYS: u64 = 7;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Web {
    pub name: String,
    pub url: String,
}

/// アプリをまとめたフォルダー(スマホのフォルダーと同じ)
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Folder {
    pub name: String,
    #[serde(default)]
    pub apps: Vec<String>,
    /// 2x2 の大きさで並べる(中の3個を直接押せる)
    #[serde(default)]
    pub big: bool,
}

/// まとめて開くセット(画面のボタン1つで、中の物を全部開く)
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Bundle {
    pub name: String,
    /// アプリの id
    #[serde(default)]
    pub apps: Vec<String>,
    /// Web ピンの URL
    #[serde(default)]
    pub webs: Vec<String>,
}

impl Bundle {
    pub fn label(&self) -> &str {
        if self.name.trim().is_empty() { "セット" } else { self.name.trim() }
    }

    /// 設定の一覧での id(Web は頭に「web:」)が入っているか
    pub fn has(&self, id: &str) -> bool {
        match id.strip_prefix("web:") {
            Some(url) => self.webs.iter().any(|w| w == url),
            None => self.apps.iter().any(|a| a == id),
        }
    }

    /// 入れる・外す
    pub fn toggle(&mut self, id: &str) {
        let (list, key) = match id.strip_prefix("web:") {
            Some(url) => (&mut self.webs, url),
            None => (&mut self.apps, id),
        };
        match list.iter().position(|x| x == key) {
            Some(i) => {
                list.remove(i);
            }
            None => list.push(key.to_string()),
        }
    }
}

/// pinned の中で、フォルダーを指す id は「folder:番号」
pub fn is_folder(id: &str) -> bool {
    id.starts_with("folder:")
}

/// 色の設定(⚙ の「色」タブ)。色は 0xRRGGBB
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct Theme {
    /// 開いた時の下の画面(壁紙やウィンドウ)の明るさで、文字と幕の色を自動で決める
    pub auto: bool,
    /// 自動の時、下の画面の色みも取り入れる(文字に色みを付け、強調の色も下の画面から選ぶ)
    pub auto_tint: bool,
    /// 文字・アイコンまわりの色
    pub text: u32,
    /// 画面全体に重ねる幕の色と濃さ(0〜0.8)
    pub veil: u32,
    pub veil_alpha: f32,
    /// 強調の色(選んだ所・スイッチ・NEW 印)
    pub accent: u32,
}

impl Default for Theme {
    fn default() -> Theme {
        Theme { auto: true, auto_tint: true, text: 0xffffff, veil: 0x000000, veil_alpha: 0.12, accent: 0x60a5fa }
    }
}

impl Theme {
    /// 白黒で決める時の(文字, 幕)の色。自動の時は下の画面の明るさで決める
    pub fn resolved(&self, bright: bool) -> (u32, u32) {
        match (self.auto, bright) {
            // 明るい画面でも幕は薄い黒(白い幕だと全体が白っぽく見えるため。読みやすさは文字の色で取る)
            (true, true) => (0x1c1c22, 0x000000),
            (true, false) => (0xffffff, 0x000000),
            _ => (self.text, self.veil),
        }
    }
}

#[derive(Serialize, Deserialize, Default, Debug)]
pub struct Config {
    /// 画面に出すアプリとフォルダー(並び順どおり)
    #[serde(default)]
    pub pinned: Vec<String>,
    /// フォルダーの中身(id → フォルダー)
    #[serde(default)]
    pub folders: BTreeMap<String, Folder>,
    /// Web ピン
    #[serde(default)]
    pub webs: Vec<Web>,
    /// まとめて開くセット
    #[serde(default)]
    pub bundles: Vec<Bundle>,
    /// 一覧で初めて見た時刻(UNIX 秒)。最初の読み込みで見つかった物は 0
    #[serde(default)]
    pub seen: BTreeMap<String, u64>,
    /// ランチャーから起動したことのあるアプリ(NEW 印を消すため)
    #[serde(default)]
    pub launched: BTreeSet<String>,
    /// 色
    #[serde(default)]
    pub theme: Theme,
    /// 再起動とシャットダウンを確認なしですぐ実行する(既定は確認する)
    #[serde(default)]
    pub power_no_confirm: bool,
    /// Alt+Tab でランチャーを開かない(既定は開く)
    #[serde(default)]
    pub alt_tab_off: bool,
    /// 動かした塊の置き場所: 塊の名前(clock / search / wins / apps / web / foot / bundle)→
    /// (真ん中の x, 上端の y) を画面の幅・高さに対する割合(0〜1)で。無い塊は既定の並び
    #[serde(default)]
    pub place: BTreeMap<String, (f32, f32)>,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// 設定の置き場所。ふだんは exe の隣(フォルダーごと持ち運べるように)。
/// exe の隣に書けない時(Program Files に置いた時など)は %LOCALAPPDATA%\WallpaperLauncher\config.json
pub fn path() -> PathBuf {
    static PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        let exe = std::env::current_exe().unwrap_or_default();
        let beside = exe.with_file_name("config.json");
        if beside.exists() || can_write(&exe.with_file_name(".write-test")) {
            return beside;
        }
        match std::env::var_os("LOCALAPPDATA") {
            Some(base) => {
                let dir = PathBuf::from(base).join("WallpaperLauncher");
                let _ = std::fs::create_dir_all(&dir);
                dir.join("config.json")
            }
            None => beside,
        }
    })
    .clone()
}

/// そこにファイルを作れるか(作ってすぐ消す)
fn can_write(test: &std::path::Path) -> bool {
    let ok = std::fs::write(test, b"").is_ok();
    let _ = std::fs::remove_file(test);
    ok
}

impl Config {
    /// 読む。壊れていたら config.broken.json に名前を変えて退避し、空の設定で始める(上書きで消さないため)
    pub fn load() -> Config {
        let p = path();
        let Ok(text) = std::fs::read_to_string(&p) else { return Config::default() };
        match serde_json::from_str(&text) {
            Ok(c) => c,
            Err(e) => {
                let _ = std::fs::rename(&p, p.with_file_name("config.broken.json"));
                eprintln!("config.json が読めないので退避しました: {e}");
                Config::default()
            }
        }
    }

    /// 書く(いったん別名で書いてから置き換える。途中で落ちても壊れないように)
    pub fn save(&self) {
        let p = path();
        let tmp = p.with_file_name("config.json.tmp");
        if let Ok(text) = serde_json::to_string_pretty(self) {
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &p);
            }
        }
    }

    pub fn is_new(&self, id: &str) -> bool {
        match self.seen.get(id) {
            Some(&t) if t > 0 => now().saturating_sub(t) < NEW_DAYS * 86400 && !self.launched.contains(id),
            _ => false,
        }
    }

    /// アプリ一覧を受け取った時: 新しく入ったアプリを記録し、画面にも並べる。変わったら true
    pub fn on_apps(&mut self, apps: &[App]) -> bool {
        if apps.is_empty() {
            return false;
        }
        let first = self.seen.is_empty();
        let t = if first { 0 } else { now() };
        let mut changed = false;
        for a in apps {
            if !self.seen.contains_key(&a.id) {
                self.seen.insert(a.id.clone(), t);
                if !first && !self.is_shown(&a.id) {
                    self.pinned.push(a.id.clone());
                }
                changed = true;
            }
        }
        changed
    }

    /// 画面に出ているアプリ(フォルダーの中も含む)を並び順で
    pub fn shown_apps(&self) -> Vec<String> {
        let mut v = Vec::new();
        for id in &self.pinned {
            if is_folder(id) {
                if let Some(f) = self.folders.get(id) {
                    v.extend(f.apps.iter().cloned());
                }
            } else {
                v.push(id.clone());
            }
        }
        v
    }

    /// 画面に出ているか(フォルダーの中も含む)
    pub fn is_shown(&self, id: &str) -> bool {
        self.pinned.iter().any(|p| p == id) || self.folders.values().any(|f| f.apps.iter().any(|a| a == id))
    }

    pub fn toggle_pin(&mut self, id: &str) {
        if self.is_shown(id) {
            self.pinned.retain(|p| p != id);
            for f in self.folders.values_mut() {
                f.apps.retain(|a| a != id);
            }
            self.tidy();
        } else {
            self.pinned.push(id.to_string());
        }
    }

    /// フォルダーを整える: 空なら消す、1個だけなら中身をその場所へ出してフォルダーを消す、並びに無いフォルダーは消す
    pub fn tidy(&mut self) {
        let mut i = 0;
        while i < self.pinned.len() {
            let id = self.pinned[i].clone();
            if is_folder(&id) {
                let apps = self.folders.get(&id).map(|f| f.apps.clone()).unwrap_or_default();
                match apps.len() {
                    0 => {
                        self.pinned.remove(i);
                        self.folders.remove(&id);
                        continue;
                    }
                    1 => {
                        self.pinned[i] = apps[0].clone();
                        self.folders.remove(&id);
                    }
                    _ => {}
                }
            }
            i += 1;
        }
        let pinned = &self.pinned;
        self.folders.retain(|k, _| pinned.contains(k));
    }

    /// アプリを別のアプリ(またはフォルダー)に重ねた: フォルダーを作る / フォルダーに入れる
    pub fn merge(&mut self, app: &str, target: &str) {
        if app == target || is_folder(app) {
            return;
        }
        if is_folder(target) {
            if let Some(f) = self.folders.get_mut(target) {
                self.pinned.retain(|p| p != app);
                f.apps.push(app.to_string());
            }
            return;
        }
        self.pinned.retain(|p| p != app);
        let Some(pos) = self.pinned.iter().position(|p| p == target) else { return };
        let n = (1..).find(|n| !self.folders.contains_key(&format!("folder:{n}"))).unwrap_or(1);
        let id = format!("folder:{n}");
        self.folders.insert(id.clone(), Folder { name: "フォルダー".into(), apps: vec![target.to_string(), app.to_string()], big: false });
        self.pinned[pos] = id;
    }

    /// フォルダーからアプリを出す(フォルダーのすぐ後ろに置く)
    pub fn take_out(&mut self, folder: &str, app: &str) {
        if let Some(f) = self.folders.get_mut(folder) {
            f.apps.retain(|a| a != app);
        }
        let pos = self.pinned.iter().position(|p| p == folder).map(|p| p + 1).unwrap_or(self.pinned.len());
        self.pinned.insert(pos, app.to_string());
        self.tidy();
    }
}
