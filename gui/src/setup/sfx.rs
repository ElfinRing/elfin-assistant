//! Содержимое самораспаковывающегося установщика Elfin-Setup-<версия>.exe.
//! Формат собирает scripts\package\build_package.py: после программы идут сжатые блоки,
//! оглавление JSON и 64-байтовый хвост с SHA-256.

use std::collections::HashSet;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::engine;

const MAGIC: &[u8; 8] = b"ELFINSFX";
const TAIL: usize = 64;
const FORMAT: u32 = 1;
const LZMS: u32 = 5;
const LIMIT: u64 = 1 << 30;
const INDEX_LIMIT: u64 = 8 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    Damaged,
    Space,
    Write(String, Reason),
    Cancelled,
}

/// Причина ошибки записи. Текст Windows приходит на языке системы, поэтому причина хранится отдельно.
#[derive(Clone, Debug, PartialEq)]
pub enum Reason {
    Denied,
    Full,
    Busy,
    Missing,
    Code(String),
}

impl Error {
    /// Шаблон сообщения и подстановки; перевод выполняется при показе.
    pub fn message(&self) -> (&'static str, Vec<String>) {
        match self {
            Self::Damaged => ("Установочный файл повреждён. Скачайте его заново.", vec![]),
            Self::Space => ("На диске не хватает места, чтобы распаковать установщик.", vec![]),
            Self::Write(name, _) => ("Не удалось распаковать {0}.", vec![name.clone()]),
            Self::Cancelled => ("Распаковка отменена.", vec![]),
        }
    }

    pub fn reason(&self) -> Option<(&'static str, Vec<String>)> {
        let Self::Write(_, why) = self else { return None };
        Some(match why {
            Reason::Denied => ("Нет доступа к папке или файлу.", vec![]),
            Reason::Full => ("На диске закончилось место.", vec![]),
            Reason::Busy => ("Файл занят другой программой.", vec![]),
            Reason::Missing => ("Папка не найдена.", vec![]),
            Reason::Code(c) => ("Код ошибки Windows: {0}.", vec![c.clone()]),
        })
    }

    pub fn text(&self) -> String {
        let show = |(t, a): (&str, Vec<String>)| crate::i18n::fmt(t, &a.iter().map(String::as_str).collect::<Vec<_>>());
        let mut out = show(self.message());
        if let Some(r) = self.reason() {
            out = format!("{out} {}", show(r));
        }
        out
    }

    pub fn retryable(&self) -> bool {
        matches!(self, Self::Space | Self::Write(..))
    }
}

fn write_err(name: &str, e: std::io::Error) -> Error {
    use std::io::ErrorKind::*;
    let why = match (e.raw_os_error(), e.kind()) {
        (Some(32 | 33), _) => Reason::Busy,
        (Some(39 | 112), _) | (_, StorageFull) => Reason::Full,
        (_, PermissionDenied | ReadOnlyFilesystem) => Reason::Denied,
        (_, NotFound) => Reason::Missing,
        (Some(c), _) => Reason::Code(c.to_string()),
        (None, k) => Reason::Code(format!("{k:?}")),
    };
    Error::Write(name.to_string(), why)
}

mod sys {
    use std::ffi::c_void;
    #[link(name = "cabinet")]
    extern "system" {
        pub fn CreateDecompressor(alg: u32, routines: *mut c_void, h: *mut *mut c_void) -> i32;
        pub fn Decompress(h: *mut c_void, data: *const u8, len: usize, buf: *mut u8, size: usize, done: *mut usize) -> i32;
        pub fn CloseDecompressor(h: *mut c_void) -> i32;
    }
}

fn decompress(data: &[u8], size: usize) -> Result<Vec<u8>, Error> {
    let mut out = vec![0u8; size];
    unsafe {
        let (mut h, mut done) = (std::ptr::null_mut(), 0usize);
        if sys::CreateDecompressor(LZMS, std::ptr::null_mut(), &mut h) == 0 {
            return Err(Error::Damaged);
        }
        let ok = sys::Decompress(h, data.as_ptr(), data.len(), out.as_mut_ptr(), size, &mut done);
        sys::CloseDecompressor(h);
        if ok == 0 || done != size {
            return Err(Error::Damaged);
        }
    }
    Ok(out)
}

