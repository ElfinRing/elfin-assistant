from __future__ import annotations

import ctypes
import json
import os
import subprocess
import time
import uuid
from ctypes import wintypes
from dataclasses import dataclass
from pathlib import Path

from .dpapi import protect, unprotect
from .paths import ROOT, SETTINGS_PATH
from .winproc import hidden_kwargs
from . import i18n

PROFILE_DIR = ROOT / "secure" / "owner"
PROFILE_PATH = PROFILE_DIR / "profile.dpapi"
# Учётная запись Windows, от имени которой Элфин запущен впервые.
OWNER_PATH = PROFILE_DIR / "owner.json"
STATUS_NO_VOICE = "голос не записан"


class _SID_AND_ATTRIBUTES(ctypes.Structure):
    _fields_ = [("Sid", ctypes.c_void_p), ("Attributes", wintypes.DWORD)]


class _TOKEN_USER(ctypes.Structure):
    _fields_ = [("User", _SID_AND_ATTRIBUTES)]


def current_sid() -> str:
    sid = _sid_from_token()
    if sid:
        return sid
    try:
        out = subprocess.check_output(
            ["whoami", "/user", "/fo", "csv", "/nh"],
            text=True,
            encoding="utf-8",
            errors="ignore",
            **hidden_kwargs(),
        )
    except Exception:
        return ""
    # "domain\\user","SID"
    parts = [p.strip().strip('"') for p in out.strip().split(",")]
    return parts[-1] if parts else ""


def _sid_from_token(process=None) -> str:
    token_query = 0x0008
    token_user = 1
    advapi32 = ctypes.WinDLL("advapi32", use_last_error=True)
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel32.GetCurrentProcess.restype = wintypes.HANDLE
    kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
    kernel32.LocalFree.argtypes = [ctypes.c_void_p]
    advapi32.OpenProcessToken.argtypes = [wintypes.HANDLE, wintypes.DWORD, ctypes.POINTER(wintypes.HANDLE)]
    advapi32.OpenProcessToken.restype = wintypes.BOOL
    advapi32.GetTokenInformation.argtypes = [
        wintypes.HANDLE,
        ctypes.c_int,
        ctypes.c_void_p,
        wintypes.DWORD,
        ctypes.POINTER(wintypes.DWORD),
    ]
    advapi32.GetTokenInformation.restype = wintypes.BOOL
    advapi32.ConvertSidToStringSidW.argtypes = [ctypes.c_void_p, ctypes.POINTER(wintypes.LPWSTR)]
    advapi32.ConvertSidToStringSidW.restype = wintypes.BOOL
    token = wintypes.HANDLE()
    if not advapi32.OpenProcessToken(process or kernel32.GetCurrentProcess(), token_query, ctypes.byref(token)):
        return ""
    try:
        size = wintypes.DWORD(0)
        advapi32.GetTokenInformation(token, token_user, None, 0, ctypes.byref(size))
        if size.value <= 0:
            return ""
        buf = ctypes.create_string_buffer(size.value)
        if not advapi32.GetTokenInformation(token, token_user, buf, size, ctypes.byref(size)):
            return ""
        sid_ptr = ctypes.cast(buf, ctypes.POINTER(_TOKEN_USER)).contents.User.Sid
        sid_str = wintypes.LPWSTR()
        if not advapi32.ConvertSidToStringSidW(sid_ptr, ctypes.byref(sid_str)):
            return ""
        try:
            return sid_str.value or ""
        finally:
            kernel32.LocalFree(sid_str)
    finally:
        kernel32.CloseHandle(token)


def process_sid(handle) -> str:
    """SID учётной записи, от имени которой работает другой процесс."""
    return _sid_from_token(handle) if handle else ""


def _confirm_text_default() -> bool:
    try:
        import tomllib

        data = tomllib.loads(SETTINGS_PATH.read_text(encoding="utf-8-sig"))
        return bool((data.get("safety") or {}).get("confirm_text", False))
    except Exception:
        return False


def current_user() -> str:
    return os.environ.get("USERNAME", "")


@dataclass
class Permit:
    token: str
    utterance_id: str
    session_id: str
    task_id: str
    expires_at: float
    used: bool = False


