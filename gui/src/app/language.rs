//! Выбор языка из установленных языковых пакетов.

use super::*;
use crate::i18n;

#[derive(Default)]
pub(super) struct LanguageUi {
    packs: Vec<i18n::Entry>,
    /// Голос исходного языка, пока выбран другой.
    pub(super) source_voice: String,
    pub(super) wake_failed: bool,
}

impl JarvisApp {
    pub(super) fn init_language(&mut self) {
        self.language.packs = i18n::available();
        if i18n::localized() {
            self.language.source_voice = std::mem::take(&mut self.tts_voice);
            self.tts_voice = i18n::saved_voice().unwrap_or_default();
        }
    }

    pub(super) fn refresh_languages(&mut self) {
        self.language.packs = i18n::available();
    }

    pub(super) fn push_language(&self) {
        if self.demo {
            return;
        }
        if let Some(backend) = &self.backend {
            backend.post_json("/v1/language", serde_json::json!({ "language": i18n::current() }));
        }
    }

    fn switch_language(&mut self, id: &str, ctx: &egui::Context) {
        if id == i18n::current() {
            return;
        }
        if self.enroll_step > 0 || self.enroll_busy {
            self.toast("Сначала завершите запись голоса");
            return;
        }
        let was_source = !i18n::localized();
        let done = if self.demo { i18n::activate(id) } else { i18n::select(id) };
        if !done {
            self.refresh_languages();
            self.toast("Не удалось загрузить языковой пакет");
            return;
        }
        if was_source {
            self.language.source_voice = self.tts_voice.clone();
        }
        self.tts_voice = if i18n::localized() { i18n::saved_voice().unwrap_or_default() } else { self.language.source_voice.clone() };
        self.refresh_tts_voices();
        self.save_ui_prefs();
        install_fonts(ctx);
        if !self.demo {
            self.push_language();
            crate::audio::warm_up_voice(self.voice_option());
            // Распознавание перезапустится само при следующем прослушивании.
            self.pause_listen();
            self.reset_duplex();
            self.stt = None;
            self.stt_rx = None;
            self.stt_fallback = false;
            self.wake = None;
            self.wake_rx = None;
            self.language.wake_failed = false;
        }
        crate::audio::voice_log(&format!("language {}", i18n::current()));
        self.toast(format!("Язык: {}", i18n::active().name));
    }

    pub(super) fn paint_language_card(&mut self, ui: &mut egui::Ui) {
        let mut picked = None;
        card(ui, |ui| {
            let about = format!("Язык интерфейса, уведомлений, речи и ответов. Новые языки добавляются пакетами в папку {}.", i18n::locales_dir().display());
            if section_with(ui, "Язык", &about, "Обновить список") {
                self.refresh_languages();
                self.toast("Список языков обновлён.");
            }
            let current = i18n::current();
            let options: Vec<(&str, &str)> = self.language.packs.iter().map(|e| (e.id.as_str(), e.name.as_str())).collect();
            // Названия языков показываются так, как записаны в пакетах.
            picked = i18n::raw(|| choice(ui, &current, &options)).map(|(id, _)| id.to_string());
        });
        if let Some(id) = picked {
            let ctx = ui.ctx().clone();
            self.switch_language(&id, &ctx);
        }
    }
}

/// Фраза, в которой есть обращение по имени или слово остановки.
pub(super) fn wakes(text: &str) -> bool {
    let pack = i18n::active();
    let lowered = text.to_lowercase();
    if pack.wake_words().iter().any(|w| lowered.contains(w.as_str())) {
        return true;
    }
    let stops = pack.stop_words();
    if pack.source {
        return stops.iter().any(|w| lowered.contains(w.as_str()));
    }
    // В других языках слово остановки легко встречается в посторонней речи.
    let words: Vec<&str> = lowered.split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|w| !w.is_empty()).collect();
    let joined = words.join(" ");
    words.len() <= 4 && stops.iter().any(|s| format!(" {joined} ").contains(&format!(" {s} ")))
}

/// Vosk расслышал похожее на имя звучание: Whisper подтверждает обращение.
/// Обычный текст возвращается в `Err`.
pub(super) fn confirm_wake(heard: String, confirm: impl FnOnce(&str) -> Option<String>) -> Result<String, String> {
    let parts: Vec<&str> = heard.split('\t').collect();
    if parts.len() != 4 || parts[0] != "WAKE" {
        return Err(heard);
    }
    let fallback = if parts[2] == "-" { "" } else { parts[2] };
    Ok(confirm(&heard).unwrap_or_else(|| fallback.to_string()))
}

/// Уточняет команду после обращения более точным распознаванием.
pub(super) fn refine_wake(heard: String, again: impl FnOnce() -> Option<String>) -> String {
    let pack = i18n::active();
    if !pack.get("recognition", "refine_wake").as_bool().unwrap_or(false) || !wakes(&heard) {
        return heard;
    }
    let wake = pack.wake_words();
    let lower = heard.to_lowercase();
    let Some((at, word)) = wake.iter().filter_map(|w| lower.find(w.as_str()).map(|i| (i, w))).min_by_key(|(i, _)| *i) else {
        return heard;
    };
    if lower[at + word.len()..].trim().is_empty() {
        return heard;
    }
    match again().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
        Some(better) if wake.iter().any(|w| better.to_lowercase().contains(w.as_str())) => better,
        Some(better) => {
            // Убираем искажённое обращение и возвращаем его в известном виде.
            let skip = lower[..at].split_whitespace().count() + word.split_whitespace().count();
            let rest = better.split_whitespace().skip(skip).collect::<Vec<_>>().join(" ");
            if rest.is_empty() { heard } else { format!("{word}, {rest}") }
        }
        None => heard,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirms_wake_candidate() {
        let asked = "WAKE\tsure\tэл фин стоп\tэл фин стоп".to_string();
        assert_eq!(confirm_wake(asked.clone(), |h| (h == asked).then(|| "Элфин, стоп".to_string())), Ok("Элфин, стоп".into()));
        assert_eq!(confirm_wake(asked.clone(), |_| Some(String::new())), Ok(String::new()));
        assert_eq!(confirm_wake(asked, |_| None), Ok("эл фин стоп".into()));
        assert_eq!(confirm_wake("WAKE\tmaybe\t-\t-".into(), |_| None), Ok(String::new()));
        assert_eq!(confirm_wake("который час".into(), |_| panic!()), Err("который час".into()));
    }
}
