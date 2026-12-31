use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AudioPrefs {
    pub input: Option<String>,
    pub output: Option<String>,
}

struct CaptureBuf {
    recording: AtomicBool,
    samples: Mutex<Vec<f32>>,
    tapping: AtomicBool,
    tap: Mutex<Vec<f32>>,
}

/// Независимый отвод звука микрофона для распознавания перебивания.
#[derive(Clone)]
pub struct MicTap {
    capture: Arc<CaptureBuf>,
    sample_rate: Arc<AtomicU32>,
}

impl MicTap {
    pub fn set(&self, on: bool) {
        self.capture.tapping.store(on, Ordering::Relaxed);
        self.capture.tap.lock().clear();
    }

    /// Забирает накопленный звук в 16 кГц.
    pub fn take(&self) -> Vec<f32> {
        let rate = self.sample_rate.load(Ordering::Relaxed).max(1);
        let mut tap = self.capture.tap.lock();
        let step = (rate / 16_000).max(1) as usize;
        if rate % 16_000 == 0 {
            let usable = tap.len() / step * step;
            let out = tap[..usable].chunks(step).map(|c| c.iter().sum::<f32>() / step as f32).collect();
            tap.drain(..usable);
            out
        } else {
            let out = resample(&tap, rate, 16_000);
            tap.clear();
            out
        }
    }
}

pub struct MicMeter {
    level_bits: Arc<AtomicU32>,
    enabled: Arc<AtomicBool>,
    capture: Arc<CaptureBuf>,
    sample_rate: Arc<AtomicU32>,
    device: Option<String>,
    _stream: Option<cpal::Stream>,
}

impl MicMeter {
    pub fn start() -> Self {
        Self::start_with(None)
    }

    pub fn start_with(device: Option<String>) -> Self {
        let level_bits = Arc::new(AtomicU32::new(0));
        let enabled = Arc::new(AtomicBool::new(true));
        let capture = Arc::new(CaptureBuf {
            recording: AtomicBool::new(false),
            samples: Mutex::new(Vec::new()),
            tapping: AtomicBool::new(false),
            tap: Mutex::new(Vec::new()),
        });
        let sample_rate = Arc::new(AtomicU32::new(48_000));
        let stream = start_input_stream(
            level_bits.clone(),
            enabled.clone(),
            capture.clone(),
            sample_rate.clone(),
            device.as_deref(),
        )
        .ok()
        .or_else(|| {
            if device.is_some() {
                start_input_stream(
                    level_bits.clone(),
                    enabled.clone(),
                    capture.clone(),
                    sample_rate.clone(),
                    None,
                )
                .ok()
            } else {
                None
            }
        });
        Self {
            level_bits,
            enabled,
            capture,
            sample_rate,
            device,
            _stream: stream,
        }
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
        if !on {
            self.level_bits.store(0, Ordering::Relaxed);
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn ready(&self) -> bool {
        self._stream.is_some()
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level_bits.load(Ordering::Relaxed))
    }

    pub fn device(&self) -> Option<&str> {
        self.device.as_deref()
    }

    pub fn switch_device(&mut self, device: Option<String>) -> Result<(), String> {
        self._stream = None;
        self.device = device;
        match start_input_stream(
            self.level_bits.clone(),
            self.enabled.clone(),
            self.capture.clone(),
            self.sample_rate.clone(),
            self.device.as_deref(),
        ) {
            Ok(stream) => {
                self._stream = Some(stream);
                Ok(())
            }
            Err(err) => {
                self._stream = None;
                Err(err)
            }
        }
    }

    pub fn tap(&self) -> MicTap {
        MicTap { capture: self.capture.clone(), sample_rate: self.sample_rate.clone() }
    }

    pub fn start_capture(&self) {
        self.capture.samples.lock().clear();
        self.capture.recording.store(true, Ordering::Relaxed);
    }

    pub fn stop_capture(&self) -> (Vec<f32>, u32) {
        self.capture.recording.store(false, Ordering::Relaxed);
        let samples = self.capture.samples.lock().clone();
        (samples, self.sample_rate.load(Ordering::Relaxed).max(1))
    }

    pub fn capturing(&self) -> bool {
        self.capture.recording.load(Ordering::Relaxed)
    }

    pub fn captured_len(&self) -> usize {
        self.capture.samples.lock().len()
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate.load(Ordering::Relaxed).max(1)
    }

    pub fn keep_capture_tail(&self, keep: usize) {
        let mut samples = self.capture.samples.lock();
        if samples.len() > keep {
            let start = samples.len() - keep;
            samples.drain(..start);
        }
    }
}

pub fn prefs_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("audio-devices.json");
        }
    }
    PathBuf::from("audio-devices.json")
}

