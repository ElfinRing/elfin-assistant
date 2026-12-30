//! Языковые пакеты: locales/<id>.json или locales/<id>/pack.json.
//! Тот же формат и те же правила перевода, что в src/jarvis_local/i18n.py.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use parking_lot::{Mutex, RwLock};
use serde_json::{json, Map, Value};

pub const SOURCE: &str = "ru";
const SECTIONS: [&str; 5] = ["ui", "notifications", "core", "prompts", "setup"];
const MAX_PACK: u64 = 8 * 1024 * 1024;

fn is_cyr(c: char) -> bool {
    matches!(c, 'А'..='я' | 'Ё' | 'ё')
}

fn has_cyr(s: &str) -> bool {
    s.chars().any(is_cyr)
}

fn cyr_count(s: &str) -> usize {
    s.chars().filter(|c| is_cyr(*c)).count()
}

fn letters(s: &str) -> usize {
    s.chars().filter(|c| c.is_alphabetic()).count()
}

#[derive(Clone, Debug)]
enum Part {
    Lit(String),
    Slot(usize, Option<Vec<String>>),
}

fn parse(text: &str) -> Vec<Part> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut rest = text;
    while let Some(i) = rest.find(['{', '}']) {
        buf.push_str(&rest[..i]);
        rest = &rest[i..];
        if rest.starts_with("{{") || rest.starts_with("}}") {
            buf.push_str(&rest[..1]);
            rest = &rest[2..];
            continue;
        }
        if rest.starts_with('{') {
            if let Some(end) = rest.find('}') {
                let inner = &rest[1..end];
                let (num, forms) = match inner.split_once('|') {
                    Some((n, f)) => (n, Some(f)),
                    None => (inner, None),
                };
                if !num.is_empty() && num.len() < 4 && num.bytes().all(|b| b.is_ascii_digit()) && !inner.contains('{') {
                    out.push(Part::Lit(std::mem::take(&mut buf)));
                    out.push(Part::Slot(num.parse().unwrap_or(0), forms.map(|f| f.split('|').map(str::to_string).collect())));
                    rest = &rest[end + 1..];
                    continue;
                }
            }
        }
        buf.push_str(&rest[..1]);
        rest = &rest[1..];
    }
    buf.push_str(rest);
    out.push(Part::Lit(buf));
    out
}

fn plain(text: &str) -> String {
    text.replace("{{", "{").replace("}}", "}")
}

pub fn plural_form<'a>(value: &str, forms: &'a [String]) -> &'a str {
    let last = forms.last().map(String::as_str).unwrap_or("");
    let Some(start) = value.find(|c: char| c.is_ascii_digit()) else { return last };
    let tail = &value[start..];
    let len = tail.bytes().take_while(u8::is_ascii_digit).count();
    let after = tail[len..].as_bytes();
    if after.len() > 1 && matches!(after[0], b'.' | b',') && after[1].is_ascii_digit() {
        return forms.get(1).map(String::as_str).unwrap_or(last);
    }
    let n: u64 = tail[..len].parse().unwrap_or(0);
    match forms.len() {
        0 | 1 => last,
        2 => &forms[if n == 1 { 0 } else { 1 }],
        _ => {
            let (d, h) = (n % 10, n % 100);
            &forms[if d == 1 && h != 11 { 0 } else if (2..=4).contains(&d) && !(12..=14).contains(&h) { 1 } else { 2 }]
        }
    }
}

fn fill(parts: &[Part], args: &HashMap<usize, String>) -> String {
    let mut out = String::new();
    for p in parts {
        match p {
            Part::Lit(s) => out.push_str(s),
            Part::Slot(i, forms) => {
                let v = args.get(i).map(String::as_str).unwrap_or("");
                out.push_str(match forms {
                    Some(f) => plural_form(v, f),
                    None => v,
                });
            }
        }
    }
    out
}

struct Template {
    lits: Vec<String>,
    slots: Vec<usize>,
    out: Vec<Part>,
    weight: usize,
    anchor: String,
    multiline: bool,
    weak: bool,
    edge: bool,
}

