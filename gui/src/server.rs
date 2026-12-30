use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[derive(Clone, Debug, Default)]
pub struct ServerStatus {
    pub profile: String,
    pub vision: bool,
    pub ctx: u32,
    pub n_cpu_moe: Option<u32>,
    pub ngl: Option<u32>,
    pub threads: Option<u32>,
    pub pid: Option<u32>,
    pub detail: String,
    pub model_path: String,
    pub model_name: String,
    /// Умеет ли запущенная модель вызывать инструменты.
    pub tools: Option<bool>,
}

#[derive(Clone, Debug)]
pub struct ChatModel {
    pub rel: String,
    pub label: String,
    pub bytes: u64,
    /// Файл выбран вне папки models.
    pub external: bool,
}

pub fn profile_label(profile: &str) -> &'static str {
    match profile {
        "voice" => "Голос",
        "code" => "Код",
        "vision" => "Зрение",
        "fit" => "Автоподбор",
        "custom" => "Свой",
        _ => "Неизвестно",
    }
}

pub fn profile_spec(profile: &str) -> &'static str {
    let plan = crate::paths::launch_plan(&crate::paths::project_root());
    if let Some(mode) = plan.as_ref().and_then(|p| p["mode"].as_str()) {
        if mode == "cpu" && matches!(profile, "voice" | "code" | "vision" | "fit") {
            return if profile == "vision" {
                "Работа на процессоре · проектор экрана, если он есть"
            } else {
                "Работа на процессоре · зрение выключено"
            };
        }
        if mode == "auto" || mode == "none" {
            match profile {
                "voice" => return "Слои подобраны под видеопамять · зрение выключено",
                "code" => return "Больше слоёв на видеокарте · зрение выключено",
                "vision" => return "Слои подобраны под видеопамять · проектор экрана, если он есть",
                "fit" => return "Автоподбор слоёв · зрение выключено",
                _ => {}
            }
        }
    }
    match profile {
        "voice" => "Контекст 14336 · GPU слои 99 · зрение выключено",
        "code" => "Контекст 14336 · GPU слои 99 · больше экспертов на GPU · зрение выключено",
        "vision" => "Контекст 10240 · GPU слои 99 · проектор экрана",
        "fit" => "Контекст 16384 · автоподбор слоёв · зрение выключено",
        _ => "Параметры текущей командной строки llama-server",
    }
}