class AccessControl:
    def __init__(self) -> None:
        PROFILE_DIR.mkdir(parents=True, exist_ok=True)
        self.session_id = str(uuid.uuid4())
        self.permits: dict[str, Permit] = {}
        self.locked_session = False
        self.profile = self._load()
        self.owner_sid = self._claim_owner()

    def _load(self) -> dict:
        if not PROFILE_PATH.exists():
            return {}
        try:
            data = json.loads(unprotect(PROFILE_PATH.read_bytes()).decode("utf-8"))
            return data if isinstance(data, dict) else {}
        except Exception:
            return {}

    def _read_owner(self) -> str:
        try:
            sid = json.loads(OWNER_PATH.read_text(encoding="utf-8")).get("sid")
        except Exception:
            return ""
        return sid if isinstance(sid, str) and sid.startswith("S-1-") else ""

    def _claim_owner(self) -> str:
        """Первый запуск закрепляет владельца. Повреждённая запись или чужой профиль закрывают доступ."""
        if OWNER_PATH.exists():
            return self._read_owner()
        sid = str(self.profile.get("sid") or "")
        if not sid:
            if PROFILE_PATH.exists():
                # Профиль голоса есть, но не читается: он принадлежит другой учётной записи.
                return ""
            sid = current_sid()
        if not sid.startswith("S-1-"):
            return ""
        record = {"sid": sid, "user": current_user() if sid == current_sid() else "", "claimed_at": time.time()}
        try:
            with OWNER_PATH.open("x", encoding="utf-8") as fh:
                json.dump(record, fh, ensure_ascii=False, indent=2)
        except FileExistsError:
            return self._read_owner()
        except OSError:
            return ""
        return sid

    def confirm_text(self) -> bool:
        """Спрашивать ли подтверждение владельца на каждое сообщение, набранное в окне."""
        path = PROFILE_DIR / "policy.json"
        if not path.exists():
            return _confirm_text_default()
        try:
            return json.loads(path.read_text(encoding="utf-8"))["confirm_text"] is not False
        except Exception:
            return True

    def set_confirm_text(self, enabled: bool) -> None:
        if not self.owner_sid_ok():
            raise PermissionError("эту настройку меняет только владелец")
        path = PROFILE_DIR / "policy.json"
        tmp = path.with_suffix(".tmp")
        tmp.write_text(json.dumps({"confirm_text": bool(enabled)}), encoding="utf-8")
        os.replace(tmp, path)

    def save_profile(self, data: dict) -> None:
        if not self.owner_sid_ok() or data.get("sid") != self.owner_sid:
            raise PermissionError("записать голос может только владелец")
        PROFILE_PATH.write_bytes(protect(json.dumps(data, ensure_ascii=False).encode("utf-8")))
        self.profile = data

    def registered(self) -> bool:
        return bool(self.profile.get("sid") and self.profile.get("embedding"))

    def voice_optional(self) -> bool:
        """Пока голос не записан, голосовые команды принимаются в сессии владельца."""
        return not self.registered() and not PROFILE_PATH.exists()

    def owner_sid_ok(self) -> bool:
        expected = self.owner_sid
        if not expected:
            return False
        profile_sid = self.profile.get("sid")
        if profile_sid and profile_sid != expected:
            return False
        return current_sid() == expected

    def hello_or_system(self, reason: str) -> bool:
        if not self.owner_sid_ok():
            return False
        reason = i18n.tr(reason)
        script = ROOT / "scripts" / "Verify-Owner.ps1"
        try:
            proc = subprocess.run(
                ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(script), "-Reason", reason],
                capture_output=True,
                text=True,
                errors="replace",
                timeout=120,
                **hidden_kwargs(),
            )
            if proc.returncode == 0 and "VERIFIED" in (proc.stdout or ""):
                return True
            if "HELLO_UNAVAILABLE" in (proc.stdout or ""):
                return self._fallback_owner_check(reason)
            return False
        except Exception:
            return self._fallback_owner_check(reason)

    def _fallback_owner_check(self, reason: str) -> bool:
        """Hello недоступен: пароль и PIN не запрашиваются. Проверяем SID текущей сессии и явное подтверждение в локальном окне."""
        if not self.owner_sid_ok():
            return False
        try:
            import tkinter as tk
            from tkinter import ttk

            result = {"ok": False}
            armed = {"ok": False}
            root = tk.Tk()
            root.title(i18n.tr("Проверка владельца"))
            root.attributes("-topmost", True)
            ttk.Label(
                root,
                text=reason + i18n.tr("\nWindows Hello недоступен. Подтверди, что за этим ПК текущая учётная запись владельца."),
                wraplength=420,
            ).pack(padx=16, pady=12)

            def accept() -> None:
                if not armed["ok"] or not root.winfo_viewable():
                    return
                result["ok"] = True
                root.destroy()

            def cancel() -> None:
                result["ok"] = False
                root.destroy()

            ttk.Button(root, text=i18n.tr("Подтверждаю"), command=accept).pack(side="left", padx=12, pady=8)
            ttk.Button(root, text=i18n.tr("Отмена"), command=cancel).pack(side="left", padx=12, pady=8)
            root.update_idletasks()
            root.update()
            if not root.winfo_viewable():
                root.destroy()
                return False
            root.after(500, lambda: armed.update(ok=True))
            root.after(30000, cancel)
            root.mainloop()
            return bool(result["ok"])
        except Exception:
            return False

    def issue(self, utterance_id: str, task_id: str = "interactive", ttl: float = 20.0) -> Permit:
        permit = Permit(str(uuid.uuid4()), utterance_id, self.session_id, task_id, time.time() + ttl)
        self.permits[permit.token] = permit
        return permit

    def consume(self, token: str, utterance_id: str) -> bool:
        permit = self.permits.get(token)
        if not permit or permit.used:
            return False
        if permit.session_id != self.session_id or permit.utterance_id != utterance_id:
            return False
        if time.time() > permit.expires_at:
            return False
        permit.used = True
        return True

    def revoke_interactive(self) -> None:
        self.permits.clear()

    def status(self) -> str:
        if not self.owner_sid_ok():
            return "Заблокировано"
        if self.locked_session:
            return "Заблокировано"
        if not self.registered():
            return STATUS_NO_VOICE if self.voice_optional() else "Нужна регистрация"
        return "ожидание"
