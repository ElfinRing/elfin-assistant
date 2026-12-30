//! Деление ответа на фразы для потоковой озвучки.

const MAX_CHARS: usize = 260;
const MIN_CHARS: usize = 12;

const ABBR: &[&str] = &["т", "г", "гг", "др", "пр", "см", "им", "ул", "руб", "коп", "тыс", "млн", "млрд", "стр", "рис", "напр", "проф", "акад", "св", "mr", "mrs", "dr", "vs", "e.g", "i.e", "т.е", "т.д", "т.п", "т.к", "т.н", "т.ч", "ч", "англ", "лат", "рус", "прим"];

/// Кусок исходного текста `[start, end)` в байтах.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chunk {
    pub start: usize,
    pub end: usize,
}

fn ends_with_abbr(before: &str) -> bool {
    let word = before.rsplit(|c: char| c.is_whitespace() || c == '(' || c == '«' || c == '"').next().unwrap_or("");
    let word = word.trim_matches(|c| c == '*' || c == '_').to_lowercase();
    if word.is_empty() {
        return false;
    }
    let n = word.chars().count();
    // Номер пункта списка в начале строки.
    if word.chars().all(|c| c.is_ascii_digit()) && before.trim().trim_start_matches(['>', '#', '*', ' ']) == word {
        return true;
    }
    (n == 1 && word.chars().all(char::is_alphabetic)) || ABBR.contains(&word.as_str())
        || (crate::i18n::localized() && crate::i18n::active().list("voice", "abbreviations").iter().any(|a| a.to_lowercase() == word))
}

fn in_fence(text: &str) -> bool {
    text.lines().filter(|l| l.trim_start().starts_with("```")).count() % 2 == 1
}

/// Готовые фразы начиная с `from`. Пока `done` ложно, незаконченный хвост остаётся ждать.
pub fn next_chunks(text: &str, from: usize, done: bool) -> Vec<Chunk> {
    let mut out = Vec::new();
    if from >= text.len() || !text.is_char_boundary(from) {
        return out;
    }
    let mut fence = in_fence(&text[..from]);
    let mut start = from;
    let mut line_start = text[..from].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let mut count = 0usize;
    let mut soft: Option<usize> = None;
    let mut row = is_row(&text[line_start..]);
    let chars: Vec<(usize, char)> = text[from..].char_indices().map(|(i, c)| (i + from, c)).collect();
    let mut k = 0;
    while k < chars.len() {
        let (i, c) = chars[k];
        let at_line = text[line_start..i].trim().is_empty();
        if at_line && text[i..].starts_with("```") {
            fence = !fence;
            // Пропускаем строку ограждения целиком.
            while k < chars.len() && chars[k].1 != '\n' {
                k += 1;
            }
            continue;
        }
        let mut cut = None;
        if c == '\n' {
            if !fence && !text[start..i].trim().is_empty() {
                cut = Some(i + 1);
            }
            line_start = i + 1;
            row = is_row(&text[line_start..]);
        } else if !fence && !row {
            // Строку таблицы (`row`) не режем: она звучит целиком.
            count += 1;
            if matches!(c, '.' | '!' | '?' | '…') {
                let mut j = k + 1;
                while j < chars.len() && matches!(chars[j].1, '.' | '!' | '?' | '…' | '»' | '"' | ')' | '*' | '\'' | '”') {
                    j += 1;
                }
                if j < chars.len() && chars[j].1.is_whitespace() && chars[j].1 != '\n' {
                    let abbr = c == '.' && ends_with_abbr(&text[line_start.max(start.min(i))..i]);
                    if !abbr && count >= MIN_CHARS {
                        cut = Some(chars[j].0);
                        k = j - 1;
                    }
                }
            } else if matches!(c, ',' | ';' | ':' | '—') && count > 60 {
                soft = Some(i + c.len_utf8());
            }
            if cut.is_none() && count > MAX_CHARS {
                cut = soft.or(if c.is_whitespace() { Some(i) } else { None });
            }
        }
        if let Some(end) = cut {
            out.push(Chunk { start, end });
            start = end;
            count = text[end..(i + c.len_utf8()).max(end)].chars().count();
            soft = None;
        }
        k += 1;
    }
    if done && !text[start..].trim().is_empty() {
        out.push(Chunk { start, end: text.len() });
    }
    out
}