impl Template {
    fn new(key: &str, value: &str) -> Self {
        let (mut lits, mut slots) = (Vec::new(), Vec::new());
        for p in parse(key) {
            match p {
                Part::Lit(s) => lits.push(s),
                Part::Slot(i, _) => slots.push(i),
            }
        }
        let weight = lits.iter().map(|s| letters(s)).sum();
        let mut anchor = String::new();
        for l in &lits {
            if l.chars().count() > anchor.chars().count() {
                anchor = l.clone();
            }
        }
        let edge = lits[0].is_empty() || lits[lits.len() - 1].is_empty();
        Template { multiline: lits.iter().any(|l| l.contains('\n')), weak: edge && weight < 4, lits, slots, out: parse(value), weight, anchor, edge }
    }

    fn find<'a>(&self, text: &'a str) -> Option<Vec<(usize, &'a str)>> {
        if !text.contains(self.anchor.as_str()) {
            return None;
        }
        let (first, last) = (&self.lits[0], &self.lits[self.lits.len() - 1]);
        if !text.starts_with(first.as_str()) || !text.ends_with(last.as_str()) || text.len() < first.len() + last.len() {
            return None;
        }
        let (mut pos, end) = (first.len(), text.len() - last.len());
        let mut args = Vec::new();
        for (i, slot) in self.slots.iter().enumerate() {
            let final_slot = i + 1 == self.slots.len();
            let stop = if final_slot {
                end
            } else {
                let lit = &self.lits[i + 1];
                if lit.is_empty() {
                    return None;
                }
                pos + text[pos..end].find(lit.as_str())?
            };
            let val = &text[pos..stop];
            if self.weak && (val.chars().count() > 24 || has_cyr(val)) {
                return None;
            }
            args.push((*slot, val));
            if !final_slot {
                pos = stop + self.lits[i + 1].len();
            }
        }
        Some(args)
    }
}

fn upper_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn recase(src: &str, out: &str) -> String {
    let cased: Vec<char> = src.chars().filter(|c| c.is_alphabetic()).collect();
    if src.chars().count() > 1 && !cased.is_empty() && cased.iter().all(|c| c.is_uppercase()) {
        return out.to_uppercase();
    }
    if src.chars().next().is_some_and(char::is_uppercase) && out.chars().next().is_some_and(char::is_lowercase) {
        return upper_first(out);
    }
    out.to_string()
}

/// Делит текст на предложения, сохраняя пробелы между ними отдельными кусками.
fn sentences(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut prev) = (0, ' ');
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if c == ' ' && matches!(prev, '.' | '!' | '?' | '…') {
            let mut end = i + 1;
            while let Some(&(j, ' ')) = it.peek() {
                end = j + 1;
                it.next();
            }
            out.push(&s[start..i]);
            out.push(&s[i..end]);
            start = end;
            prev = ' ';
            continue;
        }
        prev = c;
    }
    out.push(&s[start..]);
    out
}

const UNITS: [(&str, &str); 12] = [
    ("день", "дней"), ("дня", "дней"), ("дней", "дней"), ("час", "часов"), ("часа", "часов"), ("часов", "часов"),
    ("минуту", "минут"), ("минуты", "минут"), ("минут", "минут"), ("секунду", "секунд"), ("секунды", "секунд"), ("секунд", "секунд"),
];

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_lowercase().chain(c).collect()).unwrap_or_default()
}

#[derive(Default)]
pub struct Catalog {
    units: HashMap<String, Vec<Part>>,
    exact: HashMap<String, String>,
    folded: HashMap<String, String>,
    templates: Vec<Template>,
    prefixes: Vec<(String, String)>,
    suffixes: Vec<(String, String)>,
    cache: Mutex<HashMap<String, String>>,
}

