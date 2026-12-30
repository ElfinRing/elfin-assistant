"""Лёгкая работа с сайтами: отдельный невидимый браузер на время одного запроса.

Браузер запускается с чистым профилем, поэтому вкладки, входы и пароли пользователя ему недоступны.
"""

from __future__ import annotations

import ipaddress
import re
import socket
from html.parser import HTMLParser
from urllib.parse import quote_plus, urlparse
from . import i18n

RISKY_RE = re.compile(
    r"удал|отправ|оплат|купи|покупк|заказ|оформ|корзин|подпис|регистр|войти|вход\b|подтверд|опубликов|соглас|"
    r"delete|remove|send|submit|pay|buy|purchase|order|checkout|cart|subscribe|sign ?(in|up)|log ?in|register|"
    r"confirm|publish|accept|agree|donate|upload|загруз", re.I)
SEARCH_RE = re.compile(r"поиск|найти|искать|search|find|lookup|query|^q$|^s$|search", re.I)
TEXT_LIMIT = 2200
MAX_ELEMENTS = 25

SITES = {"википедия": "https://ru.wikipedia.org", "википедию": "https://ru.wikipedia.org",
         "википедии": "https://ru.wikipedia.org", "wikipedia": "https://en.wikipedia.org",
         "хабр": "https://habr.com", "github": "https://github.com", "гитхаб": "https://github.com",
         "ютуб": "https://www.youtube.com", "youtube": "https://www.youtube.com"}

ACTIONS = {"open": "open", "открыть": "open", "goto": "open", "navigate": "open", "go": "open",
           "read": "read", "прочитать": "read", "читать": "read", "extract": "read",
           "find": "find", "найти": "find", "search": "search", "поиск": "search", "искать": "search",
           "click": "click", "нажать": "click", "кликнуть": "click",
           "type": "type", "fill": "type", "input": "type", "ввести": "type",
           "back": "back", "назад": "back", "scroll": "more", "more": "more", "next": "more", "дальше": "more"}

COLLECT = r"""
() => {
  const clean = s => (s || '').replace(/\s+/g, ' ').trim();
  const vis = e => { const r = e.getBoundingClientRect(); const s = getComputedStyle(e);
    return r.width > 1 && r.height > 1 && s.visibility !== 'hidden' && s.display !== 'none'; };
  document.querySelectorAll('[data-jv]').forEach(e => e.removeAttribute('data-jv'));
  const main = document.querySelector('main, [role=main], #content, article');
  const sel = 'a[href], button, input:not([type=hidden]), textarea, select, [role=button], [role=link], [role=tab], [role=searchbox], [role=textbox], [role=combobox], summary';
  const out = [], seen = new Set();
  let n = 0;
  for (const e of document.querySelectorAll(sel)) {
    if (!vis(e) || e.disabled) continue;
    const tag = e.tagName.toLowerCase(), type = (e.getAttribute('type') || '').toLowerCase(), role = e.getAttribute('role') || '';
    let kind = 'button';
    if (tag === 'a' || role === 'link') kind = 'link';
    else if (tag === 'select') kind = 'select';
    else if (tag === 'textarea' || role === 'textbox' || role === 'searchbox' || role === 'combobox' ||
             (tag === 'input' && !['submit', 'button', 'checkbox', 'radio', 'reset', 'image', 'file', 'range', 'color'].includes(type))) kind = 'input';
    else if (type === 'checkbox' || type === 'radio') kind = 'check';
    let label = '';
    if (kind === 'input' || kind === 'select' || kind === 'check') {
      label = clean(e.getAttribute('aria-label')) || clean(e.labels && e.labels[0] && e.labels[0].innerText) ||
              clean(e.getAttribute('placeholder')) || clean(e.title) || clean(e.name) || clean(e.id);
    } else {
      label = clean(e.innerText) || clean(e.value) || clean(e.getAttribute('aria-label')) || clean(e.title) ||
              clean(e.querySelector('img') && e.querySelector('img').alt);
    }
    label = label.slice(0, 90);
    if (!label && kind !== 'input') continue;
    const href = kind === 'link' ? (e.href || '') : '';
    const key = kind + '|' + label + '|' + href;
    if (kind !== 'input' && seen.has(key)) continue;
    seen.add(key);
    const form = e.form || e.closest('form');
    const hint = [type, role, e.name, e.id, label, e.getAttribute('placeholder'), form && form.getAttribute('role'),
                  form && form.getAttribute('action'), form && form.id, form && form.className].join(' ');
    const id = String(++n);
    e.setAttribute('data-jv', id);
    out.push({id, kind, label, href, type, hint: String(hint).slice(0, 200),
      value: (kind === 'input' && type !== 'password') ? clean(e.value).slice(0, 80) : '',
      method: form ? (form.getAttribute('method') || 'get').toLowerCase() : '',
      submit: !!form && (type === 'submit' || (tag === 'button' && (!type || type === 'submit'))),
      main: !!main && main.contains(e), chrome: !!e.closest('nav, header, footer, aside, [role=navigation]')});
    if (n >= 600) break;
  }
  let root = document.querySelector('#mw-content-text, [itemprop=articleBody], .document, #main-content');
  if (!root || clean(root.innerText).length < 200) root = main && clean(main.innerText).length > 200 ? main : document.body;
  const text = (root ? root.innerText : '').split('\n').map(clean).filter(Boolean).join('\n');
  return {title: clean(document.title), url: location.href, text: text.slice(0, 200000), items: out};
}
"""


