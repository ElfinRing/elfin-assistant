from __future__ import annotations

import logging
import re
from logging.handlers import RotatingFileHandler
from pathlib import Path

from .paths import LOGS_DIR

_SECRET_MARKERS = ("password", "token", "api_key", "secret", "passwd", "bearer ")
# Известные форматы ключей провайдеров.
KEY_RE = re.compile(r"(?<![A-Za-z0-9])(?:AIza[0-9A-Za-z_\-]{30,}|AQ\.[0-9A-Za-z_\-]{30,}|gsk_[0-9A-Za-z]{20,}|xai-[0-9A-Za-z]{30,}"
                    r"|sk-(?:or-|ant-|proj-)?[0-9A-Za-z_\-]{24,}|hf_[0-9A-Za-z]{30,}|csk-[0-9A-Za-z]{30,})")
KNOWN_SECRETS: set[str] = set()


def has_secret(text: str) -> bool:
    return bool(KEY_RE.search(text or "")) or any(k in (text or "") for k in KNOWN_SECRETS)


def hide_secrets(text: str) -> str:
    for k in KNOWN_SECRETS:
        text = text.replace(k, "[ключ скрыт]")
    return KEY_RE.sub("[ключ скрыт]", text)


class RedactFilter(logging.Filter):
    def filter(self, record: logging.LogRecord) -> bool:
        msg = str(record.getMessage())
        lowered = msg.lower()
        if any(marker in lowered for marker in _SECRET_MARKERS) or has_secret(msg):
            record.msg = "[скрыто: возможный секрет]"
            record.args = ()
        return True


def setup_logging(name: str = "elfin") -> logging.Logger:
    LOGS_DIR.mkdir(parents=True, exist_ok=True)
    logger = logging.getLogger(name)
    if logger.handlers:
        return logger
    logger.setLevel(logging.INFO)
    handler = RotatingFileHandler(
        LOGS_DIR / "elfin.log",
        maxBytes=1_000_000,
        backupCount=5,
        encoding="utf-8",
    )
    handler.setFormatter(logging.Formatter("%(asctime)s %(levelname)s %(message)s"))
    handler.addFilter(RedactFilter())
    logger.addHandler(handler)
    return logger
