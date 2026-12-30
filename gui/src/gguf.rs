//! Сведения о GGUF-модели до запуска: поддержка инструментов и потребность в памяти.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

const MIB: u64 = 1024 * 1024;
/// Размеры контекста, которые предлагаются пользователю.
pub const CONTEXTS: [u32; 8] = [2048, 4096, 6144, 8192, 12288, 16384, 24576, 32768];
/// Ниже этого контекста описание инструментов не оставляет места для переписки.
pub const MIN_TOOL_CTX: u32 = 5120;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub arch: String,
    pub tools: bool,
    pub trained_ctx: u32,
    /// Веса, которые должны лежать в памяти.
    pub weights_mib: u64,
    /// Байт кэша внимания на один токен контекста.
    pub kv_per_token: u64,
    pub catalog: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Problem {
    Broken,
    NotChat,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Memory {
    pub vram_mib: u64,
    pub ram_mib: u64,
}

impl Memory {
    /// Та же оценка, что в scripts\Start.ps1: пятая часть ОЗУ остаётся системе.
    pub fn available(&self) -> u64 {
        self.vram_mib + self.ram_mib * 4 / 5
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    pub ctx: u32,
    pub need_mib: u64,
    pub avail_mib: u64,
    /// Предлагаемый меньший контекст и поместится ли с ним модель.
    pub smaller: Option<(u32, bool)>,
}

impl Fit {
    pub fn ok(&self) -> bool {
        self.avail_mib == 0 || self.need_mib <= self.avail_mib
    }
}

impl Info {
    pub fn need_mib(&self, ctx: u32) -> u64 {
        let kv = self.kv_per_token.saturating_mul(ctx as u64) / MIB;
        self.weights_mib + kv + 512 + ctx as u64 / 64
    }

    pub fn fit(&self, ctx: u32, mem: Memory) -> Fit {
        let mut fit = Fit { ctx, need_mib: self.need_mib(ctx), avail_mib: mem.available(), smaller: None };
        if !fit.ok() {
            let lower: Vec<u32> = CONTEXTS.iter().copied().filter(|c| *c < ctx).collect();
            fit.smaller = match lower.iter().rev().find(|c| self.need_mib(**c) <= fit.avail_mib) {
                Some(c) => Some((*c, true)),
                None => lower.iter().rev().find(|c| **c <= ctx / 2).or(lower.first()).map(|c| (*c, false)),
            };
        }
        fit
    }

    /// Контекст, с которым Start.ps1 запустит модель без ручной настройки.
    pub fn default_ctx(&self, profile_ctx: u32, mem: Memory) -> u32 {
        let mut ctx = profile_ctx;
        if !self.catalog && self.trained_ctx >= 512 {
            ctx = ctx.min(self.trained_ctx);
        }
        if mem.ram_mib > 0 {
            if mem.vram_mib < 6000 {
                ctx = ctx.min(8192);
            } else if mem.vram_mib < 10000 {
                ctx = ctx.min(10240);
            }
        }
        ctx
    }

    pub fn contexts(&self) -> Vec<u32> {
        CONTEXTS.iter().copied().filter(|c| self.trained_ctx < 512 || *c <= self.trained_ctx).collect()
    }
}

fn has_word(text: &str, word: &str) -> bool {
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(word).any(|(i, _)| {
        !text[..i].chars().next_back().is_some_and(ident) && !text[i + word.len()..].chars().next().is_some_and(ident)
    })
}

/// Шаблон чата умеет принимать список инструментов. Совпадает с local_model.py.
pub fn template_supports_tools(template: &str) -> bool {
    let low = template.to_lowercase();
    ["tools", "tool_calls", "available_tools"].iter().any(|w| has_word(&low, w))
}

/// Поддержка инструментов у запущенного llama-server по ответу /props.
pub fn props_tools(props: &Value) -> Option<bool> {
    let caps = &props["chat_template_caps"];
    if let Some(tools) = caps["supports_tools"].as_bool() {
        return Some(tools && caps["supports_tool_calls"].as_bool() != Some(false));
    }
    if props["chat_template_tool_use"].as_str().is_some_and(|t| !t.is_empty()) {
        return Some(true);
    }
    props["chat_template"].as_str().map(template_supports_tools)
}

// ---------- Чтение заголовка ----------

enum Val {
    Int(i64),
    Str(String),
    Arr(Vec<i64>),
}

struct Reader {
    r: BufReader<File>,
    pos: u64,
    len: u64,
}

type Res<T> = Result<T, Problem>;

fn size_of(t: u32) -> u64 {
    match t {
        0 | 1 | 7 => 1,
        2 | 3 => 2,
        4 | 5 | 6 => 4,
        10 | 11 | 12 => 8,
        _ => 0,
    }
}

impl Reader {
    fn bytes<const N: usize>(&mut self) -> Res<[u8; N]> {
        let mut b = [0u8; N];
        self.r.read_exact(&mut b).map_err(|_| Problem::Broken)?;
        self.pos += N as u64;
        Ok(b)
    }
    fn u32(&mut self) -> Res<u32> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }
    fn u64(&mut self) -> Res<u64> {
        Ok(u64::from_le_bytes(self.bytes()?))
    }
    fn skip(&mut self, n: u64) -> Res<()> {
        if n > self.len.saturating_sub(self.pos) {
            return Err(Problem::Broken);
        }
        self.r.seek_relative(n as i64).map_err(|_| Problem::Broken)?;
        self.pos += n;
        Ok(())
    }
    fn string(&mut self) -> Res<String> {
        let n = self.u64()?;
        if n > 16 * MIB || n > self.len.saturating_sub(self.pos) {
            return Err(Problem::Broken);
        }
        let mut b = vec![0u8; n as usize];
        self.r.read_exact(&mut b).map_err(|_| Problem::Broken)?;
        self.pos += n;
        Ok(String::from_utf8_lossy(&b).into_owned())
    }
    fn int(&mut self, t: u32) -> Res<i64> {
        Ok(match t {
            0 | 7 => self.bytes::<1>()?[0] as i64,
            1 => self.bytes::<1>()?[0] as i8 as i64,
            2 => u16::from_le_bytes(self.bytes()?) as i64,
            3 => i16::from_le_bytes(self.bytes()?) as i64,
            4 => self.u32()? as i64,
            5 => self.u32()? as i32 as i64,
            10 | 11 => self.u64()? as i64,
            _ => {
                self.skip(size_of(t))?;
                0
            }
        })
    }
    fn skip_val(&mut self, t: u32, depth: u32) -> Res<()> {
        match t {
            8 => {
                let n = self.u64()?;
                self.skip(n)
            }
            9 => {
                let (at, n) = (self.u32()?, self.u64()?);
                let s = size_of(at);
                if s > 0 {
                    return self.skip(n.checked_mul(s).ok_or(Problem::Broken)?);
                }
                if depth > 4 {
                    return Err(Problem::Broken);
                }
                for _ in 0..n {
                    self.skip_val(at, depth + 1)?;
                }
                Ok(())
            }
            _ if size_of(t) > 0 => self.skip(size_of(t)),
            _ => Err(Problem::Broken),
        }
    }
}

struct Header {
    kv: HashMap<String, Val>,
    total: u64,
    lazy: u64,
}

fn wanted(key: &str) -> bool {
    !key.starts_with("tokenizer.") || key.starts_with("tokenizer.chat_template")
}

fn header(path: &Path) -> Res<Header> {
    let file = File::open(path).map_err(|_| Problem::Broken)?;
    let len = file.metadata().map_err(|_| Problem::Broken)?.len();
    let mut r = Reader { r: BufReader::with_capacity(1 << 20, file), pos: 0, len };
    if &r.bytes::<4>()? != b"GGUF" {
        return Err(Problem::Broken);
    }
    let version = r.u32()?;
    if !(2..=3).contains(&version) {
        return Err(Problem::Broken);
    }
    let (tensors, count) = (r.u64()?, r.u64()?);
    if tensors > 1_000_000 || count > 1_000_000 {
        return Err(Problem::Broken);
    }
    let mut kv = HashMap::new();
    for _ in 0..count {
        let key = r.string()?;
        let t = r.u32()?;
        if !wanted(&key) || key.starts_with("quantize.") {
            r.skip_val(t, 0)?;
            continue;
        }
        let val = match t {
            8 => Val::Str(r.string()?),
            9 => {
                let start = r.pos;
                let (at, n) = (r.u32()?, r.u64()?);
                if size_of(at) > 0 && n <= 4096 {
                    let mut items = Vec::with_capacity(n as usize);
                    for _ in 0..n {
                        items.push(r.int(at)?);
                    }
                    Val::Arr(items)
                } else {
                    r.r.seek(SeekFrom::Start(start)).map_err(|_| Problem::Broken)?;
                    r.pos = start;
                    r.skip_val(9, 0)?;
                    continue;
                }
            }
            _ if size_of(t) > 0 => Val::Int(r.int(t)?),
            _ => return Err(Problem::Broken),
        };
        kv.insert(key, val);
    }
    let mut list = Vec::with_capacity(tensors as usize);
    for _ in 0..tensors {
        let name = r.string()?;
        let dims = r.u32()?;
        if dims > 8 {
            return Err(Problem::Broken);
        }
        r.skip(8 * dims as u64 + 4)?;
        list.push((r.u64()?, name.starts_with("per_layer_token_embd")));
    }
    let align = match kv.get("general.alignment") {
        Some(Val::Int(a)) if *a > 0 && *a <= 1 << 20 => *a as u64,
        _ => 32,
    };
    let data = len.saturating_sub(r.pos.div_ceil(align) * align);
    list.sort_by_key(|t| t.0);
    let (mut total, mut lazy) = (0, 0);
    for (i, (off, is_lazy)) in list.iter().enumerate() {
        let end = list.get(i + 1).map_or(data, |t| t.0).min(data);
        let n = end.saturating_sub(*off);
        total += n;
        if *is_lazy {
            lazy += n;
        }
    }
    Ok(Header { kv, total, lazy })
}

impl Header {
    fn s(&self, key: &str) -> &str {
        match self.kv.get(key) {
            Some(Val::Str(s)) => s,
            _ => "",
        }
    }
    fn n(&self, key: &str) -> u64 {
        match self.kv.get(key) {
            Some(Val::Int(v)) => (*v).max(0) as u64,
            Some(Val::Arr(a)) => a.iter().copied().max().unwrap_or(0).max(0) as u64,
            _ => 0,
        }
    }
    fn arr(&self, key: &str) -> Option<&[i64]> {
        match self.kv.get(key) {
            Some(Val::Arr(a)) => Some(a),
            _ => None,
        }
    }
}

/// `name-00001-of-00003.gguf` → (основа, номер, всего).
pub fn split_part(name: &str) -> Option<(&str, u32, u32)> {
    let stem = name.get(..name.len().checked_sub(5)?)?;
    let (head, total) = stem.rsplit_once("-of-")?;
    let (base, part) = head.rsplit_once('-')?;
    let digits = |s: &str| s.len() == 5 && s.bytes().all(|b| b.is_ascii_digit());
    (digits(part) && digits(total)).then(|| (base, part.parse().unwrap_or(0), total.parse().unwrap_or(0)))
}

/// Для модели из частей возвращает первую часть.
pub fn first_part(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match split_part(&name) {
        Some((base, part, total)) if part != 1 => {
            let first = path.with_file_name(format!("{base}-00001-of-{total:05}.gguf"));
            if first.is_file() { first } else { path.to_path_buf() }
        }
        _ => path.to_path_buf(),
    }
}

/// Общий размер файла модели вместе с остальными частями.
pub fn total_bytes(path: &Path) -> u64 {
    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match split_part(&name) {
        Some((base, _, total)) => (1..=total.min(999)).map(|i| size(&path.with_file_name(format!("{base}-{i:05}-of-{total:05}.gguf")))).sum(),
        None => size(path),
    }
}

const NOT_CHAT: [&str; 12] = ["clip", "bert", "nomic-bert", "nomic-bert-moe", "jina-bert-v2", "jina-bert-v3", "modern-bert", "neo-bert", "t5encoder", "wavtokenizer-dec", "gemma-embedding", "eurobert"];

pub fn read(path: &Path, catalog: bool) -> Result<Info, Problem> {
    let h = header(path)?;
    let arch = h.s("general.architecture").to_string();
    let kind = h.s("general.type");
    if NOT_CHAT.contains(&arch.as_str()) || matches!(kind, "mmproj" | "adapter" | "projector") || h.kv.contains_key(&format!("{arch}.pooling_type")) {
        return Err(Problem::NotChat);
    }
    if arch.is_empty() {
        return Err(Problem::Broken);
    }
    let k = |name: &str| format!("{arch}.{name}");
    let layers = h.n(&k("block_count")).saturating_sub(h.n(&k("nextn_predict_layers"))).min(4096);
    let heads = h.n(&k("attention.head_count"));
    let embd = h.n(&k("embedding_length"));
    let head_dim = if heads > 0 { embd / heads } else { 0 };
    let or = |v: u64, d: u64| if v > 0 { v } else { d };
    let key_len = or(h.n(&k("attention.key_length")), head_dim).min(1 << 16);
    let val_len = or(h.n(&k("attention.value_length")), key_len).min(1 << 16);
    let kv_key = k("attention.head_count_kv");
    let kv_heads = or(h.n(&kv_key), heads).min(4096);
    let per_layer = h.arr(&kv_key);
    let recurrent = h.arr(&k("attention.recurrent_layers"));
    let interval = h.n(&k("full_attention_interval"));
    let mut kv_sum = 0u64;
    for i in 0..layers as usize {
        if recurrent.is_some_and(|r| r.get(i).is_some_and(|v| *v != 0)) {
            continue;
        }
        if recurrent.is_none() && interval > 1 && (i as u64 + 1) % interval != 0 {
            continue;
        }
        kv_sum += per_layer.map_or(kv_heads, |a| a.get(i).copied().unwrap_or(0).clamp(0, 4096) as u64);
    }
    // Кэш хранится в f16: по два байта на число.
    let mut kv_per_token = kv_sum * (key_len + val_len) * 2;
    if layers == 0 || (heads == 0 && kv_heads == 0 && !arch.contains("mamba") && !arch.contains("rwkv")) {
        kv_per_token = 64 * 1024;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut weights = if h.total > 0 { h.total } else { std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) };
    if h.lazy > 1024 * MIB {
        weights -= h.lazy;
    }
    if split_part(&name).is_some() {
        weights += total_bytes(path).saturating_sub(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0));
    }
    let tools = catalog || !h.s("tokenizer.chat_template.tool_use").is_empty() || template_supports_tools(h.s("tokenizer.chat_template"));
    Ok(Info {
        tools,
        trained_ctx: h.n(&k("context_length")).min(u32::MAX as u64) as u32,
        weights_mib: weights / MIB,
        kv_per_token,
        catalog,
        arch,
    })
}