pub fn probe_status() -> ServerStatus {
    if crate::paths::no_model(&crate::paths::project_root()) {
        return ServerStatus { detail: "llama-server не найден".into(), ..Default::default() };
    }
    let (pid, cmdline) = llama_process().unwrap_or((0, String::new()));
    let props = props();
    let vision = cmdline.contains("--mmproj") || props_vision(&props);
    let n_cpu_moe = capture_u32(&cmdline, "--n-cpu-moe");
    let ngl = capture_u32(&cmdline, "-ngl");
    let threads = capture_u32(&cmdline, "-t");
    let ctx = capture_u32(&cmdline, "-c").unwrap_or(0);
    let plan = crate::paths::launch_plan(&crate::paths::project_root());
    // Путь с пробелами надёжнее брать из плана запуска.
    let model_path = plan
        .as_ref()
        .filter(|p| pid != 0 && p["pid"].as_u64() == Some(pid as u64))
        .and_then(|p| p["model"].as_str())
        .map(|rel| crate::paths::project_root().join(rel).to_string_lossy().into_owned())
        .unwrap_or_else(|| capture_flag(&cmdline, "-m").unwrap_or_default());
    let model_name = Path::new(&model_path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let planned = plan
        .as_ref()
        .filter(|p| pid != 0 && p["pid"].as_u64() == Some(pid as u64))
        .and_then(|p| p["profile"].as_str());
    let profile = if let Some(planned) = planned {
        planned
    } else if vision || n_cpu_moe == Some(36) {
        "vision"
    } else if matches!(n_cpu_moe, Some(24 | 10)) {
        // 10 и 14 выставляет Start.ps1 для Qwen4.
        "code"
    } else if matches!(n_cpu_moe, Some(32 | 14)) {
        "voice"
    } else if cmdline.contains("--fit on") || cmdline.contains("--fit=on") {
        "fit"
    } else if cmdline.is_empty() {
        ""
    } else {
        "custom"
    };
    let detail = if cmdline.is_empty() {
        if props_health() {
            "llama-server отвечает, командная строка недоступна".into()
        } else {
            "llama-server не найден".into()
        }
    } else {
        format!(
            "{} · контекст {}{}{}{}{}",
            profile_label(profile),
            if ctx == 0 { "—".into() } else { ctx.to_string() },
            ngl.map(|v| format!(" · GPU {v}")).unwrap_or_default(),
            n_cpu_moe
                .map(|v| format!(" · MoE CPU {v}"))
                .unwrap_or_default(),
            threads
                .map(|v| format!(" · потоки {v}"))
                .unwrap_or_default(),
            if vision {
                " · зрение включено"
            } else {
                " · зрение выключено"
            }
        )
    };
    let detail = if model_name.is_empty() {
        detail
    } else {
        format!("{model_name} · {detail}")
    };
    ServerStatus {
        profile: profile.into(),
        vision,
        ctx,
        n_cpu_moe,
        ngl,
        threads,
        pid: if pid == 0 { None } else { Some(pid) },
        detail,
        model_path,
        model_name,
        tools: crate::gguf::props_tools(&props),
    }
}

pub fn list_chat_models(root: &Path) -> Vec<ChatModel> {
    let mut out = Vec::new();
    collect_chat_models(&root.join("models"), root, &mut out);
    out.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
    let mut extra = external_models(root);
    let saved = saved_choice(root)["path"].as_str().unwrap_or("").replace('/', "\\");
    if Path::new(&saved).is_absolute() && !extra.iter().any(|e| e.eq_ignore_ascii_case(&saved)) {
        extra.push(saved);
    }
    for rel in extra {
        let path = PathBuf::from(&rel);
        if path.is_file() && !out.iter().any(|m| m.rel.eq_ignore_ascii_case(&rel)) {
            out.push(chat_model(&path, rel, true));
        }
    }
    out
}

fn chat_model(path: &Path, rel: String, external: bool) -> ChatModel {
    let name = path.file_name().map(|v| v.to_string_lossy().into_owned()).unwrap_or_default();
    let label = match crate::gguf::split_part(&name) {
        Some((base, _, _)) => base.to_string(),
        None => name.rsplit_once('.').map(|(stem, _)| stem.to_string()).unwrap_or_else(|| name.clone()),
    };
    ChatModel { rel, label, bytes: crate::gguf::total_bytes(path), external }
}

fn saved_choice(root: &Path) -> Value {
    crate::gguf::read_json(&root.join("config").join("selected-model.json"))
}

fn write_config(root: &Path, name: &str, value: &Value) -> Result<(), String> {
    let dir = root.join("config");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(dir.join(name), value.to_string()).map_err(|e| e.to_string())
}

fn external_models(root: &Path) -> Vec<String> {
    let v = crate::gguf::read_json(&root.join("config").join("local-models.json"));
    v["paths"].as_array().map(|a| a.iter().filter_map(|p| p.as_str()).map(|p| p.replace('/', "\\")).collect()).unwrap_or_default()
}

fn chat_name(path: &Path) -> bool {
    let name = path.file_name().map(|v| v.to_string_lossy().to_lowercase()).unwrap_or_default();
    name.ends_with(".gguf") && !name.contains("mmproj")
}

pub fn problem_text(problem: crate::gguf::Problem) -> &'static str {
    match problem {
        crate::gguf::Problem::Broken => "Не удалось прочитать файл: он повреждён или это не GGUF",
        crate::gguf::Problem::NotChat => "Не удалось добавить файл: это не языковая модель",
    }
}

/// Добавляет в список GGUF из любой папки, не копируя его. Возвращает ключ модели.
pub fn add_external_model(root: &Path, path: &Path) -> Result<String, String> {
    let path = crate::gguf::first_part(path);
    if !path.is_file() {
        return Err("выбранная модель не найдена".into());
    }
    if !chat_name(&path) {
        return Err("этот файл нельзя выбрать как языковую модель".into());
    }
    crate::gguf::read(&path, crate::gguf::in_catalog(root, &path)).map_err(problem_text)?;
    let full = path.to_string_lossy().replace('/', "\\");
    let full = full.strip_prefix("\\\\?\\").unwrap_or(&full).to_string();
    let base = format!("{}\\", root.to_string_lossy().replace('/', "\\").trim_end_matches('\\'));
    if full.to_lowercase().starts_with(&format!("{}models\\", base.to_lowercase())) {
        if let Some(rel) = full.get(base.len()..) {
            return Ok(rel.to_string());
        }
    }
    let mut list = external_models(root);
    if let Some(known) = list.iter().find(|e| e.eq_ignore_ascii_case(&full)) {
        return Ok(known.clone());
    }
    list.push(full.clone());
    write_config(root, "local-models.json", &serde_json::json!({ "paths": list }))?;
    Ok(full)
}

/// Убирает внешнюю модель из списка. Сам файл остаётся на диске.
pub fn forget_external_model(root: &Path, rel: &str) -> Result<(), String> {
    let list: Vec<String> = external_models(root).into_iter().filter(|e| !e.eq_ignore_ascii_case(rel)).collect();
    write_config(root, "local-models.json", &serde_json::json!({ "paths": list }))
}

