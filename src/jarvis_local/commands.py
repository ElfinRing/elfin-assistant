from __future__ import annotations

import re
from typing import Any

from .safety import Intent, is_question_or_negation, looks_like_injection
from . import i18n

APP_MAP = {
    "блокнот": "notepad",
    "notepad": "notepad",
    "калькулятор": "calc",
    "calculator": "calc",
    "проводник": "explorer",
    "explorer": "explorer",
    "браузер": "browser",
    "диспетчер задач": "taskmgr",
    "настройки": "settings",
    "параметры": "settings",
    "cursor": "cursor",
    "курсор": "cursor",
    "1с": "onec",
    "1c": "onec",
}

VOLUME_WORDS = {
    "ноль": 0,
    "десять": 10,
    "двадцать": 20,
    "тридцать": 30,
    "сорок": 40,
    "пятьдесят": 50,
    "шестьдесят": 60,
    "семьдесят": 70,
    "восемьдесят": 80,
    "девяносто": 90,
    "сто": 100,
}

ALLOWED_ACTIONS = {
    "open_app",
    "set_volume",
    "mute",
    "unmute",
    "media_pause",
    "media_play",
    "volume_down",
    "volume_up",
    "media_prev",
    "media_next",
    "get_time",
    "get_load",
    "forget_dialog",
    "remember",
    "recall",
    "stop_all",
    "mic_off",
    "mic_on",
    "look_screen",
    "watch_window",
    "stop_watch",
    "find_click",
    "minimize",
    "switch_window",
    "dictate",
    "search_files",
    "web_search",
    "open_url",
    "remember_result",
    "learn_rule",
    "develop_skill",
    "list_skills",
    "read_document",
    "write_draft",
    "github_search",
    "list_local_files",
    "snap_window",
    "save_macro",
    "timer_set",
    "reminder_set",
    "timer_list",
    "timer_cancel",
    "close_app",
    "save_way",
    "list_ways",
    "forget_way",
}

# Действия, которые языковой пакет может назначить в `commands.media`.
MEDIA_ACTIONS = {"volume_down", "volume_up", "media_prev", "media_next"}


def _media(original: str) -> Intent | None:
    action = i18n.media_command(original)
    if action in MEDIA_ACTIONS:
        return Intent(kind="command", action=action, spoken=original)
    return None


def _normalize(text: str) -> str:
    text = text.lower().replace("ё", "е")
    text = re.sub(r"[!.,;:]+", " ", text)
    text = re.sub(r"\s+", " ", text).strip()
    if text.startswith("элфин "):
        text = text[len("элфин ") :]
    if text.startswith("elfin "):
        text = text[len("elfin ") :]
    return text.strip(" ,")


# Команда «запомни» в исходном тексте: с возможным обращением и разделителями после неё.
_GAP = r"(?:[\s!.,;:]|[-–—]+(?=\s|$))"
REMEMBER_RE = re.compile(rf"[\s!.,;:]*(?:(?:элфин|elfin)[\s!.,;:]+)?запомни\w*{_GAP}*(?:(?:пожалуйста|себе){_GAP}+)*", re.I)
# Союз перед фактом: «Запомни, что …».
REMEMBER_THAT_RE = re.compile(rf"(?:(?:то|это|о том)[\s,]+)?что{_GAP}+(?=\S)", re.I)


def _remembered_fact(original: str) -> str:
    """Факт после команды «запомни» с сохранением регистра."""
    match = REMEMBER_RE.match(original)
    fact = original[match.end() if match else 0:]
    return REMEMBER_THAT_RE.sub("", fact, count=1).strip().strip(" ,.")


def parse_volume(text: str) -> int | None:
    match = re.search(r"(\d{1,3})\s*%?", text)
    if match:
        value = int(match.group(1))
        if 0 <= value <= 100:
            return value
        return None
    for word, value in VOLUME_WORDS.items():
        if word in text:
            return value
    return None


UI_VERB = r"(нажми|кликни|щелкни|введи|напечатай|впиши|набери|напиши|нарисуй|дорисуй|проведи|посчитай|вычисли|выбери|отметь|найди и|перенеси|скопируй|умножь|сложи|раздели|закрой)"


def _window_task(text: str) -> bool:
    """Составные просьбы о действиях в окне выполняет модель."""
    if re.search(rf"(открой|запусти|открыть|переключись на)\s+.+?\s(и|затем|потом)\s+(там\s+|в нем\s+|в ней\s+)?{UI_VERB}", text):
        return True
    if re.search(r"\b(нарисуй|дорисуй)\b", text):
        return True
    return bool(re.match(r"напиши\s+(в|во)\s+(блокнот|окн|поле|word|ворд|браузер|калькулятор|notepad|строк|поиск)", text))