impl Catalog {
    pub fn new(table: &[(String, String)]) -> Self {
        let mut c = Catalog::default();
        for (key, value) in table {
            let (key, value) = (key.trim(), value.trim());
            if key.is_empty() || value.is_empty() {
                continue;
            }
            if let Some(unit) = key.strip_prefix("{0} ") {
                if UNITS.iter().any(|(_, many)| *many == unit) {
                    c.units.insert(unit.to_string(), parse(value));
                }
            }
            let t = Template::new(key, value);
            if !t.slots.is_empty() {
                if t.weight > 0 {
                    c.templates.push(t);
                }
                continue;
            }
            let (k, v) = (plain(key), plain(value));
            // text_fit схлопывает пробелы, поэтому храним и такой вид ключа.
            let single = k.split_whitespace().collect::<Vec<_>>().join(" ");
            if single != k {
                c.exact.entry(single).or_insert_with(|| v.clone());
            }
            c.folded.entry(k.to_lowercase()).or_insert_with(|| v.clone());
            if letters(&k) >= 3 {
                if k.ends_with([':', '—', '-', '=', '(', '«']) {
                    c.prefixes.push((k.clone(), v.clone()));
                } else if k.starts_with(['.', ':', ',', ';', ')', '»', '—', '·']) {
                    c.suffixes.push((k.clone(), v.clone()));
                }
            }
            c.exact.insert(k, v);
        }
        c.templates.sort_by(|a, b| b.weight.cmp(&a.weight));
        c.prefixes.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        c.suffixes.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        c
    }

    fn lookup(&self, text: &str) -> Option<String> {
        if let Some(hit) = self.exact.get(text) {
            return Some(hit.clone());
        }
        self.folded.get(&text.to_lowercase()).map(|hit| recase(text, hit))
    }

    pub fn tr(&self, text: &str) -> String {
        if !has_cyr(text) {
            return text.to_string();
        }
        if let Some(hit) = self.cache.lock().get(text) {
            return hit.clone();
        }
        let out = if self.units.is_empty() || self.exact.contains_key(text.trim()) { self.go(text, 0) } else { self.go(&self.spans(text), 0) };
        let mut cache = self.cache.lock();
        if cache.len() > 4000 {
            cache.clear();
        }
        cache.insert(text.to_string(), out.clone());
        out
    }

