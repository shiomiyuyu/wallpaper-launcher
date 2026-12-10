//! PCの状態(CPU・メモリ・C ドライブの空き)

use windows::Win32::Foundation::FILETIME;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::core::w;

#[derive(Default)]
pub struct Stats {
    prev: Option<(u64, u64)>, // (使っていない時間, 全体の時間)
    pub cpu: u32,
    pub mem: u32,
    pub disk_free_gb: u64,
    /// メモリが残り少ない
    pub mem_warn: bool,
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

impl Stats {
    /// 測り直す。CPU は前回からの差で計算するので、1回目は 0 になる。
    pub fn update(&mut self) {
        unsafe {
            let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
            if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
                // kernel には idle も含まれる
                let total = ft(kernel) + ft(user);
                let idle = ft(idle);
                if let Some((pi, pt)) = self.prev {
                    let dt = total.saturating_sub(pt);
                    let di = idle.saturating_sub(pi);
                    if dt > 0 {
                        self.cpu = (100 * dt.saturating_sub(di) / dt) as u32;
                    }
                }
                self.prev = Some((idle, total));
            }
            let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            if GlobalMemoryStatusEx(&mut m).is_ok() {
                self.mem = m.dwMemoryLoad;
            }
            self.mem_warn = crate::memory::Totals::read().warn();
            let mut free = 0u64;
            if GetDiskFreeSpaceExW(w!("C:\\"), Some(&mut free), None, None).is_ok() {
                self.disk_free_gb = free / 1_000_000_000;
            }
        }
    }

    pub fn text(&self) -> String {
        let warn = if self.mem_warn { "     メモリ注意(押すと内訳)" } else { "" };
        format!("CPU {}%     MEM {}%     C: {} GB{warn}", self.cpu, self.mem, self.disk_free_gb)
    }
}