def parse_utterance(raw: str) -> Intent:
    original = raw.strip()
    if not looks_like_injection(original):
        from .skills import parse as parse_skill

        pack = i18n.active()
        if not (pack.injection and pack.injection.search(original)):
            skill = parse_skill(original)
            if skill:
                return Intent(kind="command", action=skill[0], arguments=skill[1], spoken=original)
    if not i18n.localized():
        return _parse(raw)
    if looks_like_injection(original):
        return _parse(raw)
    if not (pack.injection and pack.injection.search(original)):
        media = _media(original)
        if media:
            return media
    canonical, flag = i18n.command(original)
    if flag == "injection":
        return Intent(kind="blocked", spoken=original, blocked_reason="экранный или распознанный текст не является командой")
    if flag == "negation":
        return Intent(kind="chat", spoken=original, blocked_reason="отрицание")
    if flag:
        return Intent(kind="chat", spoken=original)
    if canonical is None:
        # Русские команды продолжают работать и при другом языке.
        return _parse(raw)
    intent = _parse(canonical)
    intent.spoken = original
    args = intent.arguments or {}
    if intent.action in {"look_screen", "watch_window"}:
        args["query"] = original
    elif intent.action == "github_search":
        args["query"] = original
    elif intent.action in {"learn_rule", "dangerous_stub"}:
        args["text"] = original
    return intent


