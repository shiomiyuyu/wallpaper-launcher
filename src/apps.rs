//! インストールされているアプリの一覧・アイコン・起動
//!
//! Windows の「アプリ フォルダー」(shell:AppsFolder)を読む。スタートメニューの「すべてのアプリ」と同じ中身で、
//! 普通のアプリもストアアプリも入っている。どの関数も COM を初期化したスレッドで呼ぶこと。

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::*;

#[derive(Clone, Debug)]
pub struct App {
    /// 起動に使う名前(アプリ フォルダーの中での名前。ストアアプリなら AppUserModelID)
    pub id: String,
    /// 表示名
    pub name: String,
}

/// 乗算済みアルファの BGRA 画像
#[derive(Clone)]
pub struct Icon {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

unsafe fn take_pwstr(p: PWSTR) -> String {
    let s = unsafe { p.to_string().unwrap_or_default() };
    unsafe { CoTaskMemFree(Some(p.0 as _)) };
    s
}

/// アプリの一覧を読む(名前順)。アンインストーラーなどは除く
pub fn enumerate() -> Result<Vec<App>> {
    let mut out = Vec::new();
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut buf = [None];
            let mut got = 0u32;
            if items.Next(&mut buf, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            let Some(item) = buf[0].take() else { break };
            let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).map(|p| take_pwstr(p)).unwrap_or_default();
            let id = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).map(|p| take_pwstr(p)).unwrap_or_default();
            if name.is_empty() || id.is_empty() || is_junk(&name) {
                continue;
            }
            out.push(App { id, name });
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    Ok(out)
}

/// 一覧に要らないもの(アンインストーラー)
fn is_junk(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("uninstall") || n.contains("アンインストール")
}

/// アイコンを指定の大きさ(ピクセル)で取る
pub fn icon(id: &str, px: u32) -> Option<Icon> {
    unsafe {
        let path: Vec<u16> = format!("shell:AppsFolder\\{id}").encode_utf16().chain([0]).collect();
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None).ok()?;
        let hbm = item
            .GetImage(SIZE { cx: px as i32, cy: px as i32 }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)
            .ok()?;
        let icon = bitmap_pixels(hbm);
        let _ = DeleteObject(hbm);
        icon
    }
}

/// HICON(窓のアイコン)を画像にする。HICON 自体は借り物なので消さない
pub fn icon_from_hicon(h: windows::Win32::UI::WindowsAndMessaging::HICON) -> Option<Icon> {
    use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, ICONINFO};
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(h, &mut info).ok()?;
        let icon = if info.hbmColor.is_invalid() { None } else { bitmap_pixels(info.hbmColor) };
        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(info.hbmColor);
        }
        if !info.hbmMask.is_invalid() {
            let _ = DeleteObject(info.hbmMask);
        }
        icon
    }
}

/// HBITMAP の中身を、上から下の並びの BGRA(乗算済みアルファ)で取り出す
unsafe fn bitmap_pixels(hbm: HBITMAP) -> Option<Icon> {
    unsafe {
        let mut bm = BITMAP::default();
        if GetObjectW(hbm, size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as _)) == 0 {
            return None;
        }
        let (w, h) = (bm.bmWidth as u32, bm.bmHeight as u32);
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(HWND::default());
        let n = GetDIBits(dc, hbm, 0, h, Some(px.as_mut_ptr() as _), &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(HWND::default(), dc);
        if n == 0 {
            return None;
        }
        // 透明度が全部 0 なら、透明度の無い画像なので不透明にする
        if px.iter().skip(3).step_by(4).all(|&a| a == 0) {
            for a in px.iter_mut().skip(3).step_by(4) {
                *a = 255;
            }
        } else {
            // シェルが返す画像は乗算前のことがある。色が透明度より大きい画素があれば乗算前とみなして掛ける
            let straight = px.chunks_exact(4).any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3]);
            if straight {
                for p in px.chunks_exact_mut(4) {
                    let a = p[3] as u32;
                    for c in 0..3 {
                        p[c] = ((p[c] as u32 * a + 127) / 255) as u8;
                    }
                }
            }
        }
        Some(Icon { w, h, px })
    }
}

/// アプリを起動する。アプリ フォルダーの項目を、エクスプローラーでダブルクリックした時と同じ方法で開く
/// (普通のアプリ・ストアアプリ・steam:// などの項目のどれでも動くように)
pub fn launch(id: &str) -> bool {
    launch_with(id, 0)
}

/// 起動し終わるまで待つ版(作業用スレッドから続けて開く時に使う)
pub fn launch_wait(id: &str) -> bool {
    launch_with(id, SEE_MASK_NOASYNC)
}

/// ショートカットの先の exe(小文字のパス)。ストアアプリなど、分からない物は None
pub fn target_path(id: &str) -> Option<String> {
    // System.Link.TargetParsingPath
    const KEY: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25), pid: 2 };
    let path: Vec<u16> = format!("shell:AppsFolder\\{id}").encode_utf16().chain([0]).collect();
    unsafe {
        let item: IShellItem2 = SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None).ok()?;
        let s = take_pwstr(item.GetString(&KEY).ok()?).to_lowercase();
        s.ends_with(".exe").then_some(s)
    }
}

fn launch_with(id: &str, extra: u32) -> bool {
    let target: Vec<u16> = format!("shell:AppsFolder\\{id}").encode_utf16().chain([0]).collect();
    unsafe {
        let item: Result<IShellItem> = SHCreateItemFromParsingName(PCWSTR(target.as_ptr()), None);
        let Ok(item) = item else { return open(&target) };
        let Ok(pidl) = SHGetIDListFromObject(&item) else { return open(&target) };
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_IDLIST | SEE_MASK_FLAG_NO_UI | extra,
            nShow: SW_SHOWNORMAL.0,
            lpIDList: pidl as _,
            ..Default::default()
        };
        let ok = ShellExecuteExW(&mut info).is_ok();
        ILFree(Some(pidl));
        ok || open(&target)
    }
}

/// URL を既定のブラウザーで開く
pub fn open_url(url: &str) -> bool {
    let target: Vec<u16> = url.encode_utf16().chain([0]).collect();
    open(&target)
}

fn open(target: &[u16]) -> bool {
    let r = unsafe { ShellExecuteW(None, w!("open"), PCWSTR(target.as_ptr()), None, None, SW_SHOWNORMAL) };
    r.0 as isize > 32
}
