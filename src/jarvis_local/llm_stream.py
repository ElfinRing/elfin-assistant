"""Потоковый запрос к llama, который обрывается сразу по сигналу отмены."""

from __future__ import annotations

import threading
from typing import Any, Callable

from .openai_client import OpenAIClient, StreamError  # noqa: F401

from .paths import LLAMA_PORT

HOST, PORT = "127.0.0.1", LLAMA_PORT


def local() -> OpenAIClient:
    return OpenAIClient.local(HOST, PORT)


def stream_chat(
    payload: dict[str, Any],
    cancel_event: threading.Event | None = None,
    on_text: Callable[[str], None] | None = None,
    timeout: float = 180.0,
) -> dict[str, Any]:
    """Запрос к локальному llama. При отмене — накопленный текст и признак `cancelled`."""
    return local().stream(payload, cancel_event, on_text, timeout)


# Эти инструменты ничего не меняют, поэтому их можно не дожидаться.
READ_ONLY = {"fs_list", "fs_read", "fs_search", "app_list", "window_list", "web_search", "web_fetch"}


def call_tool(runtime, name: str, args: dict, cancel_event: threading.Event | None) -> dict:
    if cancel_event is None or name not in READ_ONLY:
        return runtime.call(name, args)
    box: dict[str, Any] = {}

    def run() -> None:
        try:
            box["result"] = runtime.call(name, args)
        except Exception as exc:  # noqa: BLE001
            box["error"] = exc

    worker = threading.Thread(target=run, daemon=True)
    worker.start()
    while worker.is_alive():
        worker.join(0.05)
        if cancel_event.is_set() and worker.is_alive():
            worker.join(0.3)
            if worker.is_alive():
                return {"ok": False, "detail": "шаг прерван пользователем до получения результата"}
    if "error" in box:
        raise box["error"]
    return box["result"]
