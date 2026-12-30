//! Окно установки и удаления Элфина. Саму установку выполняют scripts\Install.ps1 и scripts\Setup.ps1.
//! В Elfin-Setup-<версия>.exe к этой программе присоединён пакет: он распаковывается во временную папку.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(dead_code, unused_imports)]

#[path = "../draw.rs"]
mod draw;
mod engine;
#[path = "../i18n.rs"]
mod i18n;
#[path = "../paths.rs"]
mod paths;
mod sfx;
mod splash;
#[path = "../style.rs"]
mod style;
#[path = "../theme.rs"]
mod theme;
mod ui;
#[path = "../widgets.rs"]
mod widgets;

use std::path::PathBuf;

#[derive(Clone, Default)]
pub struct Args {
    pub source: Option<PathBuf>,
    pub target: String,
    pub lang: String,
    pub model: String,
    pub shortcut_folder: String,
    pub skip_models: bool,
    pub check: Option<PathBuf>,
    pub verify: bool,
    pub uninstall: bool,
    pub from: Option<PathBuf>,
    pub quiet: bool,
    pub remove_models: bool,
    pub remove_data: bool,
    pub extract: Option<PathBuf>,
    pub log: Option<PathBuf>,
    pub no_desktop: bool,
    pub no_start_menu: bool,
    pub autostart: bool,
    pub unknown: Vec<String>,
}

fn parse(args: &[String]) -> Args {
    let mut a = Args::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut val = || it.next().cloned().unwrap_or_default();
        match arg.as_str() {
            "--source" => a.source = Some(val().into()),
            "--target" => a.target = val(),
            "--lang" => a.lang = val(),
            "--model" => a.model = val(),
            "--shortcut-folder" => a.shortcut_folder = val(),
            "--skip-models" => a.skip_models = true,
            "--check" => a.check = Some(val().into()),
            "--verify" => a.verify = true,
            "--uninstall" => a.uninstall = true,
            "--from" => a.from = Some(val().into()),
            "--quiet" | "--silent" | "/S" | "/s" | "/quiet" | "/silent" => a.quiet = true,
            "--extract" => a.extract = Some(val().into()),
            "--log" => a.log = Some(val().into()),
            "--no-desktop-shortcut" => a.no_desktop = true,
            "--no-start-menu-shortcut" => a.no_start_menu = true,
            "--autostart" => a.autostart = true,
            "--remove-models" => a.remove_models = true,
            "--remove-data" => a.remove_data = true,
            other => match other.strip_prefix("/D=") {
                Some(dir) => a.target = dir.to_string(),
                None => a.unknown.push(other.to_string()),
            },
        }
    }
    a
}

/// Запасные переводы на случай, когда вложенный пакет не читается.
const EMBEDDED: &str = include_str!("fallback.json");

fn default_log(args: &Args) -> PathBuf {
    args.log.clone().unwrap_or_else(|| std::env::temp_dir().join("elfin-install.log"))
}

fn quiet(root: &std::path::Path, args: &Args, lang: &str, lang_error: &str) -> i32 {
    let log = default_log(args);
    let log = std::path::absolute(&log).unwrap_or(log);
    let run = || -> Result<i32, String> {
        if let Some(bad) = args.unknown.first() {
            return Err(format!("Неизвестный параметр: {bad}"));
        }
        if !lang_error.is_empty() {
            return Err(lang_error.into());
        }
        if !engine::has_installer(root) {
            return Err("Рядом с установщиком нет файлов программы. Скачайте и запустите Elfin-Setup.".into());
        }
        let o = engine::Options {
            target: engine::check_target(root, &args.target)?,
            lang: lang.into(),
            model: args.model.clone(),
            desktop: !args.no_desktop,
            start_menu: !args.no_start_menu,
            autostart: args.autostart,
            shortcut_folder: args.shortcut_folder.clone(),
            skip_models: args.skip_models,
            ..Default::default()
        };
        engine::quiet_install(root, &o, &log)
    };
    run().unwrap_or_else(|e| {
        let _ = std::fs::write(&log, i18n::tr(&e) + "\r\n");
        1
    })
}

fn report(args: &Args, lang: &str, text: &str) {
    let _ = match &args.check {
        Some(out) => std::fs::write(out, serde_json::json!({"ok": false, "language": lang, "error": text}).to_string()),
        None => std::fs::write(default_log(args), format!("{text}\r\n")),
    };
}

/// Только распаковка в пустую или новую папку.
fn extract_to(pkg: &sfx::Package, dir: &std::path::Path, args: &Args, lang: &str) -> i32 {
    let busy = std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some());
    if dir.as_os_str().is_empty() || busy {
        report(args, lang, &i18n::tr("Для распаковки укажите пустую или новую папку."));
        return 2;
    }
    match pkg.extract(dir, |_, _| true).and_then(|_| sfx::verify(dir, |_, _| true)) {
        Ok(()) => 0,
        Err(e) => {
            report(args, lang, &e.text());
            1
        }
    }
}

fn main() {
    let code = run();
    std::process::exit(code);
}

