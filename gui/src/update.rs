//! Обновления из релизов GitHub. Проверка только читает описание релиза;
//! загрузка и установка выполняются отдельными вызовами по выбору пользователя.

use std::cmp::Ordering;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DEFAULT_REPO: &str = "ElfinRing/elfin-assistant";
const API: &str = "https://api.github.com";
const HELPER: &str = include_str!("../scripts/Apply-Update.ps1");
const MAX_SIZE: u64 = 1 << 30;

// ---------- Настройки ----------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Репозиторий GitHub в виде «владелец/имя».
    pub repo: String,
    pub check_on_start: bool,
    /// Версия, от которой пользователь отказался.
    pub skipped: String,
}

impl Default for Config {
    fn default() -> Self {
        Self { repo: DEFAULT_REPO.into(), check_on_start: true, skipped: String::new() }
    }
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(fs::read_to_string(path).ok()?.trim_start_matches('\u{feff}')).ok()
}

fn config_path(root: &Path) -> PathBuf {
    root.join("config").join("updates.json")
}

impl Config {
    pub fn load(root: &Path) -> Self {
        read_json(&config_path(root)).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> Result<(), Failure> {
        let path = config_path(root);
        fs::create_dir_all(root.join("config")).map_err(io)?;
        fs::write(path, serde_json::to_string_pretty(self).unwrap_or_default()).map_err(io)
    }
}

/// Принимает «владелец/имя» и ссылку на репозиторий.
pub fn parse_repo(text: &str) -> Option<String> {
    let mut s = text.trim().trim_end_matches('/');
    for prefix in ["https://github.com/", "http://github.com/", "github.com/"] {
        if s.len() > prefix.len() && s.is_char_boundary(prefix.len()) && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
            s = &s[prefix.len()..];
            break;
        }
    }
    let s = s.strip_suffix(".git").unwrap_or(s);
    let (owner, name) = s.split_once('/')?;
    let owner_ok = !owner.is_empty() && owner.len() <= 39 && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !owner.starts_with('-');
    let name_ok = !name.is_empty() && name.len() <= 100 && name != "." && name != ".." && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    (owner_ok && name_ok).then(|| format!("{owner}/{name}"))
}

// ---------- Версии ----------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    nums: [u64; 3],
    pre: Vec<String>,
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let s = text.trim();
        let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
        let s = s.split('+').next()?;
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (s, None),
        };
        let parts: Vec<&str> = core.split('.').collect();
        if !(2..=3).contains(&parts.len()) {
            return None;
        }
        let mut nums = [0u64; 3];
        for (i, p) in parts.iter().enumerate() {
            if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            nums[i] = p.parse().ok()?;
        }
        let pre: Vec<String> = match pre {
            Some(p) => {
                let ids: Vec<String> = p.split('.').map(str::to_string).collect();
                if ids.iter().any(|i| i.is_empty() || !i.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')) {
                    return None;
                }
                ids
            }
            None => Vec::new(),
        };
        Some(Self { nums, pre })
    }

    pub fn text(&self) -> String {
        let [a, b, c] = self.nums;
        if self.pre.is_empty() { format!("{a}.{b}.{c}") } else { format!("{a}.{b}.{c}-{}", self.pre.join(".")) }
    }
}