pub fn load_prefs() -> AudioPrefs {
    let path = prefs_path();
    let Ok(text) = fs::read_to_string(path) else {
        return AudioPrefs::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn save_prefs(prefs: &AudioPrefs) {
    let path = prefs_path();
    if let Ok(text) = serde_json::to_string_pretty(prefs) {
        let _ = fs::write(path, text);
    }
}

pub fn list_input_devices() -> Vec<String> {
    list_devices(true)
}

pub fn list_output_devices() -> Vec<String> {
    list_devices(false)
}

pub fn default_input_name() -> Option<String> {
    cpal::default_host()
        .default_input_device()
        .and_then(|device| device.name().ok())
}

pub fn default_output_name() -> Option<String> {
    cpal::default_host()
        .default_output_device()
        .and_then(|device| device.name().ok())
}

fn list_devices(input: bool) -> Vec<String> {
    let host = cpal::default_host();
    let iter = if input {
        host.input_devices()
    } else {
        host.output_devices()
    };
    let Ok(devices) = iter else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for device in devices {
        if let Ok(name) = device.name() {
            if !name.is_empty() && !names.iter().any(|item| item == &name) {
                names.push(name);
            }
        }
    }
    names
}

fn find_device(input: bool, name: Option<&str>) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    if let Some(wanted) = name.filter(|value| !value.is_empty()) {
        let iter = if input {
            host.input_devices()
        } else {
            host.output_devices()
        }
        .map_err(|e| e.to_string())?;
        for device in iter {
            if device.name().ok().as_deref() == Some(wanted) {
                return Ok(device);
            }
        }
        return Err(format!("устройство не найдено: {wanted}"));
    }
    if input {
        host.default_input_device()
            .ok_or_else(|| "микрофон не найден".to_string())
    } else {
        host.default_output_device()
            .ok_or_else(|| "устройство вывода не найдено".to_string())
    }
}

fn start_input_stream(
    level_bits: Arc<AtomicU32>,
    enabled: Arc<AtomicBool>,
    capture: Arc<CaptureBuf>,
    sample_rate: Arc<AtomicU32>,
    device_name: Option<&str>,
) -> Result<cpal::Stream, String> {
    let device = find_device(true, device_name)?;
    let config = device
        .default_input_config()
        .map_err(|e| e.to_string())?;
    sample_rate.store(config.sample_rate().0, Ordering::Relaxed);
    let channels = config.channels() as usize;
    let err_fn = |err| eprintln!("mic: {err}");
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => device
            .build_input_stream(
                &config.into(),
                move |data: &[f32], _| write_level(data, channels, &level_bits, &enabled, &capture),
                err_fn,
                None,
            )
            .map_err(|e| e.to_string())?,
        cpal::SampleFormat::I16 => {
            let level_bits = level_bits.clone();
            let enabled = enabled.clone();
            let capture = capture.clone();
            device
                .build_input_stream(
                    &config.into(),
                    move |data: &[i16], _| {
                        let converted: Vec<f32> = data.iter().map(|s| *s as f32 / 32768.0).collect();
                        write_level(&converted, channels, &level_bits, &enabled, &capture);
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| e.to_string())?
        }
        _ => return Err("формат микрофона не поддержан".into()),
    };
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

fn write_level(
    data: &[f32],
    channels: usize,
    level_bits: &AtomicU32,
    enabled: &AtomicBool,
    capture: &CaptureBuf,
) {
    if !enabled.load(Ordering::Relaxed) || data.is_empty() {
        level_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
        return;
    }
    let mut sum = 0.0;
    let mut n = 0.0;
    let mut mono = Vec::new();
    let recording = capture.recording.load(Ordering::Relaxed);
    if recording {
        mono.reserve(data.len() / channels.max(1) + 1);
    }
    for frame in data.chunks(channels.max(1)) {
        let s = frame[0];
        sum += s * s;
        n += 1.0;
        if recording {
            mono.push(s);
        }
    }
    if capture.tapping.load(Ordering::Relaxed) {
        let mut tap = capture.tap.lock();
        if tap.len() < 480_000 {
            tap.extend(data.chunks(channels.max(1)).map(|f| f[0]));
        }
    }
    if recording && !mono.is_empty() {
        capture.samples.lock().extend_from_slice(&mono);
    }
    let rms = if n > 0.0 { (sum / n).sqrt() } else { 0.0 };
    let level = (rms * 4.2).clamp(0.0, 1.0);
    let prev = f32::from_bits(level_bits.load(Ordering::Relaxed));
    let mixed = prev * 0.72 + level * 0.28;
    level_bits.store(mixed.to_bits(), Ordering::Relaxed);
}

pub fn peak_level(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |acc, s| acc.max(s.abs()))
}

pub fn normalize_quiet(samples: &[f32]) -> Vec<f32> {
    let peak = peak_level(samples);
    if peak < 0.002 || peak >= 0.55 {
        return samples.to_vec();
    }
    let gain = (0.72 / peak).min(24.0);
    samples.iter().map(|s| (s * gain).clamp(-1.0, 1.0)).collect()
}

pub fn write_wav_mono(path: &Path, samples: &[f32], sample_rate: u32) -> Result<(), String> {
    let samples_16k = resample(samples, sample_rate.max(1), 16_000);
    let mut pcm = Vec::with_capacity(samples_16k.len() * 2);
    for sample in samples_16k {
        let value = (sample.clamp(-1.0, 1.0) * 32767.0) as i16;
        pcm.extend_from_slice(&value.to_le_bytes());
    }
    let data_len = pcm.len() as u32;
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&16_000u32.to_le_bytes());
    out.extend_from_slice(&(16_000u32 * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(&pcm);
    fs::write(path, out).map_err(|e| e.to_string())
}

fn root_log_path(root: &Path) -> PathBuf {
    root.join("logs").join("stt-worker.log")
}

pub(crate) fn gui_script(name: &str) -> PathBuf {
    crate::paths::gui_script(name)
}

fn jarvis_root() -> PathBuf {
    crate::paths::project_root()
}

fn silero_model(root: &Path) -> Option<PathBuf> {
    let pack = crate::i18n::active();
    let listed = pack.list("voice", "silero_models");
    if !listed.is_empty() || !pack.source {
        return listed.iter().map(|m| pack.resolve(m)).find(|path| path.exists());
    }
    let dir = root.join("models").join("silero");
    ["v5_6_ru.pt", "v5_ru.pt", "v4_ru.pt"]
        .into_iter()
        .map(|name| dir.join(name))
        .find(|path| path.exists())
}

fn spk_python(root: &Path) -> Result<PathBuf, String> {
    let path = root.join(".venv-spk").join("Scripts").join("python.exe");
    if path.exists() {
        Ok(path)
    } else {
        Err("не найден Python для голоса Silero".into())
    }
}

pub(crate) fn voice_python(root: &Path) -> Result<PathBuf, String> {
    let path = root.join(".venv-voice").join("Scripts").join("python.exe");
    if path.exists() {
        Ok(path)
    } else {
        Err("не найден Python для распознавания речи".into())
    }
}

fn whisper_model(root: &Path) -> Result<PathBuf, String> {
    let pack = crate::i18n::active();
    let model = pack.text("recognition", "whisper_model").map(|m| pack.resolve(m)).filter(|m| m.exists())
        .unwrap_or_else(|| root.join("models").join("whisper").join("faster-whisper-small"));
    if model.exists() {
        Ok(model)
    } else {
        Err("не найдена локальная модель Whisper".into())
    }
}

pub(crate) fn vosk_model(root: &Path) -> Result<PathBuf, String> {
    let pack = crate::i18n::active();
    let model = match pack.text("recognition", "vosk_model") {
        Some(m) => pack.resolve(m),
        None if pack.source => root.join("models").join("vosk").join("vosk-model-small-ru-0.22"),
        None => return Err("не найдена локальная модель Vosk".into()),
    };
    if model.exists() {
        Ok(model)
    } else {
        Err("не найдена локальная модель Vosk".into())
    }
}

pub fn transcribe_wav(root: &Path, wav: &Path) -> Result<String, String> {
    transcribe_once(root, wav, None)
}

/// Разовое распознавание; `hint` просит подтвердить обращение по имени.
pub fn transcribe_once(root: &Path, wav: &Path, hint: Option<&str>) -> Result<String, String> {
    let python = voice_python(root)?;
    let model = whisper_model(root)?;
    let script = gui_script("stt_once.py");
    if !script.exists() {
        return Err("не найден скрипт распознавания речи".into());
    }
    let mut cmd = Command::new(python);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.arg(&script).arg(&model).arg(wav);
    if let Some(hint) = hint {
        cmd.arg(hint);
    }
    let output = cmd
        .env("JARVIS_ROOT", root)
        .env("JARVIS_LANG", crate::i18n::current())
        .env("JARVIS_STT_LANG", crate::i18n::active().stt_language())
        .env("PYTHONIOENCODING", "utf-8")
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(if err.trim().is_empty() {
            "распознавание речи не удалось".into()
        } else {
            err.trim().to_string()
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Строка из канала служебного процесса: чужая кодировка в выводе библиотек не обрывает чтение.
pub(crate) fn read_lossy(reader: &mut impl BufRead, line: &mut String) -> std::io::Result<usize> {
    let mut raw = Vec::new();
    let n = reader.read_until(b'\n', &mut raw)?;
    line.push_str(&String::from_utf8_lossy(&raw));
    Ok(n)
}

pub struct SttWorker {
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    stdout: Mutex<BufReader<ChildStdout>>,
}

impl SttWorker {
    pub fn start(root: &Path) -> Result<Self, String> {
        Self::start_with(root, "stt_worker.py", &whisper_model(root)?)
    }

    pub fn start_wake(root: &Path) -> Result<Self, String> {
        let model = match vosk_model(root) {
            Ok(model) => model,
            // Без модели Vosk обращение по имени слушает Whisper.
            Err(_) if crate::i18n::localized() => return Self::start(root),
            Err(err) => return Err(err),
        };
        Self::start_with(root, "wake_worker.py", &model)
    }

    fn start_with(root: &Path, script_name: &str, model: &Path) -> Result<Self, String> {
        let python = voice_python(root)?;
        let script = gui_script(script_name);
        if !script.exists() {
            return Err("не найден скрипт распознавания речи".into());
        }
        let mut cmd = Command::new(python);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .arg(&script)
            .arg(&model)
            .env("JARVIS_ROOT", root)
            .env("JARVIS_LANG", crate::i18n::current())
            .env("JARVIS_STT_LANG", crate::i18n::active().stt_language())
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUNBUFFERED", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        if let Some(stderr) = child.stderr.take() {
            let log_path = root_log_path(root);
            thread::spawn(move || {
                let log_path = log_path;
                let mut reader = BufReader::new(stderr);
                let mut line = String::new();
                while read_lossy(&mut reader, &mut line).ok().filter(|n| *n > 0).is_some() {
                    let _ = fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&log_path)
                        .and_then(|mut file| {
                            use std::io::Write;
                            file.write_all(line.as_bytes())
                        });
                    line.clear();
                }
            });
        }
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "не удалось открыть канал распознавания".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "не удалось открыть ответ распознавания".to_string())?;
        let mut reader = BufReader::new(stdout);
        let mut ready = String::new();
        let mut saw_ready = false;
        for _ in 0..40 {
            ready.clear();
            let read = read_lossy(&mut reader, &mut ready).map_err(|e| e.to_string())?;
            if read == 0 {
                break;
            }
            if ready.trim() == "READY" {
                saw_ready = true;
                break;
            }
        }
        if !saw_ready {
            let _ = child.kill();
            return Err("распознавание речи не запустилось".into());
        }
        Ok(Self {
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            stdout: Mutex::new(reader),
        })
    }

    pub fn transcribe(&self, wav: &Path) -> Result<String, String> {
        self.ask(&wav.display().to_string())
    }

    /// Подтверждает обращение, которое расслышал Vosk.
    pub fn confirm_wake(&self, hint: &str, wav: &Path) -> Result<String, String> {
        self.ask(&format!("{hint}\t{}", wav.display()))
    }

    fn ask(&self, request: &str) -> Result<String, String> {
        // Запрос и ответ идут парой, даже если распознавание просят из двух потоков.
        let mut stdin = self.stdin.lock();
        writeln!(stdin, "{request}").map_err(|e| e.to_string())?;
        stdin.flush().map_err(|e| e.to_string())?;
        let mut line = String::new();
        read_lossy(&mut *self.stdout.lock(), &mut line).map_err(|e| e.to_string())?;
        let text = line.trim().to_string();
        if let Some(err) = text.strip_prefix("ERR ") {
            Err(err.to_string())
        } else {
            Ok(text)
        }
    }
}

impl Drop for SttWorker {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin.get_mut(), "QUIT");
        let _ = self.stdin.get_mut().flush();
        let _ = self.child.get_mut().kill();
        let _ = self.child.get_mut().wait();
    }
}

