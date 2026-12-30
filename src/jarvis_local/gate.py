from __future__ import annotations

from .access import AccessControl
from . import i18n
from .logutil import setup_logging
from .speaker import SpeakerVerifier

log = setup_logging()


class RequestGate:
    """Единый контроль доступа. LLM, localhost и поля owner=true не выдают разрешение."""

    def __init__(self) -> None:
        self.access = AccessControl()
        self.speaker = SpeakerVerifier()

    def allow_interactive(self, *, source: str, text: str, audio, utterance_id: str, system_ok: bool = False) -> dict:
        stop_only = text.strip().lower() in {"элфин, стоп", "элфин стоп", "стоп"} or i18n.is_stop(text)
        if stop_only:
            return {"ok": True, "stop_only": True}
        if self.access.locked_session:
            return {"ok": False, "state": "Заблокировано"}
        if not self.access.owner_sid_ok():
            return {"ok": False, "state": "Заблокировано"}
        if source == "voice":
            if not self.access.registered():
                if self.access.voice_optional():
                    permit = self.access.issue(utterance_id)
                    return {"ok": True, "permit": permit.token, "state": "ожидание"}
                return {"ok": False, "state": "Нужна регистрация"}
            verdict = self.speaker.verify(audio, self.access.profile)
            log.info(
                "проверка голоса ok=%s reason=%s score=%s samples=%s",
                bool(verdict.get("ok")),
                verdict.get("reason"),
                None if verdict.get("score") is None else round(float(verdict["score"]), 4),
                0 if audio is None else int(getattr(audio, "size", 0) or 0),
            )
            if not verdict.get("ok"):
                state = "Повтори команду" if verdict.get("reason") == "repeat" else "Заблокировано"
                return {"ok": False, "state": state}
            permit = self.access.issue(utterance_id)
            return {"ok": True, "permit": permit.token, "state": "Проверяю голос"}
        if source in {"text", "tray", "hotkey"}:
            if not system_ok:
                return {"ok": False, "state": "Заблокировано", "need_system": True}
            permit = self.access.issue(utterance_id)
            return {"ok": True, "permit": permit.token}
        return {"ok": False, "state": "Заблокировано"}