impl Ord for Version {
    fn cmp(&self, o: &Self) -> Ordering {
        self.nums.cmp(&o.nums).then_with(|| match (self.pre.is_empty(), o.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            _ => {
                for (a, b) in self.pre.iter().zip(&o.pre) {
                    let r = match (a.parse::<u64>(), b.parse::<u64>()) {
                        (Ok(x), Ok(y)) => x.cmp(&y),
                        (Ok(_), _) => Ordering::Less,
                        (_, Ok(_)) => Ordering::Greater,
                        _ => a.cmp(b),
                    };
                    if r != Ordering::Equal {
                        return r;
                    }
                }
                self.pre.len().cmp(&o.pre.len())
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

pub fn newer(candidate: &str, current: &str) -> bool {
    matches!((Version::parse(candidate), Version::parse(current)), (Some(a), Some(b)) if a > b)
}

// ---------- Ошибки ----------

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    Repo,
    Network(String),
    Limited,
    Http(u16),
    Response,
    NoAsset,
    NoHash,
    Hash,
    Url,
    Size,
    Space,
    Package(String),
    Version(String),
    Source,
    Busy,
    Cancelled,
    Io(String),
}

fn io(e: std::io::Error) -> Failure {
    Failure::Io(e.to_string())
}

impl Failure {
    fn from_helper(v: &Value) -> Self {
        let detail = v["detail"].as_str().unwrap_or("").to_string();
        match v["code"].as_str().unwrap_or("") {
            "hash" => Self::Hash,
            "package" | "path" => Self::Package(detail),
            "version" => Self::Version(detail),
            "source" => Self::Source,
            "busy" => Self::Busy,
            _ => Self::Io(detail),
        }
    }

    /// Шаблон сообщения и подстановка.
    pub fn message(&self) -> (&'static str, String) {
        let plain = |t| (t, String::new());
        match self {
            Self::Repo => plain("Укажите репозиторий в виде владелец/название."),
            Self::Network(e) => ("Нет связи с GitHub: {0}", e.clone()),
            Self::Limited => plain("GitHub временно ограничил число запросов. Попробуйте позже."),
            Self::Http(c) => ("GitHub ответил ошибкой {0}.", c.to_string()),
            Self::Response => plain("Не удалось разобрать ответ GitHub."),
            Self::NoAsset => plain("В этом релизе нет установочного пакета ELFIN."),
            Self::NoHash => plain("Для пакета не опубликована сумма SHA-256. Установка отменена."),
            Self::Hash => plain("Сумма SHA-256 не совпала. Пакет повреждён или подменён, установка отменена."),
            Self::Url => plain("Файл релиза лежит вне выбранного репозитория. Загрузка отменена."),
            Self::Size => plain("Размер пакета не совпадает с указанным в релизе."),
            Self::Space => plain("На диске не хватает места для обновления."),
            Self::Package(e) => ("Пакет обновления не прошёл проверку: {0}", e.clone()),
            Self::Version(e) => ("Версия внутри пакета ({0}) не совпадает с версией релиза.", e.clone()),
            Self::Source => plain("Обновление ставится только на программу, установленную из пакета."),
            Self::Busy => plain("Окно ELFIN не закрылось вовремя. Обновление отменено."),
            Self::Cancelled => plain("Загрузка отменена."),
            Self::Io(e) => ("Не удалось записать файлы обновления: {0}", e.clone()),
        }
    }
}

// ---------- Релиз ----------

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Release {
    pub repo: String,
    pub version: String,
    pub notes: String,
    pub asset: Option<Asset>,
    /// Файл с контрольной суммой, опубликованный рядом с пакетом.
    pub sums: Option<Asset>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Checked {
    /// Репозитория или релизов пока нет.
    NoRelease,
    UpToDate,
    Available(Box<Release>),
}

#[derive(Clone, Debug)]
pub struct Source {
    api: String,
    files: String,
}

impl Source {
    pub fn github() -> Self {
        Self { api: API.into(), files: "https://github.com".into() }
    }

    #[cfg(test)]
    fn local(base: &str) -> Self {
        Self { api: base.into(), files: base.into() }
    }

    fn allowed(&self, repo: &str, url: &str) -> bool {
        let prefix = format!("{}/{}/releases/download/", self.files, repo).to_lowercase();
        let low = url.to_lowercase();
        low.starts_with(&prefix) && !low.contains("..") && !low.contains("%2e") && !low.contains("%2f") && !low.contains('\\')
    }
}

fn hex64(s: &str) -> Option<String> {
    let s = s.trim();
    (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase())
}

fn asset_of(v: &Value) -> Option<Asset> {
    if v["state"].as_str().is_some_and(|s| s != "uploaded") {
        return None;
    }
    Some(Asset {
        name: v["name"].as_str()?.to_string(),
        url: v["browser_download_url"].as_str()?.to_string(),
        size: v["size"].as_u64().unwrap_or(0),
        sha256: v["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).and_then(hex64),
    })
}

pub fn parse_release(repo: &str, v: &Value, current: &str) -> Result<Checked, Failure> {
    let tag = v["tag_name"].as_str().ok_or(Failure::Response)?;
    if v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) {
        return Ok(Checked::NoRelease);
    }
    let version = Version::parse(tag).ok_or(Failure::Response)?.text();
    if !newer(&version, current) {
        return Ok(Checked::UpToDate);
    }
    let assets: Vec<Asset> = v["assets"].as_array().map(|a| a.iter().filter_map(asset_of).collect()).unwrap_or_default();
    let find = |name: &str| assets.iter().find(|a| a.name.eq_ignore_ascii_case(name)).cloned();
    let asset = find(&format!("Elfin-Setup-{version}.exe")).or_else(|| find(&format!("Elfin-Setup-{}.exe", tag.trim_start_matches(['v', 'V']))));
    let sums = asset.as_ref().and_then(|a| find(&format!("{}.sha256", a.name)).or_else(|| find("SHA256SUMS.txt")).or_else(|| find("SHA256SUMS")));
    let notes: String = v["body"].as_str().unwrap_or("").chars().take(20_000).collect();
    Ok(Checked::Available(Box::new(Release { repo: repo.into(), version, notes, asset, sums })))
}

/// Сумма из файла «.sha256» или из общего списка сумм.
pub fn find_sum(text: &str, file: &str, dedicated: bool) -> Option<String> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    for line in &lines {
        match line.split_once(char::is_whitespace) {
            Some((h, name)) if name.trim().trim_start_matches('*').eq_ignore_ascii_case(file) => return hex64(h),
            None if dedicated && lines.len() == 1 => return hex64(line),
            _ => {}
        }
    }
    None
}

/// Текст описания на нужном языке. Разделы отмечаются строками `<!-- ru -->` и `<!-- en -->`.
pub fn notes_for(body: &str, lang: &str) -> String {
    let body = body.replace("\r\n", "\n");
    let mut common = Vec::new();
    let mut parts: Vec<(String, Vec<&str>)> = Vec::new();
    for line in body.lines() {
        let mark = line.trim().strip_prefix("<!--").and_then(|l| l.strip_suffix("-->")).map(|l| l.trim().to_lowercase());
        if let Some(id) = mark.filter(|m| { let id = m.split('-').next().unwrap_or(""); (2..=3).contains(&id.len()) && m.len() <= 8 && m.chars().all(|c| c.is_ascii_alphabetic() || c == '-') }) {
            parts.push((id, Vec::new()));
        } else if let Some((_, lines)) = parts.last_mut() {
            lines.push(line);
        } else {
            common.push(line);
        }
    }
    let pick = |id: &str| parts.iter().find(|(l, _)| l.eq_ignore_ascii_case(id));
    if let Some((_, lines)) = pick(lang).or_else(|| pick("en")).or_else(|| parts.first()) {
        common.extend(lines);
    }
    plain_notes(&common.join("\n"))
}

/// Простой текст без разметки: картинки и ссылки из описания не открываются.
fn plain_notes(text: &str) -> String {
    let mut clean = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("<!--") {
        clean.push_str(&rest[..i]);
        rest = rest[i..].find("-->").map(|j| &rest[i + j + 3..]).unwrap_or("");
    }
    clean.push_str(rest);
    let mut out: Vec<String> = Vec::new();
    for line in clean.lines() {
        let t = line.trim_end();
        let s = t.trim_start();
        if s.starts_with("```") || (s.len() >= 3 && s.chars().all(|c| c == '-' || c == '*')) {
            continue;
        }
        let indent = &t[..t.len() - s.len()];
        let mut l = if s.starts_with('#') {
            s.trim_start_matches('#').trim().to_string()
        } else if let Some(item) = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")).or_else(|| s.strip_prefix("+ ")) {
            format!("{indent}• {item}")
        } else {
            t.to_string()
        };
        l = strip_links(&l).replace("**", "").replace("__", "").replace('`', "");
        if l.is_empty() && out.last().is_none_or(|p| p.is_empty()) {
            continue;
        }
        out.push(l);
    }
    out.join("\n").trim().to_string()
}

fn strip_links(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(i) = rest.find('[') {
        let after = &rest[i + 1..];
        let parsed = after.find("](").and_then(|m| after[m + 2..].find(')').map(|e| (m, m + 2 + e)));
        let Some((mid, end)) = parsed else { break };
        let image = rest[..i].ends_with('!');
        out.push_str(&rest[..if image { i - 1 } else { i }]);
        if !image {
            out.push_str(&after[..mid]);
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

// ---------- Сеть ----------

fn agent(src: &Source) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .timeout_write(Duration::from_secs(15))
        .https_only(src.api.starts_with("https://"))
        .user_agent(concat!("ELFIN/", env!("CARGO_PKG_VERSION")))
        .build()
}

fn get(src: &Source, url: &str, accept: &str) -> Result<ureq::Response, Failure> {
    agent(src).get(url).set("Accept", accept).call().map_err(|e| match e {
        ureq::Error::Status(429, _) => Failure::Limited,
        ureq::Error::Status(403, r) if r.header("x-ratelimit-remaining") == Some("0") => Failure::Limited,
        ureq::Error::Status(c, _) => Failure::Http(c),
        ureq::Error::Transport(t) => Failure::Network(t.message().map(str::to_string).unwrap_or_else(|| t.kind().to_string())),
    })
}

fn read_small(r: ureq::Response, limit: u64) -> Result<String, Failure> {
    let mut buf = Vec::new();
    r.into_reader().take(limit).read_to_end(&mut buf).map_err(|e| Failure::Network(e.to_string()))?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

pub fn check(src: &Source, repo: &str, current: &str) -> Result<Checked, Failure> {
    let repo = parse_repo(repo).ok_or(Failure::Repo)?;
    match get(src, &format!("{}/repos/{repo}/releases/latest", src.api), "application/vnd.github+json") {
        Err(Failure::Http(404)) => Ok(Checked::NoRelease),
        Err(e) => Err(e),
        Ok(r) => {
            let v: Value = serde_json::from_str(&read_small(r, 2 << 20)?).map_err(|_| Failure::Response)?;
            parse_release(&repo, &v, current)
        }
    }
}

fn expected_hash(src: &Source, rel: &Release, asset: &Asset) -> Result<String, Failure> {
    let mut listed = None;
    if let Some(s) = &rel.sums {
        if !src.allowed(&rel.repo, &s.url) {
            return Err(Failure::Url);
        }
        let text = read_small(get(src, &s.url, "application/octet-stream")?, 64 << 10)?;
        listed = find_sum(&text, &asset.name, s.name.to_lowercase().ends_with(".sha256"));
    }
    match (asset.sha256.clone(), listed) {
        (Some(a), Some(b)) if a != b => Err(Failure::Hash),
        (Some(h), _) | (None, Some(h)) => Ok(h),
        (None, None) => Err(Failure::NoHash),
    }
}

// ---------- Windows ----------

mod sys {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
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

fn free_space(dir: &Path) -> Option<u64> {
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    let ok = unsafe { sys::GetDiskFreeSpaceExW(wide(&dir.to_string_lossy()).as_ptr(), &mut avail, &mut total, &mut free) };
    (ok != 0).then_some(avail)
}

pub fn sha256(path: &Path) -> std::io::Result<String> {
    use std::ptr::null_mut;
    let mut file = fs::File::open(path)?;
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

// ---------- Загрузка и установка ----------

/// Обновлять можно только установку из пакета, рабочую копию исходников — нельзя.
pub fn installable(root: &Path) -> bool {
    root.join("SHA256SUMS.txt").is_file() && !root.join("gui").join("Cargo.toml").exists() && !root.join(".git").exists()
}

fn work_dir(root: &Path) -> PathBuf {
    root.join("downloads").join("update")
}

fn helper(root: &Path, mode: &str, version: &str) -> Result<Command, Failure> {
    let dir = work_dir(root);
    let script = dir.join("Apply-Update.ps1");
    fs::write(&script, format!("\u{feff}{}", HELPER.trim_start_matches('\u{feff}'))).map_err(io)?;
    let mut cmd = Command::new("powershell.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .arg(mode)
        .arg("-Root")
        .arg(root)
        .arg("-Version")
        .arg(version)
        .current_dir(&dir)
        .env("JARVIS_ROOT", root)
        .env_remove("JARVIS_SETUP_EVENTS")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(cmd)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Download { done: u64, total: u64 },
    Verify,
}

/// Скачивает и проверяет пакет. `progress` возвращает `false`, чтобы прервать загрузку.
fn download(src: &Source, root: &Path, rel: &Release, progress: &mut dyn FnMut(Step) -> bool) -> Result<PathBuf, Failure> {
    let asset = rel.asset.as_ref().ok_or(Failure::NoAsset)?;
    if !src.allowed(&rel.repo, &asset.url) {
        return Err(Failure::Url);
    }
    if asset.size == 0 || asset.size > MAX_SIZE {
        return Err(Failure::Size);
    }
    let dir = work_dir(root);
    fs::create_dir_all(&dir).map_err(io)?;
    if free_space(&dir).is_some_and(|f| f < asset.size * 6) {
        return Err(Failure::Space);
    }
    let want = expected_hash(src, rel, asset)?;
    let part = dir.join("package.part");
    let mut body = get(src, &asset.url, "application/octet-stream")?.into_reader();
    let mut file = fs::File::create(&part).map_err(io)?;
    let mut buf = vec![0u8; 64 << 10];
    let mut done = 0u64;
    loop {
        if !progress(Step::Download { done, total: asset.size }) {
            return Err(Failure::Cancelled);
        }
        let n = body.read(&mut buf).map_err(|e| Failure::Network(e.to_string()))?;
        if n == 0 {
            break;
        }
        done += n as u64;
        if done > asset.size {
            return Err(Failure::Size);
        }
        file.write_all(&buf[..n]).map_err(io)?;
    }
    drop(file);
    if done != asset.size {
        return Err(Failure::Size);
    }
    if !progress(Step::Verify) {
        return Err(Failure::Cancelled);
    }
    if sha256(&part).map_err(io)? != want {
        return Err(Failure::Hash);
    }
    let exe = dir.join("package.exe");
    fs::rename(&part, &exe).map_err(io)?;
    Ok(exe)
}

/// Готовит проверенный пакет к установке. Содержимое установочного EXE читается без его запуска;
/// файлы программы на этом шаге не меняются.
pub fn prepare(src: &Source, root: &Path, rel: &Release, progress: &mut dyn FnMut(Step) -> bool) -> Result<(), Failure> {
    if !installable(root) {
        return Err(Failure::Source);
    }
    discard(root);
    let result = (|| {
        let exe = download(src, root, rel, progress)?;
        let status = helper(root, "-Prepare", &rel.version)?.arg("-Package").arg(&exe).status().map_err(io)?;
        if !status.success() {
            return Err(read_json(&work_dir(root).join("error.json")).map(|v| Failure::from_helper(&v)).unwrap_or(Failure::Package("exe".into())));
        }
        let _ = fs::remove_file(&exe);
        Ok(())
    })();
    if result.is_err() {
        discard(root);
    }
    result
}

/// Убирает скачанный, но не установленный пакет.
pub fn discard(root: &Path) {
    let dir = work_dir(root);
    // Резервная копия после неудачного отката остаётся.
    if dir.join("backup").exists() {
        for f in ["ready.json", "error.json", "package.part", "package.exe"] {
            let _ = fs::remove_file(dir.join(f));
        }
        let _ = fs::remove_dir_all(dir.join("stage"));
    } else {
        let _ = fs::remove_dir_all(&dir);
    }
}

pub fn prepared(root: &Path, current: &str) -> Option<String> {
    let v = read_json(&work_dir(root).join("ready.json"))?;
    let version = v["version"].as_str()?.to_string();
    (newer(&version, current) && work_dir(root).join("stage").is_dir()).then_some(version)
}

/// Запускает замену файлов. Она начнётся, когда этот процесс завершится, и снова откроет окно.
pub fn apply_after_exit(root: &Path, version: &str) -> Result<(), Failure> {
    if !installable(root) {
        return Err(Failure::Source);
    }
    helper(root, "-Apply", version)?.arg("-WaitPid").arg(std::process::id().to_string()).spawn().map_err(io)?;
    Ok(())
}

/// Итог прошлого обновления, читается один раз.
pub fn take_result(root: &Path) -> Option<(String, Result<(), Failure>)> {
    let path = root.join("config").join("update-result.json");
    let v = read_json(&path);
    let _ = fs::remove_file(&path);
    let v = v?;
    let version = v["version"].as_str().unwrap_or("").to_string();
    Some((version, if v["ok"].as_bool() == Some(true) { Ok(()) } else { Err(Failure::from_helper(&v)) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("elfin-upd-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// Локальный сервер, записывающий запрошенные пути.
    fn serve(routes: impl FnOnce(&str) -> Vec<(String, u16, Vec<u8>)>) -> (Source, String, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let routes = routes(&base);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let path = String::from_utf8_lossy(&buf[..n]).split(' ').nth(1).unwrap_or("").to_string();
                log.lock().unwrap().push(path.clone());
                let (code, body) = routes.iter().find(|r| r.0 == path).map(|r| (r.1, r.2.clone())).unwrap_or((404, b"{}".to_vec()));
                let _ = write!(s, "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(&body);
            }
        });
        (Source::local(&base), base, seen)
    }

    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn release(base: &str, digest: Option<&str>, sums: bool) -> Value {
        let url = |n: &str| format!("{base}/o/r/releases/download/v0.2.0/{n}");
        let mut assets = vec![serde_json::json!({"name": "Elfin-Setup-0.2.0.exe", "size": 3, "state": "uploaded",
            "browser_download_url": url("Elfin-Setup-0.2.0.exe"), "digest": digest.map(|d| format!("sha256:{d}"))})];
        if sums {
            assets.push(serde_json::json!({"name": "Elfin-Setup-0.2.0.exe.sha256", "size": 90, "browser_download_url": url("Elfin-Setup-0.2.0.exe.sha256")}));
        }
        serde_json::json!({"tag_name": "v0.2.0", "body": "## New\n- **Fast**", "assets": assets})
    }

    fn avail(v: &Value) -> Release {
        match parse_release("o/r", v, "0.1.0").unwrap() {
            Checked::Available(r) => *r,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn versions_compare() {
        assert!(newer("v0.2.0", "0.1.0") && newer("0.10.0", "0.9.9") && newer("1.0", "0.9.0"));
        assert!(newer("1.0.0", "1.0.0-rc.1") && newer("1.0.0-rc.10", "1.0.0-rc.2"));
        assert!(!newer("0.1.0", "0.1.0") && !newer("0.0.9", "0.1.0") && !newer("latest", "0.1.0") && !newer("1.0.0-../x", "0.1.0"));
    }

    #[test]
    fn repo_and_config() {
        assert_eq!(parse_repo("https://github.com/ElfinRing/elfin-assistant/").as_deref(), Some(DEFAULT_REPO));
        assert_eq!(parse_repo(" a/b.c.git ").as_deref(), Some("a/b.c"));
        for bad in ["", "a", "a/b/c", "a/..", "https://evil.com/a/b", "a/b?x=1", "владелец/имя"] {
            assert_eq!(parse_repo(bad), None, "{bad}");
        }
        let root = temp("cfg");
        assert_eq!(Config::load(&root), Config::default());
        let c = Config { repo: "x/y".into(), check_on_start: false, skipped: "0.2.0".into() };
        c.save(&root).unwrap();
        assert_eq!(Config::load(&root), c);
        fs::write(config_path(&root), r#"{"repo":"q/w"}"#).unwrap();
        assert!(Config::load(&root).check_on_start);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn release_parsing() {
        let v = release("https://github.com", Some(ABC), true);
        let r = avail(&v);
        assert_eq!(r.version, "0.2.0");
        let asset = r.asset.unwrap();
        assert_eq!((asset.name.as_str(), asset.sha256.as_deref()), ("Elfin-Setup-0.2.0.exe", Some(ABC)));
        let old: Value = serde_json::from_str(&v.to_string().replace(".exe", ".zip")).unwrap();
        assert!(avail(&old).asset.is_none());
        assert!(r.sums.is_some());
        assert_eq!(parse_release("o/r", &v, "0.2.0"), Ok(Checked::UpToDate));
        assert_eq!(parse_release("o/r", &serde_json::json!({"tag_name": "v9.0.0", "prerelease": true}), "0.1.0"), Ok(Checked::NoRelease));
        assert!(avail(&serde_json::json!({"tag_name": "1.0.0", "body": null})).asset.is_none());
    }

    #[test]
    fn sums_and_urls() {
        assert_eq!(find_sum(&format!("{ABC}  a.exe\n"), "a.exe", false).as_deref(), Some(ABC));
        assert_eq!(find_sum(&format!("{ABC} *a.exe"), "a.exe", false).as_deref(), Some(ABC));
        assert_eq!(find_sum(ABC, "a.exe", true).as_deref(), Some(ABC));
        assert_eq!(find_sum(ABC, "a.exe", false), None);
        assert_eq!(find_sum(&format!("{ABC}  b.exe"), "a.exe", true), None);
        let s = Source { api: API.into(), files: "https://github.com".into() };
        assert!(s.allowed("o/r", "https://github.com/O/R/releases/download/v1/a.exe"));
        assert!(!s.allowed("o/r", "https://github.com/o/x/releases/download/v1/a.exe"));
        assert!(!s.allowed("o/r", "http://github.com/o/r/releases/download/v1/a.exe"));
        assert!(!s.allowed("o/r", "https://github.com/o/r/releases/download/../../../x"));
    }

    #[test]
    fn notes_by_language() {
        let body = "<!-- ru -->\r\n## Что нового\r\n- **Быстрее**\r\n<!-- en -->\r\n## News\r\n- Faster [here](https://x.y)\r\n![img](https://x/y.png)\r\n<!-- hidden -->";
        assert_eq!(notes_for(body, "ru"), "Что нового\n• Быстрее");
        assert_eq!(notes_for(body, "en"), "News\n• Faster here");
        assert_eq!(notes_for(body, "de"), "News\n• Faster here");
        assert_eq!(notes_for("<!-- a b -->\nplain", "ru"), "plain");
    }

    #[test]
    fn check_only_reads_release() {
        let (src, _, seen) = serve(|b| vec![
            ("/repos/o/r/releases/latest".into(), 200, release(b, Some(ABC), false).to_string().into_bytes()),
            ("/repos/o/busy/releases/latest".into(), 429, vec![]),
        ]);
        assert_eq!(check(&src, "o/none", "0.1.0"), Ok(Checked::NoRelease));
        assert_eq!(check(&src, "o/busy", "0.1.0"), Err(Failure::Limited));
        assert!(matches!(check(&src, "o/r", "0.1.0"), Ok(Checked::Available(_))));
        assert!(seen.lock().unwrap().iter().all(|p| p.ends_with("/releases/latest")));
    }

    #[test]
    fn download_verifies_hash() {
        let root = temp("dl");
        let (src, base, _) = serve(|_| vec![
            ("/o/r/releases/download/v0.2.0/Elfin-Setup-0.2.0.exe".into(), 200, b"abc".to_vec()),
            ("/o/r/releases/download/v0.2.0/Elfin-Setup-0.2.0.exe.sha256".into(), 200, format!("{ABC}  Elfin-Setup-0.2.0.exe\n").into_bytes()),
        ]);
        let mut go = |_: Step| true;
        let bad = "0".repeat(64);
        let exe = download(&src, &root, &avail(&release(&base, Some(ABC), false)), &mut go).unwrap();
        assert_eq!(fs::read(exe).unwrap(), b"abc");
        assert!(download(&src, &root, &avail(&release(&base, None, true)), &mut go).is_ok());
        assert_eq!(download(&src, &root, &avail(&release(&base, None, false)), &mut go), Err(Failure::NoHash));
        assert_eq!(download(&src, &root, &avail(&release(&base, Some(&bad), false)), &mut go), Err(Failure::Hash));
        assert_eq!(download(&src, &root, &avail(&release(&base, Some(&bad), true)), &mut go), Err(Failure::Hash));
        assert_eq!(download(&src, &root, &avail(&release("https://evil.example", Some(ABC), false)), &mut go), Err(Failure::Url));
        assert_eq!(download(&src, &root, &avail(&release(&base, Some(ABC), false)), &mut |_| false), Err(Failure::Cancelled));
        let _ = fs::remove_dir_all(root);
    }

    /// Установочный EXE в формате scripts\\package\\build_package.py.
    fn package(dir: &Path, version: &str) -> Vec<u8> {
        use std::ffi::c_void;
        #[link(name = "cabinet")]
        extern "system" {
            fn CreateCompressor(alg: u32, routines: *mut c_void, h: *mut *mut c_void) -> i32;
            fn Compress(h: *mut c_void, data: *const u8, len: usize, buf: *mut u8, size: usize, done: *mut usize) -> i32;
            fn CloseCompressor(h: *mut c_void) -> i32;
        }
        let hash = |d: &[u8]| {
            let f = dir.join("hash.tmp");
            fs::write(&f, d).unwrap();
            let h = sha256(&f).unwrap();
            fs::remove_file(f).unwrap();
            h
        };
        let init = format!("__version__ = \"{version}\"\n");
        let mut files: Vec<(&str, Vec<u8>)> = vec![("gui/dist/elfin.exe", b"client".to_vec()), ("manifest.json", b"{}".to_vec()),
            ("src/jarvis_local/__init__.py", init.into_bytes()), ("scripts/common.ps1", b"#".to_vec())];
        let sums: String = files.iter().map(|(n, d)| format!("{}  {n}\n", hash(d))).collect();
        files.push(("SHA256SUMS.txt", sums.into_bytes()));
        let (mut raw, mut list) = (Vec::new(), Vec::new());
        for (n, d) in &files {
            list.push(serde_json::json!([n, 0, raw.len(), d.len()]));
            raw.extend_from_slice(d);
        }
        let mut body = vec![0u8; 1 << 16];
        unsafe {
            let (mut h, mut done) = (std::ptr::null_mut(), 0usize);
            assert!(CreateCompressor(5, std::ptr::null_mut(), &mut h) != 0);
            assert!(Compress(h, raw.as_ptr(), raw.len(), body.as_mut_ptr(), body.len(), &mut done) != 0);
            CloseCompressor(h);
            body.truncate(done);
        }
        let index = serde_json::json!({"version": version, "blocks": [[0, body.len(), raw.len()]], "files": list}).to_string();
        body.extend_from_slice(index.as_bytes());
        let mut out = b"MZ stub".to_vec();
        out.extend_from_slice(&body);
        out.extend_from_slice(&7u64.to_le_bytes());
        out.extend_from_slice(&(index.len() as u64).to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&5u32.to_le_bytes());
        let h = hash(&body);
        out.extend((0..32).map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).unwrap()));
        out.extend_from_slice(b"ELFINSFX");
        out
    }

    #[test]
    fn prepare_unpacks_verified_exe() {
        let root = temp("exe");
        fs::write(root.join("SHA256SUMS.txt"), "").unwrap();
        let exe = package(&root, "0.2.0");
        fs::write(root.join("x"), &exe).unwrap();
        let digest = sha256(&root.join("x")).unwrap();
        let size = exe.len();
        let (src, base, seen) = serve(|_| vec![
            ("/o/r/releases/download/v0.2.0/Elfin-Setup-0.2.0.exe".into(), 200, exe),
            ("/o/r/releases/download/v0.2.0/Elfin-Setup-0.2.0.exe.sha256".into(), 200, format!("{digest}  Elfin-Setup-0.2.0.exe\n").into_bytes()),
        ]);
        let mut rel = avail(&release(&base, None, true));
        rel.asset.as_mut().unwrap().size = size as u64;
        prepare(&src, &root, &rel, &mut |_| true).unwrap();
        assert_eq!(seen.lock().unwrap().len(), 2);
        assert_eq!(prepared(&root, "0.1.0").as_deref(), Some("0.2.0"));
        assert_eq!(fs::read(work_dir(&root).join("stage/gui/dist/elfin.exe")).unwrap(), b"client");
        assert!(!work_dir(&root).join("package.exe").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn prepare_rejects_and_cleans() {
        let root = temp("prep");
        let (src, base, _) = serve(|_| vec![("/o/r/releases/download/v0.2.0/Elfin-Setup-0.2.0.exe".into(), 200, b"abc".to_vec())]);
        let rel = avail(&release(&base, Some(ABC), false));
        assert_eq!(prepare(&src, &root, &rel, &mut |_| true), Err(Failure::Source));
        fs::write(root.join("SHA256SUMS.txt"), "").unwrap();
        assert_eq!(prepare(&src, &root, &rel, &mut |_| true), Err(Failure::Package("exe".into())));
        assert!(!work_dir(&root).exists() && prepared(&root, "0.1.0").is_none());
        fs::create_dir_all(root.join("config")).unwrap();
        fs::write(root.join("config").join("update-result.json"), r#"{"ok":false,"version":"0.2.0","code":"busy","detail":""}"#).unwrap();
        assert_eq!(take_result(&root), Some(("0.2.0".into(), Err(Failure::Busy))));
        assert_eq!(take_result(&root), None);
        let _ = fs::remove_dir_all(root);
    }
}