const SILERO_VOICES: [&str; 5] = [
    "silero:aidar",
    "silero:eugene",
    "silero:baya",
    "silero:kseniya",
    "silero:xenia",
];

/// Голос из языкового пакета: `silero:<имя>` или `piper:<имя>`.
#[derive(Clone, Debug, PartialEq)]
pub struct PackVoice {
    pub id: String,
    pub label: String,
    pub model: Option<PathBuf>,
}

pub fn pack_voices() -> Vec<PackVoice> {
    let pack = crate::i18n::active();
    let Some(list) = pack.get("voice", "voices").as_array() else { return Vec::new() };
    list.iter().filter_map(|v| {
        let id = v["id"].as_str()?.to_string();
        let label = v["label"].as_str().unwrap_or(&id).to_string();
        let model = v["model"].as_str().map(|m| pack.resolve(m));
        Some(PackVoice { id, label, model })
    }).collect()
}

/// Установленные нейросетевые голоса текущего языка.
fn neural_voices() -> Vec<PackVoice> {
    let root = jarvis_root();
    let silero = silero_model(&root).is_some();
    let listed = pack_voices();
    if listed.is_empty() && !crate::i18n::localized() {
        return if silero { SILERO_VOICES.iter().map(|n| PackVoice { id: n.to_string(), label: n.to_string(), model: None }).collect() } else { Vec::new() };
    }
    listed.into_iter().filter(|v| {
        if v.id.starts_with("silero:") {
            silero
        } else if v.id.starts_with("piper:") {
            v.model.as_ref().is_some_and(|m| m.is_file())
        } else {
            false
        }
    }).collect()
}

