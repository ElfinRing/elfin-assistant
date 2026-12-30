//! Логика установщика: язык, папка, копирование пакета и управление скриптами установки.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;
use serde_json::Value;

use crate::i18n;

pub const TEMP_ERROR: &str = "Во временную папку устанавливать нельзя. Выберите постоянную, например C:\\Elfin.";
pub const DATA_DIRS: [&str; 10] = ["runtime", "memory", "secure", "skills", "documents", "reports", "artifacts", "openjarvis-home", "logs", "config"];
pub const LONG_PATH: &str = "Путь к папке длиннее 120 символов. Если установка не удастся, перенесите папку ближе к корню диска.";

// ---------- Windows ----------

mod sys {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetUserDefaultUILanguage() -> u16;
        pub fn MultiByteToWideChar(cp: u32, flags: u32, s: *const u8, len: i32, out: *mut u16, size: i32) -> i32;
        pub fn LCIDToLocaleName(lcid: u32, name: *mut u16, len: i32, flags: u32) -> i32;
        pub fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
    #[link(name = "bcrypt")]
    extern "system" {
        pub fn BCryptOpenAlgorithmProvider(h: *mut *mut c_void, alg: *const u16, imp: *const u16, flags: u32) -> i32;
        pub fn BCryptCloseAlgorithmProvider(h: *mut c_void, flags: u32) -> i32;
        pub fn BCryptCreateHash(alg: *mut c_void, h: *mut *mut c_void, obj: *mut u8, obj_len: u32, secret: *mut u8, secret_len: u32, flags: u32) -> i32;
        pub fn BCryptHashData(h: *mut c_void, data: *const u8, len: u32, flags: u32) -> i32;
        pub fn BCryptFinishHash(h: *mut c_void, out: *mut u8, len: u32, flags: u32) -> i32;
        pub fn BCryptDestroyHash(h: *mut c_void) -> i32;
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn windows_language() -> String {
    let mut buf = [0u16; 85];
    let n = unsafe { sys::LCIDToLocaleName(sys::GetUserDefaultUILanguage() as u32, buf.as_mut_ptr(), 85, 0) };
    if n > 1 { String::from_utf16_lossy(&buf[..n as usize - 1]) } else { String::new() }
}

pub fn free_space(dir: &Path) -> Option<u64> {
    let existing = dir.ancestors().find(|d| d.is_dir())?;
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    let ok = unsafe { sys::GetDiskFreeSpaceExW(wide(&existing.to_string_lossy()).as_ptr(), &mut avail, &mut total, &mut free) };
    (ok != 0).then_some(avail)
}

pub fn sha256(path: &Path) -> std::io::Result<String> {
    sha256_of(fs::File::open(path)?)
}

pub fn sha256_of(mut file: impl Read) -> std::io::Result<String> {
    use std::ptr::null_mut;
    let fail = || std::io::Error::other("SHA-256");
    unsafe {
        let mut alg = null_mut();
        if sys::BCryptOpenAlgorithmProvider(&mut alg, wide("SHA256").as_ptr(), std::ptr::null(), 0) != 0 {
            return Err(fail());
        }
        let mut h = null_mut();
        let result = (|| {
            if sys::BCryptCreateHash(alg, &mut h, null_mut(), 0, null_mut(), 0, 0) != 0 {
                return Err(fail());
            }
            let mut buf = vec![0u8; 1 << 20];
            let mut out = [0u8; 32];
            let r = loop {
                match file.read(&mut buf) {
                    Ok(0) => break if sys::BCryptFinishHash(h, out.as_mut_ptr(), 32, 0) == 0 { Ok(()) } else { Err(fail()) },
                    Ok(n) => {
                        if sys::BCryptHashData(h, buf.as_ptr(), n as u32, 0) != 0 {
                            break Err(fail());
                        }
                    }
                    Err(e) => break Err(e),
                }
            };
            sys::BCryptDestroyHash(h);
            r.map(|_| out.iter().map(|b| format!("{b:02x}")).collect())
        })();
        sys::BCryptCloseAlgorithmProvider(alg, 0);
        result
    }
}

// ---------- Язык ----------

fn read_json(path: &Path) -> Value {
    fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or(Value::Null)
}

/// Пакеты в том же порядке, что в scripts\language.ps1, с их собственными настройками.
pub fn raw_packs(folder: &Path) -> Vec<(String, Value)> {
    let mut found: Vec<(String, Value)> = i18n::embedded();
    let mut entries: Vec<PathBuf> = fs::read_dir(folder).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    entries.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    for e in entries {
        let (path, stem) = if e.is_dir() { (e.join("pack.json"), e.file_name()) } else { (e.clone(), e.file_stem()) };
        let data = read_json(&path);
        let id = data["id"].as_str().filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| stem.unwrap_or_default().to_string_lossy().into_owned());
        found.insert(0, (id, data));
    }
    i18n::available_in(folder).into_iter().map(|e| {
        let data = found.iter().find(|(id, d)| *id == e.id && d.is_object()).map(|(_, d)| d.clone()).unwrap_or(Value::Null);
        (e.id, data)
    }).collect()
}

/// Повторяет Get-JarvisDefaultLanguage из scripts\language.ps1.
pub fn default_language(packs: &[(String, Value)], culture: &str) -> String {
    let norm = |s: &str| s.replace('_', "-").to_lowercase();
    let base_of = |s: &str| s.split('-').next().unwrap_or("").to_string();
    let want = norm(culture);
    let base = base_of(&want);
    if !want.is_empty() {
        let names: Vec<(&str, Vec<String>)> = packs.iter().map(|(id, d)| {
            let own = [Some(id.as_str()), d["locale"]["web"].as_str(), d["voice"]["culture"].as_str()];
            (id.as_str(), own.into_iter().flatten().filter(|s| !s.is_empty()).map(norm).collect())
        }).collect();
        let hit = names.iter().find(|(id, _)| norm(id) == want)
            .or_else(|| names.iter().find(|(id, _)| id.to_lowercase() == base))
            .or_else(|| names.iter().find(|(_, n)| n.contains(&want)))
            .or_else(|| names.iter().find(|(_, n)| n.iter().any(|x| base_of(x) == base)));
        if let Some((id, _)) = hit {
            return id.to_string();
        }
        for (id, d) in packs {
            let near = d["setup"]["fallback_locales"].as_array().into_iter().flatten().filter_map(Value::as_str).map(norm);
            if near.into_iter().any(|n| n == want || n == base) {
                return id.clone();
            }
        }
    }
    if let Some((id, _)) = packs.iter().find(|(_, d)| d["setup"]["default"].as_bool() == Some(true)) {
        return id.clone();
    }
    if packs.iter().any(|(id, _)| id == "ru") {
        return "ru".into();
    }
    packs.first().map(|(id, _)| id.clone()).unwrap_or_else(|| "ru".into())
}

pub fn initial_language(packs: &[(String, Value)], requested: &str, root: &Path, culture: &str) -> Result<String, String> {
    let find = |want: &str| packs.iter().find(|(id, _)| !want.is_empty() && id.eq_ignore_ascii_case(want)).map(|(id, _)| id.clone());
    if !requested.is_empty() {
        let all: Vec<&str> = packs.iter().map(|(id, _)| id.as_str()).collect();
        return find(requested).ok_or_else(|| format!("Неизвестный язык '{requested}'. Доступны: {}", all.join(", ")));
    }
    let saved = read_json(&root.join("config").join("language.json"));
    Ok(find(saved["language"].as_str().unwrap_or("")).unwrap_or_else(|| default_language(packs, culture)))
}

// ---------- Папка ----------

pub fn is_package(dir: &Path) -> bool {
    dir.join("manifest.json").is_file() && dir.join("scripts").join("Setup.ps1").is_file()
}

pub fn has_installer(dir: &Path) -> bool {
    is_package(dir) && dir.join("scripts").join("Install.ps1").is_file() && dir.join("SHA256SUMS.txt").is_file()
}

pub fn is_installed(dir: &Path) -> bool {
    dir.join(".venv-voice").join("Scripts").join("python.exe").is_file() || dir.join("config").join("selected-model.json").is_file()
}

pub fn find_source() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    dir.ancestors().find(|d| is_package(d)).map(Path::to_path_buf).unwrap_or(dir)
}

