//! Открытие папок и файлов средствами Windows.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Типы, которые открываются без вопроса. Всё остальное (программы, скрипты, ярлыки,
/// документы с макросами и неизвестные типы) требует подтверждения.
const SAFE_OPEN: &[&str] = &[
    "txt", "md", "csv", "tsv", "json", "log", "pdf", "rtf", "yaml", "yml", "toml", "ini", "srt",
    "png", "jpg", "jpeg", "gif", "bmp", "webp", "ico", "tif", "tiff", "heic",
    "docx", "xlsx", "pptx", "odt", "ods", "odp", "epub", "fb2", "djvu",
    "mp3", "wav", "flac", "ogg", "m4a", "aac", "opus", "wma",
    "mp4", "mkv", "avi", "mov", "webm", "wmv", "m4v",
    "zip", "7z", "rar",
];

pub fn open_folder(path: &Path) -> Result<String, String> {
    if !path.exists() {
        return Err(format!("папка не найдена: {}", path.display()));
    }
    Command::new("explorer.exe")
        .arg(path)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(format!("Открыта папка {}", path.display()))
}

/// Открывает папку файла и выделяет его в Проводнике.
pub fn reveal_file(path: &Path) -> Result<String, String> {
    let parent = path.parent().ok_or_else(|| format!("папка не найдена: {}", path.display()))?;
    if !path.exists() {
        return open_folder(parent);
    }
    let mut cmd = Command::new("explorer.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.raw_arg(format!("/select,\"{}\"", path.display()));
    }
    #[cfg(not(windows))]
    cmd.arg(parent);
    cmd.spawn().map_err(|e| e.to_string())?;
    Ok(format!("Открыта папка {}", parent.display()))
}

/// Нужно ли подтверждение перед открытием.
pub fn needs_confirm(path: &Path) -> bool {
    if path.is_dir() {
        return false;
    }
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    [path, real.as_path()].iter().any(|p| risky(p))
}

fn risky(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    // Windows отбрасывает точки и пробелы в конце имени; двоеточие открывает поток NTFS.
    let name = name.trim_end_matches(['.', ' ']);
    if name.contains(':') {
        return true;
    }
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    if !SAFE_OPEN.contains(&ext) {
        return true;
    }
    // Файлы, скачанные Элфином, открываются только с подтверждением.
    let parts: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
    parts.windows(2).any(|w| w[0] == "downloads" && (w[1] == "elfin" || w[1] == "jarvis"))
}

pub fn open_file(path: &Path) -> Result<String, String> {
    if !path.exists() {
        return Err(format!("файл не найден: {}", path.display()));
    }
    if path.is_dir() {
        return open_folder(path);
    }
    shell_open(&PathBuf::from(path))?;
    Ok(format!("Открыт файл {}", path.display()))
}

/// Запуск через оболочку Windows без cmd, чтобы символы в имени не считались командами.
#[cfg(windows)]
fn shell_open(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let file = wide(path.as_os_str());
    let dir = path.parent().map(|d| wide(d.as_os_str()));
    let code = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            std::ptr::null(),
            file.as_ptr(),
            std::ptr::null(),
            dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
            SW_SHOWNORMAL,
        )
    } as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(crate::i18n::fmt("Не удалось открыть файл {0}", &[&path.display().to_string()]))
    }
}

#[cfg(not(windows))]
fn shell_open(path: &Path) -> Result<(), String> {
    Command::new("xdg-open").arg(path).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_and_scripts_need_confirm() {
        for name in ["setup.exe", "run.BAT", "a.cmd", "a.ps1", "a.py", "a.lnk", "a.hta", "a.msi", "a.docm", "noext", "a.exe. ", "a.txt:b.exe"] {
            assert!(needs_confirm(&Path::new(r"C:\data").join(name)), "{name}");
        }
        for name in ["report.pdf", "Фото.JPG", "notes.txt", "table.xlsx"] {
            assert!(!needs_confirm(&Path::new(r"C:\data").join(name)), "{name}");
        }
        assert!(needs_confirm(Path::new(r"C:\Users\u\Downloads\Elfin\manual.pdf")));
    }
}