fn has_words(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

fn is_row(line: &str) -> bool {
    line.trim_start().starts_with('|')
}

fn is_rule(line: &str) -> bool {
    let t = line.trim();
    t.contains('-') && t.contains('|') && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    t.replace("\\|", "/").split('|').map(|c| inline(c.trim())).collect()
}

/// Номер и текст пункта нумерованного списка.
fn numbered(t: &str) -> Option<(u32, &str)> {
    let body = t.strip_prefix("**").unwrap_or(t);
    let digits = body.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 3 {
        return None;
    }
    let rest = body[digits..].strip_prefix(['.', ')'])?;
    let rest = rest.strip_prefix("**").unwrap_or(rest);
    if !rest.starts_with(' ') {
        return None;
    }
    Some((body[..digits].parse().ok()?, rest.trim_start()))
}

fn bullet(t: &str) -> Option<&str> {
    let mut chars = t.chars();
    let mark = chars.next()?;
    let rest = chars.as_str();
    (matches!(mark, '-' | '*' | '+' | '•' | '–' | '—' | '▪' | '◦' | '·') && rest.starts_with(' ')).then(|| rest.trim_start())
}

fn ordinal(n: u32) -> String {
    const WORDS: [&str; 10] = ["Первое", "Второе", "Третье", "Четвёртое", "Пятое", "Шестое", "Седьмое", "Восьмое", "Девятое", "Десятое"];
    if crate::i18n::localized() {
        let pack = crate::i18n::active();
        let words = pack.list("voice", "ordinals");
        if let Some(word) = (n as usize).checked_sub(1).and_then(|i| words.get(i)) {
            return word.clone();
        }
        return pack.text("voice", "item").unwrap_or("{0}").replace("{0}", &n.to_string());
    }
    match n {
        1..=10 => WORDS[n as usize - 1].to_string(),
        _ => format!("Пункт {n}"),
    }
}

fn strip_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        let tag = tail.find('>').map(|j| &tail[..j]).filter(|tag| {
            let name = tag.trim_start_matches('/');
            tag.len() < 200 && !tag.contains('<') && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        });
        match tag {
            Some(tag) if tag.starts_with("http") || tag.contains('@') && !tag.contains(' ') => {
                out.push_str(tag);
                rest = &tail[tag.len() + 1..];
            }
            Some(tag) => {
                if tag.to_ascii_lowercase().starts_with("br") {
                    out.push_str(", ");
                }
                rest = &tail[tag.len() + 1..];
            }
            None => {
                out.push('<');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&mdash;", "—")
}

/// Код внутри строки: короткое имя читается, от длинного выражения остаётся начало.
fn inline_code(text: &str) -> String {
    let parts: Vec<&str> = text.split('`').collect();
    if parts.len() < 3 {
        return text.to_string();
    }
    let mut out = String::new();
    for (i, part) in parts.iter().enumerate() {
        if i % 2 == 0 || i == parts.len() - 1 {
            out.push_str(part);
            continue;
        }
        let code = part.trim();
        let pathlike = !code.contains(' ') && (code.contains('/') || code.contains('\\'));
        let symbols = code.chars().filter(|c| "{}[]()<>=;$|&*".contains(*c)).count();
        let long = code.chars().count() > 60 || code.split_whitespace().count() > 6;
        if !pathlike && (long || symbols > 4) {
            let head: Vec<&str> = code.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')).filter(|w| w.chars().any(char::is_alphabetic)).take(3).collect();
            out.push_str(&head.join(" "));
        } else {
            out.push_str(code.trim_end_matches("()"));
        }
    }
    out
}

/// Убирает сноски вида [1], [2, 3], [^1].
fn strip_refs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('[') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        match tail.find(']') {
            Some(j) if j > 0 && j < 12 && tail[..j].chars().any(|c| c.is_ascii_digit())
                && tail[..j].chars().all(|c| c.is_ascii_digit() || matches!(c, ',' | ' ' | '-' | '^'))
                && !tail[j + 1..].starts_with('(') =>
            {
                rest = &tail[j + 1..];
            }
            _ => {
                out.push('[');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0xFE0F | 0x200D | 0x20E3 | 0x2300..=0x23FF | 0x25A0..=0x25FF)
}

/// Строка без разметки Markdown.
fn inline(text: &str) -> String {
    let text = strip_refs(&inline_code(&strip_html(text)));
    if !has_words(&text) {
        return String::new();
    }
    let text = text.replace("~~", "").replace("\\*", "*");
    let cleaned = crate::markdown::plain_speech(&text);
    let chars: Vec<char> = cleaned.chars().collect();
    let mut out = String::with_capacity(cleaned.len());
    for (i, &c) in chars.iter().enumerate() {
        let prev = if i > 0 { chars[i - 1] } else { ' ' };
        let next = chars.get(i + 1).copied().unwrap_or(' ');
        match c {
            '*' if prev.is_ascii_digit() && next.is_ascii_digit() => out.push('×'),
            '~' if next.is_ascii_digit() || next == '/' => out.push('~'),
            '*' | '|' | '~' | '`' => out.push(' '),
            '_' if !(prev.is_alphanumeric() && next.is_alphanumeric()) => out.push(' '),
            c if c.is_control() || is_emoji(c) => out.push(' '),
            c => out.push(c),
        }
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if has_words(&out) { out } else { String::new() }
}

fn closed(mut text: String) -> String {
    if text.ends_with([',', ';']) {
        text.pop();
    }
    if !text.is_empty() && !text.trim_end_matches(['"', '»', ')', '”']).ends_with(['.', '!', '?', '…', ':']) {
        text.push('.');
    }
    text
}

/// Роль фразы в ответе.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    #[default]
    Text,
    Item,
    Row,
    Heading,
    /// Фраза перед перечислением.
    Lead,
    /// Обрывок слишком длинного предложения.
    Cut,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Item => "item",
            Kind::Row => "row",
            Kind::Heading => "heading",
            Kind::Lead => "lead",
            Kind::Cut => "cut",
        }
    }
}