    /// Длительности «1 час 20 минут» переводятся до разбора шаблонов.
    fn spans(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut prev = ' ';
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            if c.is_ascii_digit() && !prev.is_alphanumeric() && prev != '_' {
                let n = rest.bytes().take_while(u8::is_ascii_digit).count();
                if let Some(tail) = rest[n..].strip_prefix(' ') {
                    let len = tail.find(|ch: char| !is_cyr(ch)).unwrap_or(tail.len());
                    if let Some(parts) = UNITS.iter().find(|(u, _)| *u == &tail[..len]).and_then(|(_, many)| self.units.get(*many)) {
                        out.push_str(&fill(parts, &HashMap::from([(0, rest[..n].to_string())])));
                        prev = 'я';
                        rest = &tail[len..];
                        continue;
                    }
                }
            }
            out.push(c);
            prev = c;
            rest = &rest[c.len_utf8()..];
        }
        out
    }

    fn go(&self, text: &str, depth: u8) -> String {
        let core = text.trim();
        if core.is_empty() || !has_cyr(core) || depth > 6 {
            return text.to_string();
        }
        let a = text.len() - text.trim_start().len();
        let b = text.trim_end().len();
        format!("{}{}{}", &text[..a], self.core(core, depth), &text[b..])
    }

    fn core(&self, core: &str, depth: u8) -> String {
        if let Some(hit) = self.lookup(core) {
            return hit;
        }
        if core.len() < 12000 {
            let lowered = if core.chars().next().is_some_and(char::is_uppercase) { lower_first(core) } else { String::new() };
            for t in &self.templates {
                let Some(args) = t.find(core) else {
                    if !lowered.is_empty() && t.lits[0].chars().next().is_some_and(char::is_lowercase) {
                        if let Some(args) = t.find(&lowered) {
                            if t.multiline || !args.iter().any(|(_, v)| v.contains('\n')) {
                                let done = fill(&t.out, &args.iter().map(|(i, v)| (*i, self.go(v, depth + 1))).collect());
                                return upper_first(&done);
                            }
                        }
                    }
                    continue;
                };
                if !t.multiline && args.iter().any(|(_, v)| v.contains('\n')) {
                    continue;
                }
                let done = fill(&t.out, &args.iter().map(|(i, v)| (*i, self.go(v, depth + 1))).collect());
                if t.edge && args.iter().any(|(_, v)| has_cyr(v) && sentences(v).len() > 1) {
                    if let Some(split) = self.split(core, depth) {
                        if cyr_count(&split) < cyr_count(&done) {
                            return split;
                        }
                    }
                }
                return done;
            }
        }
        if let Some(stem) = core.strip_suffix('…') {
            if let Some(hit) = self.lookup(stem) {
                return format!("{hit}…");
            }
        }
        if let Some((key, value)) = core.split_once(": ") {
            if !core.contains('\n') {
                if let Some(hit) = self.lookup(key) {
                    return format!("{hit}: {}", self.go(value, depth + 1));
                }
            }
        }
        if core.ends_with(['.', ':']) {
            let stem = core[..core.len() - 1].trim_end();
            if let Some(hit) = self.lookup(stem) {
                return format!("{}{}", hit.trim_end_matches(['.', ':']), &core[core.len() - 1..]);
            }
            if core.chars().next().is_some_and(char::is_uppercase) {
                for t in self.templates.iter().filter(|t| t.lits[0].is_empty() && !t.multiline) {
                    if let Some(args) = t.find(&core[..core.len() - 1]) {
                        let done = fill(&t.out, &args.iter().map(|(i, v)| (*i, self.go(v, depth + 1))).collect());
                        return format!("{done}{}", &core[core.len() - 1..]);
                    }
                }
            }
        }
        if core.chars().last().is_some_and(char::is_alphanumeric) {
            if let Some(hit) = self.lookup(&format!("{core}.")) {
                return hit.strip_suffix('.').map(str::to_string).unwrap_or(hit);
            }
        }
        for (k, v) in &self.prefixes {
            if let Some(rest) = core.strip_prefix(k.as_str()) {
                if !rest.contains('\n') {
                    return format!("{v}{}", self.go(rest, depth + 1));
                }
            }
        }
        if let Some(split) = self.split(core, depth) {
            return split;
        }
        for (k, v) in &self.suffixes {
            if let Some(rest) = core.strip_suffix(k.as_str()) {
                return format!("{}{v}", self.go(rest, depth + 1));
            }
        }
        if let Some(first) = core.chars().next() {
            let rest = &core[first.len_utf8()..];
            if matches!(first, '-' | '•' | '*' | '·') && rest.starts_with(' ') {
                return format!("{first}{}", self.go(rest, depth + 1));
            }
        }
        core.to_string()
    }

    fn split(&self, core: &str, depth: u8) -> Option<String> {
        for sep in ["\n", " · ", " — ", "; ", " | "] {
            if core.contains(sep) {
                let out = core.split(sep).map(|p| self.go(p, depth + 1)).collect::<Vec<_>>().join(sep);
                if out != core {
                    return Some(out);
                }
                if sep == "\n" {
                    return None;
                }
            }
        }
        let parts = sentences(core);
        if parts.len() > 1 {
            let out: String = parts.iter().map(|p| self.go(p, depth + 1)).collect();
            if out != core {
                return Some(out);
            }
        }
        None
    }
}

// ---------- пакеты ----------

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
}

