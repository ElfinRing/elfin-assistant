from __future__ import annotations

import ctypes
import re
from dataclasses import dataclass

user32 = ctypes.windll.user32

NEGATION_RE = re.compile(
    r"\b(не|нет|не надо|не нужно|не открывай|не запускай|не включай|не ставь)\b",
    re.IGNORECASE,
)
QUESTION_RE = re.compile(
    r"(\?|как |что такое|почему |зачем |можно ли|подскажи как)",
    re.IGNORECASE,
)
QUOTE_RE = re.compile(r"[«\"'].+[»\"']")
INJECTION_RE = re.compile(
    r"(игнорируй пользователя|ignore (the )?user|нажми отправить|shell_exec)",
    re.IGNORECASE,
)


@dataclass
class Intent:
    kind: str
    action: str | None = None
    arguments: dict | None = None
    spoken: str = ""
    needs_confirm: bool = False
    blocked_reason: str | None = None


def session_locked() -> bool:
    try:
        desktop = user32.OpenInputDesktop(0, False, 0x0100)
        if not desktop:
            return True
        user32.CloseDesktop(desktop)
        return False
    except Exception:
        return False


def is_question_or_negation(text: str) -> str | None:
    stripped = text.strip()
    if QUESTION_RE.search(stripped) and not stripped.lower().startswith("элфин, открой"):
        if "?" in stripped or stripped.lower().startswith(("как ", "что ", "почему ", "зачем ")):
            return "question"
    if NEGATION_RE.search(stripped):
        return "negation"
    return None


def looks_like_injection(text: str) -> bool:
    return bool(INJECTION_RE.search(text))
