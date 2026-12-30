use std::net::{IpAddr, ToSocketAddrs};
use std::time::Duration;

pub fn wants_web(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "найди",
        "поищи",
        "в интернете",
        "что нового",
        "последн",
        "новост",
        "кто такой",
        "что такое",
        "курс ",
        "погода",
        "википед",
        "google",
        "duckduckgo",
    ]
    .iter()
    .any(|needle| t.contains(needle))
}

pub fn search_context(query: &str) -> Result<String, String> {
    let query = sanitize_query(query);
    if query.is_empty() {
        return Err("пустой поисковый запрос".into());
    }
    let mut hits = search_duckduckgo(&query);
    if hits.is_empty() {
        hits = search_wikipedia(&query);
    }
    if hits.is_empty() {
        return Err("источники не получены".into());
    }
    let mut blocks = Vec::new();
    for hit in hits.into_iter().take(3) {
        if let Some(page) = fetch_page(&hit.0) {
            blocks.push(format!(
                "Источник: {}\nЗаголовок: {}\nФрагмент: {}",
                page.0, page.1, page.2
            ));
        } else {
            blocks.push(format!("Источник: {}\nЗаголовок: {}", hit.0, hit.1));
        }
    }
    if blocks.is_empty() {
        Err("страницы не открылись".into())
    } else {
        Ok(blocks.join("\n\n"))
    }
}

fn sanitize_query(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ch.is_control() {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(180).collect()
}

fn search_duckduckgo(query: &str) -> Vec<(String, String)> {
    let Ok(response) = ureq::get("https://html.duckduckgo.com/html/")
        .query("q", query)
        .set("User-Agent", concat!("ElfinLocal/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(12))
        .call()
    else {
        return Vec::new();
    };
    let Ok(html) = response.into_string() else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    for part in html.split("uddg=") {
        if hits.len() >= 6 {
            break;
        }
        let raw = part.split(['&', '"', '\'']).next().unwrap_or("");
        let url = urlencoding_decode(raw);
        if is_public_http_url(&url) && !hits.iter().any(|item: &(String, String)| item.0 == url) {
            hits.push((url.clone(), url));
        }
    }
    hits
}

fn search_wikipedia(query: &str) -> Vec<(String, String)> {
    let Ok(response) = ureq::get("https://ru.wikipedia.org/w/api.php")
        .query("action", "opensearch")
        .query("search", query)
        .query("limit", "5")
        .query("namespace", "0")
        .query("format", "json")
        .set("User-Agent", concat!("ElfinLocal/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(12))
        .call()
    else {
        return Vec::new();
    };
    let Ok(value) = response.into_json::<serde_json::Value>() else {
        return Vec::new();
    };
    let titles = value.get(1).and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let urls = value.get(3).and_then(|v| v.as_array()).cloned().unwrap_or_default();
    titles
        .iter()
        .zip(urls.iter())
        .filter_map(|(title, url)| {
            let title = title.as_str()?.to_string();
            let url = url.as_str()?.to_string();
            if is_public_http_url(&url) {
                Some((url, title))
            } else {
                None
            }
        })
        .collect()
}

fn fetch_page(url: &str) -> Option<(String, String, String)> {
    if !is_public_http_url(url) {
        return None;
    }
    let response = ureq::get(url)
        .set("User-Agent", concat!("ElfinLocal/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(12))
        .call()
        .ok()?;
    let final_url = response.get_url().to_string();
    if !is_public_http_url(&final_url) {
        return None;
    }
    let html = response.into_string().ok()?;
    let title = extract_title(&html).unwrap_or_else(|| final_url.clone());
    let text = strip_html(&html);
    Some((final_url, title, text.chars().take(700).collect()))
}

fn extract_title(html: &str) -> Option<String> {
    let lower = html.to_lowercase();
    let start = lower.find("<title>")? + 7;
    let end = lower[start..].find("</title>")?;
    Some(html[start..start + end].split_whitespace().collect::<Vec<_>>().join(" "))
}

fn strip_html(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_public_http_url(url: &str) -> bool {
    let lower = url.to_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return false;
    }
    let rest = lower.split("://").nth(1).unwrap_or("");
    let hostport = rest.split('/').next().unwrap_or("");
    let host = hostport.split('@').next_back().unwrap_or("").split(':').next().unwrap_or("");
    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".local")
        || host == "127.0.0.1"
        || host == "::1"
    {
        return false;
    }
    let Ok(addrs) = (host, 80).to_socket_addrs() else {
        return false;
    };
    for addr in addrs {
        if !is_public_ip(addr.ip()) {
            return false;
        }
    }
    true
}

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_broadcast()
                || v.is_unspecified()
                || v.is_multicast())
        }
        IpAddr::V6(v) => !(v.is_loopback() || v.is_unspecified() || v.is_multicast() || v.is_unique_local()),
    }
}

fn urlencoding_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(value) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