def _norm(s) -> str:
    return " ".join(str(s or "").lower().replace("ё", "е").split())


def _stems(s) -> list[str]:
    return [w[: max(4, len(w) - 2)] if len(w) >= 5 else w for w in re.findall(i18n.word_re(r"[a-zа-я0-9]+"), _norm(s)) if len(w) > 1]


def to_url(raw: str) -> str:
    t = (raw or "").strip().strip("<>\"'«»")
    if _norm(t) in SITES:
        site = SITES[_norm(t)]
        if i18n.localized() and site.endswith(".wikipedia.org"):
            return f"https://{i18n.web_locale('wikipedia', 'ru')}.wikipedia.org"
        return site
    if re.match(r"^[a-z][a-z0-9+.-]*:", t, re.I) and not re.match(r"^[\w.-]+:\d+", t):
        return t
    if re.fullmatch(r"[\w-]+(\.[\w-]+)+(:\d+)?(/\S*)?", t):
        return "https://" + t
    return ""


class _Text(HTMLParser):
    SKIP = {"script", "style", "noscript", "svg", "template", "head"}
    BLOCK = {"p", "div", "br", "li", "tr", "h1", "h2", "h3", "h4", "h5", "section", "article", "pre", "td", "th"}

    def __init__(self):
        super().__init__()
        self.parts, self.skip, self.title, self.in_title = [], 0, "", False

    def handle_starttag(self, tag, attrs):
        if tag == "title":
            self.in_title = True
        if tag in self.SKIP:
            self.skip += 1
        elif tag in self.BLOCK:
            self.parts.append("\n")

    def handle_endtag(self, tag):
        if tag == "title":
            self.in_title = False
        if tag in self.SKIP and self.skip:
            self.skip -= 1
        elif tag in self.BLOCK:
            self.parts.append("\n")

    def handle_data(self, data):
        if self.in_title:
            self.title += data
        elif not self.skip:
            self.parts.append(data)


def html_text(raw: str) -> tuple[str, str]:
    """Заголовок и читаемый текст страницы."""
    p = _Text()
    try:
        p.feed(raw)
    except Exception:
        return "", " ".join(re.sub(r"<[^>]+>", " ", raw).split())
    lines = [" ".join(x.split()) for x in "".join(p.parts).split("\n")]
    return " ".join(p.title.split()), "\n".join(x for x in lines if x)


