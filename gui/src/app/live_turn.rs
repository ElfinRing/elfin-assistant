//! Живой диалог: потоковая озвучка ответа и перебивание текстом или голосом.

use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use super::*;
use crate::audio::{voice_log, Speech};
use crate::backend::TurnOpts;
use crate::duplex::{Duplex, DuplexEvent};

pub(super) const CUT_ROLE: &str = "interrupted";

#[derive(Default, PartialEq, Clone, Copy)]
enum Phase {
    #[default]
    Off,
    Armed,
    Hearing,
    Deciding,
}

#[derive(Default)]
pub(super) struct LiveTurn {
    id: String,
    chat: String,
    /// Ядро ещё работает над ходом.
    open: bool,
    /// Ответ уже получен целиком.
    answered: bool,
    by_voice: bool,
    /// Строка ленты с ответом этого хода.
    line: Option<usize>,
    text: String,
    speech: Option<Speech>,
    /// Ход оборван голосом, следующая фраза станет уточнением.
    cut: Option<(String, Option<String>)>,
    follow_until: Option<Instant>,

    duplex: Option<Duplex>,
    duplex_boot: Option<Receiver<Result<Duplex, String>>>,
    duplex_failed: bool,
    phase: Phase,
    phase_at: Option<Instant>,
    committed: bool,
    heard_wav: String,
    heard_text: String,
    heard_rx: Option<Receiver<String>>,
    verdict_id: u64,
    said_len: usize,
    strict: bool,
}

impl LiveTurn {
    fn speaking(&self) -> bool {
        self.speech.as_ref().is_some_and(Speech::audible)
    }

    fn set_phase(&mut self, phase: Phase) {
        self.phase = phase;
        self.phase_at = Some(Instant::now());
    }

    fn drop_heard(&mut self) {
        if !self.heard_wav.is_empty() {
            let _ = std::fs::remove_file(std::mem::take(&mut self.heard_wav));
        }
        self.heard_rx = None;
        self.verdict_id += 1;
    }
}

