//! Параметры компьютера для страницы «Система». Читаются в фоне и только пока страница открыта.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PcInfo {
    pub cpu: String,
    pub cpu_mhz: u32,
    /// Установленная и доступная системе память, байты.
    pub ram_installed: u64,
    pub ram_usable: u64,
    pub gpu: String,
    pub gpu_mib: f32,
    /// Занято на томах и полная ёмкость дисков, как в «О системе» Windows.
    pub disk_used: u64,
    pub disk_total: u64,
    /// Диск с моделями: буква, свободно и всего.
    pub model_disk: String,
    pub model_free: u64,
    pub model_total: u64,
}

#[derive(Default)]
pub struct PcProbe {
    shared: Arc<Mutex<Option<PcInfo>>>,
    busy: Arc<AtomicBool>,
    last: Option<Instant>,
}

impl PcProbe {
    pub fn get(&mut self, root: &Path) -> Option<PcInfo> {
        if self.last.map_or(true, |t| t.elapsed() > Duration::from_secs(15)) && !self.busy.swap(true, Ordering::SeqCst) {
            self.last = Some(Instant::now());
            let (shared, busy, root) = (self.shared.clone(), self.busy.clone(), root.to_path_buf());
            std::thread::spawn(move || {
                let known = shared.lock().clone();
                let info = collect(&root, known);
                *shared.lock() = Some(info);
                busy.store(false, Ordering::SeqCst);
            });
        }
        self.shared.lock().clone()
    }
}

fn collect(root: &Path, known: Option<PcInfo>) -> PcInfo {
    let mut info = known.unwrap_or_else(|| {
        let (cpu, cpu_mhz) = os::cpu();
        let (ram_installed, ram_usable) = os::ram();
        let (gpu, gpu_mib) = crate::telemetry::detect_gpu();
        PcInfo { cpu: cpu.split_whitespace().collect::<Vec<_>>().join(" "), cpu_mhz: round_mhz(cpu_mhz), ram_installed: ram_installed.max(ram_usable), ram_usable, gpu, gpu_mib, ..Default::default() }
    });
    let (mut used, mut volumes) = (0u64, 0u64);
    for drive in os::fixed_drives() {
        if let Some((total, free)) = os::space(&drive) {
            volumes += total;
            used += total.saturating_sub(free);
        }
    }
    info.disk_used = used;
    info.disk_total = os::physical_total().max(volumes);
    let models = model_dir(root);
    info.model_disk = drive_of(&models);
    if let Some((total, free)) = os::space(&models) {
        (info.model_total, info.model_free) = (total, free);
    }
    info
}

/// Реестр хранит измеренную частоту (4491 МГц), Windows показывает номинальную.
fn round_mhz(mhz: u32) -> u32 {
    (mhz + 25) / 50 * 50
}

/// Папка моделей может быть ссылкой на другой диск.
fn model_dir(root: &Path) -> PathBuf {
    let dir = root.join("models");
    let dir = if dir.is_dir() { dir } else { root.to_path_buf() };
    std::fs::canonicalize(&dir).unwrap_or(dir)
}

fn drive_of(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let b = text.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        text[..2].to_uppercase()
    } else {
        String::new()
    }
}

// ---------- подписи ----------

pub struct Labels<'a> {
    pub fmt: &'a dyn Fn(&str, &[&str]) -> String,
    pub decimal: &'a dyn Fn(String) -> String,
}

