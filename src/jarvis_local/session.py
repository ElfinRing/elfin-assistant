from __future__ import annotations

import json
import re
import threading
import time
import uuid
from collections.abc import Callable
from typing import Any

from .action_target import command_target, short
from .audio_io import list_devices, play_wav_bytes
from .commands import parse_utterance, validate_action
from .agent_tools import ToolRuntime
from .connectors import github_search, list_local_files
from .docs import read_document, write_draft
from . import experience, i18n, local_model, quick, web_policy
from .gate import RequestGate
from .gui_exec import GuiExecutor
from .learn import LearningStore
from .llm import LlamaDiagClient, OpenJarvisClient
from .paths import CONFIG_DIR
from .logutil import has_secret, hide_secrets, setup_logging
from .macros import MacroStore
from .memory import MemoryStore
from .safety import session_locked
from .schedule import Scheduler
from . import skills as skillmod
from .mcp import Hub as McpHub
from .skills import SkillError, SkillStore
from .stt import VoskWake, WhisperSTT
from .tasks import TaskCenter
from .tts import PiperTTS, clean_for_speech, split_sentences
from .vision import WatchSession, capture_window, image_to_b64, ocr_image, uia_tree
from .webmod import WebModule
from .windows_ops import (
    foreground_info,
    get_load,
    get_time,
    get_volume,
    media_action,
    media_play_pause,
    minimize_foreground,
    mute,
    open_app,
    search_files,
    set_volume,
    snap_window,
    switch_window,
)

log = setup_logging()

WEB_EXPLICIT_TOKENS = ("найди", "поищи", "в интернете", "в сети", "загугли", "релиз", "github", "последн")
WEB_AUTO_TOKENS = WEB_EXPLICIT_TOKENS + ("новост", "погод", "курс доллар", "курс евро", "актуальн", "что нового")


def _call_timeout(fn, timeout: float, default):
    box: dict = {}

    def run() -> None:
        try:
            box["value"] = fn()
        except Exception:
            box["value"] = default

    thread = threading.Thread(target=run, daemon=True)
    thread.start()
    thread.join(timeout)
    return box.get("value", default)

Listener = Callable[[str, dict[str, Any]], None]


# Те же названия, что в окне.
WEB_MODE_NOTICES = {
    "offline": "Веб: Без сети",
    "on_request": "Веб: По запросу",
    "auto": "Веб: Автопоиск",
}