pub struct Pack {
    pub id: String,
    pub name: String,
    pub source: bool,
    dir: Option<PathBuf>,
    data: Value,
    table: HashMap<String, String>,
    catalog: Catalog,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.as_bytes()[0].is_ascii_alphanumeric() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn read_json(path: &Path) -> Option<Value> {
    if std::fs::metadata(path).ok()?.len() > MAX_PACK {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok().filter(Value::is_object)
}

static EMBEDDED: OnceLock<Vec<(String, Value, PathBuf)>> = OnceLock::new();

/// Пакеты, встроенные в программу. Используются, когда на диске пакетов нет.
#[allow(dead_code)]
pub fn set_embedded(packs: &str) {
    let list = serde_json::from_str::<Vec<Value>>(packs).unwrap_or_default().into_iter()
        .filter_map(|d| Some((d["id"].as_str()?.to_string(), d, PathBuf::new()))).collect();
    let _ = EMBEDDED.set(list);
}

#[allow(dead_code)]
pub fn embedded() -> Vec<(String, Value)> {
    EMBEDDED.get().into_iter().flatten().map(|(id, d, _)| (id.clone(), d.clone())).collect()
}

fn discover(folder: &Path) -> Vec<(String, Value, PathBuf)> {
    let found = discover_on_disk(folder);
    if found.is_empty() { EMBEDDED.get().cloned().unwrap_or_default() } else { found }
}

fn discover_on_disk(folder: &Path) -> Vec<(String, Value, PathBuf)> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(folder).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    entries.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entry in entries {
        let is_dir = entry.is_dir();
        let path = if is_dir { entry.join("pack.json") } else { entry.clone() };
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) {
            continue;
        }
        let Some(data) = read_json(&path) else { continue };
        let fallback = if is_dir { entry.file_name() } else { entry.file_stem() };
        let id = data["id"].as_str().filter(|s| !s.is_empty()).map(str::to_string).or_else(|| fallback.map(|f| f.to_string_lossy().into_owned())).unwrap_or_default();
        if valid_id(&id) && seen.insert(id.clone()) {
            out.push((id, data, path));
        }
    }
    out
}

fn merge(base: &mut Value, over: &Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(k) {
                    Some(old) => merge(old, v),
                    None => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, o) => *b = o.clone(),
    }
}