#[derive(Deserialize)]
struct Index {
    version: String,
    /// Смещение, сжатый и исходный размер.
    blocks: Vec<(u64, u64, u64)>,
    /// Имя, блок, смещение в блоке и размер.
    files: Vec<(String, usize, u64, u64)>,
}

pub struct Package {
    body: Vec<u8>,
    index: Index,
}

fn fits(off: u64, len: u64, total: u64) -> bool {
    off <= total && len <= total - off
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control)
        && name.split('/').all(|part| {
            let stem = part.split('.').next().unwrap_or("").to_lowercase();
            let device = matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
                || (stem.len() == 4 && (stem.starts_with("com") || stem.starts_with("lpt")) && stem.as_bytes()[3].is_ascii_digit());
            !part.is_empty() && !part.ends_with(['.', ' ']) && !device
        })
}

fn rel(name: &str) -> PathBuf {
    PathBuf::from(name.replace('/', "\\"))
}

/// Конец образа PE: данные после него без целого хвоста означают обрезанный файл.
fn image_end(file: &mut fs::File) -> Option<u64> {
    let mut head = vec![0u8; 4096];
    file.seek(SeekFrom::Start(0)).ok()?;
    file.read_exact(&mut head).ok()?;
    let u16_at = |i: usize| head.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |i: usize| head.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64);
    if &head[..2] != b"MZ" {
        return None;
    }
    let pe = u32_at(0x3c)? as usize;
    if head.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let table = pe + 24 + u16_at(pe + 20)?;
    let mut end = 0;
    for i in 0..u16_at(pe + 6)? {
        let s = table + i * 40;
        end = end.max(u32_at(s + 16)? + u32_at(s + 20)?);
    }
    Some(end)
}

impl Package {
    /// `Ok(None)` — обычный установщик без вложенного пакета.
    pub fn open(path: &Path) -> Result<Option<Package>, Error> {
        let Ok(mut file) = fs::File::open(path) else { return Ok(None) };
        let len = file.metadata().map_err(|_| Error::Damaged)?.len();
        let mut tail = [0u8; TAIL];
        if len < TAIL as u64 {
            return Ok(None);
        }
        file.seek(SeekFrom::Start(len - TAIL as u64)).and_then(|_| file.read_exact(&mut tail)).map_err(|_| Error::Damaged)?;
        if &tail[56..] != MAGIC {
            return if image_end(&mut file).is_some_and(|end| end > 0 && len > end) { Err(Error::Damaged) } else { Ok(None) };
        }
        let u64_at = |i: usize| u64::from_le_bytes(tail[i..i + 8].try_into().unwrap());
        let u32_at = |i: usize| u32::from_le_bytes(tail[i..i + 4].try_into().unwrap());
        let (start, index_len, end) = (u64_at(0), u64_at(8), len - TAIL as u64);
        if u32_at(16) != FORMAT || u32_at(20) != LZMS || start > end || end - start > LIMIT || index_len == 0 || index_len > INDEX_LIMIT || index_len > end - start {
            return Err(Error::Damaged);
        }
        let mut body = vec![0u8; (end - start) as usize];
        file.seek(SeekFrom::Start(start)).and_then(|_| file.read_exact(&mut body)).map_err(|_| Error::Damaged)?;
        let want: String = tail[24..56].iter().map(|b| format!("{b:02x}")).collect();
        if engine::sha256_of(&body[..]).map_err(|_| Error::Damaged)? != want {
            return Err(Error::Damaged);
        }
        let data_len = body.len() as u64 - index_len;
        let index: Index = serde_json::from_slice(&body[data_len as usize..]).map_err(|_| Error::Damaged)?;
        body.truncate(data_len as usize);
        let mut total = 0;
        for &(off, packed, size) in &index.blocks {
            if packed == 0 || size == 0 || size > LIMIT || !fits(off, packed, data_len) {
                return Err(Error::Damaged);
            }
            total += size;
            if total > LIMIT {
                return Err(Error::Damaged);
            }
        }
        let (mut seen, mut total) = (HashSet::new(), 0);
        for (name, b, off, size) in &index.files {
            let block = index.blocks.get(*b).ok_or(Error::Damaged)?;
            if !safe_name(name) || !seen.insert(name.to_lowercase()) || !fits(*off, *size, block.2) {
                return Err(Error::Damaged);
            }
            total += size;
            if total > LIMIT {
                return Err(Error::Damaged);
            }
        }
        Ok(Some(Package { body, index }))
    }