fn is_neural(voice: &str) -> bool {
    voice.starts_with("silero:") || voice.starts_with("piper:")
}

struct SileroWorker {
    key: String,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for SileroWorker {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "QUIT");
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn silero_slot() -> &'static Mutex<Option<SileroWorker>> {
    static SLOT: OnceLock<Mutex<Option<SileroWorker>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn worker_key(voice: &str) -> String {
    if voice.starts_with("piper:") { voice.to_string() } else { format!("silero@{}", crate::i18n::current()) }
}

fn start_silero_worker(voice: &str) -> Result<SileroWorker, String> {
    let root = jarvis_root();
    let piper = voice.starts_with("piper:");
    let model = if piper {
        pack_voices().into_iter().find(|v| v.id == voice).and_then(|v| v.model).filter(|m| m.is_file())
    } else {
        silero_model(&root)
    };
    let Some(model) = model else {
        return Err("не найдена модель Silero".into());
    };
    let python = if piper { voice_python(&root)? } else { spk_python(&root)? };
    let script = gui_script(if piper { "piper_worker.py" } else { "silero_worker.py" });
    if !script.exists() {
        return Err("не найден скрипт голоса Silero".into());
    }
    let mut cmd = Command::new(python);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .arg(&script)
        .env("JARVIS_TTS_MODEL", &model)
        .env("JARVIS_LANG", crate::i18n::current())
        .env("JARVIS_ROOT", &root)
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUNBUFFERED", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let stdin = child.stdin.take().ok_or("нет stdin голоса")?;
    let stdout = child.stdout.take().ok_or("нет stdout голоса")?;
    if let Some(stderr) = child.stderr.take() {
        thread::spawn(move || {
            let reader = BufReader::new(stderr);
            let mut reader = reader;
            let _ = std::io::copy(&mut reader, &mut std::io::sink());
        });
    }
    let mut stdout = BufReader::new(stdout);
    let started = std::time::Instant::now();
    loop {
        if started.elapsed() > Duration::from_secs(90) {
            let _ = child.kill();
            return Err("голос Silero не успел загрузиться".into());
        }
        let mut line = String::new();
        match read_lossy(&mut stdout, &mut line) {
            Ok(0) => return Err("голос Silero остановился при загрузке".into()),
            Ok(_) if line.trim() == "READY" => break,
            Ok(_) => {}
            Err(err) => return Err(err.to_string()),
        }
    }
    Ok(SileroWorker {
        key: worker_key(voice),
        child,
        stdin,
        stdout,
    })
}

/// Итог синтеза с интонацией: темп уже учтён, паузы добавляет проигрыватель.
#[derive(Debug, Default, PartialEq)]
struct Styled {
    before_ms: u32,
    after_ms: u32,
    emph: bool,
    excl: bool,
    /// Только счётчики и типы фраз, без текста.
    summary: String,
}

/// `OK styled <до> <после> q=… e=… x=… t=…`. `None` — фраза синтезирована обычным текстом.
fn parse_styled(line: &str) -> Option<Styled> {
    let mut parts = line.strip_prefix("OK styled ")?.split_whitespace();
    let before_ms = parts.next()?.parse::<u32>().ok()?.min(600);
    let after_ms = parts.next()?.parse::<u32>().ok()?.min(600);
    let rest: Vec<&str> = parts.collect();
    let used = |key: &str| rest.iter().any(|p| p.strip_prefix(key).is_some_and(|v| v != "0"));
    Some(Styled { before_ms, after_ms, emph: used("e="), excl: used("x="), summary: rest.join(" ") })
}

fn synthesize_silero(text: &str, path: &Path, speaker: &str, style: serde_json::Value) -> Result<Option<Styled>, String> {
    let mut slot = silero_slot().lock();
    if slot.as_ref().is_some_and(|w| w.key != worker_key(speaker)) {
        *slot = None;
    }
    if slot.is_none() {
        *slot = Some(start_silero_worker(speaker)?);
    }
    let worker = slot.as_mut().ok_or("голос Silero недоступен")?;
    let speaker = speaker.strip_prefix("silero:").unwrap_or(speaker);
    let payload = serde_json::json!({"text": text, "speaker": speaker, "out": path.display().to_string(), "style": style}).to_string();
    let mut raw = Vec::new();
    let io = writeln!(worker.stdin, "{payload}")
        .and_then(|_| worker.stdin.flush())
        .and_then(|_| worker.stdout.read_until(b'\n', &mut raw));
    let line = String::from_utf8_lossy(&raw).trim().to_string();
    if io.is_ok() && (line == "OK" || line.starts_with("OK ")) && path.exists() {
        return Ok(parse_styled(&line));
    }
    if io.is_ok() && line.starts_with("ERR") {
        // Синтезатор жив, не подошла только эта фраза.
        return Err(line);
    }
    *slot = None;
    Err("синтез Silero не удался".into())
}

/// Код культуры для системных голосов Windows, только безопасные символы.
fn sapi_culture() -> String {
    let pack = crate::i18n::active();
    if pack.source {
        return String::new();
    }
    let code = pack.text("voice", "culture").unwrap_or(&pack.id);
    code.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect()
}

pub fn list_tts_voices() -> Vec<String> {
    let neural = neural_voices();
    if !neural.is_empty() {
        return neural.into_iter().map(|v| v.id).collect();
    }
    let culture = sapi_culture();
    let filter = if culture.is_empty() { String::new() } else {
        let lang = culture.split('-').next().unwrap_or("");
        format!(" | Where-Object {{ $_.VoiceInfo.Culture.TwoLetterISOLanguageName -eq '{lang}' }}")
    };
    let script = format!("[Console]::OutputEncoding = [Text.Encoding]::UTF8; Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; $s.GetInstalledVoices(){filter} | ForEach-Object {{ $_.VoiceInfo.Name }}; $s.Dispose()");
    let script = script.as_str();
    let mut cmd = Command::new("powershell");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let output = cmd
        .args(["-NoProfile", "-Command", script])
        .output();
    let Ok(output) = output else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

/// Журнал озвучки и перебивания: только события и длительности, без текста и звука.
pub fn voice_log(line: &str) {
    let dir = jarvis_root().join("logs");
    let path = dir.join("voice.log");
    if fs::metadata(&path).map(|m| m.len() > 2_000_000).unwrap_or(false) {
        let _ = fs::rename(&path, dir.join("voice.old.log"));
    }
    let _ = fs::OpenOptions::new().create(true).append(true).open(path).and_then(|mut f| {
        writeln!(f, "{} {line}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"))
    });
}

pub fn warm_up_voice(voice: Option<String>) {
    thread::spawn(move || {
        let voices = neural_voices();
        let mut slot = silero_slot().lock();
        let Some(pick) = voices.iter().find(|v| Some(&v.id) == voice.as_ref()).or(voices.first()) else {
            *slot = None;
            return;
        };
        if slot.as_ref().is_some_and(|w| w.key != worker_key(&pick.id)) {
            *slot = None;
        }
        if slot.is_none() {
            *slot = start_silero_worker(&pick.id).ok();
        }
    });
}

/// Звук, ушедший в колонки, в 16 кГц: опора для защиты от эха.
fn played_tap() -> &'static Mutex<Vec<f32>> {
    static TAP: OnceLock<Mutex<Vec<f32>>> = OnceLock::new();
    TAP.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn clear_played() {
    played_tap().lock().clear();
}

pub fn take_played(len: usize) -> Vec<f32> {
    let mut tap = played_tap().lock();
    // Не даём опоре отставать от микрофона.
    if tap.len() > len + 4800 {
        let extra = tap.len() - len - 1600;
        tap.drain(..extra);
    }
    let n = len.min(tap.len());
    let mut out: Vec<f32> = tap.drain(..n).collect();
    out.resize(len, 0.0);
    out
}

#[derive(Default)]
struct Progress {
    source: String,
    /// Конец последней полностью прозвучавшей фразы.
    finished: usize,
    current: Option<crate::speech::Chunk>,
    started: bool,
    queued: usize,
    played: usize,
    seconds: f32,
}

struct SpeechShared {
    stop: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
    active: AtomicBool,
    closed: AtomicBool,
    cursor: Arc<AtomicUsize>,
    length: Arc<AtomicUsize>,
    progress: Mutex<Progress>,
}

struct Piece {
    chunk: crate::speech::Chunk,
    phrase: crate::speech::Phrase,
}

struct Ready {
    chunk: crate::speech::Chunk,
    wav: WavPcm,
    play_rate: i32,
    /// Паузы вокруг фразы в миллисекундах; в долю услышанного не входят.
    before_ms: u32,
    after_ms: u32,
}

/// Очередь озвучки одного ответа: фразы добавляются по мере генерации.
pub struct Speech {
    shared: Arc<SpeechShared>,
    tx: std::sync::mpsc::Sender<Option<Piece>>,
    fed: usize,
    /// Пропущенный кусок (например, шапка таблицы) открывал новый абзац.
    gap: bool,
    level_bits: Arc<AtomicU32>,
}

impl Speech {
    pub fn start(level_bits: Arc<AtomicU32>, device: Option<String>, voice: Option<String>, rate: i32, emotion: &str) -> Self {
        let emotion = emotion.to_string();
        let shared = Arc::new(SpeechShared {
            stop: Arc::new(AtomicBool::new(false)),
            pause: Arc::new(AtomicBool::new(false)),
            active: AtomicBool::new(true),
            closed: AtomicBool::new(false),
            cursor: Arc::new(AtomicUsize::new(0)),
            length: Arc::new(AtomicUsize::new(0)),
            progress: Mutex::default(),
        });
        let (tx, rx) = std::sync::mpsc::channel::<Option<Piece>>();
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Ready>(2);
        let synth = shared.clone();
        thread::spawn(move || {
            let voices = neural_voices();
            let speaker = voices.iter().find(|v| Some(&v.id) == voice.as_ref()).or(voices.first()).map(|v| v.id.clone()).unwrap_or_default();
            let mut silero = !speaker.is_empty();
            let idle = AtomicU32::new(0);
            let mut moderation = crate::speech::Moderation::default();
            while let Ok(Some(piece)) = rx.recv() {
                if synth.stop.load(Ordering::Relaxed) {
                    break;
                }
                let path = std::env::temp_dir().join(format!("elfin-rs-tts-{}.wav", uuid::Uuid::new_v4()));
                let mut wav = None;
                let mut play_rate = 0;
                let (mut before_ms, mut after_ms) = (0, 125);
                let p = &piece.phrase;
                if silero {
                    let allow = moderation.ask(p);
                    let style = serde_json::json!({
                        "emotion": emotion, "rate": rate, "kind": p.kind.name(), "gap": p.gap && allow.index > 0,
                        "hint": p.hint, "emph": allow.emph, "excl": allow.excl, "index": allow.index, "last": p.last,
                    });
                    match synthesize_silero(&p.text, &path, &speaker, style) {
                        Ok(styled) => {
                            wav = read_wav(&path).ok();
                            match styled {
                                Some(s) => {
                                    moderation.used(allow.index, &emotion, s.emph, s.excl);
                                    (before_ms, after_ms) = (s.before_ms, s.after_ms);
                                    voice_log(&format!("tts styled {} {} pause={}+{}ms {}", emotion, p.kind.name(), s.before_ms, s.after_ms, s.summary));
                                }
                                None => {
                                    // Разметка не удалась: обычный синтез и прежний темп воспроизведения.
                                    play_rate = rate;
                                    voice_log("tts plain: фраза без интонации");
                                }
                            }
                        }
                        Err(err) if err.starts_with("ERR") => {
                            voice_log("tts skip: фраза не синтезирована");
                            let _ = fs::remove_file(&path);
                            continue;
                        }
                        Err(_) => silero = false,
                    }
                }
                if wav.is_none() && !synth.stop.load(Ordering::Relaxed) {
                    let name = voice.as_deref().filter(|v| !is_neural(v));
                    if synthesize_wav(&p.text, &path, &synth.stop, &idle, name, rate).is_ok() {
                        wav = read_wav(&path).ok();
                        play_rate = 0;
                        (before_ms, after_ms) = (0, 125);
                    }
                }
                let _ = fs::remove_file(&path);
                if synth.stop.load(Ordering::Relaxed) {
                    break;
                }
                if let Some(wav) = wav {
                    if ready_tx.send(Ready { chunk: piece.chunk, wav, play_rate, before_ms, after_ms }).is_err() {
                        break;
                    }
                }
            }
        });
        let play = shared.clone();
        let level = level_bits.clone();
        thread::spawn(move || {
            while let Ok(Ready { chunk, wav, play_rate, before_ms, after_ms }) = ready_rx.recv() {
                while play.pause.load(Ordering::Relaxed) && !play.stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(10));
                }
                if play.stop.load(Ordering::Relaxed) {
                    break;
                }
                let n = {
                    let mut p = play.progress.lock();
                    play.cursor.store(0, Ordering::Relaxed);
                    play.length.store(0, Ordering::Relaxed);
                    p.current = Some(chunk);
                    p.started = true;
                    p.played + 1
                };
                let speed = (1.0 + play_rate.clamp(-5, 5) as f32 * 0.08).clamp(0.6, 1.4);
                let secs = wav.samples.len() as f32 / (wav.sample_rate.max(1) as f32 * speed);
                let chars = {
                    let p = play.progress.lock();
                    p.source.get(chunk.start..chunk.end).map(|s| s.chars().count()).unwrap_or(0)
                };
                voice_log(&format!("tts play #{n} chars={chars} dur={secs:.2}s streaming={}", !play.closed.load(Ordering::Relaxed)));
                let result = play_wav(wav, device.as_deref(), &play, &level, play_rate, before_ms, after_ms);
                if play.stop.load(Ordering::Relaxed) {
                    break;
                }
                let mut p = play.progress.lock();
                p.current = None;
                p.finished = chunk.end;
                if result.is_ok() {
                    p.played += 1;
                    p.seconds += secs;
                    voice_log(&format!("tts done #{n}"));
                } else {
                    voice_log(&format!("tts error #{n}"));
                }
            }
            play.active.store(false, Ordering::Relaxed);
            if !play.stop.load(Ordering::Relaxed) {
                level.store(0.0f32.to_bits(), Ordering::Relaxed);
                let p = play.progress.lock();
                voice_log(&format!("tts finished played={} queued={} total={:.2}s", p.played, p.queued, p.seconds));
            }
        });
        Self { shared, tx, fed: 0, gap: false, level_bits }
    }

    /// Принимает весь накопленный текст ответа. `done` — ответ дописан.
    pub fn feed(&mut self, text: &str, done: bool) {
        if self.shared.closed.load(Ordering::Relaxed) {
            return;
        }
        {
            let mut p = self.shared.progress.lock();
            let fed = self.fed.min(p.source.len());
            if !text.starts_with(&p.source[..fed]) {
                // Модель начала ответ заново, например после вызова инструмента.
                self.fed = 0;
                p.finished = 0;
                p.current = None;
                p.started = false;
            }
            p.source = text.to_string();
        }
        for chunk in crate::speech::next_chunks(text, self.fed, done) {
            self.fed = chunk.end;
            let mut phrase = crate::speech::phrase(text, chunk, done);
            if phrase.text.is_empty() {
                self.gap |= phrase.gap;
                continue;
            }
            phrase.gap |= std::mem::take(&mut self.gap);
            self.shared.progress.lock().queued += 1;
            let _ = self.tx.send(Some(Piece { chunk, phrase }));
        }
        if done {
            self.close();
        }
    }

    pub fn close(&self) {
        if !self.shared.closed.swap(true, Ordering::Relaxed) {
            voice_log(&format!("tts input closed queued={}", self.shared.progress.lock().queued));
            let _ = self.tx.send(None);
        }
    }

    pub fn closed(&self) -> bool {
        self.shared.closed.load(Ordering::Relaxed)
    }

    /// Озвучка идёт или ждёт следующих фраз.
    pub fn active(&self) -> bool {
        self.shared.active.load(Ordering::Relaxed) && !self.shared.stop.load(Ordering::Relaxed)
    }

    /// Есть что произносить прямо сейчас.
    pub fn audible(&self) -> bool {
        self.active() && (self.closed() || self.shared.progress.lock().queued > 0)
    }

    pub fn pause(&self, on: bool) {
        self.shared.pause.store(on, Ordering::Relaxed);
        if on {
            self.level_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
        }
    }

    /// Текст, который успел прозвучать. `None` — звук ещё не начинался.
    pub fn spoken(&self) -> Option<String> {
        let p = self.shared.progress.lock();
        if !p.started {
            return None;
        }
        let len = self.shared.length.load(Ordering::Relaxed);
        let out = match p.current {
            Some(chunk) => {
                let share = if len == 0 { 0.0 } else { self.shared.cursor.load(Ordering::Relaxed) as f32 / len as f32 };
                crate::speech::spoken_prefix(&p.source, chunk, share)
            }
            None => p.source.get(..p.finished).unwrap_or("").trim().to_string(),
        };
        Some(out)
    }

    pub fn stop(&self) {
        if self.shared.stop.swap(true, Ordering::Relaxed) {
            return;
        }
        if self.shared.active.swap(false, Ordering::Relaxed) {
            let p = self.shared.progress.lock();
            voice_log(&format!("tts stopped played={} queued={}", p.played, p.queued));
            self.level_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
        }
        let _ = self.tx.send(None);
    }
}