fn manifest(root: &Path) -> Value {
    read_json(&root.join("manifest.json"))
}

pub fn read_json(path: &Path) -> Value {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or(Value::Null)
}

pub fn in_catalog(root: &Path, path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    manifest(root)["llm_catalog"].as_array().is_some_and(|c| c.iter().any(|e| e["model"]["file"].as_str().is_some_and(|f| f.eq_ignore_ascii_case(&name))))
}

pub fn profile_ctx(root: &Path, profile: &str) -> u32 {
    read_json(&root.join("config").join("profiles.json"))[profile]["ctx"].as_u64().filter(|c| *c > 0).unwrap_or(14336) as u32
}

/// Память компьютера из последнего плана запуска.
pub fn planned_memory(root: &Path) -> Option<Memory> {
    let plan = crate::paths::launch_plan(root)?;
    let ram_mib = plan["ram_mib"].as_u64().filter(|v| *v > 0)?;
    Some(Memory { vram_mib: plan["vram_mib"].as_u64().unwrap_or(0), ram_mib })
}

/// До первого запуска память определяется теми же правилами, что в Start.ps1.
pub fn detect_memory(root: &Path) -> Memory {
    let quote = |p: PathBuf| format!("'{}'", p.display().to_string().replace('\'', "''"));
    let scripts = root.join("scripts");
    let code = format!(
        ". {}; . {}; $h = Get-JarvisHardware -Root {}; Write-Output \"MEM=$($h.VramMiB),$($h.RamMiB)\"",
        quote(scripts.join("common.ps1")),
        quote(scripts.join("hardware.ps1")),
        quote(root.to_path_buf())
    );
    let mut cmd = std::process::Command::new("powershell");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &code]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    out.lines()
        .find_map(|l| l.trim().strip_prefix("MEM=")?.split_once(','))
        .and_then(|(v, r)| Some(Memory { vram_mib: v.parse().ok()?, ram_mib: r.parse().ok()? }))
        .unwrap_or_default()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn s(out: &mut Vec<u8>, v: &str) {
        out.extend((v.len() as u64).to_le_bytes());
        out.extend(v.as_bytes());
    }

    pub fn sample(arch: &str, template: Option<&str>) -> Vec<u8> {
        let mut kv = Vec::new();
        let mut n = 0u64;
        let mut text = |kv: &mut Vec<u8>, k: &str, v: &str| {
            s(kv, k);
            kv.extend(8u32.to_le_bytes());
            s(kv, v);
            n += 1;
        };
        text(&mut kv, "general.architecture", arch);
        if let Some(t) = template {
            text(&mut kv, "tokenizer.chat_template", t);
        }
        for (k, v) in [("block_count", 32u32), ("context_length", 8192), ("embedding_length", 4096), ("attention.head_count", 32), ("attention.head_count_kv", 8)] {
            s(&mut kv, &format!("{arch}.{k}"));
            kv.extend(4u32.to_le_bytes());
            kv.extend(v.to_le_bytes());
            n += 1;
        }
        s(&mut kv, "tokenizer.ggml.tokens");
        kv.extend(9u32.to_le_bytes());
        kv.extend(8u32.to_le_bytes());
        kv.extend(2u64.to_le_bytes());
        s(&mut kv, "a");
        s(&mut kv, "b");
        n += 1;
        let mut out = b"GGUF".to_vec();
        out.extend(3u32.to_le_bytes());
        out.extend(1u64.to_le_bytes());
        out.extend(n.to_le_bytes());
        out.extend(kv);
        s(&mut out, "blk.0.attn_q.weight");
        out.extend(1u32.to_le_bytes());
        out.extend(8u64.to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out.extend(0u64.to_le_bytes());
        out.resize(out.len().div_ceil(32) * 32 + 2 * MIB as usize, 0);
        out
    }

    fn temp(name: &str, data: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("elfin-gguf-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, data).unwrap();
        p
    }

    #[test]
    fn reads_header_and_tools() {
        let info = read(&temp("a.gguf", &sample("llama", Some("{% if tools %}{{ tools }}{% endif %}"))), false).unwrap();
        assert!(info.tools);
        assert_eq!((info.trained_ctx, info.weights_mib), (8192, 2));
        assert_eq!(info.kv_per_token, 32 * 8 * 256 * 2);
        assert_eq!(info.contexts(), vec![2048, 4096, 6144, 8192]);
        assert_eq!(info.default_ctx(14336, Memory { vram_mib: 16000, ram_mib: 32000 }), 8192);
        let plain = temp("b.gguf", &sample("gemma3", Some("{% for m in messages %}{{ m.content }}{% endfor %}")));
        assert!(!read(&plain, false).unwrap().tools);
        assert!(read(&plain, true).unwrap().tools);
        assert!(!read(&temp("c.gguf", &sample("llama", None)), false).unwrap().tools);
        assert_eq!(read(&temp("d.gguf", b"not a model"), false), Err(Problem::Broken));
        assert_eq!(read(&temp("e.gguf", &sample("llama", None)[..60]), false), Err(Problem::Broken));
        assert_eq!(read(&temp("f.gguf", &sample("bert", None)), false), Err(Problem::NotChat));
    }

    #[test]
    fn offers_smaller_context() {
        let info = Info { weights_mib: 8000, kv_per_token: 256 * 1024, ..Default::default() };
        let roomy = info.fit(16384, Memory { vram_mib: 16000, ram_mib: 32000 });
        assert!(roomy.ok() && roomy.smaller.is_none());
        let tight = info.fit(16384, Memory { vram_mib: 4000, ram_mib: 9000 });
        assert!(!tight.ok());
        let (ctx, fits) = tight.smaller.unwrap();
        assert!(fits && ctx < 16384 && info.need_mib(ctx) <= tight.avail_mib);
        assert_eq!(info.fit(16384, Memory { vram_mib: 0, ram_mib: 4000 }).smaller, Some((8192, false)));
        assert!(info.fit(16384, Memory::default()).ok());
    }

    #[test]
    fn live_caps_and_parts() {
        assert_eq!(props_tools(&serde_json::json!({"chat_template_caps": {"supports_tools": true, "supports_tool_calls": true}})), Some(true));
        assert_eq!(props_tools(&serde_json::json!({"chat_template_caps": {"supports_tools": false}, "chat_template": "tools"})), Some(false));
        assert_eq!(props_tools(&serde_json::json!({"chat_template": "{{ toolset }}"})), Some(false));
        assert_eq!(props_tools(&serde_json::json!({})), None);
        assert_eq!(split_part("big-Q4-00002-of-00003.gguf"), Some(("big-Q4", 2, 3)));
        assert_eq!(split_part("model.gguf"), None);
    }
}