impl Labels<'_> {
    fn num(&self, v: f64, digits: usize) -> String {
        (self.decimal)(format!("{v:.digits$}"))
    }

    fn f(&self, t: &str, args: &[&str]) -> String {
        (self.fmt)(t, args)
    }

    fn size(&self, bytes: u64) -> String {
        let gb = bytes as f64 / GIB;
        if gb >= 1000.0 {
            self.f("{0} ТБ", &[&self.num(gb / 1024.0, 2)])
        } else {
            self.f("{0} ГБ", &[&self.num(gb, 0)])
        }
    }

    fn gb1(&self, bytes: u64) -> String {
        self.f("{0} ГБ", &[&self.num(bytes as f64 / GIB, 1)])
    }

    /// Строки блока: (подпись, значение).
    pub fn rows(&self, info: &PcInfo, vram: Option<(f32, f32)>) -> Vec<(String, String)> {
        let none = || self.f("Нет данных", &[]);
        let cpu = match (info.cpu.is_empty(), info.cpu_mhz) {
            (true, _) => none(),
            (false, 0) => info.cpu.clone(),
            (false, mhz) => format!("{} ({} GHz)", info.cpu, self.num(mhz as f64 / 1000.0, 2)),
        };
        let ram = if info.ram_usable == 0 { none() } else { self.f("{0} (доступно: {1})", &[&self.gb1(info.ram_installed), &self.gb1(info.ram_usable)]) };
        let gpu = if info.gpu.is_empty() {
            none()
        } else if info.gpu_mib > 0.0 {
            let gb = info.gpu_mib as f64 / 1024.0;
            format!("{} ({})", info.gpu, self.f("{0} ГБ", &[&self.num(gb, if gb < 4.0 { 1 } else { 0 })]))
        } else {
            info.gpu.clone()
        };
        let disk = if info.disk_total == 0 { none() } else { self.f("Используется {0} из {1}", &[&self.size(info.disk_used), &self.size(info.disk_total)]) };
        let free_vram = match vram {
            Some((used, total)) if total > 0.0 => self.f("{0} из {1}", &[
                &self.f("{0} ГБ", &[&self.num(((total - used).max(0.0) / 1024.0) as f64, 1)]),
                &self.f("{0} ГБ", &[&self.num((total / 1024.0) as f64, 0)]),
            ]),
            _ => none(),
        };
        let models = if info.model_total == 0 {
            none()
        } else {
            let free = self.f("свободно {0} из {1}", &[&self.size(info.model_free), &self.size(info.model_total)]);
            if info.model_disk.is_empty() { free } else { format!("{} — {free}", info.model_disk) }
        };
        vec![
            (self.f("Процессор", &[]), cpu),
            (self.f("Оперативная память", &[]), ram),
            (self.f("Графическая плата", &[]), gpu),
            (self.f("Память@@storage", &[]), disk),
            (self.f("Свободная видеопамять", &[]), free_vram),
            (self.f("Диск с моделями", &[]), models),
        ]
    }
}

#[cfg(windows)]
mod os {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    const HKLM: isize = 0x8000_0002u32 as i32 as isize;

    #[repr(C)]
    #[derive(Default)]
    struct MemStatus {
        len: u32,
        load: u32,
        total: u64,
        rest: [u64; 6],
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(key: isize, sub: *const u16, name: *const u16, flags: u32, kind: *mut u32, data: *mut c_void, len: *mut u32) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetPhysicallyInstalledSystemMemory(kb: *mut u64) -> i32;
        fn GlobalMemoryStatusEx(status: *mut MemStatus) -> i32;
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
        fn CreateFileW(name: *const u16, access: u32, share: u32, sec: *mut c_void, disp: u32, flags: u32, tpl: isize) -> isize;
        fn DeviceIoControl(h: isize, code: u32, inp: *mut c_void, in_len: u32, out: *mut c_void, out_len: u32, got: *mut u32, ov: *mut c_void) -> i32;
        fn CloseHandle(h: isize) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    pub fn cpu() -> (String, u32) {
        let key = wide(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
        let mut name = [0u16; 256];
        let mut len = (name.len() * 2) as u32;
        let mut mhz = 0u32;
        let mut mlen = 4u32;
        unsafe {
            if RegGetValueW(HKLM, key.as_ptr(), wide("ProcessorNameString").as_ptr(), 0x2, std::ptr::null_mut(), name.as_mut_ptr().cast(), &mut len) != 0 {
                name[0] = 0;
            }
            if RegGetValueW(HKLM, key.as_ptr(), wide("~MHz").as_ptr(), 0x10, std::ptr::null_mut(), (&mut mhz as *mut u32).cast(), &mut mlen) != 0 {
                mhz = 0;
            }
        }
        let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        (String::from_utf16_lossy(&name[..end]), mhz)
    }

    pub fn ram() -> (u64, u64) {
        let mut kb = 0u64;
        let mut st = MemStatus { len: std::mem::size_of::<MemStatus>() as u32, ..Default::default() };
        unsafe {
            if GetPhysicallyInstalledSystemMemory(&mut kb) == 0 {
                kb = 0;
            }
            if GlobalMemoryStatusEx(&mut st) == 0 {
                st.total = 0;
            }
        }
        (kb * 1024, st.total)
    }

    pub fn fixed_drives() -> Vec<std::path::PathBuf> {
        let mask = unsafe { GetLogicalDrives() };
        (0..26u8)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| format!("{}:\\", (b'A' + i) as char))
            .filter(|d| unsafe { GetDriveTypeW(wide(d).as_ptr()) } == 3)
            .map(Into::into)
            .collect()
    }