pub fn default_target(source: &Path) -> String {
    if is_installed(source) {
        return source.display().to_string();
    }
    format!("{}\\Elfin", std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()))
}

fn key(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

pub fn same_dir(a: &Path, b: &Path) -> bool {
    key(a) == key(b)
}

fn inside(child: &Path, parent: &Path) -> bool {
    key(child).starts_with(&format!("{}\\", key(parent)))
}

pub fn in_temp(dir: &Path, temp: &Path) -> bool {
    let (d, t) = (key(dir), key(temp));
    if !t.is_empty() && (d == t || d.starts_with(&format!("{t}\\"))) {
        return true;
    }
    d.split('\\').any(|part| part.strip_prefix("temp").is_some_and(|rest| {
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        rest.starts_with('_') && rest.contains(".zip")
    }))
}

/// Папка, выбранная в диалоге: в непустую чужую папку добавляется подпапка Elfin.
pub fn picked_target(dir: &Path) -> String {
    let empty = fs::read_dir(dir).map(|mut d| d.next().is_none()).unwrap_or(true);
    if dir.parent().is_none() || (!empty && !is_package(dir)) { dir.join("Elfin").display().to_string() } else { dir.display().to_string() }
}

pub fn check_target(source: &Path, text: &str) -> Result<PathBuf, String> {
    let text = text.trim().trim_matches('"').replace('/', "\\");
    let b = text.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return Err("Укажите полный путь к папке на локальном диске, например C:\\Elfin.".into());
    }
    let trimmed = text.trim_end_matches('\\');
    if trimmed.len() <= 2 {
        return Err("Выберите папку, а не корень диска, например C:\\Elfin.".into());
    }
    let path = PathBuf::from(trimmed);
    if trimmed[2..].contains(['<', '>', ':', '"', '|', '?', '*']) || path.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) {
        return Err("В пути к папке есть недопустимые символы.".into());
    }
    if !Path::new(&trimmed[..3]).exists() {
        return Err(format!("Диск {} не найден.", &trimmed[..2]));
    }
    let temp = std::env::var_os("TEMP").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    if in_temp(&path, &temp) {
        return Err(TEMP_ERROR.into());
    }
    if path.is_file() {
        return Err(format!("{trimmed} — это файл. Укажите папку."));
    }
    if inside(&path, source) || inside(source, &path) {
        return Err("Папка установки не должна быть вложена в папку пакета или содержать её.".into());
    }
    if !same_dir(source, &path) && is_package(&path) && !path.join("SHA256SUMS.txt").is_file() {
        return Err("В этой папке лежит установка из исходников. Выберите другую папку.".into());
    }
    Ok(path)
}