/// Одна строка разметки в виде, удобном для слуха.
fn line_speech(line: &str, at_start: bool) -> (String, Kind) {
    let mut t = line.trim();
    if !at_start {
        return (inline(t), Kind::Text);
    }
    while let Some(rest) = t.strip_prefix('>') {
        t = rest.trim_start();
    }
    if is_row(t) {
        let row: Vec<String> = cells(t).into_iter().filter(|c| !c.is_empty()).collect();
        return (closed(row.join(", ")), Kind::Row);
    }
    let hashes = t.chars().take_while(|&c| c == '#').count();
    if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
        return (closed(inline(t[hashes..].trim().trim_end_matches('#'))), Kind::Heading);
    }
    if let Some(rest) = bullet(t) {
        let rest = ["[ ] ", "[x] ", "[X] "].iter().find_map(|m| rest.strip_prefix(m)).unwrap_or(rest);
        return (closed(inline(rest)), Kind::Item);
    }
    if let Some((n, rest)) = numbered(t) {
        let body = inline(rest);
        if body.is_empty() {
            return (body, Kind::Item);
        }
        return (closed(format!("{}, {body}", ordinal(n))), Kind::Item);
    }
    // Строка целиком жирным — по сути заголовок.
    let whole_bold = t.len() > 4 && t.starts_with("**") && (t.ends_with("**") || t.ends_with("**:")) && t.matches("**").count() == 2;
    let text = inline(t);
    if whole_bold && !text.ends_with(['.', '!', '?', ':', '…']) && text.split_whitespace().count() <= 10 {
        return (closed(text), Kind::Heading);
    }
    (text, Kind::Text)
}

fn lines_speech(raw: &str, at_start: bool) -> (String, Kind) {
    let mut lines = Vec::new();
    let mut kind = Kind::Text;
    let mut fence = false;
    let mut first = at_start;
    for line in raw.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            fence = !fence;
            first = true;
            continue;
        }
        if fence || !has_words(t) {
            first |= t.is_empty() && raw.len() > line.len();
            continue;
        }
        let (text, k) = line_speech(t, first);
        first = true;
        if !text.is_empty() {
            kind = k;
            lines.push(text);
        }
    }
    let n = lines.len();
    let out = lines.into_iter().enumerate().map(|(i, l)| if i + 1 < n { closed(l) } else { l }).collect::<Vec<_>>().join(" ");
    (out, kind)
}

