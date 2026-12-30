//! Запуск в один щелчок: единственный экземпляр окна, старт и остановка серверов.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;

const PROFILES: [&str; 4] = ["voice", "code", "vision", "fit"];

fn read_json(path: &Path) -> Option<serde_json::Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

fn profile_of(value: Option<serde_json::Value>) -> Option<String> {
    let name = value?["profile"].as_str()?.to_string();
    PROFILES.contains(&name.as_str()).then_some(name)
}

/// Профиль, явно выбранный пользователем.
pub fn chosen_profile(root: &Path) -> Option<String> {
    profile_of(read_json(&root.join("config").join("selected-profile.json")))
}

/// Профиль следующего запуска: выбранный, затем последний запущенный.
pub fn saved_profile(root: &Path) -> String {
    chosen_profile(root)
        .or_else(|| profile_of(crate::paths::launch_plan(root)))
        .unwrap_or_else(|| "voice".into())
}

pub fn save_profile(root: &Path, profile: &str) -> Result<(), String> {
    if !PROFILES.contains(&profile) {
        return Err("неизвестный профиль".into());
    }
    let dir = root.join("config");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(dir.join("selected-profile.json"), serde_json::json!({ "profile": profile }).to_string()).map_err(|e| e.to_string())
}

// ---------- Единственный экземпляр ----------

static SHOW: AtomicBool = AtomicBool::new(false);

fn instance_key(root: &Path) -> String {
    let full = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in full.to_string_lossy().to_lowercase().bytes() {
        hash = (hash ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
    format!("Local\\ElfinClient-{hash:016x}")
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    pub type Handle = *mut c_void;
    #[link(name = "kernel32")]
    extern "system" {
        pub fn CreateMutexW(attrs: *const c_void, owner: i32, name: *const u16) -> Handle;
        pub fn CreateEventW(attrs: *const c_void, manual: i32, initial: i32, name: *const u16) -> Handle;
        pub fn SetEvent(h: Handle) -> i32;
        pub fn WaitForSingleObject(h: Handle, ms: u32) -> u32;
        pub fn GetLastError() -> u32;
    }
    #[link(name = "user32")]
    extern "system" {
        pub fn AllowSetForegroundWindow(pid: u32) -> i32;
    }
    pub fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
}

static EVENT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `false`, если окно этой установки уже открыто: ему отправлен сигнал показаться.
pub fn claim_instance(root: &Path) -> bool {
    #[cfg(windows)]
    unsafe {
        let key = instance_key(root);
        let event = win::CreateEventW(std::ptr::null(), 0, 0, win::wide(&format!("{key}-show")).as_ptr());
        let mutex = win::CreateMutexW(std::ptr::null(), 0, win::wide(&key).as_ptr());
        if !mutex.is_null() && win::GetLastError() == 183 {
            win::AllowSetForegroundWindow(u32::MAX);
            if !event.is_null() {
                win::SetEvent(event);
            }
            return false;
        }
        // Дескрипторы живут до конца процесса.
        EVENT.store(event as usize, Ordering::Relaxed);
    }
    true
}

pub fn watch_instance(wake: impl Fn() + Send + 'static) {
    #[cfg(windows)]
    {
        let event = EVENT.load(Ordering::Relaxed);
        if event == 0 {
            return;
        }
        std::thread::spawn(move || loop {
            if unsafe { win::WaitForSingleObject(event as win::Handle, u32::MAX) } != 0 {
                return;
            }
            SHOW.store(true, Ordering::Relaxed);
            wake();
        });
    }
}

pub fn take_show_request() -> bool {
    SHOW.swap(false, Ordering::Relaxed)
}

// ---------- Серверы ----------

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Phase {
    #[default]
    Idle,
    Checking,
    Starting,
    Ready,
    Failed(String),
    /// Компоненты ещё не установлены.
    NotInstalled,
    Stopping,
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub phase: Phase,
    pub stage: String,
    pub text: String,
}

#[derive(Clone, Default)]
pub struct Launcher {
    state: Arc<Mutex<Progress>>,
    child: Arc<AtomicU32>,
}

pub const STEPS: [(&str, &str); 5] = [
    ("prepare", "Проверка компьютера"),
    ("model", "Загрузка модели"),
    ("warmup", "Прогрев модели"),
    ("agent", "Запуск Elfin Agent"),
    ("bridge", "Запуск Elfin Core"),
];

pub fn step_index(stage: &str) -> usize {
    match stage {
        "servers" => 4,
        "ready" => STEPS.len(),
        _ => STEPS.iter().position(|(id, _)| *id == stage).unwrap_or(0),
    }
}

fn hidden(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
}

fn script(root: &Path, name: &str) -> PathBuf {
    root.join("scripts").join(name)
}

fn powershell(root: &Path, name: &str, log: &str) -> Result<Command, String> {
    let dir = root.join("logs");
    let _ = fs::create_dir_all(&dir);
    // Вывод идёт в файл: серверы наследуют дескрипторы и держали бы канал открытым.
    let out = File::create(dir.join(log)).map_err(|e| e.to_string())?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = Command::new("powershell.exe");
    hidden(&mut cmd);
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(script(root, name))
        .current_dir(root)
        .env("JARVIS_ROOT", root)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err));
    Ok(cmd)
}