impl Drop for Speech {
    fn drop(&mut self) {
        self.stop();
    }
}

/// PowerShell считает одинарной кавычкой и типографские апострофы.
fn ps_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out
}

fn synthesize_wav(
    text: &str,
    path: &Path,
    stop: &AtomicBool,
    level_bits: &AtomicU32,
    voice: Option<&str>,
    rate: i32,
) -> Result<(), String> {
    let escaped = ps_quote(text);
    let wav = ps_quote(&path.display().to_string());
    let rate = rate.clamp(-10, 10);
    let culture = sapi_culture();
    let voice_cmd = voice
        .filter(|name| !name.is_empty())
        .map(|name| format!("$s.SelectVoice('{}');", ps_quote(name)))
        .unwrap_or_else(|| if culture.is_empty() { String::new() } else {
            format!("try {{ $s.SelectVoiceByHints('NotSet', 'NotSet', 0, [Globalization.CultureInfo]'{culture}') }} catch {{}};")
        });
    let script = format!(
        "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; {voice_cmd} $s.Rate = {rate}; $s.SetOutputToWaveFile('{wav}'); $s.Speak('{escaped}'); $s.Dispose()"
    );
    let mut cmd = std::process::Command::new("powershell");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let child = cmd.args(["-NoProfile", "-Command", &script]).spawn();
    let Ok(mut child) = child else {
        return Err("не удалось запустить синтез речи".into());
    };
    let started = std::time::Instant::now();
    while started.elapsed() < Duration::from_secs(90) {
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            return Err("остановлено".into());
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() && path.exists() {
                    Ok(())
                } else {
                    Err("синтез речи не удался".into())
                };
            }
            Ok(None) => {
                let pulse = 0.16 + 0.07 * ((started.elapsed().as_secs_f32() * 2.1).sin() * 0.5 + 0.5);
                let prev = f32::from_bits(level_bits.load(Ordering::Relaxed));
                level_bits.store((prev * 0.7 + pulse * 0.3).to_bits(), Ordering::Relaxed);
                thread::sleep(Duration::from_millis(40));
            }
            Err(_) => return Err("синтез речи прерван".into()),
        }
    }
    let _ = child.kill();
    Err("синтез речи превысил время".into())
}

