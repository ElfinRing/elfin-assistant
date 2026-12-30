from __future__ import annotations

import json
from typing import Any

from .commands import ALLOWED_ACTIONS, validate_action

SCHEMA_ACTIONS = set(ALLOWED_ACTIONS) | {"web_search", "open_url", "remember_result"}


def parse_tool_json(raw: str) -> tuple[bool, dict[str, Any] | str]:
    try:
        data = json.loads(raw)
    except json.JSONDecodeError:
        return False, "ответ не является JSON"
    if not isinstance(data, dict):
        return False, "ожидался объект"
    action = data.get("action")
    arguments = data.get("arguments", {})
    if not isinstance(action, str) or action not in SCHEMA_ACTIONS:
        return False, "неизвестное действие"
    if not isinstance(arguments, dict):
        return False, "arguments должны быть объектом"
    if action in ALLOWED_ACTIONS:
        ok, reason = validate_action(action, arguments)
        if not ok:
            return False, reason
    if action == "web_search":
        query = arguments.get("query")
        if not isinstance(query, str) or not query.strip() or len(query) > 300:
            return False, "некорректный поисковый запрос"
    if action == "open_url":
        url = arguments.get("url")
        if not isinstance(url, str) or not url.startswith(("http://", "https://")):
            return False, "разрешены только HTTP(S)"
    return True, {"action": action, "arguments": arguments}