def _parse(raw: str) -> Intent:
    original = raw.strip()
    if looks_like_injection(original):
        return Intent(kind="blocked", spoken=original, blocked_reason="экранный или распознанный текст не является командой")
    flag = is_question_or_negation(original)
    text = _normalize(original)
    if not text:
        return Intent(kind="empty", spoken=original)
    from . import experience, quick
    from .skills import parse as parse_skill

    skill = parse_skill(original)
    if skill:
        return Intent(kind="command", action=skill[0], arguments=skill[1], spoken=original)

    fast = experience.parse(original) or quick.parse(original)
    if fast:
        return Intent(kind="command", action=fast[0], arguments=fast[1], spoken=original)
    if flag == "negation":
        return Intent(kind="chat", spoken=original, blocked_reason="отрицание")

    if text in {"стоп", "остановись", "прекрати"}:
        return Intent(kind="command", action="stop_all", spoken=original)
    if "забудь диалог" in text or text == "забудь разговор":
        return Intent(kind="command", action="forget_dialog", spoken=original)
    if text.startswith("запомни"):
        fact = _remembered_fact(original)
        return Intent(kind="command", action="remember", arguments={"text": fact}, spoken=original)
    if "сколько времени" in text or text in {"который час", "время"}:
        return Intent(kind="command", action="get_time", spoken=original)
    if flag == "question":
        return Intent(kind="chat", spoken=original)
    media = _media(original)
    if media:
        return media
    if re.search(r"загрузк\w*.{0,16}(пк|компьютер|процессор)", text):
        return Intent(kind="command", action="get_load", spoken=original)
    if "выключи микрофон" in text or "отключи микрофон" in text:
        return Intent(kind="command", action="mic_off", spoken=original)
    if "включи микрофон" in text:
        return Intent(kind="command", action="mic_on", spoken=original)
    if "перестань смотреть" in text or "останови наблюдение" in text:
        return Intent(kind="command", action="stop_watch", spoken=original)
    if _window_task(text):
        return Intent(kind="chat", spoken=original)
    if text.startswith("посмотри на экран") or "объясни ошибку" in text:
        return Intent(kind="command", action="look_screen", arguments={"query": original}, spoken=original)
    if text.startswith("следи за"):
        return Intent(kind="command", action="watch_window", arguments={"query": original}, spoken=original)
    if "найди кнопку" in text and "нажми" in text:
        return Intent(kind="command", action="find_click", arguments={"query": original}, spoken=original, needs_confirm=False)
    if "покажи куда нажать" in text or "покажи, куда нажать" in original.lower():
        return Intent(kind="command", action="find_click", arguments={"query": original, "highlight_only": True}, spoken=original)

    if "громкость" in text or "звук на" in text:
        value = parse_volume(text)
        if value is None:
            return Intent(kind="clarify", spoken=original, blocked_reason="нужно число громкости от 0 до 100")
        return Intent(kind="command", action="set_volume", arguments={"percent": value}, spoken=original)
    if "выключи звук" in text or "без звука" in text:
        return Intent(kind="command", action="mute", spoken=original)
    if "включи звук" in text:
        return Intent(kind="command", action="unmute", spoken=original)
    if "пауза" in text or "приостанови воспроизведение" in text:
        return Intent(kind="command", action="media_pause", spoken=original)
    if "продолжи воспроизведение" in text or "продолжить воспроизведение" in text:
        return Intent(kind="command", action="media_play", spoken=original)
    if text.startswith("сверни"):
        return Intent(kind="command", action="minimize", spoken=original)
    if text.startswith("переключись на") or text.startswith("переключи окно"):
        title = text.split("на", 1)[-1].strip()
        return Intent(kind="command", action="switch_window", arguments={"title": title}, spoken=original)
    if text.startswith("продиктуй") or text.startswith("напиши"):
        payload = original.split(" ", 1)[-1]
        return Intent(kind="command", action="dictate", arguments={"text": payload}, spoken=original, needs_confirm=True)
    if (
        "найди в интернете" in text
        or text.startswith("проверь на сайте")
        or "что изменилось в последней" in text
        or "последний релиз" in text
        or "последняя версия" in text
        or text.startswith("найди последний")
    ):
        return Intent(kind="chat", spoken=original)
    if text.startswith("покажи файлы") or text.startswith("список файлов"):
        return Intent(kind="chat", spoken=original)
    if "github" in text and not re.search(r"на сайте|зайди|перейди|нажми|github\.com", original.lower()) and ("найди" in text or "поиск" in text or "релиз" in text):
        return Intent(kind="command", action="github_search", arguments={"query": original}, spoken=original)
    if text.startswith("открой ссылку") or text.startswith("открой второй источник"):
        return Intent(kind="command", action="open_url", arguments={"url": original}, spoken=original)
    if "запомни результат" in text:
        return Intent(kind="command", action="remember_result", spoken=original)
    if "в следующий раз делай так" in text or text.startswith("это неправильно"):
        return Intent(kind="command", action="learn_rule", arguments={"text": original}, spoken=original)
    if text.startswith("найди файл") or text.startswith("прочитай файл") or text.startswith("прочитай документ"):
        return Intent(kind="chat", spoken=original)
    if text.startswith("сохрани черновик"):
        payload = original.split(" ", 2)[-1]
        return Intent(kind="command", action="write_draft", arguments={"text": payload}, spoken=original, needs_confirm=True)
    if "на левую половину" in text or "слева экрана" in text:
        return Intent(kind="command", action="snap_window", arguments={"side": "left"}, spoken=original)
    if "на правую половину" in text or "справа экрана" in text:
        return Intent(kind="command", action="snap_window", arguments={"side": "right"}, spoken=original)
    if "разверни окно" in text or "на весь экран" in text:
        return Intent(kind="command", action="snap_window", arguments={"side": "max"}, spoken=original)
    if text.startswith("создай команду") or text.startswith("создай макрос"):
        return Intent(kind="command", action="save_macro", arguments={"text": original}, spoken=original, needs_confirm=True)

    open_match = re.search(r"(открой|запусти|открыть)\s+(.+)", text)
    if open_match:
        target = open_match.group(2).strip()
        if re.search(rf"\s{UI_VERB}\b", target) or re.search(r"https?://|\bсайт", original.lower()):
            return Intent(kind="chat", spoken=original)
        for name, app_id in APP_MAP.items():
            if name in target:
                return Intent(kind="command", action="open_app", arguments={"app": app_id}, spoken=original)
        return Intent(kind="chat", spoken=original)

    if any(word in text for word in ("перезагруз", "выключи компьютер")):
        return Intent(
            kind="command",
            action="dangerous_stub",
            arguments={"text": original},
            spoken=original,
            needs_confirm=True,
        )

    return Intent(kind="chat", spoken=original)


def validate_action(action: str, arguments: dict[str, Any] | None) -> tuple[bool, str]:
    if action not in ALLOWED_ACTIONS and action != "dangerous_stub":
        return False, "действие не входит в белый список"
    arguments = arguments or {}
    if action == "set_volume":
        value = arguments.get("percent")
        if not isinstance(value, int) or not 0 <= value <= 100:
            return False, "громкость должна быть целым числом 0–100"
    if action == "open_app":
        app = arguments.get("app")
        if app not in set(APP_MAP.values()):
            return False, "приложение не разрешено"
    if action == "search_files":
        query = arguments.get("query")
        if not isinstance(query, str) or not query or len(query) > 120:
            return False, "некорректный поисковый запрос"
    return True, ""