struct WavPcm {
    sample_rate: u32,
    samples: Vec<f32>,
}

fn read_wav(path: &Path) -> Result<WavPcm, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("неверный WAV".into());
    }
    let mut offset = 12;
    let mut sample_rate = 22050u32;
    let mut channels = 1u16;
    let mut bits = 16u16;
    let mut format = 1u16;
    let mut data: Option<&[u8]> = None;
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let start = offset + 8;
        let end = (start + size).min(bytes.len());
        if id == b"fmt " && size >= 16 {
            format = u16::from_le_bytes(bytes[start..start + 2].try_into().unwrap());
            channels = u16::from_le_bytes(bytes[start + 2..start + 4].try_into().unwrap());
            sample_rate = u32::from_le_bytes(bytes[start + 4..start + 8].try_into().unwrap());
            bits = u16::from_le_bytes(bytes[start + 14..start + 16].try_into().unwrap());
        } else if id == b"data" {
            data = Some(&bytes[start..end]);
        }
        offset = start + size + (size % 2);
    }
    let data = data.ok_or_else(|| "в WAV нет данных".to_string())?;
    let channels = channels.max(1) as usize;
    let mut samples = Vec::new();
    match (format, bits) {
        (1, 16) => {
            for frame in data.chunks_exact(2 * channels) {
                let mut acc = 0.0;
                for ch in 0..channels {
                    let i = ch * 2;
                    let v = i16::from_le_bytes([frame[i], frame[i + 1]]) as f32 / 32768.0;
                    acc += v;
                }
                samples.push(acc / channels as f32);
            }
        }
        (3, 32) => {
            for frame in data.chunks_exact(4 * channels) {
                let mut acc = 0.0;
                for ch in 0..channels {
                    let i = ch * 4;
                    let v = f32::from_le_bytes(frame[i..i + 4].try_into().unwrap());
                    acc += v;
                }
                samples.push(acc / channels as f32);
            }
        }
        _ => return Err("формат WAV не поддержан".into()),
    }
    Ok(WavPcm {
        sample_rate,
        samples,
    })
}