fn up(port: u16) -> bool {
    ureq::get(&format!("http://127.0.0.1:{port}/health"))
        .timeout(Duration::from_secs(3))
        .call()
        .map(|r| r.status() == 200)
        .unwrap_or(false)
}

pub fn installed(root: &Path) -> bool {
    (root.join("vendor").join("llama.cpp").join("llama-server.exe").is_file()
        // Прерванная замена компонентов после обновления продолжится при запуске.
        || root.join("config").join("update-components.json").is_file())
        && root.join(".venv-voice").join("Scripts").join("python.exe").is_file()
}

pub fn installer(root: &Path) -> Option<PathBuf> {
    ["elfin-setup.exe", "Install Elfin.cmd", "Установить Элфин.cmd"].iter().map(|name| root.join(name)).find(|path| path.is_file())
}

pub fn run_installer(root: &Path) -> Result<(), String> {
    let path = installer(root).ok_or("установщик не найден")?;
    let mut cmd = Command::new(&path);
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
        // Доустанавливаем в эту же папку.
        cmd.arg("--target").arg(root);
    } else {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0000_0010); // CREATE_NEW_CONSOLE
        }
    }
    cmd.current_dir(root).env("JARVIS_ROOT", root).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

impl Launcher {
    pub fn progress(&self) -> Progress {
        self.state.lock().clone()
    }

    pub fn set(&self, phase: Phase) {
        self.state.lock().phase = phase;
    }

    pub fn busy(&self) -> bool {
        matches!(self.state.lock().phase, Phase::Checking | Phase::Starting | Phase::Stopping)
    }

    pub fn start(&self, root: &Path) {
        if self.busy() {
            return;
        }
        if !script(root, "Launch.ps1").is_file() {
            return;
        }
        *self.state.lock() = Progress { phase: Phase::Checking, stage: "prepare".into(), text: String::new() };
        let me = self.clone();
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            let ports = crate::paths::ports();
            if up(ports.bridge) && up(ports.llama) && up(ports.agent) {
                me.set(Phase::Ready);
                return;
            }
            if !installed(&root) {
                me.set(Phase::NotInstalled);
                return;
            }
            me.set(Phase::Starting);
            let result = me.run(&root);
            me.child.store(0, Ordering::Relaxed);
            if me.progress().phase == Phase::Stopping {
                return;
            }
            me.set(match result {
                Ok(()) => Phase::Ready,
                Err(err) => Phase::Failed(err),
            });
        });
    }

    fn run(&self, root: &Path) -> Result<(), String> {
        let status = root.join("runtime").join("launch-status.json");
        let _ = fs::remove_file(&status);
        let mut child = powershell(root, "Launch.ps1", "launch.log")?.spawn().map_err(|e| e.to_string())?;
        self.child.store(child.id(), Ordering::Relaxed);
        let read = || {
            read_json(&status).map(|v| (v["stage"].as_str().unwrap_or("").to_string(), v["text"].as_str().unwrap_or("").to_string()))
        };
        loop {
            let done = child.try_wait().map_err(|e| e.to_string())?;
            let now = read();
            if let Some((stage, text)) = &now {
                if stage != "error" {
                    let mut s = self.state.lock();
                    s.stage = stage.clone();
                    s.text = text.clone();
                }
            }
            if let Some(code) = done {
                if code.success() {
                    return Ok(());
                }
                return Err(match now {
                    Some((stage, text)) if stage == "error" && !text.is_empty() => text,
                    _ => "Запуск прервался. Подробности в logs\\launch.log.".into(),
                });
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    /// Останавливает серверы этой установки и закрывает процесс окна.
    pub fn stop_and_exit(&self, root: &Path) {
        if self.progress().phase == Phase::Stopping {
            return;
        }
        self.set(Phase::Stopping);
        let me = self.clone();
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            let pid = me.child.load(Ordering::Relaxed);
            if pid != 0 {
                let mut kill = Command::new("taskkill.exe");
                hidden(&mut kill);
                let _ = kill.args(["/T", "/F", "/PID", &pid.to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status();
            }
            if let Ok(mut cmd) = powershell(&root, "Stop.ps1", "stop.log") {
                if let Ok(mut child) = cmd.arg("-KeepGui").spawn() {
                    for _ in 0..300 {
                        if !matches!(child.try_wait(), Ok(None)) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
            }
            std::process::exit(0);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_is_remembered() {
        let root = std::env::temp_dir().join(format!("jarvis-launch-{}", std::process::id()));
        fs::create_dir_all(root.join("runtime")).unwrap();
        assert_eq!(saved_profile(&root), "voice");
        fs::write(root.join("runtime").join("launch-plan.json"), r#"{"profile":"code"}"#).unwrap();
        assert_eq!(saved_profile(&root), "code");
        save_profile(&root, "fit").unwrap();
        assert_eq!(saved_profile(&root), "fit");
        assert!(save_profile(&root, "other").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn second_instance_signals_first() {
        let root = std::env::temp_dir().join(format!("jarvis-one-{}", std::process::id()));
        assert!(claim_instance(&root));
        watch_instance(|| {});
        assert!(!claim_instance(&root));
        for _ in 0..50 {
            if take_show_request() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("сигнал не пришёл");
    }
}
