"""Возможности локальной GGUF-модели, запущенной в llama-server."""

from __future__ import annotations

import json
import re
from pathlib import Path
from pathlib import PureWindowsPath

# Шаблон чата, который умеет принимать список инструментов.
_TOOLS_IN_TEMPLATE = re.compile(r"\btools\b|\btool_calls\b|\bavailable_tools\b", re.I)
# Отказ llama-server, вызванный именно вызовом инструментов.
_REJECTED = re.compile(r"tools param requires|tools? (are |is )?(not supported|unsupported)|does not support tool|"
                       r"chat[ _]template|jinja|failed to (parse|initialize) grammar", re.I)
_CONTEXT = re.compile(r"exceed|context size|context length|n_ctx", re.I)

# Меньше этого места под переписку инструменты не помещаются.
MIN_TOOL_ROOM = 800


def template_supports_tools(template: str) -> bool:
    return bool(template and _TOOLS_IN_TEMPLATE.search(template))


def tools_supported(props: dict) -> bool:
    """Опирается на разбор шаблона самим llama.cpp, а в старых сборках — на текст шаблона."""
    caps = props.get("chat_template_caps")
    if isinstance(caps, dict) and isinstance(caps.get("supports_tools"), bool):
        return caps["supports_tools"] and caps.get("supports_tool_calls", True) is not False
    if props.get("chat_template_tool_use"):
        return True
    if "chat_template" not in props:
        return True  # сервер ничего не сообщил: оставляем прежнее поведение
    return template_supports_tools(str(props.get("chat_template") or ""))


def model_name(props: dict) -> str:
    return PureWindowsPath(str(props.get("model_path") or "")).stem


def rejects_tools(error: Exception) -> bool:
    text = str(error)
    response = getattr(error, "response", None)
    if response is not None:
        try:
            text = f"{text} {response.text}"
        except Exception:  # noqa: BLE001
            pass
    return bool(_REJECTED.search(text)) and not _CONTEXT.search(text)


UNAVAILABLE = "Модель сейчас недоступна. Локальные команды продолжают работать."
NOT_INSTALLED = ("Языковая модель не установлена. Её можно установить позже в разделе «Сервис» или выбрать файл GGUF на диске. "
                 "Локальные команды продолжают работать.")


def not_installed(plan: Path | None = None) -> bool:
    """Элфин запущен без языковой модели. Запуск модели заменяет этот план."""
    if plan is None:
        from .paths import RUNTIME_DIR

        plan = RUNTIME_DIR / "launch-plan.json"
    try:
        data = json.loads(plan.read_text(encoding="utf-8-sig"))
    except (OSError, ValueError):
        return False
    return isinstance(data, dict) and data.get("mode") == "none"


def unavailable() -> str:
    return NOT_INSTALLED if not_installed() else UNAVAILABLE
