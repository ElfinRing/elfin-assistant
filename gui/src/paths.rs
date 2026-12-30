//! Корень проекта: каталог установки над exe, для сборок вне gui\dist — JARVIS_ROOT.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn is_root(dir: &Path) -> bool {
    dir.join("manifest.json").is_file() && dir.join("config").is_dir()
        || dir.join("scripts").join("common.ps1").is_file()
}

fn find_up(start: &Path) -> Option<PathBuf> {
    start.ancestors().find(|dir| is_root(dir)).map(Path::to_path_buf)
}

/// Установленный в gui\dist клиент работает только со своей установкой: ядро доверяет ему.
fn installed_root(exe_dir: &Path) -> Option<PathBuf> {
    let named = |p: &Path, n: &str| p.file_name().is_some_and(|f| f.eq_ignore_ascii_case(n));
    let gui = exe_dir.parent()?;
    let root = gui.parent()?;
    (named(exe_dir, "dist") && named(gui, "gui") && is_root(root)).then(|| root.to_path_buf())
}

fn resolve(env: Option<PathBuf>, exe_dir: Option<&Path>, cwd: Option<&Path>) -> PathBuf {
    if let Some(root) = exe_dir.and_then(installed_root) {
        return root;
    }
    if let Some(path) = env {
        if !path.as_os_str().is_empty() && path.is_dir() {
            return path;
        }
    }
    if let Some(found) = exe_dir.and_then(find_up).or_else(|| cwd.and_then(find_up)) {
        return found;
    }
    exe_dir.or(cwd).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."))
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

pub fn project_root() -> PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let env = std::env::var_os("JARVIS_ROOT").map(PathBuf::from);
        resolve(env, exe_dir().as_deref(), std::env::current_dir().ok().as_deref())
    })
    .clone()
}

/// Скрипт клиента из gui\scripts.
pub fn gui_script(name: &str) -> PathBuf {
    let script = project_root().join("gui").join("scripts").join(name);
    if script.exists() {
        return script;
    }
    if let Some(dir) = exe_dir() {
        for base in dir.ancestors().take(3) {
            let candidate = base.join("scripts").join(name);
            if candidate.exists() {
                return candidate;
            }
        }
    }
    script
}

/// План запуска модели, который записывает scripts\Start.ps1.
pub fn launch_plan(root: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(root.join("runtime").join("launch-plan.json")).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// Элфин запущен без языковой модели: серверы модели опрашивать незачем.
pub fn no_model(root: &Path) -> bool {
    launch_plan(root).is_some_and(|p| p["mode"] == "none")
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ports {
    pub llama: u16,
    pub agent: u16,
    pub bridge: u16,
}

fn read_ports(cfg: &serde_json::Value, env: impl Fn(&str) -> Option<String>) -> Ports {
    let pick = |key: &str, var: &str, default: u16| {
        env(var)
            .and_then(|v| v.trim().parse::<u64>().ok())
            .or_else(|| cfg[key].as_u64())
            .filter(|p| (1024..=65535).contains(p))
            .map_or(default, |p| p as u16)
    };
    Ports {
        llama: pick("llama", "JARVIS_LLAMA_PORT", 8080),
        agent: pick("openjarvis", "JARVIS_AGENT_PORT", 8000),
        bridge: pick("bridge", "JARVIS_BRIDGE_PORT", 8765),
    }
}

/// Порты сервисов. Меняются только для второй, изолированной установки.
pub fn ports() -> Ports {
    static PORTS: OnceLock<Ports> = OnceLock::new();
    *PORTS.get_or_init(|| {
        let cfg = std::fs::read_to_string(project_root().join("config").join("ports.json"))
            .ok()
            .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default();
        read_ports(&cfg, |name| std::env::var(name).ok())
    })
}

pub fn llama_url(path: &str) -> String {
    format!("http://127.0.0.1:{}{path}", ports().llama)
}

pub fn agent_url(path: &str) -> String {
    format!("http://127.0.0.1:{}{path}", ports().agent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_default_and_override() {
        let none = |_: &str| None;
        assert_eq!(read_ports(&serde_json::Value::Null, none), Ports { llama: 8080, agent: 8000, bridge: 8765 });
        let cfg = serde_json::json!({"llama": 18080, "openjarvis": 80});
        let p = read_ports(&cfg, |n| (n == "JARVIS_BRIDGE_PORT").then(|| "18765".to_string()));
        assert_eq!(p, Ports { llama: 18080, agent: 8000, bridge: 18765 });
    }

    #[test]
    fn root_comes_from_exe_location_or_env() {
        let base = std::env::temp_dir().join(format!("jarvis-paths-{}", std::process::id()));
        let root = base.join("Другая папка");
        let dist = root.join("gui").join("dist");
        let release = root.join("gui").join("target").join("release");
        std::fs::create_dir_all(&dist).unwrap();
        std::fs::create_dir_all(&release).unwrap();
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(root.join("manifest.json"), "{}").unwrap();

        assert_eq!(resolve(None, Some(&dist), None), root);
        assert_eq!(resolve(None, Some(&release), None), root);
        assert_eq!(resolve(Some(base.clone()), Some(&dist), None), root);
        assert_eq!(resolve(Some(base.clone()), Some(&release), None), base);
        assert_eq!(resolve(Some(base.join("missing")), Some(&dist), None), root);
        assert_eq!(resolve(None, Some(&base), Some(&dist)), root);
        let _ = std::fs::remove_dir_all(&base);
    }
}
