//! Загрузка языковой модели из каталога после установки. Скачивает и проверяет файлы Setup.ps1.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Part {
    pub path: String,
    pub size: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Offer {
    pub id: String,
    pub title: String,
    pub recommended: bool,
    pub fits: bool,
    pub files: Vec<Part>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Catalog {
    models: Vec<Offer>,
}

fn len(path: &str) -> Option<u64> {
    fs::metadata(path).ok().map(|m| m.len())
}

impl Offer {
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// Сколько байт уже на диске, включая незавершённую загрузку.
    pub fn have(&self) -> u64 {
        self.files
            .iter()
            .map(|f| if len(&f.path) == Some(f.size) { f.size } else { len(&format!("{}.partial", f.path)).unwrap_or(0).min(f.size) })
            .sum()
    }
}

fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

fn setup(root: &Path) -> Command {
    let mut cmd = Command::new("powershell.exe");
    hidden(&mut cmd)
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(root.join("scripts").join("Setup.ps1"))
        .current_dir(root)
        .env("JARVIS_ROOT", root)
        .env_remove("JARVIS_SETUP_EVENTS")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

pub fn available(root: &Path) -> bool {
    root.join("scripts").join("Setup.ps1").is_file() && root.join("manifest.json").is_file()
}

fn runtime(root: &Path, name: &str) -> PathBuf {
    let dir = root.join("runtime");
    let _ = fs::create_dir_all(&dir);
    dir.join(name)
}

pub fn catalog(root: &Path) -> Result<Vec<Offer>, String> {
    let out = runtime(root, "model-catalog.json");
    let _ = fs::remove_file(&out);
    let status = setup(root).arg("-ModelCatalog").arg(&out).status().map_err(|e| e.to_string())?;
    let text = fs::read_to_string(&out).unwrap_or_default();
    let _ = fs::remove_file(&out);
    let list = serde_json::from_str::<Catalog>(text.trim_start_matches('\u{feff}')).map(|c| c.models).unwrap_or_default();
    if !status.success() || list.is_empty() {
        return Err("Не удалось получить список моделей.".into());
    }
    Ok(list)
}

#[derive(Default, Debug, PartialEq)]
struct Events {
    verifying: bool,
    error: String,
}

fn read_events(text: &str) -> Events {
    let mut out = Events::default();
    for e in text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
        match e["t"].as_str().unwrap_or("") {
            "file" => out.verifying = e["state"] == "verify",
            "error" => out.error = e["text"].as_str().unwrap_or("").to_string(),
            _ => {}
        }
    }
    out
}

pub struct Download {
    child: Child,
    events: PathBuf,
    log: PathBuf,
    pub offer: Offer,
    pub have: u64,
    pub verifying: bool,
}

impl Download {
    pub fn start(root: &Path, offer: &Offer, lang: &str) -> Result<Download, String> {
        let events = runtime(root, "model-download.jsonl");
        let _ = fs::remove_file(&events);
        let dir = root.join("logs");
        let _ = fs::create_dir_all(&dir);
        let log = dir.join("model-download.log");
        let out = File::create(&log).map_err(|e| e.to_string())?;
        let err = out.try_clone().map_err(|e| e.to_string())?;
        let child = setup(root)
            .args(["-ModelOnly", "-Model", &offer.id, "-Language", lang])
            .env("JARVIS_SETUP_EVENTS", &events)
            .stdout(out)
            .stderr(err)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(Download { child, events, log, offer: offer.clone(), have: offer.have(), verifying: false })
    }

    /// Обновляет ход загрузки и возвращает итог, когда она закончилась.
    pub fn poll(&mut self) -> Option<Result<(), String>> {
        let done = self.child.try_wait();
        let seen = read_events(&String::from_utf8_lossy(&fs::read(&self.events).unwrap_or_default()));
        self.have = self.offer.have();
        self.verifying = seen.verifying;
        let ok = match done {
            Ok(None) => return None,
            Ok(Some(status)) => status.success(),
            Err(_) => false,
        };
        if ok {
            return Some(Ok(()));
        }
        let mut why = seen.error;
        if why.is_empty() {
            let raw = String::from_utf8_lossy(&fs::read(&self.log).unwrap_or_default()).trim().to_string();
            why = raw.chars().skip(raw.chars().count().saturating_sub(600)).collect();
        }
        if why.is_empty() {
            why = "Загрузка прервалась. Повторный запуск продолжит её.".into();
        }
        Some(Err(why))
    }

    /// Останавливает загрузку; скачанная часть остаётся на диске.
    pub fn cancel(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let mut kill = Command::new("taskkill.exe");
            let _ = hidden(&mut kill).args(["/T", "/F", "/PID", &self.child.id().to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status();
            let _ = self.child.wait();
        }
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        self.cancel();
        let _ = fs::remove_file(&self.events);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_counts_partial_files() {
        let dir = std::env::temp_dir().join(format!("elfin-download-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let part = |name: &str, size| Part { path: dir.join(name).display().to_string(), size };
        let offer = Offer { files: vec![part("a.gguf", 10), part("b.gguf", 20)], ..Default::default() };
        assert_eq!((offer.size(), offer.have()), (30, 0));
        fs::write(dir.join("a.gguf"), [0; 10]).unwrap();
        fs::write(dir.join("b.gguf.partial"), [0; 5]).unwrap();
        assert_eq!(offer.have(), 15);
        let _ = fs::remove_dir_all(dir);

        let e = read_events("{\"t\":\"file\",\"state\":\"download\"}\n{\"t\":\"file\",\"state\":\"verify\"}\n{\"t\":");
        assert!(e.verifying);
        let e = read_events("{\"t\":\"file\",\"state\":\"failed\"}\n{\"t\":\"error\",\"text\":\"x\"}\n");
        assert_eq!(e, Events { verifying: false, error: "x".into() });
    }
}