pub(super) fn paint_cut_note(ui: &mut egui::Ui, text: &str) {
    ui.add_space(-GAP_S * 0.5);
    ui.horizontal(|ui| {
        ui.add_space(6.0);
        let (r, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
        paint_icon(ui.painter(), r, "stop", WARN);
        label(ui, text, 13.0, WARN);
    });
}

impl JarvisApp {
    pub(super) fn is_speaking(&self) -> bool {
        self.live.speaking()
    }

    fn new_speech(&self) -> Speech {
        Speech::start(self.output_bits.clone(), self.audio_prefs.output.clone(), self.voice_option(), self.tts_rate, &self.talk_emotion)
    }

    pub(super) fn say_now(&mut self, text: &str) {
        let mut speech = self.new_speech();
        speech.feed(&crate::i18n::tr(text), true);
        self.live.speech = Some(speech);
        self.live.line = None;
        if !self.live.open {
            self.live.id.clear();
        }
    }

    pub(super) fn on_reminder(&mut self, text: String, private: bool) {
        self.toast(text.clone());
        self.toast_until = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let private = private || self.private_mode;
        if !private {
            self.notices.insert(0, Notice { text: text.clone(), read: false });
        }
        let mut line = ChatLine::new("assistant", &crate::i18n::tr(&text));
        line.private = private;
        // Пока идёт ответ, напоминание встаёт перед ним, чтобы не разорвать ход.
        match self.live.line {
            Some(i) if self.live.open && !self.live.answered && i < self.messages.len() => {
                self.messages.insert(i, line);
                self.live.line = Some(i + 1);
            }
            _ => self.messages.push(line),
        }
        self.save_chat();
        self.refresh_lists();
        if !private && !self.turn_active() {
            self.say_now(&text);
        }
    }

    pub(super) fn on_model_note(&mut self, text: String) {
        if self.mode != Mode::Window || self.page != "chat" {
            self.toast(text.clone());
        }
        let mut line = ChatLine::new(models::NOTE_ROLE, &text);
        line.private = self.private_mode || self.private_turn;
        match self.live.line {
            Some(i) if self.live.open && !self.live.answered && i < self.messages.len() => {
                self.messages.insert(i, line);
                self.live.line = Some(i + 1);
            }
            _ => self.messages.push(line),
        }
    }

    fn turn_active(&self) -> bool {
        !self.live.id.is_empty() && self.live.chat == self.chats.active && ((self.live.open && !self.live.answered) || self.live.speaking())
    }

    /// Готовит отправку нового сообщения, обрывая незаконченный ответ.
    pub(super) fn begin_turn(&mut self) -> TurnOpts {
        let mut opts = TurnOpts { turn: uuid::Uuid::new_v4().simple().to_string(), ..Default::default() };
        self.disarm_duplex();
        if self.turn_active() {
            let (turn, spoken) = self.cut_turn();
            opts.interrupt = true;
            opts.cut_turn = turn;
            opts.spoken = spoken;
        } else if (self.live.cut.is_some() || self.voice_followup()) && self.live.chat == self.chats.active {
            // Ход уже оборван голосом, ядро сохранило услышанное.
            opts.interrupt = true;
        }
        if opts.interrupt {
            voice_log(&format!("turn interrupted by {}", if self.pending_source == "voice" { "voice" } else { "text" }));
        }
        self.live.speech = None;
        self.live.cut = None;
        self.live.follow_until = None;
        self.live.id = opts.turn.clone();
        self.live.chat = self.chats.active.clone();
        self.live.open = true;
        self.live.answered = false;
        self.live.by_voice = self.pending_source == "voice";
        self.live.line = None;
        self.live.text.clear();
        opts
    }

    /// Останавливает озвучку и помечает ответ в ленте. Возвращает ход и услышанный текст.
    fn cut_turn(&mut self) -> (String, Option<String>) {
        let spoken = self.live.speech.as_ref().filter(|s| s.active()).and_then(Speech::spoken);
        if let Some(speech) = self.live.speech.take() {
            speech.stop();
        }
        self.output_level = 0.0;
        let spoken = spoken.map(|s| s.trim().to_string());
        let line = self.live.line.filter(|&i| self.messages.get(i).is_some_and(|m| m.role == "assistant"));
        let mut kept = spoken.clone();
        if let Some(i) = line {
            if let Some(heard) = &spoken {
                let full = self.messages[i].text.trim().to_string();
                if heard.is_empty() {
                    // Ни одного слова не прозвучало: оставляем текст на экране.
                    kept = None;
                } else if heard.len() < full.len() {
                    self.messages[i].text = format!("{}…", heard.trim_end_matches([',', ';', ':', ' ']));
                } else {
                    kept = Some(full);
                }
            }
        } else {
            kept = None;
        }
        self.mark_cut();
        self.confirm_id.clear();
        self.live.open = false;
        self.live.answered = true;
        self.busy = false;
        self.save_chat();
        (self.live.id.clone(), kept)
    }

    fn mark_cut(&mut self) {
        self.steps_mut().for_each(ActionStep::interrupt);
        if self.messages.last().is_some_and(|m| m.role != CUT_ROLE) {
            self.messages.push(ChatLine::new(CUT_ROLE, "Ответ прерван"));
        }
    }

    /// Кнопка «Стоп»: только остановка.
    pub(super) fn halt_turn(&mut self) {
        self.disarm_duplex();
        let generating = !self.live.id.is_empty() && self.live.open && !self.live.answered && self.live.chat == self.chats.active;
        self.live.speech = None;
        self.live.cut = None;
        self.live.follow_until = None;
        self.live.open = false;
        self.live.answered = true;
        if generating {
            self.mark_cut();
        }
    }

    /// При смене чата озвучка прежнего ответа замолкает.
    pub(super) fn leave_turn(&mut self) {
        if self.live.chat == self.chats.active {
            return;
        }
        self.disarm_duplex();
        self.live.speech = None;
        self.live.cut = None;
        self.live.follow_until = None;
        self.live.open = false;
        self.live.line = None;
        self.live.id.clear();
    }

    /// Пропускает события текущего хода. `None` — событие устарело.
    pub(super) fn route_turn(&mut self, turn: &str, event: BackendEvent) -> Option<BackendEvent> {
        if turn == self.live.id && self.live.open {
            return Some(event);
        }
        if let BackendEvent::Action { name, stage, target, note, files } = &event {
            // Шаг, начатый до перебивания, мог успеть завершиться.
            if stage != "исполнение" {
                let _ = actions::apply_found(self.steps_mut(), name, stage, target, note, files);
                self.save_chat();
            }
        }
        None
    }

    fn put_answer(&mut self, text: &str) {
        let private = self.private_mode || self.private_turn;
        let last = self.messages.len().checked_sub(1);
        match self.live.line {
            Some(i) if Some(i) == last && self.messages[i].role == "assistant" => {
                self.messages[i].text = text.to_string();
                self.messages[i].private |= private;
            }
            _ => {
                self.messages.push(ChatLine::new("assistant", text));
                self.live.line = Some(self.messages.len() - 1);
            }
        }
    }

    pub(super) fn on_turn_token(&mut self, text: String, tagged: bool) {
        if !tagged {
            self.busy = true;
            self.status = "Отвечаю".into();
            match self.messages.last_mut() {
                Some(last) if last.role == "assistant" => last.text = text,
                _ => self.messages.push(ChatLine::new("assistant", &text)),
            }
            return;
        }
        if !self.live.open || self.live.answered {
            return;
        }
        self.busy = true;
        self.status = "Отвечаю".into();
        self.put_answer(&text);
        if !self.private_mode {
            if self.live.speech.is_none() {
                let speech = self.new_speech();
                speech.pause(!self.live.strict && matches!(self.live.phase, Phase::Hearing | Phase::Deciding));
                self.live.speech = Some(speech);
            }
            if let Some(speech) = self.live.speech.as_mut() {
                speech.feed(&text, false);
            }
        }
        self.live.text = text;
    }

    pub(super) fn on_turn_done(&mut self, text: String, tagged: bool) {
        let source = crate::i18n::source_of(&text);
        self.steps_mut().for_each(|step| step.on_reply(&source));
        let text = crate::i18n::tr(&text);
        self.busy = false;
        if !tagged {
            let private = self.private_mode || self.private_turn;
            match self.messages.last_mut() {
                Some(last) if last.role == "assistant" => {
                    last.text = text.clone();
                    last.private |= private;
                }
                _ => self.messages.push(ChatLine::new("assistant", &text)),
            }
            if !self.health.bridge {
                self.live.open = false;
            }
            if !self.private_mode && !self.turn_active() {
                self.say_now(&text);
            }
            self.status = "Готов".into();
            return;
        }
        voice_log("generation done");
        if self.live.answered {
            // Ещё один ответ того же хода, например следующий шаг макроса.
            self.live.line = None;
            self.live.speech = None;
        }
        self.put_answer(&text);
        self.live.answered = true;
        if !self.private_mode {
            if self.live.speech.as_ref().map_or(true, Speech::closed) {
                let speech = self.new_speech();
                speech.pause(!self.live.strict && matches!(self.live.phase, Phase::Hearing | Phase::Deciding));
                self.live.speech = Some(speech);
            }
            if let Some(speech) = self.live.speech.as_mut() {
                speech.feed(&text, true);
            }
        }
        self.live.text = text;
        self.status = "Готов".into();
    }

    pub(super) fn on_turn_error(&mut self) {
        if self.health.bridge || !self.connected {
            self.live.open = false;
            self.live.speech = None;
        }
    }

    pub(super) fn on_turn_idle(&mut self, tagged: bool) {
        if tagged {
            self.live.open = false;
            if let Some(speech) = &self.live.speech {
                speech.close();
            }
        }
    }

    // ---------- Перебивание голосом ----------

    fn disarm_duplex(&mut self) {
        if let Some(d) = self.live.duplex.as_mut() {
            if self.live.phase != Phase::Off {
                d.disarm();
            }
        }
        self.live.drop_heard();
        self.live.committed = false;
        self.live.set_phase(Phase::Off);
    }

    /// Разговор голосом выключен посреди перебивания.
    pub(super) fn drop_barge(&mut self) {
        if self.live.phase != Phase::Off {
            self.disarm_duplex();
            self.resume_after_barge("mic off");
        }
        self.live.cut = None;
        self.live.follow_until = None;
    }

    pub(super) fn barge_status(&self) -> Option<&'static str> {
        match self.live.phase {
            Phase::Hearing => Some("Слушаю"),
            Phase::Deciding => Some("Распознаю"),
            _ => None,
        }
    }

    /// Обычное прослушивание уступает место распознаванию перебивания.
    pub(super) fn duplex_holds_mic(&self) -> bool {
        self.live.phase != Phase::Off
    }

    pub(super) fn voice_followup(&self) -> bool {
        // Фразу, начатую в окне ожидания, дослушиваем до конца.
        self.live.follow_until.is_some_and(|t| Instant::now() < t || ((self.listen_heard || self.listen_rx.is_some()) && Instant::now() < t + Duration::from_secs(30)))
    }

    /// После смены языка перебивание слушает другая модель.
    pub(super) fn reset_duplex(&mut self) {
        self.drop_barge();
        self.live.duplex = None;
        self.live.duplex_boot = None;
        self.live.duplex_failed = false;
    }

    fn ensure_duplex(&mut self) {
        if let Some(rx) = &self.live.duplex_boot {
            if let Ok(result) = rx.try_recv() {
                self.live.duplex_boot = None;
                match result {
                    Ok(d) => self.live.duplex = Some(d),
                    Err(err) => {
                        voice_log(&format!("duplex unavailable: {err}"));
                        self.live.duplex_failed = true;
                    }
                }
            }
        } else if self.live.duplex.is_none() && !self.live.duplex_failed {
            let (tx, rx) = mpsc::channel();
            self.live.duplex_boot = Some(rx);
            let root = self.root.clone();
            let tap = self.mic.tap();
            std::thread::spawn(move || {
                let _ = tx.send(Duplex::start(&root, tap));
            });
        }
    }

    fn commit_barge(&mut self) {
        if self.live.committed {
            return;
        }
        self.live.committed = true;
        voice_log("barge-in committed");
        if self.turn_active() {
            let (turn, spoken) = self.cut_turn();
            if let Some(backend) = &self.backend {
                backend.interrupt(&turn, spoken.clone());
            }
            self.live.cut = Some((turn, spoken));
        }
        self.status = "Слушаю".into();
    }

    fn resume_after_barge(&mut self, why: &str) {
        voice_log(&format!("barge-in ignored: {why}"));
        self.live.drop_heard();
        self.live.committed = false;
        self.live.set_phase(Phase::Off);
        if let Some(speech) = &self.live.speech {
            speech.pause(false);
        }
        self.status = if self.busy { "Готовлю ответ".into() } else { "Готов".into() };
    }

    pub(super) fn poll_duplex(&mut self) {
        if self.demo {
            return;
        }
        let can_listen = self.mic_enabled && (self.voice_live || self.wake_enabled) && self.enroll_step == 0;
        if can_listen {
            self.ensure_duplex();
        }
        let mut events = Vec::new();
        if let Some(d) = &self.live.duplex {
            while let Ok(e) = d.rx.try_recv() {
                events.push(e);
            }
        }
        for event in events {
            match event {
                DuplexEvent::Gone => {
                    self.live.duplex = None;
                    self.live.duplex_failed = true;
                    if self.live.phase != Phase::Off {
                        self.resume_after_barge("worker gone");
                    }
                }
                DuplexEvent::Onset if self.live.phase == Phase::Armed => {
                    self.live.set_phase(Phase::Hearing);
                    // В режиме ожидания «Элфин» посторонний разговор не должен прерывать озвучку.
                    if self.live.strict {
                        voice_log("barge-in onset: listening along");
                    } else {
                        voice_log("barge-in onset: paused");
                        if let Some(speech) = &self.live.speech {
                            speech.pause(true);
                        }
                    }
                }
                DuplexEvent::Commit if self.live.phase == Phase::Hearing => self.commit_barge(),
                DuplexEvent::End { wav, text, committed } => {
                    if self.live.phase != Phase::Hearing {
                        let _ = std::fs::remove_file(wav);
                        continue;
                    }
                    if committed {
                        self.commit_barge();
                    }
                    self.live.set_phase(Phase::Deciding);
                    self.live.heard_wav = wav.clone();
                    self.live.heard_text = text;
                    self.status = "Распознаю".into();
                    let (tx, rx) = mpsc::channel();
                    self.live.heard_rx = Some(rx);
                    let stt = self.stt.clone();
                    let root = self.root.clone();
                    std::thread::spawn(move || {
                        let path = Path::new(&wav);
                        let heard = match stt {
                            Some(w) => w.transcribe(path),
                            None => transcribe_wav(&root, path),
                        }
                        .unwrap_or_default();
                        let _ = tx.send(heard);
                    });
                }
                DuplexEvent::Verdict { id, kind, text } if id == self.live.verdict_id && self.live.phase == Phase::Deciding => {
                    self.on_verdict(&kind, text);
                }
                _ => {}
            }
        }
        if let Some(heard) = self.live.heard_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.live.heard_rx = None;
            if let Some(d) = &self.live.duplex {
                d.classify(self.live.verdict_id, &heard);
            }
        }
        let waited = self.live.phase_at.map_or(Duration::ZERO, |t| t.elapsed());
        match self.live.phase {
            Phase::Hearing if waited > Duration::from_secs(20) => {
                let committed = self.live.committed;
                self.disarm_duplex();
                if committed {
                    self.hold_for_followup();
                } else {
                    self.resume_after_barge("timeout");
                }
            }
            Phase::Deciding if waited > Duration::from_secs(12) => {
                let text = self.live.heard_text.clone();
                let kind = if self.live.committed && !text.is_empty() { "take" } else { "noise" };
                self.on_verdict(kind, text);
            }
            _ => {}
        }

        let want = can_listen && self.turn_active() && self.confirm_id.is_empty() && self.listen_rx.is_none();
        match self.live.phase {
            Phase::Off if want && self.live.duplex.is_some() => {
                if self.listening && self.listen_heard {
                    return;
                }
                self.pause_listen();
                let strict = !self.voice_live && !self.live.by_voice;
                self.live.strict = strict;
                if let Some(d) = self.live.duplex.as_mut() {
                    d.arm(strict);
                }
                self.live.said_len = 0;
                self.live.committed = false;
                self.live.set_phase(Phase::Armed);
            }
            Phase::Armed if !want || self.live.strict != (!self.voice_live && !self.live.by_voice) => self.disarm_duplex(),
            _ => {}
        }
        if self.live.phase == Phase::Armed && self.live.text.len() != self.live.said_len {
            self.live.said_len = self.live.text.len();
            if let Some(d) = &self.live.duplex {
                d.said(&self.live.text);
            }
        }
    }

    fn hold_for_followup(&mut self) {
        self.live.cut = None;
        self.live.follow_until = Some(Instant::now() + Duration::from_secs(10));
        self.status = "Слушаю".into();
    }

    fn on_verdict(&mut self, kind: &str, text: String) {
        match kind {
            "take" if !text.trim().is_empty() => {
                self.commit_barge();
                let wav = std::mem::take(&mut self.live.heard_wav);
                self.live.drop_heard();
                self.live.committed = false;
                self.live.set_phase(Phase::Off);
                if self.live.chat != self.chats.active {
                    let _ = std::fs::remove_file(wav);
                    return;
                }
                self.pending_source = "voice".into();
                self.pending_wav = wav;
                self.chat_menu.own_send = true;
                self.submit_text(text);
            }
            "stop" | "hold" => {
                self.commit_barge();
                voice_log(&format!("barge-in {kind}"));
                self.live.drop_heard();
                self.live.committed = false;
                self.live.set_phase(Phase::Off);
                if kind == "hold" {
                    self.hold_for_followup();
                } else {
                    self.live.cut = None;
                    self.status = "Готов".into();
                }
            }
            other => self.resume_after_barge(other),
        }
    }
}
