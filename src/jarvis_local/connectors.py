from __future__ import annotations

import json
import re
import urllib.parse
import urllib.request
from pathlib import Path

from .paths import ROOT
from . import i18n
from .webmod import is_public_http_url

ALLOWED_FILE_ROOTS = [ROOT / "documents", ROOT / "reports", ROOT / "skills"]


def github_search(query: str, limit: int = 5) -> dict:
    cleaned = query
    for token in ("найди", "на github", "github", "поиск", "релиз"):
        cleaned = cleaned.replace(token, " ")
        cleaned = cleaned.replace(token.upper(), " ")
    for token in i18n.words("commands", "github_strip"):
        cleaned = re.sub(rf"(?<!\w){re.escape(token)}(?!\w)", " ", cleaned, flags=re.I)
    cleaned = " ".join(cleaned.split()) or query
    q = urllib.parse.quote(cleaned[:180])
    url = f"https://api.github.com/search/repositories?q={q}&per_page={limit}"
    if not is_public_http_url(url):
        return {"ok": False, "detail": "адрес GitHub отклонён"}
    req = urllib.request.Request(url, headers={"Accept": "application/vnd.github+json", "User-Agent": "ElfinLocal/0.1"})
    try:
        with urllib.request.urlopen(req, timeout=20) as resp:
            data = json.loads(resp.read().decode("utf-8", errors="ignore"))
    except Exception as exc:
        return {"ok": False, "detail": f"GitHub недоступен: {exc}"}
    items = []
    for row in data.get("items") or []:
        items.append({"name": row.get("full_name"), "url": row.get("html_url"), "desc": row.get("description") or ""})
    return {"ok": True, "items": items, "detail": f"найдено {len(items)}"}


def list_local_files(query: str = "", limit: int = 20) -> dict:
    hits: list[str] = []
    needle = query.lower().strip()
    for root in ALLOWED_FILE_ROOTS:
        if not root.exists():
            continue
        for path in root.rglob("*"):
            if not path.is_file():
                continue
            if needle and needle not in path.name.lower():
                continue
            hits.append(str(path))
            if len(hits) >= limit:
                return {"ok": True, "files": hits, "detail": f"найдено {len(hits)}"}
    return {"ok": True, "files": hits, "detail": f"найдено {len(hits)}"}