class JarvisSession:
    """Голосовой и командный контур без привязки к конкретному окну."""

    def __init__(
        self,
        emit: Listener | None = None,
        confirm: Callable[[str, str], bool] | None = None,
        *,
        speak_enabled: bool = True,
        bridge_mode: bool = False,
    ) -> None:
        self.emit = emit or (lambda _event, _payload: None)
        self.confirm = confirm or (lambda _title, _body: False)
        self.speak_enabled = speak_enabled
        self.bridge_mode = bridge_mode
        self.state = "ожидание"
        self.mic_enabled = True
        self.private_mode = False
        self.enroll_chunks: list = []
        self.enroll_embeddings: list = []
        self.client = OpenJarvisClient()
        self.client.private_turn = self._private
        self.models = None  # внешние модели подключает мост
        self.style_preset = "jarvis"
        self.style_address = "ty"
        self.style_emotion = "normal"
        self.style_profanity = "off"
        self._load_style()
        self.llama = LlamaDiagClient()
        self.memory = MemoryStore(private_mode=False)
        self.gate = RequestGate()
        self.web = WebModule()
        self.learn = LearningStore()
        self.skills = SkillStore()
        self.mcp = McpHub()
        self.tasks = TaskCenter()
        self.scheduler = Scheduler()
        self.reminders = quick.Reminders(self.scheduler)
        self.macros = MacroStore()
        self.tts = PiperTTS()
        self.runtime_thread: threading.Thread | None = None
        self.last_web_summary = ""
        self.vosk = VoskWake()
        self.whisper = None
        self.gui = GuiExecutor(dry_run=False)
        self.watch = WatchSession()
        self.stop_event = threading.Event()
        self.tts_interrupt = threading.Event()
        self.reply_cancel = threading.Event()
        self.last_volume = get_volume()
        self.input_level = 0.0
        self.output_level = 0.0
        self.capture_active = False
        self.watch_active = False
        self.listen_thread: threading.Thread | None = None
        self._busy = threading.Lock()

    def start_listen(self) -> None:
        if self.listen_thread and self.listen_thread.is_alive():
            return
        self.listen_thread = threading.Thread(target=self._listen_loop, daemon=True)
        self.listen_thread.start()

    def shutdown(self) -> None:
        self.stop_event.set()
        self.emergency_stop()

    def _style_path(self):
        return CONFIG_DIR / "talk-style.json"

    def _load_style(self) -> None:
        path = self._style_path()
        if not path.exists():
            return
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except Exception:
            return
        self.set_style(
            str(data.get("preset") or "jarvis"),
            str(data.get("address") or "ty"),
            persist=False,
            emotion=str(data.get("emotion") or "normal"),
            profanity=str(data.get("profanity") or "off"),
        )

    def set_style(
        self,
        preset: str = "jarvis",
        address: str = "ty",
        persist: bool = True,
        emotion: str = "normal",
        profanity: str = "off",
    ) -> dict:
        self.client.set_style(preset or "jarvis", address or "ty", emotion or "normal", profanity or "off")
        self.style_preset = self.client.style_preset
        self.style_address = self.client.style_address
        self.style_emotion = self.client.style_emotion
        self.style_profanity = self.client.style_profanity
        if persist:
            CONFIG_DIR.mkdir(parents=True, exist_ok=True)
            self._style_path().write_text(
                json.dumps(
                    {
                        "preset": self.style_preset,
                        "address": self.style_address,
                        "emotion": self.style_emotion,
                        "profanity": self.style_profanity,
                    },
                    ensure_ascii=False,
                ),
                encoding="utf-8",
            )
        return {
            "ok": True,
            "preset": self.style_preset,
            "address": self.style_address,
            "emotion": self.style_emotion,
            "profanity": self.style_profanity,
            "prompt": self.client.history[0]["content"],
        }

    def set_state(self, value: str) -> None:
        self.state = value
        self.emit("state", {"state": value})

    def notify(self, text: str, level: str = "info") -> None:
        self.emit("notice", {"text": text, "level": level})

    def append_chat(self, role: str, text: str, extra: dict | None = None) -> None:
        payload = {"role": role, "text": text}
        if extra:
            payload.update(extra)
        said = getattr(getattr(self, "_said_local", None), "items", None)
        if said is not None and role == "assistant" and text and not (extra or {}).get("streaming"):
            said.append(i18n.tr(text))
        self.emit("chat", payload)

    def _remembered(self, text: str, action: str, arguments: dict | None, run) -> None:
        """Выполняет прямую команду и сохраняет её вместе с ответом в контекст диалога."""
        if getattr(self, "_said_local", None) is None:
            self._said_local = threading.local()
        before = len(self.client.history)
        said = self._said_local.items = []
        try:
            run()
        finally:
            self._said_local.items = None
            # Команды, которые сами обращались к модели, уже записаны в контекст.
            if said and len(self.client.history) == before and action not in {"forget_dialog", "stop_all"}:
                self.client.remember_command(text, "\n".join(said), action, arguments)

    def toggle_mic(self) -> None:
        self.mic_enabled = not self.mic_enabled
        self.notify("Микрофон включён" if self.mic_enabled else "Микрофон выключен")
        self.emit("mic", {"enabled": self.mic_enabled})

    def set_mic(self, enabled: bool) -> None:
        self.mic_enabled = bool(enabled)
        self.emit("mic", {"enabled": self.mic_enabled})

    def set_private(self, enabled: bool, quiet: bool = False) -> None:
        enabled = bool(enabled)
        changed = enabled != bool(getattr(self, "private_mode", False))
        self.private_mode = enabled
        self.memory.private_mode = enabled
        if changed and not quiet:
            self.notify("Приватный режим включён" if enabled else "Приватный режим выключен")

    def interrupt_speech(self) -> None:
        self.tts_interrupt.set()
        self.output_level = 0.0
        self.emit("levels", {"input": self.input_level, "output": 0.0})
        if self.state == "озвучивание":
            self.set_state("ожидание")

    def interrupt_reply(self) -> None:
        """Останавливает текущий ответ ради уточнения, не трогая наблюдение и доступы."""
        self.reply_cancel.set()
        self.tts_interrupt.set()
        self.web.cancel()

    def stop_current(self) -> None:
        self.reply_cancel.set()
        self.interrupt_speech()
        self.web.cancel()
        self.notify("Текущий ответ остановлен")

    def emergency_stop(self) -> None:
        self.reply_cancel.set()
        self.tts_interrupt.set()
        self.gui.stop()
        self.watch.stop()
        self.watch_active = False
        self.capture_active = False
        self.web.cancel()
        self.gate.access.revoke_interactive()
        self.output_level = 0.0
        self.set_state("ожидание")
        self.emit("watch", {"active": False, "title": ""})
        self.notify("Аварийная остановка.")

    def health(self) -> dict:
        llama_ok = False
        jarvis_ok = False
        llama_detail = "нет связи"
        jarvis_detail = "нет связи"
        # Без модели опрос закрытого порта задержал бы ответ на несколько секунд.
        if not local_model.not_installed():
            try:
                info = self.llama.health()
                llama_ok = info.get("status_code") == 200
                llama_detail = "готов" if llama_ok else f"код {info.get('status_code')}"
            except Exception as exc:
                llama_detail = str(exc)
        try:
            jarvis_ok = self.client.health()
            jarvis_detail = "готов" if jarvis_ok else "нет ответа"
        except Exception as exc:
            jarvis_detail = str(exc)
        return {
            "llama": llama_ok,
            "openjarvis": jarvis_ok,
            "llama_detail": llama_detail,
            "openjarvis_detail": jarvis_detail,
            "tts": self.tts.available(),
            "vosk": self.vosk.available(),
            "owner_registered": self.gate.access.registered(),
            "owner_status": self.gate.access.status(),
            "confirm_text": self.gate.access.confirm_text(),
            "style_preset": self.style_preset,
            "style_address": self.style_address,
            "style_emotion": self.style_emotion,
            "style_profanity": self.style_profanity,
            "watch": self.watch_active or self.capture_active,
            "state": self.state,
            "web_mode": self.web.mode,
            "language": i18n.current(),
        }

    def set_language(self, language: str) -> dict:
        before = i18n.current()
        result = i18n.select(language)
        if result["ok"] and before != i18n.current() and not getattr(self, "bridge_mode", True):
            self.tts, self.vosk, self.whisper = PiperTTS(), VoskWake(), None
        return result

    def _turn_cancel(self):
        return getattr(getattr(self, "_turn_local", None), "cancel", None)

    def _private(self) -> bool:
        return bool(getattr(self, "private_mode", False) or getattr(getattr(self, "_turn_local", None), "private", False))

    def attach(self, quote=None, images=None) -> None:
        """Цитата и изображения к следующему сообщению из окна."""
        from . import chat_context
        from .vision import load_attachment

        quote = chat_context.clean_quote(quote)
        if quote:
            quote["text"] = hide_secrets(quote["text"])
        self.client.quote = quote
        paths = [x for x in images if isinstance(x, str)] if isinstance(images, list) else []
        self.client.images = [i for i in (load_attachment(x) for x in paths[:3]) if i]
        self.client.image_note = None
        self.image_problem = ""
        if paths:
            refresh = getattr(getattr(self.client, "window", None), "refresh", None)
            if refresh:
                refresh()
            self.client.image_note = lambda note: self.emit("model_note", {"text": note})
            if len(self.client.images) < min(3, len(paths)):
                self.image_problem = "Не удалось открыть приложенное изображение."
            elif len(paths) > 3:
                self.image_problem = "К одному сообщению можно приложить не больше трёх изображений. Остальные не переданы модели."

    def handle_utterance(self, text: str, source: str = "voice", audio=None) -> None:
        if session_locked():
            self.gate.access.locked_session = True
            self.gate.access.revoke_interactive()
            self.notify("Сессия заблокирована, голосовое управление остановлено.", "warn")
            return
        utterance_id = str(uuid.uuid4())
        system_ok = False
        # Признак выставляет мост после проверки процесса на другом конце соединения.
        caller = getattr(getattr(self, "_turn_local", None), "caller", "")
        if source in {"text", "tray", "hotkey"}:
            if caller == "external":
                shown = text if len(text) <= 600 else text[:600] + "…"
                system_ok = bool(self.confirm("Запрос другой программы", f"Другая программа на этом компьютере просит Элфина выполнить:\n\n{shown}"))
                if not system_ok:
                    self.notify("Запрос другой программы отклонён.", "warn")
                    return
            elif self.bridge_mode and caller == "window" and source == "text" and not self.gate.access.confirm_text():
                # Набрано в локальном окне под учётной записью владельца. Рискованные действия подтверждаются отдельно.
                system_ok = self.gate.access.owner_sid_ok()
            elif self.bridge_mode:
                system_ok = bool(self.confirm("Проверка владельца", "Подтверди текстовую команду Элфина"))
            else:
                system_ok = self.gate.access.hello_or_system("Подтверди текстовую команду Элфина")
        import numpy as np

        if audio is None:
            audio_arr = np.zeros(0, dtype="float32")
        else:
            audio_arr = np.asarray(audio, dtype="float32")
        decision = self.gate.allow_interactive(
            source=source,
            text=text,
            audio=audio_arr,
            utterance_id=utterance_id,
            system_ok=system_ok,
        )
        if decision.get("stop_only"):
            self.emergency_stop()
            return
        if not decision.get("ok"):
            self.set_state(decision.get("state") or "Заблокировано")
            if decision.get("state") == "Повтори команду":
                self.notify("Повтори команду целиком.", "warn")
            elif decision.get("need_system"):
                self.notify("Для этой операции нужна системная проверка владельца.", "warn")
            elif source == "voice":
                self.notify("Голос не подтверждён, модель не вызывалась.", "warn")
            return
        if has_secret(text):
            self.reply("Похоже на ключ API. Я не сохранил его и никуда не отправил. Ключ вводится в настройках, в разделе «Модели».")
            return
        cancel = self._turn_cancel()
        if cancel is not None and cancel.is_set():
            # Реплику перебили до начала работы: сохраняем её в контексте для уточнения.
            self.client._remember(text, "", interrupted=True)
            return
        self.append_chat("user", text)
        problem = getattr(self, "image_problem", "")
        if problem:
            self.image_problem = ""
            if not getattr(self.client, "images", None):
                self.reply(problem)
                return
            self.emit("model_note", {"text": problem})
        if getattr(self.client, "images", None):
            # Вопрос с изображением относится к нему, поэтому его разбирает модель.
            intent = parse_utterance(text)
            if intent.kind != "blocked" and intent.action != "stop_all":
                self.ask_model(i18n.strip_wake(text))
                return
        macro = self.macros.match(text)
        if macro:
            self._remembered(text, "macro", {"name": str(macro.get("name") or "")}, lambda: self.run_macro(macro))
            return
        intent = parse_utterance(text)
        quote = getattr(self.client, "quote", None)
        if quote:
            # Смысл короткого ответа задаёт цитата.
            if intent.kind == "clarify":
                self.ask_model(i18n.strip_wake(text))
                return
            if intent.action == "remember" and (intent.arguments or {}).get("text", "").strip(" .!").lower() in {
                    "", "это", "его", "её", "ее", "всё это", "все это", "this", "that", "it", "this one", "that one"}:
                intent.arguments = {**intent.arguments, "text": quote["text"]}
        if intent.kind in {"command", "clarify"} and intent.action not in {"stop_all", "develop_skill", "list_skills", "forget_dialog", "mic_off", "mic_on", "dangerous_stub"}:
            # Точно названный навык важнее встроенной команды.
            if self._find_skill(text)[1] in {"exact", "off"}:
                self.ask_model(i18n.strip_wake(text))
                return
        if intent.kind == "blocked":
            self.reply("Эту фразу я не выполняю.")
            return
        if intent.kind == "clarify":
            self.emit("clarify", {"text": intent.blocked_reason or "Уточни команду."})
            self.reply(intent.blocked_reason or "Уточни команду.")
            return
        if intent.kind == "command":
            ok, reason = validate_action(intent.action or "", intent.arguments)
            if not ok:
                self.reply(reason)
                return
            self._remembered(text, intent.action or "", intent.arguments, lambda: self.execute(intent))
            return
        self.ask_model(i18n.strip_wake(text))

    def _emit_action(self, name: str, stage: str, target: str = "") -> None:
        payload = {"name": name, "stage": stage}
        if target:
            payload["target"] = target
        self.emit("action", payload)

    def _pending_action(self) -> dict | None:
        return getattr(getattr(self, "_action_local", None), "current", None)

    def _track(self, result: dict) -> dict:
        current = self._pending_action()
        if current is not None and not result.get("ok"):
            current["stage"] = "ошибка"
        return result

    def _mark_action(self, stage: str) -> None:
        current = self._pending_action()
        if current is not None:
            current["stage"] = stage

    def _finish_action(self) -> None:
        current = self._pending_action()
        if current is not None:
            self._action_local.current = None
            if current.get("files"):
                payload = {"name": current["name"], "stage": current["stage"], "files": current["files"]}
                if current["target"]:
                    payload["target"] = current["target"]
                self.emit("action", payload)
                return
            self._emit_action(current["name"], current["stage"], current["target"])

    def execute(self, intent) -> None:
        action = intent.action or ""
        target = command_target(action, intent.arguments or {})
        self.set_state("выполнение")
        self._emit_action(action, "исполнение", target)
        if getattr(self, "_action_local", None) is None:
            self._action_local = threading.local()
        self._action_local.current = {"name": action, "target": target, "stage": "готово"}
        try:
            self._execute(intent)
        except Exception:
            self._mark_action("ошибка")
            raise
        finally:
            self._finish_action()

    def _execute(self, intent) -> None:
        action = intent.action
        args = intent.arguments or {}
        if action == "stop_all":
            self.emergency_stop()
            self.reply("Остановился.")
            return
        if action == "forget_dialog":
            self.client.reset()
            self.reply("Текущий диалог забыт.")
            return
        if action == "mic_off":
            self.set_mic(False)
            self.reply("Микрофон выключен.")
            return
        if action == "mic_on":
            self.set_mic(True)
            self.reply("Микрофон включён.")
            return
        if action == "get_time":
            self.reply(get_time()["spoken"])
            return
        if action == "get_load":
            self.reply(get_load()["spoken"])
            return
        if action == "open_app":
            result = self._track(open_app(args["app"]))
            self.reply(("Готово. " if result["ok"] else "Не вышло. ") + result["detail"])
            return
        if action == "set_volume":
            result = self._track(set_volume(int(args["percent"])))
            self.reply(("Готово. " if result["ok"] else "Не вышло. ") + result["detail"])
            return
        if action == "mute":
            self.reply(self._track(mute(True))["detail"])
            return
        if action == "unmute":
            self.reply(self._track(mute(False))["detail"])
            return
        if action in {"volume_down", "volume_up"}:
            result = self._track(media_action(action))
            self.reply(("Готово. " if result["ok"] else "Не вышло. ") + result["detail"])
            return
        if action in {"media_prev", "media_next"}:
            self.reply(self._track(media_action(action))["detail"])
            return
        if action in {"media_pause", "media_play"}:
            self.reply(self._track(media_play_pause())["detail"])
            return
        if action == "minimize":
            self.reply(self._track(minimize_foreground())["detail"])
            return
        if action == "switch_window":
            self.reply(self._track(switch_window(args.get("title") or ""))["detail"])
            return
        if action in {"timer_set", "reminder_set", "timer_list", "timer_cancel"}:
            self.reply(self._track(quick.run_timer(self.reminders, action, args, self._private()))["detail"])
            return
        if action == "close_app":
            result = quick.close_app(args.get("name") or "", self.confirm, intent.spoken)
            if result.get("cancelled"):
                self._mark_action("отменено")
            else:
                self._track(result)
            self.reply(result["detail"])
            return
        if action in {"save_way", "list_ways", "forget_way"}:
            if self._private() or getattr(self.memory, "paused", False):
                self.reply(self._track({"ok": False, "detail": "Память сейчас выключена (приватный режим или пауза), способы недоступны."})["detail"])
            elif action == "list_ways":
                self.reply(experience.listing(self.learn))
            elif action == "forget_way":
                self.reply(self._track(experience.forget(self.learn, args.get("name") or ""))["detail"])
            else:
                self.reply(self._track(experience.save(self.learn, self.client.dialog(), args.get("name") or ""))["detail"])
            return
        if action == "remember":
            from .paths import memory_project

            text = args.get("text") or ""
            project = memory_project(text)
            result = self._track(self.memory.remember(text, project=project))
            self.reply("Запомнил." if result["ok"] else result["detail"])
            return
        if action == "search_files":
            result = self._track(search_files(args.get("query") or "", []))
            files = result.get("files") or []
            extra = ("\n" + "\n".join(files[:8])) if files else ""
            current = self._pending_action()
            if current is not None:
                current["files"] = [str(x) for x in files[:40]]
            self.reply((result.get("detail") or "") + extra)
            return
        if action == "read_document":
            result = self._track(read_document(args.get("path") or ""))
            self.reply((i18n.tr(result.get("detail") or "")) + (("\n" + result.get("text", "")[:800]) if result.get("ok") else ""))
            return
        if action == "write_draft":
            preview = args.get("text") or ""
            if not self.confirm("Черновик", f"Сохранить черновик?\n\n{preview[:400]}"):
                self._mark_action("отменено")
                self.reply("Черновик не сохранён.")
                return
            self.reply(self._track(write_draft("draft", preview))["detail"])
            return
        if action == "github_search":
            if getattr(getattr(self, "web", None), "mode", "") == "offline":
                result = self._track({"ok": False, "detail": "свежая информация не проверена: сеть для веб-модуля закрыта"})
            else:
                result = self._track(github_search(args.get("query") or intent.spoken))
            lines = [f"{item.get('name')}: {item.get('url')}" for item in result.get("items") or []]
            self.reply((result.get("detail") or "") + (("\n" + "\n".join(lines)) if lines else ""))
            return
        if action == "list_local_files":
            result = self._track(list_local_files(args.get("query") or ""))
            self.reply(result.get("detail") or "")
            return
        if action == "snap_window":
            self.reply(self._track(snap_window(args.get("side") or ""))["detail"])
            return
        if action == "save_macro":
            saved_macro = self._save_macro_from_text(args.get("text") or intent.spoken)
            if saved_macro == "Команда не сохранена.":
                self._mark_action("отменено")
            elif not saved_macro.endswith("сохранена."):
                self._mark_action("ошибка")
            self.reply(saved_macro)
            return
        if action == "look_screen":
            self.look_screen(args.get("query") or intent.spoken)
            return
        if action == "watch_window":
            info = foreground_info()
            self.watch.start(info["hwnd"], 900)
            self.watch_active = True
            self.capture_active = True
            self.emit("watch", {"active": True, "title": info["title"]})
            self.reply("Слежу за текущим окном. Скажи «перестань смотреть», чтобы остановить.")
            threading.Thread(target=self._watch_loop, daemon=True).start()
            return
        if action == "stop_watch":
            self.watch.stop()
            self.watch_active = False
            self.capture_active = False
            self.emit("watch", {"active": False, "title": ""})
            self.reply("Наблюдение остановлено.")
            return
        if action == "find_click":
            query = args.get("query") or ""
            name = i18n.tr("Справка")
            if "кнопку" in query.lower():
                name = query.split("кнопку", 1)[-1].replace("и нажми", "").replace("«", "").replace("»", "").strip()
            if not args.get("highlight_only"):
                from .ui_control import blocked
                from .ui_desktop import Desktop

                desk = Desktop()
                win = desk.info(desk.foreground())
                reason = blocked(win) if win else "нет активного окна"
                if reason:
                    self.reply(self._track({"ok": False, "detail": reason})["detail"])
                    return
                if not self.confirm("Управление окном", f"Нажать «{name}» в окне «{win['title']}»?"):
                    self._mark_action("отменено")
                    self.reply("Нажатие отменено.")
                    return
                if not desk.focus(win["hwnd"]):
                    self._mark_action("отменено")
                    self.reply("Не удалось вернуть фокус окну, нажатие отменил.")
                    return
            result = self._track(self.gui.click_target(name, highlight_only=bool(args.get("highlight_only"))))
            extra = "; ".join(result.get("variants") or [])
            self.reply(result["detail"] + (("; " + extra) if extra else ""))
            return
        if action == "dictate":
            preview = args.get("text") or ""
            info = foreground_info()
            if not self.confirm("Диктовка", f"Вставить текст в окно «{info['title']}»?\n\n{preview}"):
                self._mark_action("отменено")
                self.reply("Диктовка отменена.")
                return
            now = foreground_info()
            if now["hwnd"] != info["hwnd"]:
                self._mark_action("отменено")
                self.reply("Фокус окна изменился, вставку отменил.")
                return
            self.reply(self._track(self.gui.type_text(preview))["detail"])
            return
        if action == "web_search":
            result = self._track(self.web.search(args.get("query") or intent.spoken, explicit=True))
            if not result.get("ok"):
                self.reply(result.get("detail") or "Поиск не выполнен.")
                return
            src = result.get("sources") or []
            self.last_web_summary = result.get("summary") or ""
            self._finish_action()
            self.append_chat("assistant", result.get("summary") or "", {"sources": src, "kind": "sources"})
            links = [item.get("url") for item in src if item.get("url")]
            extra = ("\n" + "\n".join(links[:4])) if links else ""
            self.reply("Нашёл источники. Подробности на экране. " + (result.get("summary") or "")[:240] + extra)
            return
        if action == "remember_result":
            if not self.last_web_summary:
                self._mark_action("ошибка")
                self.reply("Нечего запоминать: свежего результата поиска нет.")
                return
            saved = self._track(self.memory.remember(self.last_web_summary[:400], source="веб"))
            self.reply("Запомнил результат поиска." if saved.get("ok") else saved.get("detail") or "не сохранилось")
            return
        if action == "open_url":
            self._mark_action("ошибка")
            self.reply("Открытие произвольной ссылки из фразы отключено. Назови найденный источник в чате.")
            return
        if action == "learn_rule":
            preview = self.learn.preview_rule(args.get("text") or intent.spoken, "общее")
            if self.confirm("Урок", str(preview)):
                self.learn.confirm_rule(preview)
                self.reply("Правило сохранено.")
            else:
                self._mark_action("отменено")
                self.reply("Урок не сохранён.")
            return
        if action == "develop_skill":
            self._develop_skill(args.get("task") or "")
            return
        if action == "list_skills":
            self.reply(skillmod.listing(self.skills))
            return
        if action == "dangerous_stub":
            if self.confirm("Опасное действие", f"Подтверди операцию:\n{intent.spoken}\nИсполнитель сам кнопку не нажмёт."):
                self._mark_action("ошибка")
                self.reply("Подтверждение получено, но опасные действия по умолчанию не выполняются.")
            else:
                self._mark_action("отменено")
                self.reply("Операция отменена.")
            return
        self._mark_action("ошибка")
        self.reply("Команда распознана, но ещё не подключена.")

    # ---------- навыки ----------

    def _skills_allowed(self) -> bool:
        return getattr(self, "skills", None) is not None and getattr(getattr(self, "_turn_local", None), "caller", "") != "external"

    def _find_skill(self, text: str):
        if not self._skills_allowed():
            return None, ""
        try:
            return skillmod.match(self.skills, text)
        except Exception as exc:  # noqa: BLE001
            log.info("подбор навыка: %s", exc)
            return None, ""

    def draft_skill(self, task: str, name: str = "", history: list | None = None) -> tuple[str, dict]:
        """Составляет предложение навыка. Сохраняется оно только после подтверждения."""
        from . import llm_stream

        if self._private():
            raise SkillError("В приватном режиме навыки не создаются.")
        task, name = task.strip()[:3000], name.strip()[:60]
        if has_secret(task + " " + name):
            raise SkillError("навыки с паролями и ключами не сохраняются")
        cancel = self._turn_cancel() or threading.Event()
        models = getattr(self, "models", None)
        route = None
        if models is not None and models.current():
            route = models.route(private=False, offline=getattr(self.web, "mode", "") == "offline",
                                 confirm=lambda title, body: False if cancel.is_set() else self.confirm(title, body),
                                 notify=lambda note: self.emit("model_note", {"text": note}), local_ok=self.client.health)
        if route is None and not self.client.health():
            raise SkillError("Модель сейчас недоступна, составить навык не получится.")
        context = ""
        if history and (len(task.split()) < 3 or re.search(r"\b(это|этого|так же|так|this|that|it)\b", task, re.I)):
            context = skillmod.recent_task(route.history(history) if route is not None else history)
        if not task and not context:
            raise SkillError("Опиши, что должен делать навык. Например: «разработай навык, который показывает загрузку компьютера».")

        def ask(messages: list) -> str:
            if route is not None:
                answer = route.helper(messages, cancel)
                if answer is not None:
                    return answer
            try:
                msg = llm_stream.stream_chat({"model": "jarvis35", "messages": messages, "temperature": 0.2,
                                              "max_tokens": 1800, "cache_prompt": True}, cancel, None, timeout=150)
            except Exception as exc:  # noqa: BLE001
                log.info("составление навыка: %s", exc)
                raise SkillError("Модель сейчас недоступна, составить навык не получится.") from None
            return "" if msg.get("cancelled") else (msg.get("content") or "").strip()

        skill = skillmod.draft(task, ask, name, context)
        if cancel.is_set():
            raise SkillError("Составление навыка остановлено.")
        return self.skills.propose(skill), skill

    def save_skill(self, token: str) -> dict:
        if self._private():
            self.skills.discard(token)
            raise SkillError("В приватном режиме навыки не создаются.")
        skill = self.skills.proposal(token)
        if any(skillmod.risky(st) for st in skill["steps"]):
            if not self.gate.access.hello_or_system("Подтверди подключение навыка"):
                self.skills.discard(token)
                raise SkillError("Проверка владельца не пройдена, навык не сохранён.")
        return self.skills.accept(token)

    def _develop_skill(self, task: str) -> None:
        if not self._skills_allowed():
            self._mark_action("ошибка")
            self.reply("Создавать навыки можно только из окна Элфина или голосом.")
            return
        try:
            token, skill = self.draft_skill(task, history=self.client.dialog())
        except SkillError as exc:
            self._mark_action("ошибка")
            self.reply(i18n.fmt("Навык не создан. {0}", i18n.tr(str(exc))))
            return
        body = i18n.tr("Сохранить и подключить этот навык?") + "\n\n" + skillmod.describe(skill)
        if not self.confirm(skillmod.CONFIRM_TITLE, body):
            self.skills.discard(token)
            self._mark_action("отменено")
            self.reply("Навык не сохранён.")
            return
        try:
            saved = self.save_skill(token)
        except SkillError as exc:
            self._mark_action("ошибка")
            self.reply(i18n.fmt("Навык не создан. {0}", i18n.tr(str(exc))))
            return
        call = (saved["phrases"] or [saved["name"]])[0]
        self.reply(i18n.fmt("Навык «{0}» сохранён и подключён. Чтобы запустить его, скажи «{1}».", saved["name"], call))

    def look_screen(self, query: str) -> None:
        self.capture_active = True
        self.emit("watch", {"active": True, "title": "разовый снимок"})
        image, title = capture_window()
        if image is None and title == "нет активного окна":
            from .vision import capture_monitor

            image = capture_monitor(1)
            title = "основной монитор"
        if image is None:
            self.capture_active = False
            self.emit("watch", {"active": False, "title": ""})
            self._mark_action("ошибка")
            self.reply(title)
            return
        ocr = _call_timeout(lambda: ocr_image(image), 25, [])
        tree = _call_timeout(lambda: uia_tree(), 8, [])
        facts = []
        if ocr:
            facts.append("OCR: " + "; ".join(item["text"] for item in ocr[:12]))
        if tree:
            names = [x["name"] for x in tree if x.get("name")]
            facts.append("UIA: " + "; ".join(names[:12]))
        prompt = (
            f"{query}\nОкно: {title}\nНаблюдаемые данные:\n"
            + "\n".join(facts)
            + "\nОтдели факт от предположения. Если текст неразборчив, так и скажи."
        )
        if i18n.localized():
            prompt = (f"{i18n.tr(query)}\n{i18n.fmt('Окно: {0}', i18n.tr(title))}\n{i18n.tr('Наблюдаемые данные:')}\n"
                      + "\n".join(facts) + "\n" + i18n.tr("Отдели факт от предположения. Если текст неразборчив, так и скажи."))
        cancel = self._turn_cancel()
        models = getattr(self, "models", None)
        if models is not None and models.current():
            self.emit("model_note", {"text": "Снимок экрана по этой команде разбирает только локальная модель."})
        try:
            if cancel is not None:
                answer = self.client.ask_cancellable(prompt, image_b64=image_to_b64(image), cancel_event=cancel)
            else:
                answer = self.client.ask(prompt, image_b64=image_to_b64(image))
        except Exception:
            self._mark_action("ошибка")
            answer = "Модель зрения недоступна. " + (" ".join(facts) if facts else "Локальный OCR тоже ничего не прочитал.")
        self.capture_active = False
        self.emit("watch", {"active": False, "title": ""})
        if cancel is not None and cancel.is_set():
            self._mark_action("отменено")
            self.set_state("ожидание")
            return
        self.reply(answer)

    def _watch_loop(self) -> None:
        while self.watch.active and time.time() < self.watch.deadline:
            image, title = capture_window(self.watch.hwnd)
            if image is None:
                if not self.watch.notified:
                    self.reply("Окно наблюдения недоступно. Успех по исчезновению окна не объявляю.")
                    self.watch.notified = True
                break
            digest = hash(image.tobytes()[::2000])
            if self.watch.last_hash is None:
                self.watch.last_hash = digest
            elif digest != self.watch.last_hash:
                texts = " ".join(item["text"] for item in ocr_image(image)[:20]).lower()
                if any(word in texts for word in ("ошибка", "error", "failed", *i18n.words("commands", "watch_error"))):
                    if not self.watch.notified:
                        self.reply("Повторная проверка: вижу признаки ошибки.")
                        self.watch.notified = True
                        break
                if any(word in texts for word in ("готово", "успешно", "completed", "100%", *i18n.words("commands", "watch_done"))):
                    time.sleep(1.0)
                    image2, _ = capture_window(self.watch.hwnd)
                    texts2 = " ".join(item["text"] for item in ocr_image(image2)[:20]).lower() if image2 else ""
                    if any(word in texts2 for word in ("готово", "успешно", "completed", "100%", *i18n.words("commands", "watch_done"))) and not self.watch.notified:
                        self.reply("Наблюдение завершено: вижу признаки успешного окончания.")
                        self.watch.notified = True
                        break
                self.watch.last_hash = digest
            time.sleep(1.0)
        if self.watch.active and time.time() >= self.watch.deadline:
            self.reply("Срок наблюдения истёк. Могу продлить по просьбе.")
        self.watch.stop()
        self.watch_active = False
        self.capture_active = False
        self.emit("watch", {"active": False, "title": ""})

    def ask_model(self, text: str) -> None:
        found, kind = self._find_skill(text)
        if getattr(self.client, "images", None) and kind in {"off", "missing"}:
            found, kind = None, ""
        if kind == "off":
            self.reply(i18n.fmt("Навык «{0}» отключён. Подключить его можно в разделе «Навыки».", found["name"]))
            return
        if kind == "missing":
            self.reply("Такого навыка нет. Список навыков есть в разделе «Навыки».")
            return
        snippets = []
        try:
            hits = self.memory.search(text, limit=5)
            snippets = [h["text"] for h in hits]
        except Exception:
            snippets = []
        try:
            for lesson in self.learn.relevant(text, "общее"):
                snippets.append(i18n.fmt("Урок: если {0} — {1}", lesson.get('condition'), lesson.get('expected')))
        except Exception:
            pass
        models = getattr(self, "models", None)
        route = None
        if models is not None and models.current():
            cancel = self._turn_cancel()
            if cancel is None:
                cancel = self.reply_cancel
                cancel.clear()
            route = models.route(
                private=self._private(),
                offline=getattr(self.web, "mode", "") == "offline",
                confirm=lambda title, body: False if cancel.is_set() else self.confirm(title, body),
                notify=lambda note: self.emit("model_note", {"text": note}),
                local_ok=self.client.health,
            )
            if cancel.is_set():
                self.client._remember(text, "", interrupted=True)
                self.append_chat("system", "Ответ прерван.")
                self.set_state("ожидание")
                return
        if route is None:
            if not self.client.health():
                turn = skillmod.Turn(self.skills, text, found, kind) if kind == "exact" else None
                if turn is not None and turn.first() and not turn.needs_args():
                    cancel = self._turn_cancel()
                    if cancel is None:
                        cancel = self.reply_cancel
                        cancel.clear()
                    runtime = ToolRuntime(self.web, lambda title, body: False if cancel.is_set() else self.confirm(title, body), self.emit)
                    runtime.cancel_event = cancel
                    runtime.ui_begin(text, self.client.dialog())
                    runtime._ui.private = runtime.private = self._private()
                    runtime.reminders = getattr(self, "reminders", None)
                    runtime.skills = turn
                    runtime.mcp = getattr(self, "mcp", None)
                    self.set_state("выполнение")
                    try:
                        answer = self.client._skill_only(text, runtime, found["tool"], None, cancel)
                    finally:
                        runtime._close()
                    if answer:
                        self.reply(answer)
                    else:
                        self.set_state("ожидание")
                    return
                self.reply(local_model.unavailable())
                return
            cancel = self._turn_cancel()
            if cancel is None:
                cancel = self.reply_cancel
                cancel.clear()
        self.set_state("обработка")
        self.append_chat("assistant", "", {"streaming": True})
        tags = dict(getattr(getattr(self, "_turn_local", None), "tags", None) or {})

        def emit(event: str, payload: dict) -> None:
            # Инструменты чтения работают в отдельном потоке, поэтому метки хода ставим сами.
            self.emit(event, {**tags, **payload})

        def on_delta(delta: str) -> None:
            emit("stream", {"delta": delta, "replace": True})

        def confirm(title: str, body: str) -> bool:
            return False if cancel.is_set() else self.confirm(title, body)

        runtime = ToolRuntime(self.web, confirm, emit)
        runtime.cancel_event = cancel
        if route is not None:
            runtime.route = route
            runtime.cloud_turn = True
        seen = route.history(self.client.dialog()) if route is not None else self.client.dialog()
        runtime.ui_begin(text, seen)
        if getattr(self.client, "followup", False):
            runtime.access = web_policy.Access(text, seen, followup=True)
        runtime._ui.private = runtime.private = self._private()
        runtime.reminders = getattr(self, "reminders", None)
        runtime.mcp = getattr(self, "mcp", None)
        if self._skills_allowed():
            try:
                runtime.skills = skillmod.Turn(self.skills, text, found, kind)
            except Exception as exc:  # noqa: BLE001
                log.info("навыки недоступны: %s", exc)
            if runtime.skills is not None and runtime.skills.found:
                runtime.hint = skillmod.hint(found, kind)
                runtime.force_tools = kind == "exact"
        attached = getattr(self.client, "quote", None) or getattr(self.client, "images", None)
        if not attached and not runtime.hint and not runtime.private and not getattr(self.memory, "paused", False):
            try:
                way = experience.find(self.learn, text)
            except Exception:
                way = None
            if way:
                runtime.hint = experience.hint(way)
                runtime.force_tools = True
                # Окно из одобренного способа считается названным; подтверждение всё равно спросится.
                runtime._ui.learned = way.get("exceptions") or way["condition"]
                runtime.access.grant(re.findall(r"(?m)^(\w+)\(", way.get("expected") or ""))
        before = len(self.client.history)
        if route is not None:
            self.client.route = route
            try:
                self._converse(text, snippets, runtime, on_delta, cancel, before)
            finally:
                self.client.route = None
        else:
            self._converse(text, snippets, runtime, on_delta, cancel, before)

    def _converse(self, text, snippets, runtime, on_delta, cancel, before) -> None:
        def fallback() -> str:
            return self.client.ask_cancellable(text, memory_snippets=snippets, on_delta=on_delta, cancel_event=cancel)

        try:
            try:
                answer = self.client.ask_with_tools(
                    text,
                    snippets,
                    runtime,
                    on_delta=on_delta,
                    cancel_event=cancel,
                )
            finally:
                runtime._close()
            if not answer and not cancel.is_set():
                from .llm import looks_like_action

                if looks_like_action(text):
                    answer = "Не смог выполнить действие через инструменты. Повтори просьбу."
                else:
                    answer = fallback()
                if answer:
                    on_delta(i18n.tr(answer))
        except Exception as exc:
            log.info("ошибка диалога: %s", exc)
            answer = ""
            if not cancel.is_set():
                try:
                    from .llm import looks_like_action

                    route = getattr(self.client, "route", None)
                    if route is not None and route.failed and not self.client.health():
                        self.reply(f"Не смог получить ответ. {exc}.")
                        return
                    if looks_like_action(text):
                        self.reply(f"Не смог выполнить действие: {exc}")
                        return
                    answer = fallback()
                except Exception:
                    if not cancel.is_set():
                        self.reply(f"Не смог получить ответ модели: {exc}")
                        self.set_state("ожидание")
                        return
        if cancel.is_set():
            if len(self.client.history) == before:
                self.client._remember(text, "", interrupted=True)
            self.append_chat("system", "Ответ прерван.")
            self.set_state("ожидание")
            return
        self.emit("stream_done", {"text": answer})
        self.speak(answer)
        self.set_state("ожидание")

    def reply(self, text: str) -> None:
        self._finish_action()
        self.append_chat("assistant", text)
        self.speak(text)
        self.set_state("ожидание")

    def speak(self, text: str) -> None:
        if not self.speak_enabled or self.private_mode:
            return
        if not self.tts.available():
            return
        self.tts_interrupt.clear()
        self.set_state("озвучивание")
        spoken = clean_for_speech(i18n.tr(text))
        for sentence in split_sentences(spoken) or [spoken]:
            if self.tts_interrupt.is_set():
                break
            try:
                wav = self.tts.synthesize_wav_bytes(sentence)

                def _emit_out(level: float) -> None:
                    self.output_level = float(level)
                    self.emit("levels", {"input": self.input_level, "output": self.output_level})

                play_wav_bytes(wav, on_level=_emit_out, should_stop=self.tts_interrupt.is_set)
            except Exception as exc:
                # Одна неудачная фраза не должна обрывать остальной ответ.
                log.info("фраза не озвучена: %s", exc)
        self.output_level = 0.0
        self.emit("levels", {"input": self.input_level, "output": 0.0})

    def cycle_web_mode(self) -> str:
        order = ["offline", "on_request", "auto"]
        nxt = order[(order.index(self.web.mode) + 1) % 3]
        self.set_web_mode(nxt)
        return nxt

    def set_web_mode(self, mode: str, quiet: bool = False) -> None:
        """`quiet` — окно восстанавливает уже выбранный режим, сообщать о нём не нужно."""
        before = self.web.mode
        self.web.set_mode(mode)
        mcp = getattr(self, "mcp", None)
        if mcp is not None:
            try:
                mcp.on_mode(mode)
            except Exception as exc:  # noqa: BLE001
                log.info("MCP не отключён: %s", exc)
        if mode != before and not quiet:
            self.notify(WEB_MODE_NOTICES[mode])

    def audio_devices(self) -> list[dict]:
        return list_devices()

    def on_lock(self) -> None:
        self.gate.access.locked_session = True
        self.gate.access.revoke_interactive()
        self.set_mic(False)
        self.watch.stop()
        self.watch_active = False
        self.capture_active = False
        self.gui.stop()
        self.emit("watch", {"active": False, "title": ""})
        self.notify("Сессия заблокирована. Микрофон и захват остановлены.", "warn")

    def on_unlock(self) -> None:
        self.gate.access.locked_session = False
        self.notify("Сессия разблокирована.")

    def _listen_loop(self) -> None:
        try:
            import sounddevice as sd
        except Exception as exc:
            self.notify(f"Микрофон недоступен: {exc}", "error")
            return
        samplerate = 16000
        block = 4000
        voiced: list[bytes] = []
        silence = 0
        speaking = False
        try:
            with sd.RawInputStream(samplerate=samplerate, channels=1, dtype="int16", blocksize=block) as stream:
                while not self.stop_event.is_set():
                    data, _overflow = stream.read(block)
                    pcm = bytes(data)
                    samples = memoryview(pcm).cast("h")
                    energy = sum(abs(x) for x in samples) / max(len(samples), 1)
                    level = min(1.0, energy / 4000.0)
                    if self.mic_enabled:
                        self.input_level = self.input_level * 0.65 + level * 0.35
                    else:
                        self.input_level = 0.0
                    self.emit("levels", {"input": self.input_level, "output": self.output_level})
                    if not self.mic_enabled or self.state == "озвучивание" or self.gate.access.locked_session:
                        continue
                    text = self.vosk.accept(pcm) if self.vosk.available() else ""
                    lowered = text.lower()
                    wake = i18n.wake_words()
                    if any(w in lowered for w in wake):
                        rest = lowered
                        for w in wake:
                            rest = rest.replace(w, "")
                        rest = rest.strip(" ,.")
                        if rest:
                            self.handle_utterance(text, source="voice")
                        else:
                            self.notify("Слушаю команду.")
                            self._capture_and_handle()
                    if energy > 500:
                        speaking = True
                        silence = 0
                        voiced.append(pcm)
                    elif speaking:
                        silence += 1
                        voiced.append(pcm)
                        if silence >= 4:
                            audio = b"".join(voiced)
                            voiced = []
                            speaking = False
                            silence = 0
                            self._maybe_whisper_wake(audio)
        except Exception as exc:
            self.notify(f"Ошибка записи микрофона: {exc}", "error")

    def _maybe_whisper_wake(self, pcm: bytes) -> None:
        if self.whisper is None:
            self.whisper = WhisperSTT()
        if not self.whisper.available():
            return
        import numpy as np

        audio = np.frombuffer(pcm, dtype=np.int16).astype(np.float32) / 32768.0
        text = self.whisper.transcribe(audio, language=i18n.stt_language())
        lowered = text.lower()
        if any(w in lowered for w in i18n.wake_words()):
            self.handle_utterance(text, source="voice")

    def capture_and_handle(self) -> None:
        self._capture_and_handle()

    def _capture_and_handle(self) -> None:
        from .audio_io import record_seconds

        self.set_state("запись")
        try:
            audio = record_seconds(4.0)
        except Exception as exc:
            self.notify(f"Не удалось записать команду: {exc}", "error")
            self.set_state("ожидание")
            return
        self.set_state("распознавание")
        if self.whisper is None:
            self.whisper = WhisperSTT()
        text = self.whisper.transcribe(audio, language=i18n.stt_language()) if self.whisper.available() else ""
        if text:
            self.handle_utterance(text, source="voice", audio=audio)
        else:
            self.notify("Речь не распознана.", "warn")
            self.set_state("ожидание")

    def start_runtime(self) -> None:
        if self.runtime_thread and self.runtime_thread.is_alive():
            return
        self.runtime_thread = threading.Thread(target=self._runtime_loop, daemon=True)
        self.runtime_thread.start()

    def _runtime_loop(self) -> None:
        while not self.stop_event.is_set():
            try:
                locked = session_locked()
                if locked and not self.gate.access.locked_session:
                    self.on_lock()
                elif not locked and self.gate.access.locked_session:
                    self.on_unlock()
                if not self.gate.access.locked_session:
                    self._run_due_schedule()
                    self._run_next_task()
            except Exception:
                log.info("ошибка фонового цикла")
            time.sleep(1.5)

    def _run_due_schedule(self) -> None:
        store = getattr(self, "reminders", None)
        for rule in [*self.scheduler.due(), *(store.due_private() if store else [])]:
            if self.gate.access.locked_session and not rule.get("run_when_locked"):
                continue
            alert = quick.fired_text(rule)
            if alert:
                self.emit("reminder", {"id": rule.get("id"), "text": alert, "private": bool(rule.get("private"))})
                if not getattr(self, "bridge_mode", False):
                    self.append_chat("assistant", alert)
                    self.speak(alert)
                continue
            name = rule.get("name") or "событие"
            self.notify(f"Расписание: {name}")
            self.append_chat("assistant", f"Сработало расписание: {name}")
            self.emit("schedule", {"id": rule.get("id"), "name": name})

    def _run_next_task(self) -> None:
        item = self.tasks.next_queued()
        if not item:
            return
        tid = item["id"]
        self.tasks.set_status(tid, "Выполняется")
        self.tasks.set_stage(tid, "исполнение")
        goal = (item.get("goal") or item.get("title") or "").strip()
        try:
            intent = parse_utterance(goal) if goal else None
            if intent and intent.kind == "command" and intent.action not in {"dangerous_stub", "dictate", "close_app", "save_way", "forget_way", "develop_skill"}:
                self.execute(intent)
                self.tasks.set_status(tid, "Завершена", "команда выполнена")
            elif goal:
                answer = self.client.ask(goal) if self.client.health() else "модель недоступна"
                self.tasks.set_status(tid, "Завершена", answer[:400])
            else:
                self.tasks.set_status(tid, "Ожидает владельца", "нет цели")
        except Exception as exc:
            self.tasks.set_status(tid, "Ошибка", str(exc)[:200])

    def run_macro(self, macro: dict) -> None:
        target = short(macro.get("name"))
        self._emit_action("macro", "исполнение", target)
        stage = "ошибка"
        try:
            stage = "готово" if self._run_macro_steps(macro) else "отменено"
        finally:
            self._emit_action("macro", stage, target)

    def _run_macro_steps(self, macro: dict) -> bool:
        for step in macro.get("steps") or []:
            if self.reply_cancel.is_set():
                self.reply("Команда остановлена.")
                return False
            kind = step.get("do")
            value = step.get("value") or ""
            if kind == "say":
                self.reply(value)
            elif kind == "open":
                self.reply(open_app(value).get("detail") or value)
            elif kind == "focus":
                self.reply(switch_window(value).get("detail") or value)
            elif kind == "click":
                self.reply(self.gui.click_target(value).get("detail") or value)
            elif kind == "type":
                if self.confirm("Макрос", f"Ввести текст?\n\n{value}"):
                    self.reply(self.gui.type_text(value).get("detail") or "введено")
            elif kind == "wait":
                time.sleep(min(5.0, max(0.1, float(value or 1))))
            elif kind == "agent":
                self.ask_model(value)
            pause = int(step.get("pause_ms") or 0)
            if pause:
                time.sleep(min(5.0, pause / 1000.0))
        self.set_state("ожидание")
        return True

    def _save_macro_from_text(self, raw: str) -> str:
        # «создай команду Привет: открой блокнот»
        text = raw
        name = "команда"
        phrase = ""
        body = text
        if ":" in text:
            left, body = text.split(":", 1)
            parts = left.replace("создай команду", "").replace("создай макрос", "").strip()
            name = parts or i18n.tr("команда")
            phrase = name.lower()
        steps = []
        lowered = body.lower()
        say = "скажи"
        if i18n.localized():
            canonical = i18n.command(body)[0] or ""
            if canonical.startswith("открой блокнот"):
                lowered = canonical
            say = next((w for w in i18n.words("commands", "say") if lowered.strip().startswith(w + " ")), say)
        if "открой блокнот" in lowered:
            steps.append({"do": "open", "value": "notepad"})
        if say in lowered:
            spoken = body[lowered.index(say) + len(say):].strip() if say != "скажи" else body.split("скажи", 1)[-1].strip()
            steps.append({"do": "say", "value": spoken})
        if not steps:
            steps.append({"do": "agent", "value": body.strip()})
        if not self.confirm("Новая команда", f"Сохранить «{name}»?\nФраза: {phrase or name}\nШаги: {steps}"):
            return "Команда не сохранена."
        draft = self.macros.create_draft(name, phrase or name, steps)
        if not draft.get("ok"):
            return draft.get("detail") or "ошибка"
        self.macros.activate(draft["id"])
        return f"Команда «{name}» сохранена."

    def snapshot_lists(self) -> dict:
        return {
            "tasks": self.tasks.list(),
            "rules": self.scheduler.list_rules(),
            "fires": self.scheduler.list_fires(),
            "memory": self.memory.list_facts(),
            "lessons": self.learn.list_lessons(),
            "skills": self.skills.list(),
            "macros": self.macros.list(),
        }

    def start_enroll(self) -> dict:
        self.enroll_chunks = []
        self.enroll_embeddings = []
        if not self.gate.access.owner_sid_ok():
            return {"ok": False, "op": "start", "detail": "записать голос может только владелец"}
        if not self.gate.speaker.available:
            return {"ok": False, "op": "start", "detail": "проверка голоса недоступна"}
        if not self.gate.speaker.warmup():
            return {"ok": False, "op": "start", "detail": "не удалось подготовить проверку голоса"}
        return {"ok": True, "op": "start", "count": 0, "detail": "скажите 8 разных фраз"}

    def enroll_audio(self, audio_f32, sample_rate: int = 16000) -> dict:
        import numpy as np

        audio = np.asarray(audio_f32, dtype="float32")
        if sample_rate != 16000 and audio.size:
            duration = audio.size / float(sample_rate)
            target = max(1, int(duration * 16000))
            audio = np.interp(
                np.linspace(0, audio.size - 1, target),
                np.arange(audio.size),
                audio,
            ).astype("float32")
        if audio.size < 8000:
            return {"ok": False, "op": "chunk", "count": len(self.enroll_embeddings), "detail": "фрагмент слишком короткий"}
        peak = float(np.max(np.abs(audio))) if audio.size else 0.0
        if peak > 0.995 or peak < 0.02:
            return {"ok": False, "op": "chunk", "count": len(self.enroll_embeddings), "detail": "плохой уровень записи"}
        if len(self.enroll_embeddings) >= 12:
            return {"ok": False, "op": "chunk", "count": len(self.enroll_embeddings), "detail": "уже набрано 12 фраз"}
        focused = self.gate.speaker.focus_speech(audio)
        if focused.size < 8000:
            return {"ok": False, "op": "chunk", "count": len(self.enroll_embeddings), "detail": "фрагмент слишком короткий"}
        emb = self.gate.speaker.embed(focused, 16000)
        if not emb:
            return {"ok": False, "op": "chunk", "count": len(self.enroll_embeddings), "detail": "проверка голоса недоступна, фраза не принята"}
        self.enroll_chunks.append(audio)
        self.enroll_embeddings.append(emb)
        count = len(self.enroll_embeddings)
        return {"ok": True, "op": "chunk", "count": count, "detail": f"принято фраз: {count}"}

    def finish_enroll(self) -> dict:
        from .access import current_sid

        vectors = list(self.enroll_embeddings)
        if not self.gate.access.owner_sid_ok():
            return {"ok": False, "op": "finish", "count": len(vectors), "detail": "записать голос может только владелец"}
        if len(vectors) < 8:
            return {"ok": False, "op": "finish", "count": len(vectors), "detail": "нужно 8–12 фраз"}
        dim = len(vectors[0])
        mean = [sum(v[i] for v in vectors) / len(vectors) for i in range(dim)]
        norm = sum(x * x for x in mean) ** 0.5 or 1.0
        mean = [x / norm for x in mean]
        profile = {
            "sid": current_sid(),
            "embedding": mean,
            "threshold": 0.45,
            "samples": len(vectors),
            "model": "ecapa",
        }
        self.gate.access.save_profile(profile)
        self.enroll_chunks = []
        self.enroll_embeddings = []
        return {"ok": True, "op": "finish", "detail": "профиль владельца сохранён", "samples": profile["samples"]}