/// Свой размер контекста для этой модели; 0 — по профилю.
pub fn saved_context(root: &Path, rel: &str) -> u32 {
    let v = saved_choice(root);
    if v["path"].as_str().unwrap_or("").replace('/', "\\").eq_ignore_ascii_case(rel) {
        v["ctx"].as_u64().unwrap_or(0) as u32
    } else {
        0
    }
}

pub fn save_context(root: &Path, rel: &str, ctx: u32) -> Result<(), String> {
    check_model(root, rel)?;
    let rel = rel.replace('/', "\\");
    let payload = if ctx > 0 { serde_json::json!({ "path": rel, "ctx": ctx }) } else { serde_json::json!({ "path": rel }) };
    write_config(root, "selected-model.json", &payload)
}

pub fn selected_model_rel(root: &Path) -> String {
    let cfg = root.join("config").join("selected-model.json");
    if let Ok(text) = fs::read_to_string(cfg) {
        let text = text.trim_start_matches('\u{feff}');
        if let Ok(value) = serde_json::from_str::<Value>(text) {
            if let Some(path) = value.get("path").and_then(|v| v.as_str()) {
                let rel = path.replace('/', "\\");
                if root.join(&rel).is_file() {
                    return rel;
                }
            }
        }
    }
    if let Some(rel) = crate::paths::launch_plan(root).and_then(|p| p["model"].as_str().map(str::to_string)) {
        if root.join(&rel).is_file() {
            return rel;
        }
    }
    list_chat_models(root)
        .into_iter()
        .next()
        .map(|item| item.rel)
        .unwrap_or_default()
}

fn check_model(root: &Path, rel: &str) -> Result<(), String> {
    let rel_norm = rel.replace('/', "\\");
    let outside = Path::new(&rel_norm).is_absolute();
    if !outside && (rel_norm.split('\\').any(|part| part == "..") || !rel_norm.to_lowercase().starts_with("models\\")) {
        return Err("модель должна лежать в каталоге models".into());
    }
    let path = root.join(&rel_norm);
    if !path.is_file() {
        return Err("выбранная модель не найдена".into());
    }
    if !chat_name(&path) {
        return Err("этот файл нельзя выбрать как языковую модель".into());
    }
    Ok(())
}

pub fn save_selected_model(root: &Path, rel: &str) -> Result<(), String> {
    save_context(root, rel, saved_context(root, &rel.replace('/', "\\")))
}

fn collect_chat_models(dir: &Path, root: &Path, out: &mut Vec<ChatModel>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_chat_models(&path, root, out);
            continue;
        }
        let name = path
            .file_name()
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !chat_name(&path) || crate::gguf::split_part(&name).is_some_and(|(_, part, _)| part != 1) {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .map(|v| v.to_string_lossy().replace('/', "\\"))
            .unwrap_or_else(|_| name.clone());
        out.push(chat_model(&path, rel, false));
    }
}

pub fn restart_model(root: &Path, profile: &str, model: &str) -> Result<String, String> {
    let model_arg = if model.is_empty() {
        String::new()
    } else if Path::new(model).is_absolute() {
        model.to_string()
    } else {
        root.join(model).to_string_lossy().into_owned()
    };
    run_restart_script(
        root,
        profile,
        &model_arg,
        "Restart-Model.ps1",
        "не найден скрипт перезапуска модели",
    )?;
    Ok(format!(
        "Модель перезапущена в режиме {}.",
        profile_label(profile)
    ))
}

pub fn restart_agent(root: &Path, profile: &str) -> Result<String, String> {
    run_restart_script(
        root,
        profile,
        "",
        "Restart-Agent.ps1",
        "не найден скрипт перезапуска OpenJarvis",
    )?;
    Ok("Elfin Agent перезапущен. Модель осталась на месте.".into())
}