/// Текст фразы для синтезатора.
#[cfg(test)]
pub fn speakable(raw: &str) -> String {
    lines_speech(raw, true).0
}

/// Короткое выделение жирным внутри фразы — кандидат на эмфазу.
fn bold_hint(raw: &str) -> String {
    let parts: Vec<&str> = raw.split("**").collect();
    if parts.len() < 3 {
        return String::new();
    }
    let total = raw.split_whitespace().count();
    for i in (1..parts.len() - 1).step_by(2) {
        let span = parts[i].trim();
        let after = parts[i + 1].trim_start();
        let words = span.split_whitespace().count();
        let label = span.ends_with(':') || after.starts_with(':') || (!has_words(parts[i - 1]) && after.starts_with(['—', '–', '-', '.']));
        if label || words == 0 || words > 3 || words * 2 > total || span.contains(['`', '[', '/', '\\']) {
            continue;
        }
        let hint = inline(span).trim_matches(|c: char| !c.is_alphanumeric()).to_string();
        if hint.chars().filter(|c| c.is_alphabetic()).count() >= 3 {
            return hint;
        }
    }
    String::new()
}

/// Строка таблицы с названиями столбцов.
fn row_speech(header: &[String], row: &[String]) -> String {
    let mut out = Vec::new();
    for (i, cell) in row.iter().enumerate() {
        if cell.is_empty() {
            continue;
        }
        let name = header.get(i).map(String::as_str).unwrap_or("");
        let generic = matches!(name.to_lowercase().as_str(), "" | "параметр" | "название" | "имя" | "наименование" | "характеристика" | "свойство" | "показатель" | "критерий" | "name" | "поле" | "пункт")
            || (crate::i18n::localized() && crate::i18n::active().list("voice", "generic_headers").iter().any(|h| h.to_lowercase() == name.to_lowercase()));
        if name.is_empty() || (i == 0 && (generic || row.len() == 2)) {
            out.push(cell.clone());
        } else {
            out.push(format!("{name}: {cell}"));
        }
    }
    closed(out.join("; "))
}

/// Фраза, подготовленная для голоса. В чат этот текст не попадает.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Phrase {
    pub text: String,
    pub kind: Kind,
    /// Перед фразой начинается новый абзац.
    pub gap: bool,
    pub hint: String,
    pub last: bool,
}

/// Готовит кусок `chunk` с учётом окружающего текста.
pub fn phrase(text: &str, chunk: Chunk, done: bool) -> Phrase {
    let Some(raw) = text.get(chunk.start..chunk.end) else { return Phrase::default() };
    let lead = raw.len() - raw.trim_start().len();
    let begin = chunk.start + lead;
    let before = &text[..begin];
    let line_start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
    let at_start = before[line_start..].trim().is_empty();
    let prev = before.trim_end();
    let gap = !prev.is_empty() && before[prev.len()..].matches('\n').count() >= 2;
    let after = &text[chunk.end..];
    let last = done && !has_words(after);
    let body = raw.trim();

    let (mut spoken, mut kind) = lines_speech(raw, at_start);
    if kind == Kind::Row {
        let mut block: Vec<&str> = text[..line_start].lines().rev().take_while(|l| is_row(l)).collect();
        block.reverse();
        let next = after.lines().next().unwrap_or("");
        if block.is_empty() && is_rule(next) {
            // Заголовки столбцов прозвучат в каждой строке.
            spoken.clear();
        } else if block.len() >= 2 && is_rule(block[1]) {
            spoken = row_speech(&cells(block[0]), &cells(body));
        }
    }
    let ends_line = raw.ends_with('\n') || after.trim_start_matches([' ', '\t', '\r']).starts_with('\n') || after.trim().is_empty();
    if kind == Kind::Text && !spoken.is_empty() {
        let tail = spoken.trim_end_matches(['"', '»', ')', '”', '\'']);
        if tail.ends_with(':') {
            kind = Kind::Lead;
        } else if !tail.ends_with(['.', '!', '?', '…']) {
            let line = text[line_start..].trim_start();
            if !ends_line {
                kind = Kind::Cut;
            } else {
                spoken = closed(spoken);
                if !at_start && (bullet(line).is_some() || numbered(line).is_some()) {
                    kind = Kind::Item;
                }
            }
        } else if !at_start && ends_line {
            let line = text[line_start..].trim_start();
            if bullet(line).is_some() || numbered(line).is_some() {
                kind = Kind::Item;
            }
        }
    } else if kind == Kind::Item && !ends_line {
        kind = Kind::Text;
    }
    let hint = if matches!(kind, Kind::Text | Kind::Lead) { bold_hint(body) } else { String::new() };
    Phrase { text: spoken, kind, gap, hint, last }
}

