//! メモリの見張り(使用量の合計と、多く使っているアプリの上位)
//!
//! 主に見せるのは、タスクマネージャーと同じ実メモリ。
//! 「コミット」(予約分も含めた量)は、上限に届くと実メモリが空いていてもアプリが落ちるが、
//! 上限はふつう Windows がページファイルを広げて上げるので、広げきった時の上限に近い時だけ知らせる。

use std::collections::HashMap;

use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_MULTI_SZ, RegGetValueW};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::core::{HSTRING, w};

use crate::switcher;

const GB: f64 = 1024.0 * 1024.0 * 1024.0;
/// 予約が、広げきった時の上限のこの割合を超えたら知らせる
const WARN_COMMIT: f64 = 0.85;
/// 実メモリがこの割合を超えたら知らせる
const WARN_PHYS: f64 = 0.92;
/// Windows の内部(ドライバなど)がこれを超えたら知らせる(GB)。
/// 大量のファイル検索だけで 4.8 GB まで増えたことがあるので、それより上にする
const WARN_KERNEL_GB: f64 = 8.0;
/// 内部のうち、記録の仕組み(ETW)の分がこれを超えたら知らせる(GB)。
/// ふだんはほぼ 0。音の通知の受け取りが詰まると、ここだけが何十 GB も増える
const WARN_ETW_GB: f64 = 1.0;

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, buf: *mut u8, len: u32, ret: *mut u32) -> i32;
}

/// Windows の内部のうち、指定した種類(プールのタグ)が使っている量(GB)。読めなければ 0
pub fn pool_gb(tags: &[&[u8; 4]]) -> f64 {
    const ENTRY: usize = 40;
    let mut buf = vec![0u8; 1 << 18];
    loop {
        let mut need = 0u32;
        // 22 = SystemPoolTagInformation
        let st = unsafe { NtQuerySystemInformation(22, buf.as_mut_ptr(), buf.len() as u32, &mut need) };
        match st as u32 {
            0 => break,
            // 入れ物が小さい
            0xC000_0004 if buf.len() < 1 << 24 => buf.resize(buf.len() * 2, 0),
            _ => return 0.0,
        }
    }
    let u64_at = |i: usize| u64::from_le_bytes(buf[i..i + 8].try_into().unwrap());
    let count = u32::from_le_bytes(buf[..4].try_into().unwrap()) as usize;
    let count = count.min((buf.len() - 8) / ENTRY);
    let mut sum = 0u64;
    for i in 0..count {
        let p = 8 + i * ENTRY;
        if tags.iter().any(|t| t[..] == buf[p..p + 4]) {
            // ページングできる分 + できない分
            sum += u64_at(p + 16) + u64_at(p + 32);
        }
    }
    sum as f64 / GB
}

/// ページファイルの設定を読む(1つにつき「場所 最小MB 最大MB」。大きさが無いか 0 なら Windows におまかせ)
fn paging_files() -> Option<Vec<String>> {
    let mut buf = [0u16; 1024];
    let mut len = size_of_val(&buf) as u32;
    let key = w!("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management");
    let p = Some(buf.as_mut_ptr() as *mut _);
    let st = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key, w!("PagingFiles"), RRF_RT_REG_MULTI_SZ, None, p, Some(&mut len)) };
    st.is_ok().then(|| {
        let s = String::from_utf16_lossy(&buf[..len as usize / 2]);
        s.split('\0').filter(|x| !x.trim().is_empty()).map(String::from).collect()
    })
}

/// ページファイルを広げきった時の上限(GB)。分からなければ今の上限をそのまま返す
fn commit_cap(phys: f64, limit: f64) -> f64 {
    let now = (limit - phys).max(0.0);
    let mut room_now = now; // 今あるページファイルの分(最初の1つにだけ数える)
    let mut sum = 0.0;
    for f in paging_files().unwrap_or_default() {
        // 場所に空白があっても数えられるよう、後ろから読む
        let mut it = f.rsplitn(3, ' ');
        let max_mb = it.next().and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0);
        if max_mb > 0.0 {
            sum += max_mb / 1024.0;
            continue;
        }
        // おまかせの最大(Microsoft の資料): 実メモリの3倍か 4 GB の大きい方。ただしドライブの 1/8 まで
        let drive = f.chars().next().filter(|c| c.is_ascii_alphabetic()).unwrap_or('C');
        let (mut total, mut free) = (0u64, 0u64);
        let root = HSTRING::from(format!("{drive}:\\"));
        if unsafe { GetDiskFreeSpaceExW(&root, None, Some(&mut total), Some(&mut free)) }.is_err() {
            continue;
        }
        let max = (phys * 3.0).max(4.0).min(total as f64 / GB / 8.0);
        // 空きが 1 GB は残るように
        sum += max.min(room_now + (free as f64 / GB - 1.0).max(0.0));
        room_now = 0.0;
    }
    limit.max(phys + sum)
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Totals {
    /// 予約分も含めた使用量と、その上限(GB)
    pub commit: f64,
    pub limit: f64,
    /// ページファイルを広げきった時の上限(GB)。広がらない設定なら limit と同じ
    pub cap: f64,
    /// 実メモリの使用量と合計(GB)
    pub phys: f64,
    pub phys_total: f64,
    /// Windows の内部(ドライバなど)が使っている量(GB)
    pub kernel: f64,
    /// そのうち、記録の仕組み(ETW)の分(GB)
    pub etw: f64,
}