    pub fn version(&self) -> &str {
        &self.index.version
    }

    pub fn count(&self) -> usize {
        self.index.files.len()
    }

    pub fn size(&self) -> u64 {
        self.index.files.iter().map(|f| f.3).sum()
    }

    fn unpack(&self, dir: &Path, only: impl Fn(&str) -> bool, mut progress: impl FnMut(&str, u64) -> bool) -> Result<(), Error> {
        for (b, &(off, packed, size)) in self.index.blocks.iter().enumerate() {
            let files: Vec<_> = self.index.files.iter().filter(|f| f.1 == b && only(&f.0)).collect();
            let Some(first) = files.first() else { continue };
            if !progress(&first.0, 0) {
                return Err(Error::Cancelled);
            }
            let raw = decompress(&self.body[off as usize..(off + packed) as usize], size as usize)?;
            for (name, _, at, len) in files {
                let to = dir.join(rel(name));
                if let Some(parent) = to.parent() {
                    fs::create_dir_all(parent).map_err(|e| write_err(name, e))?;
                }
                fs::write(&to, &raw[*at as usize..(*at + *len) as usize]).map_err(|e| write_err(name, e))?;
                if !progress(name, *len) {
                    return Err(Error::Cancelled);
                }
            }
        }
        Ok(())
    }

    /// Языковые пакеты и лицензии нужны раньше остальных файлов, для первого экрана.
    pub fn extract_first(&self, dir: &Path) -> Result<(), Error> {
        self.unpack(dir, |n| n.starts_with("locales/") || n == "LICENSE" || n == "THIRD-PARTY-NOTICES.txt", |_, _| true)
    }

    /// Распаковывает все файлы. `progress` получает имя файла и число записанных байт; `false` прерывает работу.
    pub fn extract(&self, dir: &Path, progress: impl FnMut(&str, u64) -> bool) -> Result<(), Error> {
        if engine::free_space(dir).is_some_and(|f| f < self.size() + (16 << 20)) {
            return Err(Error::Space);
        }
        fs::create_dir_all(dir).map_err(|e| write_err(&dir.display().to_string(), e))?;
        self.unpack(dir, |_| true, progress)
    }
}

/// Сверяет каждый распакованный файл с SHA256SUMS.txt.
pub fn verify(dir: &Path, mut progress: impl FnMut(&str, u64) -> bool) -> Result<(), Error> {
    let files = engine::package_files(dir).map_err(|_| Error::Damaged)?;
    for (hash, name) in files {
        let path = dir.join(&name);
        if engine::sha256(&path).map_err(|_| Error::Damaged)? != hash {
            return Err(Error::Damaged);
        }
        let len = fs::metadata(&path).map_or(0, |m| m.len());
        if !progress(&name.display().to_string(), len) {
            return Err(Error::Cancelled);
        }
    }
    Ok(())
}

