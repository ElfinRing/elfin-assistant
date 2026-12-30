#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod app;
mod audio;
mod orb_alpha;
mod backend;
mod chats;
mod clipboard;
mod draw;
mod duplex;
mod gguf;
mod i18n;
mod launcher;
mod paths;
mod pcinfo;
mod speech;
mod markdown;
mod model_download;
mod server;
mod skills;
mod store;
mod style;
mod telemetry;
mod theme;
mod tools;
mod update;
mod web;
mod widgets;
mod window_frame;

#[cfg(windows)]
fn set_app_id() {
    #[link(name = "shell32")]
    extern "system" {
        fn SetCurrentProcessExplicitAppUserModelID(app_id: *const u16) -> i32;
    }
    let id: Vec<u16> = "ELFIN.AI.Client\0".encode_utf16().collect();
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(id.as_ptr());
    }
}

fn main() -> eframe::Result<()> {
    #[cfg(windows)]
    set_app_id();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Проверка путей без окна: elfin.exe --print-root <файл>.
    if let Some(pair) = args.windows(2).find(|pair| pair[0] == "--print-root") {
        let text = format!("{}\n{}\n", paths::project_root().display(), paths::gui_script("stt_worker.py").display());
        // Существующие файлы не перезаписываются.
        use std::io::Write;
        if let Ok(mut out) = std::fs::OpenOptions::new().write(true).create_new(true).open(&pair[1]) {
            let _ = out.write_all(text.as_bytes());
        }
        return Ok(());
    }
    let demo = args.iter().any(|a| a == "--demo");
    let visual = args
        .windows(2)
        .find(|pair| pair[0] == "--visual")
        .map(|pair| pair[1].clone());
    let launch = app::Launch {
        demo: demo || visual.is_some(),
        visual,
        autostart: !args.iter().any(|a| a == "--no-start"),
    };
    let root = paths::project_root();
    if !launch.demo && !launcher::claim_instance(&root) {
        return Ok(());
    }
    i18n::activate_saved();
    // Служебные процессы Python обмениваются с окном текстом в UTF-8.
    std::env::set_var("PYTHONIOENCODING", "utf-8");
    std::env::set_var("JARVIS_ROOT", &root);

    let (width, height) = match launch.visual.as_deref() {
        Some("command") => (1672.0, 941.0),
        Some("orb") => (440.0, 454.0),
        Some("tray") => (288.0, 445.0),
        _ if !launch.demo => {
            let size = window_frame::WindowFrame::saved().size;
            (size.x, size.y)
        }
        _ => (1504.0, 820.0),
    };

    let (icon_rgba, icon_w, icon_h) = style::window_icon();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(draw::WINDOW_TITLE)
            .with_inner_size([width, height])
            .with_min_inner_size([320.0, 320.0])
            .with_decorations(false)
            .with_resizable(true)
            .with_transparent(true)
            .with_active(true)
            .with_icon(egui::IconData {
                rgba: icon_rgba,
                width: icon_w,
                height: icon_h,
            }),
        vsync: true,
        persist_window: false,
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };

    eframe::run_native(
        "ELFIN",
        options,
        Box::new(move |cc| {
            style::install_fonts(&cc.egui_ctx);
            Ok(Box::new(app::JarvisApp::new(cc, launch.clone())))
        }),
    )
}
