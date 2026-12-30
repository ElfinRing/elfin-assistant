//! Связь с процессом, который слушает микрофон во время ответа.

use std::io::{BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::{json, Value};

use crate::audio::{gui_script, take_played, voice_python, vosk_model, MicTap};

#[derive(Debug, Clone)]
pub enum DuplexEvent {
    Onset,
    Commit,
    End { wav: String, text: String, committed: bool },
    Verdict { id: u64, kind: String, text: String },
    Gone,
}

struct Link {
    stdin: Mutex<ChildStdin>,
    child: Mutex<Child>,
    /// Номер текущего прослушивания; 0 — выключено.
    armed: Mutex<u64>,
    tap: MicTap,
}

impl Link {
    fn send(&self, msg: Value) {
        let mut stdin = self.stdin.lock();
        let _ = writeln!(stdin, "{msg}").and_then(|_| stdin.flush());
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let child = self.child.get_mut();
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub struct Duplex {
    link: Arc<Link>,
    pub rx: Receiver<DuplexEvent>,
    gen: u64,
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len() * 4 / 3 + 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

fn pcm(samples: &[f32]) -> String {
    let bytes: Vec<u8> = samples.iter().flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect();
    base64(&bytes)
}

fn pump(link: std::sync::Weak<Link>) {
    loop {
        thread::sleep(Duration::from_millis(40));
        let Some(link) = link.upgrade() else { return };
        let armed = link.armed.lock();
        if *armed == 0 {
            continue;
        }
        let mic = link.tap.take();
        if mic.is_empty() {
            continue;
        }
        let played = take_played(mic.len());
        link.send(json!({"cmd": "audio", "gen": *armed, "mic": pcm(&mic), "ref": pcm(&played)}));
    }
}

fn reader(out: std::process::ChildStdout, tx: Sender<(u64, DuplexEvent)>) {
    let mut reader = BufReader::new(out);
    loop {
        let mut line = String::new();
        if !matches!(crate::audio::read_lossy(&mut reader, &mut line), Ok(n) if n > 0) {
            break;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let event = match v["event"].as_str().unwrap_or("") {
            "onset" => DuplexEvent::Onset,
            "commit" => DuplexEvent::Commit,
            "end" => DuplexEvent::End { wav: s("wav"), text: s("text"), committed: v["committed"].as_bool().unwrap_or(false) },
            "verdict" => DuplexEvent::Verdict { id: v["id"].as_u64().unwrap_or(0), kind: s("kind"), text: s("text") },
            _ => continue,
        };
        if tx.send((v["gen"].as_u64().unwrap_or(0), event)).is_err() {
            return;
        }
    }
    let _ = tx.send((0, DuplexEvent::Gone));
}

impl Duplex {
    pub fn start(root: &Path, tap: MicTap) -> Result<Self, String> {
        let mut cmd = Command::new(voice_python(root)?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .arg(gui_script("duplex_worker.py"))
            .arg(vosk_model(root)?)
            .env("JARVIS_LANG", crate::i18n::current())
            .env("JARVIS_ROOT", root)
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUNBUFFERED", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let stdin = child.stdin.take().ok_or("нет канала")?;
        let mut out = child.stdout.take().ok_or("нет канала")?;
        let mut ready = Vec::new();
        let mut byte = [0u8; 1];
        while std::io::Read::read(&mut out, &mut byte).unwrap_or(0) == 1 && byte[0] != b'\n' {
            ready.push(byte[0]);
        }
        if String::from_utf8_lossy(&ready).trim() != "READY" {
            let _ = child.kill();
            return Err("распознавание перебивания не запустилось".into());
        }
        let link = Arc::new(Link { stdin: Mutex::new(stdin), child: Mutex::new(child), armed: Mutex::new(0), tap });
        let (raw_tx, raw_rx) = mpsc::channel();
        thread::spawn(move || reader(out, raw_tx));
        let (tx, rx) = mpsc::channel();
        let weak = Arc::downgrade(&link);
        thread::spawn(move || {
            while let Ok((gen, event)) = raw_rx.recv() {
                let Some(link) = weak.upgrade() else { return };
                let mut armed = link.armed.lock();
                let current = matches!(event, DuplexEvent::Verdict { .. } | DuplexEvent::Gone) || (gen != 0 && gen == *armed);
                if !current {
                    if let DuplexEvent::End { wav, .. } = event {
                        let _ = std::fs::remove_file(wav);
                    }
                    continue;
                }
                if matches!(event, DuplexEvent::End { .. }) {
                    *armed = 0;
                    link.tap.set(false);
                }
                drop(armed);
                if tx.send(event).is_err() {
                    return;
                }
            }
        });
        let weak = Arc::downgrade(&link);
        thread::spawn(move || pump(weak));
        Ok(Self { link, rx, gen: 0 })
    }

    pub fn arm(&mut self, strict: bool) {
        self.gen += 1;
        let mut armed = self.link.armed.lock();
        *armed = self.gen;
        self.link.tap.set(true);
        crate::audio::clear_played();
        self.link.send(json!({"cmd": "arm", "strict": strict}));
    }

    pub fn disarm(&mut self) {
        let mut armed = self.link.armed.lock();
        *armed = 0;
        self.link.tap.set(false);
        self.link.send(json!({"cmd": "disarm"}));
    }

    pub fn said(&self, text: &str) {
        self.link.send(json!({"cmd": "said", "text": text}));
    }

    pub fn classify(&self, id: u64, text: &str) {
        self.link.send(json!({"cmd": "classify", "id": id, "text": text}));
    }
}