/// Временная папка с распакованным пакетом; удаляется вместе с объектом.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new() -> Result<Scratch, Error> {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("ElfinSetup-{}-{:x}", std::process::id(), stamp));
        fs::create_dir(&dir).map_err(|e| write_err(&dir.display().to_string(), e))?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for _ in 0..10 {
            if fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::ffi::c_void;

    #[link(name = "cabinet")]
    extern "system" {
        fn CreateCompressor(alg: u32, routines: *mut c_void, h: *mut *mut c_void) -> i32;
        fn Compress(h: *mut c_void, data: *const u8, len: usize, buf: *mut u8, size: usize, done: *mut usize) -> i32;
        fn CloseCompressor(h: *mut c_void) -> i32;
    }

    fn compress(raw: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; raw.len() + (1 << 16)];
        unsafe {
            let (mut h, mut done) = (std::ptr::null_mut(), 0usize);
            assert!(CreateCompressor(LZMS, std::ptr::null_mut(), &mut h) != 0);
            assert!(Compress(h, raw.as_ptr(), raw.len(), out.as_mut_ptr(), out.len(), &mut done) != 0);
            CloseCompressor(h);
            out.truncate(done);
        }
        out
    }

    pub fn build(files: &[(&str, &[u8])]) -> Vec<u8> {
        let (mut raw, mut list) = (Vec::new(), Vec::new());
        for (n, d) in files {
            list.push(serde_json::json!([n, 0, raw.len(), d.len()]));
            raw.extend_from_slice(d);
        }
        let mut body = compress(&raw);
        let index = serde_json::json!({"version": "0.1.0", "blocks": [[0, body.len(), raw.len()]], "files": list}).to_string();
        body.extend_from_slice(index.as_bytes());
        let mut out = b"MZ stub".to_vec();
        out.extend_from_slice(&body);
        out.extend_from_slice(&7u64.to_le_bytes());
        out.extend_from_slice(&(index.len() as u64).to_le_bytes());
        out.extend_from_slice(&FORMAT.to_le_bytes());
        out.extend_from_slice(&LZMS.to_le_bytes());
        let h = engine::sha256_of(&body[..]).unwrap();
        out.extend((0..32).map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).unwrap()));
        out.extend_from_slice(MAGIC);
        out
    }

    fn open(dir: &Path, data: &[u8]) -> Result<Option<Package>, Error> {
        let f = dir.join("setup.exe");
        fs::write(&f, data).unwrap();
        Package::open(&f)
    }

    #[test]
    fn unpacks_and_verifies() {
        let tmp = Scratch::new().unwrap();
        let sums = format!("{}  scripts/a.txt\n", engine::sha256_of(&b"abc"[..]).unwrap());
        let data = build(&[("locales/en.json", b"{}"), ("scripts/a.txt", b"abc"), ("empty", b""), ("SHA256SUMS.txt", sums.as_bytes())]);
        let pkg = open(&tmp.0, &data).unwrap().unwrap();
        assert_eq!((pkg.version(), pkg.count(), pkg.size()), ("0.1.0", 4, 5 + sums.len() as u64));
        let out = tmp.0.join("out");
        pkg.extract_first(&out).unwrap();
        assert!(out.join("locales/en.json").is_file() && !out.join("scripts").exists());
        assert_eq!(pkg.extract(&out, |_, _| false), Err(Error::Cancelled));
        let mut done = 0;
        pkg.extract(&out, |_, n| { done += n; true }).unwrap();
        assert_eq!(done, pkg.size());
        verify(&out, |_, _| true).unwrap();
        fs::write(out.join("scripts/a.txt"), b"abd").unwrap();
        assert_eq!(verify(&out, |_, _| true), Err(Error::Damaged));
        let dir = tmp.0.clone();
        drop(tmp);
        assert!(!dir.exists());
    }

    #[test]
    fn rejects_bad_packages() {
        let tmp = Scratch::new().unwrap();
        let mut data = build(&[("a.txt", b"abc")]);
        data[10] ^= 1;
        assert_eq!(open(&tmp.0, &data).err(), Some(Error::Damaged));
        for bad in ["../a", "a/../../b", "C:/a", "/a", "a\\b", "nul.txt", "a.", ""] {
            assert_eq!(open(&tmp.0, &build(&[(bad, b"x")])).err(), Some(Error::Damaged), "{bad}");
        }
        assert_eq!(open(&tmp.0, &build(&[("a", b"x"), ("A", b"y")])).err(), Some(Error::Damaged));
        assert!(open(&tmp.0, &[0u8; 100]).unwrap().is_none());
    }

    #[test]
    fn errors_follow_language() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("locales");
        let en = crate::i18n::load(&dir, "en").unwrap();
        let mut all = vec![Error::Damaged, Error::Space, Error::Cancelled];
        for code in [2, 5, 32, 112, 1234] {
            all.push(write_err("a.txt", std::io::Error::from_raw_os_error(code)));
        }
        for e in all {
            for (t, _) in [Some(e.message()), e.reason()].into_iter().flatten() {
                assert!(!en.fmt(t, &["x"]).chars().any(|c| ('а'..='я').contains(&c)), "{t}");
            }
        }
        assert_eq!(write_err("a", std::io::Error::from_raw_os_error(5)), Error::Write("a".into(), Reason::Denied));
    }

    #[test]
    fn plain_exe_has_no_package() {
        let exe = std::env::current_exe().unwrap();
        assert!(Package::open(&exe).unwrap().is_none());
    }
}