/// Проверка записи, как в Install.ps1. Созданные для проверки папки удаляются.
pub fn check_writable(dir: &Path) -> Result<(), String> {
    let created: Vec<&Path> = dir.ancestors().take_while(|d| !d.exists()).collect();
    let probe = dir.join(format!(".write-{}", std::process::id()));
    let ok = fs::create_dir_all(dir).is_ok() && fs::write(&probe, b"").is_ok();
    let _ = fs::remove_file(&probe);
    for d in created {
        let _ = fs::remove_dir(d);
    }
    if ok { Ok(()) } else { Err(format!("В папку {} нельзя записывать. Выберите другую, например C:\\Elfin.", dir.display())) }
}

// ---------- Копирование пакета ----------

pub fn package_files(source: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let text = fs::read_to_string(source.join("SHA256SUMS.txt")).map_err(|_| "В пакете нет файла SHA256SUMS.txt. Скачайте установщик заново.".to_string())?;
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let (hash, name) = line.split_once("  ").ok_or("Файл SHA256SUMS.txt повреждён. Скачайте установщик заново.")?;
        let rel = PathBuf::from(name.replace('/', "\\"));
        if hash.len() != 64 || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err("Файл SHA256SUMS.txt повреждён. Скачайте установщик заново.".into());
        }
        out.push((hash.to_lowercase(), rel));
    }
    Ok(out)
}

pub fn copy_package(source: &Path, target: &Path, mut progress: impl FnMut(usize, usize)) -> Result<(), String> {
    if same_dir(source, target) {
        return Ok(());
    }
    let files = package_files(source)?;
    let before = package_files(target).unwrap_or_default();
    // Сначала проверяем весь пакет, чтобы не оставить половину установки.
    for (hash, rel) in &files {
        let from = source.join(rel);
        let actual = sha256(&from).map_err(|_| format!("В пакете нет файла {}. Скачайте установщик заново.", rel.display()))?;
        if &actual != hash {
            return Err(format!("SHA256 не совпал для {} : {actual}", rel.display()));
        }
    }
    let fail = |rel: &Path, e: std::io::Error| format!("Не удалось скопировать {}: {e}", rel.display());
    for (i, (_, rel)) in files.iter().enumerate() {
        let to = target.join(rel);
        // Настройки, изменённые пользователем, при повторной установке сохраняются.
        if rel.starts_with("config") && to.is_file() {
            let shipped = before.iter().find(|(_, r)| r == rel).map(|(h, _)| h.clone());
            if shipped.is_none() || sha256(&to).ok() != shipped {
                progress(i + 1, files.len());
                continue;
            }
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(|e| fail(rel, e))?;
        }
        fs::copy(source.join(rel), &to).map_err(|e| fail(rel, e))?;
        progress(i + 1, files.len());
    }
    fs::copy(source.join("SHA256SUMS.txt"), target.join("SHA256SUMS.txt")).map_err(|e| fail(Path::new("SHA256SUMS.txt"), e))?;
    Ok(())
}