def find_in(text: str, query: str, limit: int = 6) -> list[str]:
    lines = text.split("\n")
    q, stems = _norm(query), _stems(query)
    scored = []
    for i, line in enumerate(lines):
        n = _norm(line)
        score = 10 if q and q in n else sum(1 for s in stems if s in n)
        if score and (score == 10 or score >= max(1, (len(stems) + 1) // 2)):
            scored.append((-score, i))
    out = []
    for _, i in sorted(scored)[:limit]:
        chunk = " | ".join(lines[i:i + 3]) if len(lines[i]) < 80 else lines[i]
        pos = max(0, _norm(chunk).find(q) - 150) if len(chunk) > 500 else 0
        out.append(chunk[pos:pos + 500])
    return out


COMMON = {"зайди", "сайт", "найди", "поищи", "поиск", "через", "статью", "статья", "перейди", "ссылке", "ссылку", "скажи",
          "какая", "какой", "какие", "открой", "прочитай", "нажми", "страницу", "странице", "википедии", "https", "wikipedia"}


def relevant(text: str, request: str, limit: int = 4) -> list[str]:
    """Строки из дальней части страницы, похожие на то, о чём спрашивали."""
    common = COMMON | i18n.common() if i18n.localized() else COMMON
    keys = [k for k in dict.fromkeys(_stems(request)) if len(k) >= 4 and not any(k.startswith(c[:5]) for c in common)]
    if not keys:
        return []
    lines = text.split("\n")
    scored = sorted(((-sum(k in _norm(l) for k in keys), i) for i, l in enumerate(lines)))
    return [" | ".join(lines[i:i + 2])[:300] for sc, i in scored[:limit] if sc <= -min(2, len(keys))]


def pick(items: list[dict], target: str, kinds=None) -> tuple[dict | None, list[dict]]:
    pool = [i for i in items if not kinds or i["kind"] in kinds]
    raw = str(target or "").strip()
    m = re.fullmatch(r"[\[#]?(\d+)[\].]?", raw) or re.match(r"\[(\d+)\]", raw)
    if m:
        hit = next((i for i in items if i["id"] == m.group(1)), None)
        if hit and not any(_norm(i["label"]) == raw for i in pool):
            return hit, []
    q = _norm(raw).strip(" «»\"'")
    q = re.sub(r"^(ссылк\w*|кнопк\w*|link|button)\s+(на\s+)?", "", q).strip(" «»\"'")
    if not q:
        return None, []
    for test in (lambda n: n == q, lambda n: n.startswith(q), lambda n: q in n):
        hits = [i for i in pool if test(_norm(i["label"]))]
        if hits:
            hits.sort(key=lambda i: (not i.get("main"), len(i["label"])))
            return hits[0], []
    stems = _stems(q)
    if stems:
        scored = sorted(((sum(s in _norm(i["label"]) for s in stems), i) for i in pool), key=lambda x: (-x[0], len(x[1]["label"])))
        scored = [(s, i) for s, i in scored if s]
        if scored and scored[0][0] >= max(1, (len(stems) + 1) // 2):
            return scored[0][1], []
        return None, [i for _, i in scored[:8]]
    return None, []


def is_search(i: dict) -> bool:
    return i["kind"] == "input" and i.get("type") != "password" and (
        i.get("type") == "search" or bool(SEARCH_RE.search(i.get("hint", ""))) or i.get("label", "").lower() in {"q", "s"})


def line(i: dict) -> str:
    kind = {"link": "ссылка", "button": "кнопка", "input": "поле", "select": "список", "check": "флажок"}[i["kind"]]
    s = f"[{i['id']}] {kind} «{i['label']}»"
    return s + (f" = «{i['value']}»" if i.get("value") else "")


class Browser:
    def __init__(self, confirm, cancelled=lambda: False, allowed=None, request: str = "", last_url: str = ""):
        self.confirm = confirm
        self.cancelled = cancelled
        self.allowed = allowed or self._public
        self.request = request
        self.last_url = last_url
        self._pw = self._browser = self._ctx = self.page = None
        self._hosts: dict[str, bool] = {}
        self.state: dict = {}
        self.offset = 0
        self.leaked = False

    def _public(self, url: str) -> bool:
        p = urlparse(url)
        if p.scheme not in {"http", "https"} or not p.hostname:
            return False
        host = p.hostname.lower()
        if host not in self._hosts:
            ok = host != "localhost" and not host.endswith(".local")
            if ok:
                try:
                    for info in socket.getaddrinfo(host, None):
                        ip = ipaddress.ip_address(info[4][0].split("%")[0])
                        if not ip.is_global or ip.is_multicast:
                            ok = False
                            break
                except Exception:
                    ok = False
            self._hosts[host] = ok
        return self._hosts[host]

    def _route(self, route):
        req = route.request
        try:
            if req.resource_type in {"image", "media", "font"} or not self.allowed(req.url):
                route.abort()
            else:
                route.continue_()
        except Exception:
            pass

    def _watch(self, req):
        # Перенаправления браузер выполняет мимо перехвата, поэтому сверяем их отдельно.
        try:
            if req.redirected_from is not None and req.url.startswith("http") and not self.allowed(req.url):
                self.leaked = True
        except Exception:
            pass

    def _start(self):
        if self.page is not None:
            return
        from playwright.sync_api import sync_playwright

        self._pw = sync_playwright().start()
        err = None
        for opts in ({"channel": "msedge"}, {"channel": "chrome"}, {}):
            try:
                self._browser = self._pw.chromium.launch(headless=True, timeout=20000, **opts)
                break
            except Exception as exc:
                err = exc
        if self._browser is None:
            self.close()
            raise RuntimeError(f"не удалось запустить браузер: {str(err)[:150]}")
        self._ctx = self._browser.new_context(locale=i18n.web_locale("web", "ru-RU"), viewport={"width": 1280, "height": 900},
                                              accept_downloads=False, service_workers="block")
        self._ctx.set_default_timeout(8000)
        self._ctx.route("**/*", self._route)
        self._ctx.on("request", self._watch)
        self.page = self._ctx.new_page()
        self.page.on("dialog", lambda d: d.dismiss())

    def close(self):
        for obj, meth in ((self._browser, "close"), (self._pw, "stop")):
            if obj is not None:
                try:
                    getattr(obj, meth)()
                except Exception:
                    pass
        self._pw = self._browser = self._ctx = self.page = None

    def _settle(self, wait=2500):
        try:
            self.page.wait_for_load_state("domcontentloaded", timeout=10000)
            self.page.wait_for_load_state("networkidle", timeout=wait)
        except Exception:
            pass

    def _look(self) -> dict:
        if self.leaked:
            self.leaked = False
            self.close()
            raise ValueError("переход на закрытый адрес отклонён")
        for attempt in range(3):
            try:
                self.state = self.page.evaluate(COLLECT)
                break
            except Exception:
                if attempt == 2:
                    raise
                self.page.wait_for_timeout(700)
                self._settle()
        self.last_url = self.state["url"]
        return self.state

    def _view(self, detail="", limit=TEXT_LIMIT, items=None) -> dict:
        st = self.state
        text = st["text"]
        part = text[self.offset:self.offset + limit]
        if items is None:
            stems = [s for s in _stems(self.request) if len(s) > 3]
            ranked = sorted(st["items"], key=lambda i: (
                0 if is_search(i) else 1 if any(s in _norm(i["label"]) for s in stems) else
                2 if i["kind"] == "input" else 3 if i["main"] and not i["chrome"] else 4 if not i["chrome"] else 5,
                int(i["id"])))
            items = sorted(ranked[:MAX_ELEMENTS], key=lambda i: int(i["id"]))
        res = {"ok": True, "url": st["url"], "title": st["title"]}
        if detail:
            res["detail"] = detail
        res["text"] = part or "(текста на странице нет)"
        if self.offset + limit < len(text):
            res["more"] = "текст продолжается: action=more или find"
            if not self.offset:
                extra = relevant(text[limit:], self.request)
                if extra:
                    res["text"] += "\n…\n" + "\n".join(extra)
        res["elements"] = "\n".join(line(i) for i in items)
        return res

    def _goto(self, url: str):
        if not self.allowed(url):
            raise ValueError("ссылка недоступна: открываю только публичные сайты")
        self._start()
        try:
            self.page.goto(url, wait_until="domcontentloaded", timeout=25000)
        except Exception as exc:
            if "Timeout" not in type(exc).__name__ or self.page.url in ("about:blank", ""):
                raise ValueError(f"страница не открылась: {str(exc).splitlines()[0][:150]}")
        self._settle()
        if not self.allowed(self.page.url):
            self.close()
            raise ValueError("переход на закрытый адрес отклонён")
        self.offset = 0
        self._look()

    def _loc(self, i):
        return self.page.locator(f'[data-jv="{i["id"]}"]').first

    def _after(self, before_url, before_text, pages):
        self.page.wait_for_timeout(500)
        self._settle()
        extra = [p for p in self._ctx.pages if p not in pages]
        if extra:
            old, self.page = self.page, extra[-1]
            self.page.on("dialog", lambda d: d.dismiss())
            self._settle()
            try:
                old.close()
            except Exception:
                pass
        if not self.allowed(self.page.url):
            self.close()
            raise ValueError("переход на закрытый адрес отклонён")
        self._look()
        changed = self.state["url"] != before_url or self.state["text"] != before_text
        if changed:
            self.offset = 0
        return changed

    def _ask(self, what: str) -> bool:
        host = urlparse(self.state.get("url", "")).hostname or ""
        return self.confirm("Действие на сайте", f"{what} на сайте {host}?")

    def act(self, action="", url="", target="", text="") -> dict:
        action = ACTIONS.get(_norm(action), _norm(action))
        url, target, text = str(url or "").strip(), str(target or "").strip(), str(text or "").strip()
        if not action:
            action = "open" if url else "click" if target else "read"
        if action not in set(ACTIONS.values()):
            return {"ok": False, "detail": "action: open, read, find, search, click, type, back, more"}
        if self.cancelled():
            return {"ok": False, "detail": "остановлено пользователем"}
        try:
            return self._act(action, url, target, text)
        except ValueError as exc:
            return {"ok": False, "detail": str(exc)}
        except Exception as exc:
            return {"ok": False, "detail": f"не получилось: {str(exc).splitlines()[0][:200] if str(exc) else type(exc).__name__}"}

    def _act(self, action, url, target, text):
        if action in {"click", "type", "find", "search", "read"} and url and not to_url(url) and not (target or text):
            target, url = url, ""
        if action == "click" and url and not (target or text) and self.page is not None:
            target, url = url, ""
        same = False
        if url and self.page is not None and action != "open":
            dest, cur = urlparse(to_url(url)), urlparse(self.state.get("url", ""))
            same = bool(dest.hostname) and (dest.hostname or "").removeprefix("www.") == (cur.hostname or "").removeprefix("www.") \
                and (dest.path in ("", "/") or dest.path == cur.path)
        if action == "open" or (url and not same):
            dest = to_url(url or target)
            if not dest:
                q = url or target or text
                if not q:
                    return {"ok": False, "detail": "нужен адрес сайта в url"}
                dest = "https://html.duckduckgo.com/html/?q=" + quote_plus(q)
            self._goto(dest)
            if action == "open":
                return self._search(text) if text else self._view("страница открыта")
        if self.page is None:
            if not self.last_url:
                return {"ok": False, "detail": "сайт ещё не открыт: передай адрес в url"}
            self._goto(self.last_url)
        st = self.state
        if action == "read":
            if target or text:
                return self._find(target or text, fallback=False)
            return self._view("страница открыта" if url else "")
        if action == "more":
            if self.offset + TEXT_LIMIT >= len(st["text"]):
                return {"ok": False, "detail": "это конец страницы"}
            self.offset += TEXT_LIMIT
            return self._view(items=[])
        if action == "find":
            return self._find(target or text)
        if action == "search":
            return self._search(text or target)
        if action == "back":
            self.page.go_back(wait_until="domcontentloaded", timeout=15000)
            self._settle()
            if not self.allowed(self.page.url):
                self._goto(st["url"])
                return {"ok": False, "detail": "предыдущей страницы нет"}
            self.offset = 0
            self._look()
            return self._view("вернулся назад")
        if action == "click":
            return self._click(target or text)
        return self._type(target, text)

    def _find(self, q, fallback=True):
        if not q:
            return {"ok": False, "detail": "что искать? Передай text"}
        st = self.state
        stems = _stems(q)
        hits = [i for i in st["items"] if _norm(q) in _norm(i["label"])] or [
            i for i in st["items"] if stems and sum(s in _norm(i["label"]) for s in stems) >= max(1, (len(stems) + 1) // 2)]
        found = find_in(st["text"], q)
        if not hits and not found:
            if not fallback:
                return self._view()
            if any(is_search(i) for i in st["items"]):
                return self._search(q)
            return {"ok": False, "url": st["url"], "detail": f"«{q}» на странице не найдено"}
        res = {"ok": True, "url": st["url"], "title": st["title"], "detail": f"найдено на странице: {len(found) + len(hits)}",
               "text": "\n".join(found), "elements": "\n".join(line(i) for i in hits[:15])}
        if any(is_search(i) for i in st["items"]):
            res["hint"] = "это совпадения на текущей странице; для поиска по всему сайту вызови action=search"
        return res

    def _search(self, q, field=None):
        if not q:
            return {"ok": False, "detail": "что искать? Передай text"}
        st = self.state
        field = field or next((i for i in st["items"] if is_search(i)), None)
        if field is None:
            opener = next((i for i in st["items"] if i["kind"] == "button" and re.fullmatch(r"(поиск|search|открыть поиск|open search)", _norm(i["label"]))), None)
            if opener:
                self._loc(opener).click()
                self.page.wait_for_timeout(600)
                st = self._look()
                field = next((i for i in st["items"] if is_search(i) or i["kind"] == "input"), None)
        if field is None:
            host = urlparse(st["url"]).hostname
            self._goto("https://html.duckduckgo.com/html/?q=" + quote_plus(f"site:{host} {q}"))
            return self._view("своего поиска на сайте нет, искал по сайту через поисковик")
        before, pages = (st["url"], st["text"]), list(self._ctx.pages)
        loc = self._loc(field)
        loc.fill(q)
        loc.press("Enter")
        if not self._after(*before, pages):
            btn = next((i for i in self.state["items"] if i["kind"] == "button" and (i["submit"] or SEARCH_RE.search(i["label"]))), None)
            if btn:
                self._loc(btn).click()
                if self._after(*before, pages):
                    return self._view(f"поиск «{q}» выполнен")
            return {"ok": False, "url": self.state["url"], "detail": "поиск на сайте ничего не изменил"}
        return self._view(f"поиск «{q}» выполнен")

    def _click(self, target):
        st = self.state
        item, near = pick(st["items"], target)
        if item is None and target.startswith("http"):
            item = next((i for i in st["items"] if i.get("href") == target), None)
            if item is None:
                self._goto(target)
                return self._view("страница открыта")
        if item is None:
            return {"ok": False, "url": st["url"], "detail": f"элемент «{target}» на странице не найден",
                    "elements": "\n".join(line(i) for i in (near or st["items"])[:20])}
        if is_search(item):
            return {"ok": False, "url": st["url"], "detail": "это поле поиска: вызови action=search с text"}
        href = item.get("href") or ""
        nav = item["kind"] == "link" and href.startswith("http")
        risky = RISKY_RE.search(item["label"]) and not (nav and not re.search(r"удал|delete|remove|logout|выйти", _norm(item["label"] + href)))
        risky = risky or (i18n.risky(item["label"]) and not nav)
        post = item.get("submit") and item.get("method") == "post"
        if (risky or post) and not self._ask(f"Нажать «{item['label']}»"):
            return {"ok": False, "detail": "пользователь не разрешил нажатие"}
        if href and not href.startswith(("http", "javascript")):
            return {"ok": False, "detail": f"такую ссылку не открываю: {href[:60]}"}
        before, pages = (st["url"], st["text"]), list(self._ctx.pages)
        try:
            self._loc(item).click(timeout=5000)
        except Exception:
            if not nav:
                raise
            self._goto(href)
            return self._view(f"перешёл по ссылке «{item['label']}»")
        changed = self._after(*before, pages)
        if not changed and nav and href.split("#")[0] != before[0].split("#")[0]:
            self._goto(href)
            changed = True
        if not changed and item["kind"] not in {"input", "check", "select"}:
            return {"ok": False, "url": self.state["url"], "detail": f"после нажатия «{item['label']}» страница не изменилась"}
        res = self._view(f"нажал «{item['label']}»")
        res["element"] = item["label"]
        return res

    def _type(self, target, text):
        st = self.state
        fields = [i for i in st["items"] if i["kind"] in {"input", "select"}]
        item = pick(st["items"], target, {"input", "select"})[0] if target else (fields[0] if len(fields) == 1 else None)
        if item is None and not target and any(is_search(i) for i in fields):
            return self._search(text)
        if item is None:
            return {"ok": False, "detail": "поле не найдено", "elements": "\n".join(line(i) for i in fields[:15])}
        if item.get("type") == "password" or re.search(r"парол|password|card|карт[аы]|cvv|cvc", _norm(item.get("hint"))):
            return {"ok": False, "detail": "пароли и платёжные данные на сайтах я не ввожу"}
        if is_search(item) and text:
            return self._search(text, item)
        if not is_search(item) and not self._ask(f"Ввести «{text[:100]}» в поле «{item['label']}»"):
            return {"ok": False, "detail": "пользователь не разрешил ввод"}
        loc = self._loc(item)
        if item["kind"] == "select":
            loc.select_option(label=text)
        else:
            loc.fill(text)
        self.page.wait_for_timeout(400)
        self._look()
        return self._view(f"ввёл текст в «{item['label']}»", limit=1200)