fn run() -> i32 {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut args = parse(&raw);
    let exe = std::env::current_exe().unwrap_or_default();
    let here = exe.parent().map(PathBuf::from).unwrap_or_default();
    if exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case(engine::UNINSTALLER)) {
        args.uninstall = true;
    }

    // Вложенный пакет важнее файлов рядом с EXE.
    let mut packed = if args.uninstall || args.source.is_some() { None } else { sfx::Package::open(&exe).transpose() };
    let headless = args.quiet || args.check.is_some() || args.extract.is_some();
    if packed.is_some() {
        i18n::set_embedded(EMBEDDED);
    } else if args.extract.is_some() {
        return 1;
    }
    let mut scratch = None;
    if let Some(Ok(pkg)) = &packed {
        match sfx::Scratch::new().and_then(|s| pkg.extract_first(&s.0).map(|_| s)) {
            Ok(s) => scratch = Some(s),
            Err(e) => packed = Some(Err(e)),
        }
    }
    if let (true, None, Some(Ok(pkg)), Some(s)) = (headless, &args.extract, &packed, &scratch) {
        if let Err(e) = pkg.extract(&s.0, |_, _| true).and_then(|_| sfx::verify(&s.0, |_, _| true)) {
            packed = Some(Err(e));
        }
    }

    let root = if let Some(s) = &scratch {
        s.0.clone()
    } else if packed.is_some() {
        // Языковые пакеты чужой установки рядом с повреждённым файлом не используются.
        std::env::temp_dir().join(format!("ElfinSetup-{}-none", std::process::id()))
    } else if args.uninstall {
        match &args.from {
            Some(root) => root.clone(),
            None => {
                if engine::can_uninstall(&here) {
                    let extra: Vec<String> = raw.iter().filter(|a| *a != "--uninstall").cloned().collect();
                    if engine::relocate_uninstaller(&here, &extra).is_ok() {
                        return 0;
                    }
                }
                here
            }
        }
    } else {
        args.source.clone().unwrap_or_else(engine::find_source)
    };

    if args.uninstall && args.quiet {
        let code = if engine::can_uninstall(&root) { engine::quiet_uninstall(&root, args.remove_models, args.remove_data) } else { 1 };
        engine::drop_relocated();
        return code;
    }

    std::env::set_var("JARVIS_ROOT", &root);
    std::env::set_var("JARVIS_LOCALES", root.join("locales"));
    let packs = engine::raw_packs(&root.join("locales"));
    let culture = engine::windows_language();
    // При повторной установке из EXE предлагается язык уже установленной программы.
    let saved_in = if packed.is_some() { PathBuf::from(if args.target.is_empty() { engine::default_target(&root) } else { args.target.clone() }) } else { root.clone() };
    let (lang, lang_error) = match engine::initial_language(&packs, &args.lang, &saved_in, &culture) {
        Ok(l) => (l, String::new()),
        Err(e) => (engine::default_language(&packs, &culture), e),
    };
    i18n::activate(&lang);
    if args.target.is_empty() {
        args.target = engine::default_target(&root);
    }

    if let (true, Some(Err(e))) = (headless, &packed) {
        report(&args, &lang, &e.text());
        return 1;
    }
    if let (Some(dir), Some(Ok(pkg))) = (&args.extract, &packed) {
        return extract_to(pkg, dir, &args, &lang);
    }
    if let Some(out) = &args.check {
        let (code, report) = ui::check_report(&root, &args, &lang, &lang_error, &culture);
        let _ = std::fs::write(out, serde_json::to_string_pretty(&report).unwrap_or_default());
        return code;
    }
    if args.quiet {
        return quiet(&root, &args, &lang, &lang_error);
    }

    let (rgba, width, height) = style::window_icon();
    let title = i18n::tr(if args.uninstall { "Удаление Элфина" } else { "Установка Элфина" });
    let size = if args.uninstall { [800.0, 580.0] } else { [980.0, 680.0] };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size(size)
            .with_min_inner_size([720.0, 500.0])
            .with_decorations(false)
            .with_icon(egui::IconData { rgba, width, height }),
        vsync: true,
        centered: true,
        persist_window: false,
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    let relocated = args.from.is_some();
    let _ = eframe::run_native(
        "ELFIN Setup",
        options,
        Box::new(move |cc| {
            style::install_fonts(&cc.egui_ctx);
            style::apply_style(&cc.egui_ctx);
            Ok(match packed {
                Some(pkg) => Box::new(splash::Splash::new(pkg, root, args, lang, lang_error)) as Box<dyn eframe::App>,
                None => Box::new(ui::Setup::new(root, args, lang, lang_error)),
            })
        }),
    );
    if relocated {
        engine::drop_relocated();
    }
    drop(scratch);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_switches() {
        let a = parse(&["/S", "/D=C:\\Apps\\Elfin", "--no-desktop-shortcut", "--autostart", "--typo"].map(String::from));
        assert!(a.quiet && a.no_desktop && a.autostart && !a.no_start_menu);
        assert_eq!((a.target.as_str(), a.unknown), ("C:\\Apps\\Elfin", vec!["--typo".to_string()]));
        let o = engine::Options { lang: "en".into(), start_menu: true, autostart: true, ..Default::default() };
        assert_eq!(engine::quiet_args(&o).join(" "), "-Quiet -Language en -DesktopShortcut no -StartMenuShortcut yes -Autostart yes");
    }
}