impl Totals {
    pub fn read() -> Totals {
        let mut p = PERFORMANCE_INFORMATION { cb: size_of::<PERFORMANCE_INFORMATION>() as u32, ..Default::default() };
        let cb = p.cb;
        if unsafe { GetPerformanceInfo(&mut p, cb) }.is_err() {
            return Totals::default();
        }
        let gb = |pages: usize| pages as f64 * p.PageSize as f64 / GB;
        let (limit, phys_total) = (gb(p.CommitLimit), gb(p.PhysicalTotal));
        Totals {
            commit: gb(p.CommitTotal),
            limit,
            cap: commit_cap(phys_total, limit),
            phys: gb(p.PhysicalTotal.saturating_sub(p.PhysicalAvailable)),
            phys_total,
            kernel: gb(p.KernelPaged + p.KernelNonpaged),
            etw: pool_gb(&[b"EtwD", b"Etwr"]),
        }
    }

    /// 実メモリの使用率
    pub fn ratio(&self) -> f64 {
        if self.phys_total > 0.0 { self.phys / self.phys_total } else { 0.0 }
    }

    /// 実メモリが残り少ない(帯を赤くする)
    pub fn full(&self) -> bool {
        self.ratio() >= WARN_PHYS
    }

    /// 予約の上限を、Windows がまだ広げられる
    pub fn can_grow(&self) -> bool {
        self.cap > self.limit + 0.5
    }

    /// 知らせる理由(内訳の箱に赤く出す1行)。何もなければ None
    pub fn reason(&self) -> Option<String> {
        if self.cap > 0.0 && self.commit / self.cap >= WARN_COMMIT {
            Some("予約がほぼ上限です。アプリが落ちる前に、使っていない物を閉じてください。".into())
        } else if self.full() {
            Some("残りが少ないです。動きが遅くなるかもしれません。".into())
        } else if self.etw >= WARN_ETW_GB {
            Some(format!("Windows の記録(ETW)が {:.1} GB たまっています。増え続けるなら再起動を。", self.etw))
        } else if self.kernel >= WARN_KERNEL_GB {
            Some(format!("Windows の内部が {:.1} GB と多めです。ファイル検索などで一時的に増えることもあります。", self.kernel))
        } else {
            None
        }
    }

    pub fn warn(&self) -> bool {
        self.reason().is_some()
    }
}

/// アプリ1つ(同じ名前の exe をまとめた物)
pub struct Proc {
    pub name: String,
    pub gb: f64,
    /// 閉じられる窓
    pub windows: Vec<HWND>,
}

/// 多く使っている順に n 個
pub fn top(n: usize) -> Vec<Proc> {
    let mut by_name: HashMap<String, (u64, Vec<u32>)> = HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return Vec::new() };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID) {
                let mut m = PROCESS_MEMORY_COUNTERS_EX2 { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
                let cb = m.cb;
                let mut ok = GetProcessMemoryInfo(h, &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS, cb).is_ok();
                // タスクマネージャーの「メモリ」と同じ、自分だけで使っている実メモリ
                let mut used = m.PrivateWorkingSetSize;
                if !ok {
                    // 古い Windows では、その項目が無いので共有分も入った量にする
                    let cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                    ok = GetProcessMemoryInfo(h, &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS, cb).is_ok();
                    used = m.WorkingSetSize;
                }
                if ok {
                    let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
                    let exe = String::from_utf16_lossy(&e.szExeFile[..len]);
                    let name = exe.strip_suffix(".exe").unwrap_or(&exe).to_string();
                    let v = by_name.entry(name).or_default();
                    v.0 += used as u64;
                    v.1.push(e.th32ProcessID);
                }
                let _ = CloseHandle(h);
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    let mut list: Vec<(String, u64, Vec<u32>)> =
        by_name.into_iter().filter(|(k, _)| k != "wallpaper-launcher").map(|(k, (b, p))| (k, b, p)).collect();
    list.sort_by(|a, b| b.1.cmp(&a.1));
    list.truncate(n);
    let wins = switcher::windows_with_pid();
    list.into_iter()
        .map(|(name, bytes, pids)| {
            // エクスプローラーはデスクトップそのものなので、閉じる対象にしない
            let can = !name.eq_ignore_ascii_case("explorer");
            let windows = wins.iter().filter(|(_, pid)| can && pids.contains(pid)).map(|(h, _)| *h).collect();
            Proc { name, gb: bytes as f64 / GB, windows }
        })
        .collect()
}
