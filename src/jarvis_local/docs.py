from __future__ import annotations

import zipfile
from pathlib import Path
from xml.etree import ElementTree

from .paths import ROOT

DOCS_DIR = ROOT / "documents"
ALLOWED_READ = {".txt", ".md", ".csv", ".json", ".pdf", ".docx", ".bsl"}


def _safe_path(raw: str) -> Path | None:
    path = Path(raw).expanduser()
    if not path.is_absolute():
        path = (DOCS_DIR / path).resolve()
    else:
        path = path.resolve()
    roots = [DOCS_DIR.resolve(), ROOT.resolve()]
    if not any(str(path).lower().startswith(str(root).lower()) for root in roots):
        return None
    return path


def read_document(raw: str, limit: int = 4000) -> dict:
    path = _safe_path(raw)
    if path is None or not path.exists() or not path.is_file():
        return {"ok": False, "detail": "файл не найден или путь вне разрешённых папок"}
    if path.suffix.lower() not in ALLOWED_READ:
        return {"ok": False, "detail": "этот тип файла пока не читается"}
    try:
        if path.suffix.lower() == ".docx":
            text = _read_docx(path)
        elif path.suffix.lower() == ".pdf":
            text = _read_pdf(path)
        else:
            text = path.read_text(encoding="utf-8", errors="ignore")
    except Exception as exc:
        return {"ok": False, "detail": f"не удалось прочитать файл: {exc}"}
    text = " ".join(text.split())
    return {"ok": True, "path": str(path), "text": text[:limit], "detail": f"прочитан {path.name}"}


def write_draft(name: str, text: str) -> dict:
    DOCS_DIR.mkdir(parents=True, exist_ok=True)
    safe = "".join(ch for ch in name if ch.isalnum() or ch in {" ", "-", "_"}).strip() or "draft"
    path = DOCS_DIR / f"{safe}.txt"
    path.write_text(text, encoding="utf-8")
    return {"ok": True, "path": str(path), "detail": f"черновик сохранён: {path.name}"}


def _read_docx(path: Path) -> str:
    with zipfile.ZipFile(path) as zf:
        xml = zf.read("word/document.xml")
    root = ElementTree.fromstring(xml)
    ns = {"w": "http://schemas.openxmlformats.org/wordprocessingml/2006/main"}
    parts = [node.text or "" for node in root.findall(".//w:t", ns)]
    return " ".join(parts)


def _read_pdf(path: Path) -> str:
    data = path.read_bytes()
    # Грубое извлечение текстовых литералов PDF без внешней библиотеки.
    chunks: list[str] = []
    current = bytearray()
    in_str = False
    escape = False
    for byte in data:
        if not in_str:
            if byte == 0x28:  # (
                in_str = True
                current = bytearray()
            continue
        if escape:
            current.append(byte)
            escape = False
            continue
        if byte == 0x5C:
            escape = True
            continue
        if byte == 0x29:
            in_str = False
            try:
                chunks.append(current.decode("latin-1"))
            except Exception:
                pass
            continue
        current.append(byte)
    return " ".join(chunks)