fn name_of(id: &str, data: &Value) -> String {
    data["name"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or(id).to_string()
}

pub fn locales_dir() -> PathBuf {
    std::env::var_os("JARVIS_LOCALES").map(PathBuf::from).unwrap_or_else(|| crate::paths::project_root().join("locales"))
}

pub fn available_in(folder: &Path) -> Vec<Entry> {
    let mut items: Vec<Entry> = discover(folder).into_iter().map(|(id, d, _)| Entry { name: name_of(&id, &d), id }).collect();
    items.sort_by(|a, b| (a.id != SOURCE, &a.id).cmp(&(b.id != SOURCE, &b.id)));
    if items.is_empty() {
        items.push(Entry { id: SOURCE.into(), name: "Русский".into() });
    }
    items
}

pub fn available() -> Vec<Entry> {
    available_in(&locales_dir())
}

pub fn load(folder: &Path, id: &str) -> Option<Pack> {
    let found = discover(folder);
    let get = |want: &str| found.iter().find(|(i, _, _)| i == want);
    let (_, data, path) = get(id)?;
    let mut chain = vec![data];
    let mut seen = vec![id.to_string()];
    while let Some((next, d, _)) = chain[chain.len() - 1]["fallback"].as_str().and_then(get) {
        if seen.contains(next) {
            break;
        }
        seen.push(next.clone());
        chain.push(d);
    }
    let mut merged = json!({});
    for layer in chain.iter().rev() {
        merge(&mut merged, layer);
    }
    let source = id == SOURCE || data["source"].as_bool().unwrap_or(false);
    let mut table = HashMap::new();
    let mut order: Vec<(String, String)> = Vec::new();
    if !source {
        for sec in SECTIONS {
            if let Some(map) = merged["strings"][sec].as_object() {
                for (k, v) in map {
                    if let Some(v) = v.as_str().filter(|v| !v.trim().is_empty()) {
                        table.insert(k.trim().to_string(), v.trim().to_string());
                    }
                }
            }
        }
        order.extend(table.iter().map(|(k, v)| (k.clone(), v.clone())));
        order.sort();
    }
    let dir = path.file_name().filter(|n| *n == "pack.json").and_then(|_| path.parent()).map(Path::to_path_buf);
    Some(Pack { id: id.into(), name: name_of(id, data), source, dir, data: merged, table, catalog: Catalog::new(&order) })
}

impl Pack {
    fn builtin() -> Self {
        Pack { id: SOURCE.into(), name: "Русский".into(), source: true, dir: None, data: json!({}), table: HashMap::new(), catalog: Catalog::default() }
    }

    pub fn get(&self, section: &str, key: &str) -> &Value {
        &self.data[section][key]
    }

    pub fn text(&self, section: &str, key: &str) -> Option<&str> {
        self.get(section, key).as_str().filter(|s| !s.is_empty())
    }

    pub fn list(&self, section: &str, key: &str) -> Vec<String> {
        self.get(section, key).as_array().map(|a| a.iter().filter_map(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string).collect()).unwrap_or_default()
    }

    pub fn resolve(&self, value: &str) -> PathBuf {
        let p = PathBuf::from(value);
        if p.is_absolute() {
            return p;
        }
        if let Some(dir) = &self.dir {
            if dir.join(&p).exists() {
                return dir.join(&p);
            }
        }
        crate::paths::project_root().join(p)
    }

    pub fn tr(&self, text: &str) -> String {
        if self.source { text.to_string() } else { self.catalog.tr(text) }
    }

    pub fn fmt(&self, template: &str, args: &[&str]) -> String {
        // «Память@@storage»: уточнение смысла для перевода, в исходном тексте не показывается.
        if let Some((plain, _)) = template.split_once("@@") {
            if !self.table.contains_key(template.trim()) {
                return self.fmt(plain, args);
            }
        }
        let value = match self.table.get(template.trim()) {
            Some(v) => {
                let a = template.len() - template.trim_start().len();
                let b = template.trim_end().len();
                format!("{}{v}{}", &template[..a], &template[b..])
            }
            None => template.to_string(),
        };
        fill(&parse(&value), &args.iter().enumerate().map(|(i, a)| (i, a.to_string())).collect())
    }

    pub fn stt_language(&self) -> String {
        match self.text("recognition", "whisper_language") {
            Some(code) => code.to_string(),
            None if self.source => "ru".into(),
            None => self.id.split(['-', '_']).next().unwrap_or("auto").to_string(),
        }
    }

    pub fn wake_words(&self) -> Vec<String> {
        let mut out: Vec<String> = self.list("recognition", "wake_words").iter().map(|w| w.to_lowercase()).collect();
        if out.is_empty() {
            out = vec!["элфин".into(), "elfin".into()];
        }
        out
    }

    pub fn stop_words(&self) -> Vec<String> {
        let out: Vec<String> = self.list("recognition", "stop_words").iter().map(|w| w.to_lowercase()).collect();
        if out.is_empty() && self.source { vec!["стоп".into()] } else { out }
    }

    /// Указание модели отвечать на языке пакета.
    pub fn reply_instruction(&self) -> String {
        if self.source {
            return String::new();
        }
        self.text("model", "reply_instruction").map(str::to_string).unwrap_or_else(|| format!("Always reply in {} (language code: {}).", self.name, self.id))
    }
}

static LOCALIZED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static RAW: Cell<bool> = const { Cell::new(false) };
}

fn slot() -> &'static RwLock<Arc<Pack>> {
    static SLOT: OnceLock<RwLock<Arc<Pack>>> = OnceLock::new();
    SLOT.get_or_init(|| RwLock::new(Arc::new(Pack::builtin())))
}

pub fn active() -> Arc<Pack> {
    slot().read().clone()
}

pub fn current() -> String {
    slot().read().id.clone()
}

pub fn localized() -> bool {
    LOCALIZED.load(Ordering::Relaxed)
}

pub fn activate(id: &str) -> bool {
    let pack = match load(&locales_dir(), id) {
        Some(p) => p,
        None if id == SOURCE => Pack::builtin(),
        None => return false,
    };
    LOCALIZED.store(!pack.source, Ordering::Relaxed);
    *slot().write() = Arc::new(pack);
    true
}