fn resample(samples: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if samples.is_empty() || src_rate == 0 || dst_rate == 0 || src_rate == dst_rate {
        return samples.to_vec();
    }
    let ratio = src_rate as f32 / dst_rate as f32;
    let out_len = ((samples.len() as f32) / ratio).ceil() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f32 * ratio;
        let i0 = pos.floor() as usize;
        let i1 = (i0 + 1).min(samples.len() - 1);
        let t = pos - i0 as f32;
        let s0 = samples[i0.min(samples.len() - 1)];
        let s1 = samples[i1];
        out.push(s0 + (s1 - s0) * t);
    }
    out
}

fn play_wav(
    wav: WavPcm,
    device_name: Option<&str>,
    shared: &Arc<SpeechShared>,
    level_bits: &Arc<AtomicU32>,
    rate: i32,
    before_ms: u32,
    after_ms: u32,
) -> Result<(), String> {
    let device = find_device(false, device_name).or_else(|_| find_device(false, None))?;
    let config = device
        .default_output_config()
        .map_err(|e| e.to_string())?;
    let channels = config.channels() as usize;
    let out_rate = config.sample_rate().0;
    let speed = (1.0 + rate.clamp(-5, 5) as f32 * 0.08).clamp(0.6, 1.4);
    let sped_rate = ((wav.sample_rate as f32) * speed).round().max(8000.0) as u32;
    let silence = |ms: u32| out_rate as usize * ms as usize / 1000;
    let mut samples = vec![0.0f32; silence(before_ms)];
    samples.extend(resample(&wav.samples, sped_rate, out_rate));
    let voiced = samples.len();
    // Пауза после фразы; заодно её конец успевает выйти из буфера устройства.
    samples.extend(std::iter::repeat(0.0).take(silence(after_ms.max(100))));
    shared.length.store(voiced, Ordering::Relaxed);
    let samples = Arc::new(samples);
    let done = Arc::new(AtomicBool::new(false));
    let err_fn = |err| eprintln!("out: {err}");
    let mut out = Output { samples, shared: shared.clone(), done: done.clone(), level: level_bits.clone(), channels, rate: out_rate, phase: 0.0 };
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => device
            .build_output_stream(&config.into(), move |data: &mut [f32], _| out.write(data), err_fn, None)
            .map_err(|e| e.to_string())?,
        cpal::SampleFormat::I16 => device
            .build_output_stream(
                &config.into(),
                move |data: &mut [i16], _| {
                    let mut tmp = vec![0.0f32; data.len()];
                    out.write(&mut tmp);
                    for (dst, src) in data.iter_mut().zip(tmp) {
                        *dst = (src.clamp(-1.0, 1.0) * 32767.0) as i16;
                    }
                },
                err_fn,
                None,
            )
            .map_err(|e| e.to_string())?,
        _ => return Err("формат вывода не поддержан".into()),
    };
    stream.play().map_err(|e| e.to_string())?;
    let mut seen = (0usize, std::time::Instant::now());
    while !done.load(Ordering::Relaxed) && !shared.stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(10));
        let at = shared.cursor.load(Ordering::Relaxed);
        if at != seen.0 || shared.pause.load(Ordering::Relaxed) {
            seen = (at, std::time::Instant::now());
        } else if seen.1.elapsed() > Duration::from_secs(5) {
            return Err("устройство вывода не отвечает".into());
        }
    }
    drop(stream);
    Ok(())
}