/// Следит, чтобы эмфаза и восклицания звучали умеренно.
#[derive(Default)]
pub struct Moderation {
    index: usize,
    next_emph: usize,
    next_excl: usize,
}

pub struct Allowance {
    pub index: usize,
    pub emph: bool,
    pub excl: bool,
}

impl Moderation {
    /// Сколько фраз должно пройти между выделениями.
    fn spacing(emotion: &str) -> (usize, usize) {
        match emotion {
            "calm" => (6, 5),
            "lively" => (3, 3),
            "vivid" => (2, 2),
            _ => (4, 3),
        }
    }

    pub fn ask(&mut self, phrase: &Phrase) -> Allowance {
        let index = self.index;
        self.index += 1;
        let plain = matches!(phrase.kind, Kind::Text | Kind::Lead);
        Allowance { index, emph: plain && index >= self.next_emph, excl: index >= self.next_excl }
    }

    pub fn used(&mut self, index: usize, emotion: &str, emph: bool, excl: bool) {
        let (e, x) = Self::spacing(emotion);
        if emph {
            self.next_emph = index + e;
        }
        if excl {
            self.next_excl = index + x;
        }
    }
}

/// Часть исходного текста, которая успела прозвучать: `share` — доля текущей фразы.
pub fn spoken_prefix(text: &str, chunk: Chunk, share: f32) -> String {
    let end = chunk.end.min(text.len());
    let start = chunk.start.min(end);
    if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return String::new();
    }
    let piece = &text[start..end];
    let total = piece.chars().count();
    let take = ((total as f32) * share.clamp(0.0, 1.0)) as usize;
    let mut cut = piece.char_indices().nth(take).map(|(i, _)| i).unwrap_or(piece.len());
    if cut < piece.len() {
        cut = piece[..cut].rfind(char::is_whitespace).unwrap_or(0);
    }
    text[..start + cut].trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(text: &str, done: bool) -> Vec<&str> {
        next_chunks(text, 0, done).into_iter().map(|c| text[c.start..c.end].trim()).collect()
    }

    #[test]
    fn whole_answer_is_split() {
        let t = "Первое предложение ответа. Второе предложение ответа! Третье предложение? И хвост";
        assert_eq!(parts(t, true).len(), 4);
        assert_eq!(parts(t, false).len(), 3);
        assert!(parts("Незаконченная фраза без точки.", false).is_empty());
    }

    #[test]
    fn keeps_numbers_and_lists() {
        let t = "Версия 3.12 вышла давно и т. е. работает.\n1. Первый пункт списка\n2. Второй пункт";
        assert_eq!(parts(t, true), vec!["Версия 3.12 вышла давно и т. е. работает.", "1. Первый пункт списка", "2. Второй пункт"]);
    }

    #[test]
    fn skips_code() {
        let t = "Вот пример кода ниже.\n```py\nprint(1). Что-то внутри кода. Ещё.\n```\nПосле кода идёт текст.";
        let spoken: Vec<String> = parts(t, true).into_iter().map(speakable).filter(|s| !s.is_empty()).collect();
        assert_eq!(spoken, vec!["Вот пример кода ниже.", "После кода идёт текст."]);
    }

    #[test]
    fn long_sentence_is_cut() {
        let t = "слово ".repeat(200);
        let chunks = next_chunks(&t, 0, true);
        assert!(chunks.len() >= 4);
        assert_eq!(chunks.last().unwrap().end, t.len());
        assert!(chunks.windows(2).all(|w| w[0].end == w[1].start));
    }

    fn phrases(text: &str) -> Vec<Phrase> {
        next_chunks(text, 0, true).into_iter().map(|c| phrase(text, c, true)).filter(|p| !p.text.is_empty()).collect()
    }

    fn said(text: &str) -> Vec<String> {
        phrases(text).into_iter().map(|p| p.text).collect()
    }

    #[test]
    fn questions_keep_their_mark() {
        assert_eq!(said("Ты **уверен** в этом?"), vec!["Ты уверен в этом?"]);
        assert_eq!(said("«Продолжить загрузку?»"), vec!["«Продолжить загрузку?»"]);
        assert_eq!(said("- Открыть файл сейчас?"), vec!["Открыть файл сейчас?"]);
        assert_eq!(said("Это лежит на [сайте](https://example.com/a?b=1)?"), vec!["Это лежит на сайте?"]);
    }

    #[test]
    fn lists_and_headings_sound_natural() {
        let p = phrases("## План на день\n\nНужно сделать:\n1. Купить хлеб\n2. Позвонить маме;\n- [x] Проверить почту ✅");
        let t: Vec<&str> = p.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(t, vec!["План на день.", "Нужно сделать:", "Первое, Купить хлеб.", "Второе, Позвонить маме.", "Проверить почту."]);
        assert_eq!(p[0].kind, Kind::Heading);
        assert!(p[1].gap && !p[2].gap);
        assert_eq!(p[1].kind, Kind::Lead);
        assert_eq!(p[2].kind, Kind::Item);
        assert!(p[4].last && !p[3].last);
    }

    #[test]
    fn table_rows_name_columns() {
        let t = "| Город | Население | Погода |\n|---|---|---|\n| Минск | 2 млн | Облачно. Возможен дождь |\n| Брест | 340 тыс | — |";
        assert_eq!(said(t), vec!["Город: Минск; Население: 2 млн; Погода: Облачно. Возможен дождь.", "Город: Брест; Население: 340 тыс."]);
        assert_eq!(said("| Параметр | Значение |\n|---|---|\n| Память | 16 ГБ |"), vec!["Память; Значение: 16 ГБ."]);
    }

    #[test]
    fn markup_is_cleaned() {
        assert_eq!(said("Это _важно_ и ~~не~~ точно[1]."), vec!["Это важно и не точно."]);
        assert_eq!(said("Нажми `Enter` и запусти `get_user()`."), vec!["Нажми Enter и запусти get_user."]);
        assert_eq!(said("Смотри <b>сюда</b> и <https://habr.com/ru>."), vec!["Смотри сюда и https://habr.com/ru."]);
        assert!(said("---\n\n🎉🎉").is_empty());
    }

    #[test]
    fn only_short_bold_is_a_hint() {
        assert_eq!(phrases("Этот файл **нельзя** удалять с диска.")[0].hint, "нельзя");
        assert_eq!(phrases("**Важно:** сохрани файл перед выходом.")[0].hint, "");
        assert_eq!(phrases("**Вся эта фраза выделена жирным целиком.**")[0].hint, "");
        assert_eq!(phrases("- **Память** — шестнадцать гигабайт")[0].hint, "");
    }

    #[test]
    fn emphasis_is_spaced() {
        let mut m = Moderation::default();
        let p = Phrase::default();
        let a = m.ask(&p);
        assert!(a.emph && a.excl);
        m.used(a.index, "normal", true, true);
        assert!(!m.ask(&p).emph);
        assert!(!m.ask(&p).excl);
        let b = m.ask(&p);
        assert!(!b.emph && b.excl);
        assert!(m.ask(&p).emph);
    }

    #[test]
    fn cut_sentence_stays_open() {
        let t = "слово ".repeat(100);
        assert_eq!(phrases(&t)[0].kind, Kind::Cut);
    }

    #[test]
    fn prefix_stops_on_word() {
        let t = "Один два три четыре";
        assert_eq!(spoken_prefix(t, Chunk { start: 0, end: t.len() }, 0.6), "Один два");
    }
}
