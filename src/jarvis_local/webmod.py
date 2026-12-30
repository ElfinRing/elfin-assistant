from __future__ import annotations

import ipaddress
import re
import socket
import time
from dataclasses import dataclass, field
from urllib.parse import urlparse
from . import i18n

PRIVATE_HOSTS = {"localhost", "127.0.0.1", "::1"}


def is_public_http_url(url: str) -> bool:
    parsed = urlparse(url)
    if parsed.scheme not in {"http", "https"}:
        return False
    host = parsed.hostname or ""
    if host.lower() in PRIVATE_HOSTS or host.endswith(".local"):
        return False
    try:
        infos = socket.getaddrinfo(host, None)
    except Exception:
        return False
    for info in infos:
        ip = ipaddress.ip_address(info[4][0])
        if ip.is_private or ip.is_loopback or ip.is_link_local or ip.is_reserved:
            return False
    return True


def sanitize_query(text: str) -> str:
    text = re.sub(r"[A-Za-z]:\\[^\s]+", " ", text)
    text = re.sub(r"\b\d{1,3}(?:\.\d{1,3}){3}\b", " ", text)
    text = re.sub(r"(пароль|token|api[_-]?key)\S*", " ", text, flags=re.I)
    for word in i18n.words("commands", "secret_words"):
        text = re.sub(re.escape(word) + r"\S*", " ", text, flags=re.I)
    return re.sub(r"\s+", " ", text).strip()[:240]


@dataclass
class Evidence:
    claim: str
    fragment: str
    url: str
    title: str
    checked_at: float


@dataclass
class WebTask:
    mode: str = "on_request"
    cancelled: bool = False
    evidence: list[Evidence] = field(default_factory=list)
    pages: int = 0
    queries: int = 0
    started: float = field(default_factory=time.time)
    budget_queries: int = 4
    budget_pages: int = 8
    budget_s: int = 90

    def expired(self) -> bool:
        return self.cancelled or (time.time() - self.started) > self.budget_s or self.pages >= self.budget_pages


