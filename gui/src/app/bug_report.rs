//! Сообщение об ошибке: черновик письма в почтовой программе пользователя. Сама программа писем не отправляет.

use super::*;
use crate::i18n::Pack;

pub(super) const ADDRESS: &str = "ilya_ring@elfsrv.biz";

const TITLE: &str = "Помощь и ошибки";
const ABOUT: &str = "Откроется черновик письма на {0} с версией ELFIN, версией Windows и языком. Журналы и чаты не прикладываются, письмо отправляете вы сами.";
const BUTTON: &str = "Сообщить об ошибке";
const COPY: &str = "Копировать адрес";
const COPIED: &str = "Адрес скопирован.";
const FAILED: &str = "Не удалось открыть почтовую программу. Адрес {0} скопирован в буфер обмена.";

const SUBJECT: &str = "ELFIN {0}: сообщение об ошибке";
const WHAT: &str = "Что случилось:";
const STEPS: &str = "Как повторить:";
const EXPECTED: &str = "Что ожидалось:";
const ATTACH: &str = "Журналы, чаты и пути к файлам автоматически не прикладываются. При желании приложите их к письму сами.";
const L_APP: &str = "Версия ELFIN: {0}";
const L_OS: &str = "Версия Windows: {0}";
const L_LANG: &str = "Язык: {0}";

/// Тема и текст черновика. Других сведений в письмо не попадает.
fn draft(pack: &Pack, version: &str, windows: &str) -> (String, String) {
    let lang = format!("{} ({})", pack.name, pack.id);
    let lines = [
        pack.tr(WHAT),
        String::new(),
        String::new(),
        pack.tr(STEPS),
        String::new(),
        String::new(),
        pack.tr(EXPECTED),
        String::new(),
        String::new(),
        pack.tr(ATTACH),
        String::new(),
        pack.fmt(L_APP, &[version]),
        pack.fmt(L_OS, &[windows]),
        pack.fmt(L_LANG, &[&lang]),
    ];
    (pack.fmt(SUBJECT, &[version]), lines.join("\r\n"))
}

fn encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn mailto(subject: &str, body: &str) -> String {
    format!("mailto:{ADDRESS}?subject={}&body={}", encode(subject), encode(body))
}

fn windows_version() -> String {
    let name = sysinfo::System::long_os_version().unwrap_or_else(|| "Windows".into());
    match sysinfo::System::kernel_version() {
        Some(build) if !name.contains(&build) => format!("{name} (build {build})"),
        _ => name,
    }
}

fn open_mail(url: &str) -> bool {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (verb, file) = (wide("open"), wide(url));
    let code = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    code as isize > 32
}

impl JarvisApp {
    pub(super) fn paint_bug_report(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            let w = buttons_width(ui, &[COPY, BUTTON]);
            let about = crate::i18n::fmt(ABOUT, &[ADDRESS]);
            let picked = split_row(ui, w, |ui| section(ui, TITLE, &about), |ui| {
                if ghost_button(ui, COPY).clicked() {
                    1
                } else if button_ex(ui, BUTTON, ButtonKind::Primary, 0.0, true).clicked() {
                    2
                } else {
                    0
                }
            });
            match picked {
                1 => {
                    ui.ctx().copy_text(ADDRESS.into());
                    self.toast(COPIED);
                }
                2 => {
                    let (subject, body) = draft(&crate::i18n::active(), crate::draw::VERSION, &windows_version());
                    if !open_mail(&mailto(&subject, &body)) {
                        ui.ctx().copy_text(ADDRESS.into());
                        self.toast(crate::i18n::fmt(FAILED, &[ADDRESS]));
                    }
                }
                _ => {}
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(id: &str) -> Pack {
        crate::i18n::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("locales"), id).unwrap()
    }

    #[test]
    fn draft_has_versions_and_language() {
        let (subject, body) = draft(&pack("ru"), "1.2.3", "Windows 11 Pro");
        assert_eq!(subject, "ELFIN 1.2.3: сообщение об ошибке");
        for part in ["Версия ELFIN: 1.2.3", "Версия Windows: Windows 11 Pro", "Язык: Русский (ru)", "приложите их к письму сами"] {
            assert!(body.contains(part), "{body}");
        }
        let (subject, body) = draft(&pack("en"), "1.2.3", "Windows 11 Pro");
        assert!(body.contains("ELFIN version: 1.2.3") && body.contains("Windows version: Windows 11 Pro") && body.contains("(en)"), "{body}");
        let en = pack("en");
        for s in [subject, body, en.tr(TITLE), en.fmt(ABOUT, &[ADDRESS]), en.tr(BUTTON), en.tr(COPY), en.tr(COPIED), en.fmt(FAILED, &[ADDRESS])] {
            assert!(!s.chars().any(|c| ('а'..='я').contains(&c.to_lowercase().next().unwrap())), "{s}");
        }
    }

    #[test]
    fn link_is_encoded_and_short() {
        let (subject, body) = draft(&pack("ru"), "10.20.30", &windows_version());
        let url = mailto(&subject, &body);
        assert!(url.starts_with(&format!("mailto:{ADDRESS}?subject=ELFIN%2010.20.30%3A")));
        assert!(url.is_ascii() && !url.contains(' ') && url.matches('&').count() == 1);
        assert!(url.len() < 2000, "{}", url.len());
        assert!(windows_version().contains("Windows"));
    }
}