    pub fn space(dir: &Path) -> Option<(u64, u64)> {
        let w: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        (unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) } != 0).then_some((total, free))
    }

    /// Суммарная ёмкость физических дисков. Запрос геометрии не требует прав администратора.
    pub fn physical_total() -> u64 {
        const GEOMETRY_EX: u32 = 0x0007_00A0;
        let mut sum = 0u64;
        for i in 0..32 {
            let name = wide(&format!(r"\\.\PhysicalDrive{i}"));
            unsafe {
                let h = CreateFileW(name.as_ptr(), 0, 3, std::ptr::null_mut(), 3, 0, 0);
                if h == -1 {
                    continue;
                }
                let mut buf = [0u64; 32];
                let mut got = 0u32;
                if DeviceIoControl(h, GEOMETRY_EX, std::ptr::null_mut(), 0, buf.as_mut_ptr().cast(), 256, &mut got, std::ptr::null_mut()) != 0 {
                    sum += buf[3];
                }
                CloseHandle(h);
            }
        }
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(id: &str, info: &PcInfo) -> Vec<(String, String)> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("locales");
        let pack = crate::i18n::load(&dir, id).unwrap();
        let sep = pack.text("locale", "decimal").unwrap().to_string();
        Labels { fmt: &|t, a| pack.fmt(t, a), decimal: &|s| s.replace('.', &sep) }.rows(info, Some((4096.0, 16384.0)))
    }

    #[test]
    fn formats_detected_values() {
        let g = GIB as u64;
        let info = PcInfo { cpu: "Test CPU".into(), cpu_mhz: round_mhz(3591), ram_installed: 32 * g, ram_usable: 31 * g + g / 2, gpu: "Test GPU".into(), gpu_mib: 12288.0,
            disk_used: 1536 * g, disk_total: 2048 * g, model_disk: "D:".into(), model_free: 100 * g, model_total: 500 * g };
        let ru = rows("ru", &info);
        assert_eq!(ru[0], ("Процессор".into(), "Test CPU (3,60 GHz)".into()));
        assert_eq!(ru[1].1, "32,0 ГБ (доступно: 31,5 ГБ)");
        assert_eq!(ru[2].1, "Test GPU (12 ГБ)");
        assert_eq!(ru[3], ("Память".into(), "Используется 1,50 ТБ из 2,00 ТБ".into()));
        let en = rows("en", &info);
        assert_eq!(en[1].1, "32.0 GB (31.5 GB usable)");
        assert_eq!(en[3], ("Storage".into(), "1.50 TB of 2.00 TB used".into()));
        assert_eq!(en[4].1, "12.0 GB of 16 GB");
        assert_eq!(en[5].1, "D: — 100 GB free of 500 GB");
        assert_eq!(rows("en", &PcInfo::default())[0].1, "No data");
    }

    #[test]
    fn reads_this_machine() {
        let info = collect(Path::new(env!("CARGO_MANIFEST_DIR")), None);
        println!("{info:?}");
        assert!(!info.cpu.is_empty() && info.ram_usable > 0 && info.ram_installed >= info.ram_usable);
        assert!(info.disk_used > 0 && info.disk_total >= info.disk_used && info.model_total > 0);
        assert_eq!(drive_of(Path::new(r"\\?\c:\models")), "C:");
    }
}