class WebModule:
    def __init__(self) -> None:
        self.mode = "on_request"
        self.current: WebTask | None = None
        self.last_sources: list[Evidence] = []

    def set_mode(self, mode: str) -> None:
        if mode not in {"offline", "on_request", "auto"}:
            raise ValueError("неизвестный сетевой режим")
        if mode == "offline":
            self.cancel()
        self.mode = mode

    def cancel(self) -> None:
        if self.current:
            self.current.cancelled = True

    def allowed(self, explicit: bool) -> bool:
        if self.mode == "offline":
            return False
        if self.mode == "on_request":
            return explicit
        return True

    def search(self, query: str, explicit: bool = True) -> dict:
        if not self.allowed(explicit):
            return {"ok": False, "detail": "свежая информация не проверена: сеть для веб-модуля закрыта"}
        query = sanitize_query(query)
        task = WebTask(mode=self.mode)
        self.current = task
        results = self._search_duckduckgo(query, task)
        api_hits = self._search_public_apis(query)
        merged = []
        seen = set()
        for item in api_hits + results:
            url = item.get("url") or ""
            if not url or url in seen:
                continue
            seen.add(url)
            merged.append(item)
        results = merged
        pages = []
        for item in results[:3]:
            if task.expired():
                break
            page = self._fetch_page(item["url"], task)
            if page:
                pages.append(page)
                task.evidence.append(
                    Evidence(
                        claim=page["title"],
                        fragment=page["text"][:400],
                        url=page["url"],
                        title=page["title"],
                        checked_at=time.time(),
                    )
                )
        self.last_sources = list(task.evidence)
        if not pages:
            return {"ok": False, "detail": "источники не получены", "query": query}
        summary = pages[0]["text"][:500]
        return {
            "ok": True,
            "query": query,
            "summary": summary,
            "sources": [e.__dict__ for e in task.evidence],
            "partial": task.expired(),
        }

    def _search_duckduckgo(self, query: str, task: WebTask) -> list[dict]:
        task.queries += 1
        try:
            from playwright.sync_api import sync_playwright
            hits = []
            with sync_playwright() as p:
                browser = None
                for opts in ({}, {"channel": "msedge"}, {"channel": "chrome"}):
                    try:
                        browser = p.chromium.launch(headless=True, **opts)
                        break
                    except Exception:
                        continue
                if browser is None:
                    raise RuntimeError("браузер для поиска не найден")
                context = browser.new_context()
                page = context.new_page()
                page.goto("https://duckduckgo.com/?q=" + query, wait_until="domcontentloaded", timeout=30000)
                for a in page.locator("a[data-testid='result-title-a']").all()[:8]:
                    href = a.get_attribute("href") or ""
                    title = a.inner_text()
                    if is_public_http_url(href):
                        hits.append({"url": href, "title": title})
                context.close()
                browser.close()
            if hits:
                return hits
        except Exception:
            pass
        hits = self._search_http(query)
        if hits:
            return hits
        return self._search_public_apis(query)

    def _latin_query(self, query: str) -> str:
        tokens = re.findall(r"[A-Za-z0-9][A-Za-z0-9._+-]*", query)
        return " ".join(tokens).strip()

    def _search_public_apis(self, query: str) -> list[dict]:
        import httpx

        hits = []
        headers = {"Accept": "application/vnd.github+json", "User-Agent": "ElfinLocal/0.1"}
        queries = [query]
        latin = self._latin_query(query)
        if latin and latin.lower() != query.lower():
            queries.append(latin)
        try:
            for item_q in queries:
                r = httpx.get(
                    "https://api.github.com/search/repositories",
                    params={"q": item_q, "per_page": 5},
                    timeout=20,
                    headers=headers,
                )
                if r.status_code != 200:
                    continue
                for item in r.json().get("items", []):
                    url = item.get("html_url") or ""
                    if is_public_http_url(url):
                        hits.append({"url": url, "title": item.get("full_name") or url})
                if hits:
                    break
        except Exception:
            pass
        if "llama.cpp" in query.lower() or "llama.cpp" in latin.lower():
            try:
                r = httpx.get(
                    "https://api.github.com/repos/ggml-org/llama.cpp/releases/latest",
                    timeout=20,
                    headers=headers,
                )
                if r.status_code == 200:
                    data = r.json()
                    url = data.get("html_url") or ""
                    title = f"llama.cpp {data.get('tag_name') or ''} {data.get('published_at') or ''}".strip()
                    if is_public_http_url(url):
                        hits.insert(0, {"url": url, "title": title})
            except Exception:
                pass
        wiki_headers = {"User-Agent": "ElfinLocal/0.1 (local assistant; https://localhost)"}
        try:
            r = httpx.get(
                f"https://{i18n.web_locale('wikipedia', 'ru')}.wikipedia.org/w/api.php",
                params={"action": "opensearch", "search": latin or query, "limit": 5, "namespace": 0, "format": "json"},
                timeout=20,
                headers=wiki_headers,
            )
            data = r.json()
            for title, url in zip(data[1], data[3]):
                if is_public_http_url(url):
                    hits.append({"url": url, "title": title})
        except Exception:
            pass
        return hits

    def _search_http(self, query: str) -> list[dict]:
        import httpx

        r = httpx.get(
            "https://html.duckduckgo.com/html/",
            params={"q": query},
            timeout=20,
            follow_redirects=True,
            headers={"User-Agent": "ElfinLocal/0.1"},
        )
        urls = re.findall(r'uddg=([^&"]+)', r.text)
        from urllib.parse import unquote

        hits = []
        seen = set()
        for raw in urls:
            url = unquote(raw)
            if url in seen:
                continue
            if is_public_http_url(url):
                seen.add(url)
                hits.append({"url": url, "title": url})
        return hits[:8]

    def _fetch_page(self, url: str, task: WebTask) -> dict | None:
        if not is_public_http_url(url):
            return None
        import httpx

        try:
            r = httpx.get(url, timeout=20, follow_redirects=True, headers={"User-Agent": "ElfinLocal/0.1"})
        except Exception:
            return None
        final = str(r.url)
        if not is_public_http_url(final):
            return None
        task.pages += 1
        text = re.sub(r"<script[\s\S]*?</script>", " ", r.text, flags=re.I)
        text = re.sub(r"<style[\s\S]*?</style>", " ", text, flags=re.I)
        text = re.sub(r"<[^>]+>", " ", text)
        text = re.sub(r"\s+", " ", text).strip()
        title_m = re.search(r"<title>(.*?)</title>", r.text, flags=re.I | re.S)
        title = re.sub(r"\s+", " ", title_m.group(1)).strip() if title_m else final
        return {"url": final, "title": title, "text": text[:8000]}