struct Output {
    samples: Arc<Vec<f32>>,
    shared: Arc<SpeechShared>,
    done: Arc<AtomicBool>,
    level: Arc<AtomicU32>,
    channels: usize,
    rate: u32,
    phase: f32,
}

impl Output {
    fn write(&mut self, data: &mut [f32]) {
        if self.shared.stop.load(Ordering::Relaxed) || self.shared.pause.load(Ordering::Relaxed) {
            data.fill(0.0);
            if self.shared.stop.load(Ordering::Relaxed) {
                self.done.store(true, Ordering::Relaxed);
            } else {
                self.level.store(0.0f32.to_bits(), Ordering::Relaxed);
            }
            return;
        }
        let begin = self.shared.cursor.load(Ordering::Relaxed);
        let mut pos = begin;
        let mut sum = 0.0;
        let mut n = 0.0;
        for frame in data.chunks_mut(self.channels.max(1)) {
            let sample = if pos < self.samples.len() {
                pos += 1;
                self.samples[pos - 1]
            } else {
                0.0
            };
            frame.fill(sample);
            sum += sample * sample;
            n += 1.0;
        }
        self.shared.cursor.store(pos, Ordering::Relaxed);
        if let Some(mut tap) = played_tap().try_lock() {
            let step = self.rate as f32 / 16_000.0;
            let block = &self.samples[begin..pos];
            while (self.phase as usize) < block.len() {
                tap.push(block[self.phase as usize]);
                self.phase += step;
            }
            self.phase = (self.phase - block.len() as f32).max(0.0);
            if tap.len() > 32_000 {
                let extra = tap.len() - 16_000;
                tap.drain(..extra);
            }
        }
        if pos >= self.samples.len() {
            self.done.store(true, Ordering::Relaxed);
        }
        let rms = if n > 0.0 { (sum / n).sqrt() } else { 0.0 };
        let level = (rms * 3.4).clamp(0.0, 1.0);
        let prev = f32::from_bits(self.level.load(Ordering::Relaxed));
        self.level.store((prev * 0.78 + level * 0.22).to_bits(), Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styled_reply_is_parsed() {
        let s = parse_styled("OK styled 250 300 q=0 e=1 x=0 t=st").unwrap();
        assert_eq!((s.before_ms, s.after_ms, s.emph, s.excl), (250, 300, true, false));
        assert_eq!(parse_styled("OK styled 0 9999 q=1").unwrap().after_ms, 600);
        assert_eq!(parse_styled("OK plain"), None);
        assert_eq!(parse_styled("OK"), None);
        assert_eq!(parse_styled("OK styled x"), None);
    }
}