fn run_restart_script(root: &Path, profile: &str, model: &str, file: &str, missing: &str) -> Result<(), String> {
    let script = script_path(file);
    if !script.exists() {
        return Err(missing.into());
    }
    let log_dir = root.join("logs");
    let _ = fs::create_dir_all(&log_dir);
    let log_path = log_dir.join("restart-ui.log");
    let stdout = File::create(&log_path).map_err(|e| e.to_string())?;
    let stderr = stdout.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = Command::new("powershell");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let command = if model.is_empty() {
        format!(
            "$code = [System.IO.File]::ReadAllText({}, [System.Text.UTF8Encoding]::new($false)); & ([scriptblock]::Create($code)) -Profile {}",
            powershell_literal(&script.display().to_string()),
            powershell_literal(profile),
        )
    } else {
        format!(
            "$code = [System.IO.File]::ReadAllText({}, [System.Text.UTF8Encoding]::new($false)); & ([scriptblock]::Create($code)) -Profile {} -Model {}",
            powershell_literal(&script.display().to_string()),
            powershell_literal(profile),
            powershell_literal(model),
        )
    };
    let _ = fs::remove_file(root.join("runtime").join("launch-status.json"));
    let status = cmd
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &command,
        ])
        .env("JARVIS_ROOT", root)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        let status = fs::read_to_string(root.join("runtime").join("launch-status.json")).unwrap_or_default();
        if let Ok(v) = serde_json::from_str::<Value>(&status) {
            if let (Some("error"), Some(text)) = (v["stage"].as_str(), v["text"].as_str()) {
                return Err(format!("Не удалось запустить сервер: {text}"));
            }
        }
        let text = String::from_utf8_lossy(&fs::read(&log_path).unwrap_or_default()).into_owned();
        if text.trim().is_empty() {
            Err("перезапуск завершился с ошибкой".into())
        } else {
            Err(text.trim().to_string())
        }
    }
}

fn powershell_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn script_path(file: &str) -> PathBuf {
    crate::paths::gui_script(file)
}

fn llama_process() -> Option<(u32, String)> {
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    for process in sys.processes().values() {
        let name = process.name().to_string_lossy();
        if name.eq_ignore_ascii_case("llama-server.exe") {
            let cmd = process
                .cmd()
                .iter()
                .map(|part| part.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ");
            if capture_u32(&cmd, "--port").unwrap_or(8080) == crate::paths::ports().llama as u32 && !cmd.is_empty() {
                return Some((process.pid().as_u32(), cmd));
            }
        }
    }
    None
}

fn props_health() -> bool {
    ureq::get(&crate::paths::llama_url("/health"))
        .timeout(Duration::from_secs(2))
        .call()
        .map(|r| r.status() == 200)
        .unwrap_or(false)
}

fn props() -> Value {
    ureq::get(&crate::paths::llama_url("/props"))
        .timeout(Duration::from_secs(2))
        .call()
        .ok()
        .and_then(|r| r.into_json::<Value>().ok())
        .unwrap_or(Value::Null)
}

fn props_vision(value: &Value) -> bool {
    value["modalities"]["vision"].as_bool().unwrap_or(false)
        || value.to_string().contains("\"vision\":true")
}

fn capture_u32(text: &str, flag: &str) -> Option<u32> {
    capture_flag(text, flag)?.parse().ok()
}

fn capture_flag(text: &str, flag: &str) -> Option<String> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    for pair in parts.windows(2) {
        if pair[0] == flag {
            return Some(pair[1].trim_matches('"').to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_models_and_context() {
        let base = std::env::temp_dir().join(format!("elfin-models-test-{}", std::process::id()));
        let root = base.join("app");
        fs::create_dir_all(root.join("models")).unwrap();
        let data = crate::gguf::tests::sample("llama", None);
        fs::write(root.join("models").join("in.gguf"), &data).unwrap();
        fs::write(root.join("models").join("big-00001-of-00002.gguf"), &data).unwrap();
        fs::write(root.join("models").join("big-00002-of-00002.gguf"), &data).unwrap();
        let outside = base.join("my model.gguf");
        fs::write(&outside, &data).unwrap();
        fs::write(base.join("bad.gguf"), b"nope").unwrap();

        assert_eq!(list_chat_models(&root).len(), 2);
        assert_eq!(add_external_model(&root, &root.join("models").join("in.gguf")).unwrap(), "models\\in.gguf");
        assert!(add_external_model(&root, &base.join("bad.gguf")).is_err());
        let rel = add_external_model(&root, &outside).unwrap();
        assert_eq!(add_external_model(&root, &outside).unwrap(), rel);
        let list = list_chat_models(&root);
        assert_eq!(list.len(), 3);
        assert!(list[2].external && list[2].label == "my model");

        save_context(&root, &rel, 4096).unwrap();
        save_selected_model(&root, &rel).unwrap();
        assert_eq!((selected_model_rel(&root), saved_context(&root, &rel)), (rel.clone(), 4096));
        save_selected_model(&root, "models\\in.gguf").unwrap();
        assert_eq!(saved_context(&root, "models\\in.gguf"), 0);
        assert!(save_selected_model(&root, "models\\..\\x.gguf").is_err());
        forget_external_model(&root, &rel).unwrap();
        assert_eq!(list_chat_models(&root).len(), 2);
        assert!(outside.is_file());
        let _ = fs::remove_dir_all(base);
    }
}