fn settings_path() -> PathBuf {
    crate::paths::project_root().join("config").join("language.json")
}

fn settings() -> Map<String, Value> {
    match read_json(&settings_path()) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

fn update_settings(change: impl FnOnce(&mut Map<String, Value>)) {
    let mut data = settings();
    change(&mut data);
    let path = settings_path();
    let tmp = path.with_extension("gui.tmp");
    if let Ok(text) = serde_json::to_string_pretty(&Value::Object(data)) {
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

pub fn activate_saved() {
    let id = std::env::var("JARVIS_LANG").ok().filter(|s| !s.is_empty()).or_else(|| settings().get("language").and_then(Value::as_str).map(str::to_string));
    if !activate(id.as_deref().unwrap_or(SOURCE)) {
        activate(SOURCE);
    }
}

pub fn select(id: &str) -> bool {
    if !activate(id) {
        return false;
    }
    update_settings(|d| {
        d.insert("language".into(), json!(id));
    });
    true
}

/// Голос, выбранный для текущего языка. Голос исходного языка хранится в ui-prefs.
pub fn saved_voice() -> Option<String> {
    settings().get("voices")?.get(current())?.as_str().map(str::to_string)
}

pub fn save_voice(voice: &str) {
    let id = current();
    update_settings(|d| {
        let voices = d.entry("voices").or_insert_with(|| json!({}));
        if !voices.is_object() {
            *voices = json!({});
        }
        voices[id] = json!(voice);
    });
}

fn sources() -> &'static Mutex<HashMap<String, String>> {
    static MAP: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    MAP.get_or_init(Default::default)
}

/// Запоминает исходную строку переведённого события ядра.
pub fn remember_source(shown: &str, source: &str) {
    let mut map = sources().lock();
    if map.len() > 200 {
        map.clear();
    }
    map.insert(shown.to_string(), source.to_string());
}

/// Исходная строка для проверок, которые опираются на русские формулировки.
pub fn source_of(text: &str) -> String {
    if !localized() {
        return text.to_string();
    }
    sources().lock().get(text).cloned().unwrap_or_else(|| text.to_string())
}

/// Перевод строки для показа.
pub fn tr(text: &str) -> String {
    if !localized() || RAW.with(Cell::get) || !has_cyr(text) {
        return text.to_string();
    }
    active().catalog.tr(text)
}

pub fn fmt(template: &str, args: &[&str]) -> String {
    active().fmt(template, args)
}

/// Показывает пользовательские данные без перевода.
pub fn raw<R>(f: impl FnOnce() -> R) -> R {
    let before = RAW.with(|r| r.replace(true));
    let out = f();
    RAW.with(|r| r.set(before));
    out
}

/// Для пользовательских данных в живом режиме перевод отключается.
pub fn user_data<R>(keep: bool, f: impl FnOnce() -> R) -> R {
    if keep { raw(f) } else { f() }
}

pub fn quote(text: &str) -> String {
    fmt("«{0}»", &[text])
}

/// Подсказка модели на языке пакета вместе с указанием языка ответа.
pub fn prompt(text: &str) -> String {
    if !localized() {
        return text.to_string();
    }
    let pack = active();
    format!("{} {}", pack.tr(text), pack.reply_instruction())
}

pub fn decimal(text: String) -> String {
    let pack = active();
    let sep = pack.text("locale", "decimal").unwrap_or(if pack.source { "," } else { "." });
    if sep == "." { text } else { text.replace('.', sep) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog(pairs: &[(&str, &str)]) -> Catalog {
        Catalog::new(&pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>())
    }

    #[test]
    fn translates_exact_templates_and_parts() {
        let c = catalog(&[
            ("Настройки", "Settings"),
            ("готов", "ready"),
            ("Готово.", "Done."),
            ("Фраза {0} из {1}", "Phrase {0} of {1}"),
            ("Статус: {0}", "Status: {0}"),
            ("{0} задач", "{0} {0|task|tasks}"),
            ("Таймер:", "Timer:"),
            ("{0} в {1}", "{0} at {1}"),
        ]);
        assert_eq!(c.tr("Настройки"), "Settings");
        assert_eq!(c.tr("НАСТРОЙКИ"), "SETTINGS");
        assert_eq!(c.tr("Готов"), "Ready");
        assert_eq!(c.tr("Фраза 2 из 8"), "Phrase 2 of 8");
        assert_eq!(c.tr("Статус: готов"), "Status: ready");
        assert_eq!(c.tr("1 задач"), "1 task");
        assert_eq!(c.tr("5 задач"), "5 tasks");
        assert_eq!(c.tr("Настройки · готов"), "Settings · ready");
        assert_eq!(c.tr("Готово. Фраза 1 из 2"), "Done. Phrase 1 of 2");
        assert_eq!(c.tr("Таймер: чай"), "Timer: чай");
        assert_eq!(c.tr("30.12 в 10:00"), "30.12 at 10:00");
        assert_eq!(c.tr("я живу в Минске"), "я живу в Минске");
        assert_eq!(c.tr("  готов "), "  ready ");
    }

    #[test]
    fn translates_durations_and_case() {
        let c = catalog(&[
            ("{0} часов", "{0} {0|hour|hours}"),
            ("{0} минут", "{0} {0|minute|minutes}"),
            ("Таймер на {0} запущен.", "Timer set for {0}."),
            ("сейчас {0}", "it's {0}"),
            ("{0} запущен", "{0} launched"),
        ]);
        assert_eq!(c.tr("Таймер на 1 час 20 минут запущен."), "Timer set for 1 hour 20 minutes.");
        assert_eq!(c.tr("Сейчас 10:00."), "It's 10:00.");
        assert_eq!(c.tr("Paint запущен."), "Paint launched.");
    }

    #[test]
    fn new_pack_file_adds_language() {
        let dir = std::env::temp_dir().join(format!("jarvis-i18n-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("fr")).unwrap();
        std::fs::write(dir.join("xx.json"), r#"{"id":"xx","name":"Xish","strings":{"ui":{"Чат":"Chat","Меню":"Menu"}},"voice":{"culture":"xx-XX"}}"#).unwrap();
        std::fs::write(dir.join("broken.json"), "{oops").unwrap();
        assert_eq!(available_in(&dir).len(), 1);
        std::fs::write(dir.join("fr").join("pack.json"), r#"{"name":"Français","fallback":"xx","strings":{"ui":{"Чат":"Discussion"}},"recognition":{"wake_words":["Elfin"]}}"#).unwrap();
        std::fs::write(dir.join("fr").join("voice.onnx"), "x").unwrap();
        let ids: Vec<String> = available_in(&dir).into_iter().map(|e| e.id).collect();
        assert_eq!(ids, ["fr", "xx"]);
        let fr = load(&dir, "fr").unwrap();
        assert_eq!(fr.tr("Чат"), "Discussion");
        assert_eq!(fr.tr("Меню"), "Menu");
        assert_eq!(fr.stt_language(), "fr");
        assert_eq!(fr.wake_words(), ["elfin"]);
        assert_eq!(fr.text("voice", "culture"), Some("xx-XX"));
        assert_eq!(fr.resolve("voice.onnx"), dir.join("fr").join("voice.onnx"));
        assert!(fr.reply_instruction().contains("Français"));
        assert!(load(&dir, "nope").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shipped_packs_load() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("locales");
        let ru = load(&dir, "ru").unwrap();
        assert!(ru.source);
        assert_eq!(ru.tr("Настройки"), "Настройки");
        let en = load(&dir, "en").unwrap();
        assert_eq!(en.tr("Настройки"), "Settings");
        assert_eq!(en.stt_language(), "en");
        assert_eq!(en.list("voice", "enroll_phrases").len(), 8);
        assert_eq!(en.fmt("Не удалось {0} ", &["open"]), "Failed to open ");
        assert!(!localized());
    }
}