// ---------- Скрипты ----------

fn hidden(cmd: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000)
}

fn system32(exe: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32").join(exe)
}

fn powershell(root: &Path, script: &Path) -> Command {
    let mut cmd = Command::new(system32("WindowsPowerShell\\v1.0\\powershell.exe"));
    hidden(&mut cmd)
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(script)
        .current_dir(root)
        .env("JARVIS_ROOT", root)
        .env_remove("JARVIS_SETUP_EVENTS")
        .env_remove("PYTHONPATH")
        .stdin(Stdio::null());
    cmd
}

fn scratch(name: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!("elfin-setup-{}-{}-{name}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)))
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PlanFile {
    pub group: String,
    pub title: String,
    pub path: String,
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub state: String,
    pub partial: u64,
    pub optional: bool,
    pub mutable: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CatalogModel {
    pub id: String,
    pub title: String,
    pub recommended: bool,
    pub fits: bool,
    pub need: u64,
    pub files: Vec<PlanFile>,
}

impl CatalogModel {
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Venv {
    pub title: String,
    pub total: u64,
    pub missing: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Plan {
    pub root: String,
    pub hardware: String,
    pub model: String,
    pub saved_model: bool,
    /// При прошлой установке модель отложили.
    pub later: bool,
    pub no_model: bool,
    pub need: u64,
    pub free: i64,
    pub reserve: u64,
    pub redist: bool,
    pub browser: String,
    pub python: String,
    pub verified: bool,
    pub venvs: Vec<Venv>,
    pub files: Vec<PlanFile>,
    pub catalog: Vec<CatalogModel>,
}

impl Plan {
    pub fn entry(&self, id: &str) -> Option<&CatalogModel> {
        self.catalog.iter().find(|m| m.id == id)
    }
    /// Модель, которая будет скачана; пустая строка — никакая.
    pub fn wanted<'a>(&self, id: &'a str, later: bool) -> &'a str {
        if later { "" } else { id }
    }
    pub fn all_files(&self, id: &str) -> Vec<PlanFile> {
        let mut out = self.files.clone();
        if let Some(m) = self.entry(id) {
            out.extend(m.files.iter().cloned());
        }
        out
    }
    /// Объём моделей, который сверяет с диском Setup.ps1.
    pub fn need_for(&self, id: &str) -> u64 {
        self.need + self.entry(id).map_or(0, |m| m.need)
    }
    pub fn no_space(&self, id: &str) -> bool {
        let need = self.need_for(id);
        self.free >= 0 && need > 0 && need + self.reserve > self.free as u64
    }
}

pub fn load_plan(source: &Path, target: &Path, lang: &str, model: &str, verify: bool) -> Result<Plan, String> {
    let out = scratch("plan.json");
    let mut cmd = powershell(source, &source.join("scripts").join("Setup.ps1"));
    cmd.arg("-Plan").arg(&out).arg("-PlanRoot").arg(target).args(["-Language", lang]);
    if !model.is_empty() {
        cmd.args(["-Model", model]);
    }
    if verify {
        cmd.arg("-VerifyHashes");
    }
    let res = cmd.output().map_err(|e| format!("Не удалось запустить PowerShell: {e}"))?;
    let data = read_json(&out);
    let _ = fs::remove_file(&out);
    if let Some(err) = data["error"].as_str() {
        return Err(err.to_string());
    }
    if data.is_null() {
        return Err(format!("Setup.ps1 завершился с ошибкой (код {}).", res.status.code().unwrap_or(-1)));
    }
    serde_json::from_value(data).map_err(|e| e.to_string())
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub target: PathBuf,
    pub lang: String,
    pub model: String,
    pub redist: bool,
    pub desktop: bool,
    pub start_menu: bool,
    pub autostart: bool,
    pub shortcut_folder: String,
    pub skip_models: bool,
}

pub fn install_args(o: &Options, events: &Path) -> Vec<String> {
    let yn = |b: bool| if b { "yes" } else { "no" }.to_string();
    let mut a = vec!["-Gui".into(), events.display().to_string(), "-Language".into(), o.lang.clone()];
    a.extend(["-Model".into(), if o.model.is_empty() { "auto".into() } else { o.model.clone() }]);
    a.extend(["-Redist".into(), yn(o.redist), "-DesktopShortcut".into(), yn(o.desktop), "-StartMenuShortcut".into(), yn(o.start_menu), "-Autostart".into(), yn(o.autostart)]);
    if (o.desktop || o.start_menu) && !o.shortcut_folder.is_empty() {
        a.extend(["-ShortcutFolder".into(), o.shortcut_folder.clone()]);
    }
    if o.skip_models {
        a.push("-SkipModels".into());
    }
    a
}

/// Тихая установка с теми же умолчаниями, что у Install.ps1 -Quiet.
pub fn quiet_args(o: &Options) -> Vec<String> {
    let mut a: Vec<String> = vec!["-Quiet".into(), "-Language".into(), o.lang.clone()];
    if !o.model.is_empty() {
        a.extend(["-Model".into(), o.model.clone()]);
    }
    if !o.shortcut_folder.is_empty() {
        a.extend(["-ShortcutFolder".into(), o.shortcut_folder.clone()]);
    } else if !o.desktop || !o.start_menu {
        let yn = |b: bool| if b { "yes" } else { "no" }.to_string();
        a.extend(["-DesktopShortcut".into(), yn(o.desktop), "-StartMenuShortcut".into(), yn(o.start_menu)]);
    }
    if o.autostart {
        a.extend(["-Autostart".into(), "yes".into()]);
    }
    if o.skip_models {
        a.push("-SkipModels".into());
    }
    a
}

/// Копирует пакет и выполняет установку без окна. Ход работы пишется в `log`.
pub fn quiet_install(source: &Path, o: &Options, log: &Path) -> Result<i32, String> {
    check_writable(&o.target)?;
    copy_package(source, &o.target, |_, _| {})?;
    let fail = |e: std::io::Error| format!("Не удалось записать журнал {}: {e}", log.display());
    let out = fs::File::create(log).map_err(fail)?;
    let err = out.try_clone().map_err(fail)?;
    let mut cmd = powershell(&o.target, &o.target.join("scripts").join("Install.ps1"));
    cmd.args(quiet_args(o)).env_remove("JARVIS_LOCALES").stdout(out).stderr(err);
    let status = cmd.status().map_err(|e| format!("Не удалось запустить PowerShell: {e}"))?;
    drop(cmd);
    // PowerShell 5.1 пишет русский вывод в кодовой странице консоли.
    if let Ok(raw) = fs::read(log) {
        let _ = fs::write(log, console_text(&raw));
    }
    Ok(status.code().unwrap_or(1))
}

fn console_text(raw: &[u8]) -> String {
    let mut out = String::new();
    for line in raw.split_inclusive(|b| *b == b'\n') {
        if let Ok(s) = std::str::from_utf8(line) {
            out.push_str(s);
            continue;
        }
        let mut buf = vec![0u16; line.len()];
        let n = unsafe { sys::MultiByteToWideChar(1, 0, line.as_ptr(), line.len() as i32, buf.as_mut_ptr(), buf.len() as i32) };
        out.push_str(&String::from_utf16_lossy(&buf[..n.max(0) as usize]));
    }
    out
}

pub struct Run {
    child: Child,
    events: PathBuf,
    raw: PathBuf,
    offset: u64,
    rest: Vec<u8>,
}

impl Run {
    pub fn start(o: &Options) -> Result<Run, String> {
        Self::spawn(&o.target, "Install.ps1", false, |events| install_args(o, events))
    }

    pub fn uninstall(root: &Path, models: bool, data: bool) -> Result<Run, String> {
        Self::spawn(root, "Uninstall.ps1", true, |_| {
            let mut a = Vec::new();
            if models {
                a.push("-RemoveModels".to_string());
            }
            if data {
                a.push("-RemoveData".to_string());
            }
            a
        })
    }

    fn spawn(root: &Path, script: &str, outside: bool, args: impl FnOnce(&Path) -> Vec<String>) -> Result<Run, String> {
        let (events, raw) = (scratch("events.jsonl"), scratch("out.log"));
        let log = fs::File::create(&raw).map_err(|e| e.to_string())?;
        let err = log.try_clone().map_err(|e| e.to_string())?;
        let mut cmd = powershell(root, &root.join("scripts").join(script));
        cmd.args(args(&events));
        if outside {
            // Папку нельзя удалить, пока она рабочая у процесса.
            cmd.env("JARVIS_SETUP_EVENTS", &events).current_dir(std::env::temp_dir());
        }
        let child = cmd.stdout(log).stderr(err).spawn().map_err(|e| format!("Не удалось запустить PowerShell: {e}"))?;
        Ok(Run { child, events, raw, offset: 0, rest: Vec::new() })
    }

    pub fn poll(&mut self) -> Vec<Value> {
        if let Ok(mut f) = fs::File::open(&self.events) {
            if f.seek(SeekFrom::Start(self.offset)).is_ok() {
                self.offset += f.read_to_end(&mut self.rest).unwrap_or(0) as u64;
            }
        }
        let Some(end) = self.rest.iter().rposition(|b| *b == b'\n') else { return Vec::new() };
        let chunk: Vec<u8> = self.rest.drain(..=end).collect();
        chunk.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice(l).ok()).collect()
    }

    pub fn finished(&mut self) -> Option<i32> {
        self.child.try_wait().ok().flatten().map(|s| s.code().unwrap_or(-1))
    }

    /// Вывод, который не прошёл через события.
    pub fn raw_output(&self) -> String {
        let text = String::from_utf8_lossy(&fs::read(&self.raw).unwrap_or_default()).trim().to_string();
        let skip = text.chars().count().saturating_sub(1500);
        text.chars().skip(skip).collect()
    }

    pub fn reply(&self, yes: bool) {
        let path = format!("{}.reply", self.events.display());
        let tmp = format!("{path}.tmp");
        if fs::write(&tmp, if yes { "yes" } else { "no" }).is_ok() {
            let _ = fs::rename(tmp, path);
        }
    }

    pub fn cancel(&mut self) {
        let mut cmd = Command::new(system32("taskkill.exe"));
        let _ = hidden(&mut cmd).args(["/T", "/F", "/PID", &self.child.id().to_string()]).output();
        let _ = self.child.wait();
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if self.finished().is_none() {
            self.cancel();
        }
        let _ = fs::remove_file(&self.events);
        let _ = fs::remove_file(&self.raw);
        let _ = fs::remove_file(format!("{}.reply", self.events.display()));
    }
}

pub const UNINSTALLER: &str = "elfin-uninstall.exe";

pub fn can_uninstall(root: &Path) -> bool {
    root.join("scripts").join("Uninstall.ps1").is_file() && root.join("SHA256SUMS.txt").is_file()
}

/// Деинсталлятор работает из временной копии, чтобы удалить и собственный файл.
pub fn relocate_uninstaller(root: &Path, extra: &[String]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = scratch("remove");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let copy = dir.join(UNINSTALLER);
    fs::copy(exe, &copy).map_err(|e| e.to_string())?;
    Command::new(&copy).args(["--uninstall", "--from"]).arg(root).args(extra).current_dir(&dir).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

/// Тихое удаление: вызывающий дожидается результата.
pub fn quiet_uninstall(root: &Path, models: bool, data: bool) -> i32 {
    let Ok(mut run) = Run::uninstall(root, models, data) else { return 1 };
    loop {
        if let Some(code) = run.finished() {
            return code;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// Удаляет временную копию деинсталлятора после выхода.
pub fn drop_relocated() {
    use std::os::windows::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(dir) = exe.parent() else { return };
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    if !(name.starts_with("elfin-setup-") && name.ends_with("-remove")) {
        return;
    }
    let mut cmd = Command::new(system32("cmd.exe"));
    hidden(&mut cmd)
        .current_dir(std::env::temp_dir())
        .raw_arg(format!("/C ping -n 3 127.0.0.1 >nul & del /f /q \"{}\" & rmdir \"{}\"", exe.display(), dir.display()));
    let _ = cmd.spawn();
}

pub fn dir_size(dir: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(dir) else { return 0 };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    fs::read_dir(dir).map(|d| d.flatten().map(|e| dir_size(&e.path())).sum()).unwrap_or(0)
}

pub fn data_size(root: &Path) -> u64 {
    let prefs: u64 = fs::read_dir(root.join("gui").join("dist")).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).map(|p| dir_size(&p)).sum()).unwrap_or(0);
    prefs + DATA_DIRS.iter().map(|d| dir_size(&root.join(d))).sum::<u64>()
}

pub fn launch(target: &Path) -> Result<(), String> {
    Command::new(target.join("gui").join("dist").join("elfin.exe"))
        .current_dir(target.join("gui"))
        .env("JARVIS_ROOT", target)
        .env_remove("JARVIS_LOCALES")
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Не удалось запустить Элфина: {e}"))
}

pub fn open_path(path: &Path) {
    let _ = Command::new("explorer.exe").arg(path).spawn();
}

// ---------- Ход установки ----------

pub const STAGES: [(&str, &str); 7] = [
    ("prepare", "Подготовка"),
    ("tools", "uv и llama.cpp"),
    ("python", "Python и окружения"),
    ("agent", "OpenJarvis"),
    ("speech", "Речевые модели"),
    ("model", "Языковая модель"),
    ("finish", "Завершение"),
];

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum State {
    #[default]
    Waiting,
    Download,
    Verify,
    Done,
    Failed,
    Mismatch,
    Skipped,
}

#[derive(Clone, Debug, Default)]
pub struct Item {
    pub file: PlanFile,
    pub state: State,
    pub have: u64,
    pub actual: String,
}

impl Item {
    pub fn new(file: PlanFile) -> Item {
        let have = if file.state == "ok" { file.size } else { file.partial.min(file.size) };
        Item { file, state: State::Waiting, have, actual: String::new() }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Ask {
    pub url: String,
    pub expected: String,
    pub expected_size: u64,
    pub actual: String,
    pub actual_size: u64,
}

#[derive(Default)]
pub struct Progress {
    pub stage: usize,
    pub step: String,
    pub items: Vec<Item>,
    pub log: Vec<String>,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
    pub ask: Option<Ask>,
}

impl Progress {
    pub fn enter(&mut self, stage: usize) {
        // Файлы пройденных этапов, о которых не было событий, уже стояли на месте.
        for it in &mut self.items {
            let idx = STAGES.iter().position(|(id, _)| *id == it.file.group).unwrap_or(0);
            if idx < stage && it.state == State::Waiting {
                it.state = State::Done;
                it.have = it.file.size;
            }
        }
        self.stage = stage;
        self.step.clear();
    }

    pub fn apply(&mut self, e: &Value, plan: &Plan) {
        let s = |k: &str| e[k].as_str().unwrap_or("").to_string();
        match e["t"].as_str().unwrap_or("") {
            "log" => self.log.push(s("text")),
            "warn" => {
                self.log.push(s("text"));
                self.warnings.push(s("text"));
            }
            "error" => {
                self.log.push(s("text"));
                self.errors.push(s("text"));
            }
            "step" => self.step = s("text"),
            "stage" => {
                if let Some(i) = STAGES.iter().position(|(id, _)| *id == s("id")) {
                    self.enter(i);
                }
            }
            "model" => {
                // После установки llama.cpp автоматический выбор мог уточниться.
                if let Some(m) = plan.entry(&s("id")) {
                    if !self.items.iter().any(|it| m.files.iter().any(|f| f.path == it.file.path)) {
                        self.items.retain(|it| it.file.group != "model");
                        self.items.extend(m.files.iter().cloned().map(Item::new));
                    }
                }
            }
            "file" => {
                let path = s("path");
                if let Some(it) = self.items.iter_mut().find(|it| it.file.path.eq_ignore_ascii_case(&path)) {
                    it.state = match e["state"].as_str().unwrap_or("") {
                        "download" => State::Download,
                        "verify" => State::Verify,
                        "done" => State::Done,
                        "failed" => State::Failed,
                        "mismatch" => State::Mismatch,
                        "skipped" => State::Skipped,
                        _ => it.state,
                    };
                    if !s("hash").is_empty() {
                        it.actual = s("hash");
                    }
                    if matches!(it.state, State::Verify | State::Done) {
                        it.have = it.file.size;
                    }
                }
            }
            "ask" => {
                self.ask = Some(Ask {
                    url: s("url"),
                    expected: s("expected"),
                    expected_size: e["expected_size"].as_u64().unwrap_or(0),
                    actual: s("actual"),
                    actual_size: e["actual_size"].as_u64().unwrap_or(0),
                })
            }
            _ => {}
        }
        if self.log.len() > 2000 {
            self.log.drain(..500);
        }
    }

    pub fn measure(&mut self) {
        for it in self.items.iter_mut().filter(|it| it.state == State::Download) {
            if let Ok(m) = fs::metadata(format!("{}.partial", it.file.path)) {
                it.have = m.len().min(it.file.size);
            }
        }
    }

    pub fn totals(&self) -> (u64, u64) {
        self.items.iter().fold((0, 0), |(h, t), it| (h + if it.state == State::Skipped { it.file.size } else { it.have }, t + it.file.size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmp(name: &str) -> PathBuf {
        let d = scratch(name);
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn language_matches_script() {
        let packs = vec![
            ("ru".to_string(), json!({"locale": {"web": "ru-RU"}, "setup": {"fallback_locales": ["be", "kk", "uz", "hy"]}})),
            ("en".to_string(), json!({"locale": {"web": "en-US"}, "setup": {"default": true}})),
        ];
        for (c, want) in [("en-US", "en"), ("en-GB", "en"), ("ru-RU", "ru"), ("be-BY", "ru"), ("uz-Latn-UZ", "ru"), ("de-DE", "en"), ("ja-JP", "en")] {
            assert_eq!(default_language(&packs, c), want, "{c}");
        }
        let d = tmp("lang");
        fs::create_dir_all(d.join("config")).unwrap();
        fs::write(d.join("config").join("language.json"), r#"{"language":"ru"}"#).unwrap();
        assert_eq!(initial_language(&packs, "", &d, "en-US").unwrap(), "ru");
        assert_eq!(initial_language(&packs, "EN", &d, "ru-RU").unwrap(), "en");
        assert!(initial_language(&packs, "xx", &d, "ru-RU").is_err());
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn targets() {
        let src = Path::new("C:\\pkg-elfin-test\\Elfin");
        assert!(check_target(src, "C:\\elfin-test-none\\Elfin\\").is_ok());
        assert!(check_target(src, "Elfin").is_err());
        assert!(check_target(src, "C:\\").is_err());
        assert!(check_target(src, "C:\\pkg-elfin-test\\Elfin\\sub").is_err());
        assert!(check_target(src, "C:\\a?b").is_err());
        assert_eq!(check_target(src, &std::env::temp_dir().join("x").display().to_string()).unwrap_err(), TEMP_ERROR);
        assert!(in_temp(Path::new("C:\\x\\Temp1_Elfin.zip\\Elfin"), Path::new("C:\\t")));
        assert!(!in_temp(Path::new("C:\\Elfin"), Path::new("C:\\t")));
    }

    #[test]
    fn copies_verified_package() {
        let (src, dst) = (tmp("src"), tmp("dst").join("Elfin"));
        fs::create_dir_all(src.join("scripts")).unwrap();
        fs::write(src.join("scripts").join("a.txt"), b"abc").unwrap();
        let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256(&src.join("scripts").join("a.txt")).unwrap(), hash);
        fs::write(src.join("SHA256SUMS.txt"), format!("{hash}  scripts/a.txt\n")).unwrap();
        check_writable(&dst).unwrap();
        assert!(!dst.exists());
        copy_package(&src, &dst, |_, _| {}).unwrap();
        assert!(dst.join("scripts").join("a.txt").is_file() && dst.join("SHA256SUMS.txt").is_file());
        fs::write(src.join("scripts").join("a.txt"), b"abd").unwrap();
        assert!(copy_package(&src, &dst, |_, _| {}).unwrap_err().starts_with("SHA256"));
        fs::write(src.join("SHA256SUMS.txt"), format!("{hash}  ../a.txt\n")).unwrap();
        assert!(package_files(&src).is_err());
        let _ = fs::remove_dir_all(src);
        let _ = fs::remove_dir_all(dst.parent().unwrap());
    }

    #[test]
    fn progress_events() {
        let f = |g: &str, p: &str| PlanFile { group: g.into(), path: p.into(), size: 100, state: "missing".into(), ..Default::default() };
        let plan = Plan { files: vec![f("tools", "a"), f("speech", "b")], catalog: vec![CatalogModel { id: "m".into(), files: vec![f("model", "c")], need: 100, ..Default::default() }], free: 150, reserve: 100, ..Default::default() };
        assert!(plan.no_space("m"));
        let later = plan.wanted("m", true);
        assert!(!plan.no_space(later) && plan.all_files(later).iter().all(|f| f.group != "model"));
        assert_eq!(plan.all_files(plan.wanted("m", false)).len(), 3);
        assert!(install_args(&Options { skip_models: true, ..Default::default() }, Path::new("e")).contains(&"-SkipModels".to_string()));
        let mut p = Progress { items: plan.all_files("x").into_iter().map(Item::new).collect(), ..Default::default() };
        p.apply(&json!({"t": "model", "id": "m"}), &plan);
        p.apply(&json!({"t": "stage", "id": "speech"}), &plan);
        p.apply(&json!({"t": "file", "path": "b", "state": "mismatch", "hash": "ff"}), &plan);
        p.apply(&json!({"t": "ask", "actual": "ff", "actual_size": 5}), &plan);
        assert_eq!((p.items[0].state, p.items[1].state, p.totals()), (State::Done, State::Mismatch, (100, 300)));
        assert_eq!(p.ask.unwrap().actual_size, 5);
        let args = install_args(&Options { lang: "en".into(), desktop: true, ..Default::default() }, Path::new("e")).join(" ");
        assert!(args.contains("-Model auto") && args.contains("-DesktopShortcut yes") && args.contains("-StartMenuShortcut no") && args.contains("-Autostart no"));
    }
}
