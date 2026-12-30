from __future__ import annotations

import ctypes
import time
from ctypes import wintypes

from .safety import looks_like_injection
from .vision import uia_tree
from .windows_ops import foreground_info

user32 = ctypes.windll.user32

MOUSEEVENTF_MOVE = 0x0001
MOUSEEVENTF_LEFTDOWN = 0x0002
MOUSEEVENTF_LEFTUP = 0x0004
MOUSEEVENTF_RIGHTDOWN = 0x0008
MOUSEEVENTF_RIGHTUP = 0x0010
MOUSEEVENTF_ABSOLUTE = 0x8000
MOUSEEVENTF_VIRTUALDESK = 0x4000
INPUT_MOUSE = 0
INPUT_KEYBOARD = 1
KEYEVENTF_KEYUP = 0x0002
KEYEVENTF_UNICODE = 0x0004


class MOUSEINPUT(ctypes.Structure):
    _fields_ = [
        ("dx", wintypes.LONG),
        ("dy", wintypes.LONG),
        ("mouseData", wintypes.DWORD),
        ("dwFlags", wintypes.DWORD),
        ("time", wintypes.DWORD),
        ("dwExtraInfo", ctypes.POINTER(ctypes.c_ulong)),
    ]


class KEYBDINPUT(ctypes.Structure):
    _fields_ = [
        ("wVk", wintypes.WORD),
        ("wScan", wintypes.WORD),
        ("dwFlags", wintypes.DWORD),
        ("time", wintypes.DWORD),
        ("dwExtraInfo", ctypes.POINTER(ctypes.c_ulong)),
    ]


class INPUTUNION(ctypes.Union):
    _fields_ = [("mi", MOUSEINPUT), ("ki", KEYBDINPUT)]


class INPUT(ctypes.Structure):
    _fields_ = [("type", wintypes.DWORD), ("union", INPUTUNION)]


class GuiExecutor:
    def __init__(self, dry_run: bool = False) -> None:
        self.dry_run = dry_run
        self.held_keys: set[int] = set()
        self.held_buttons: set[str] = set()
        self.cancelled = False

    def stop(self) -> None:
        self.cancelled = True
        self.release_all()

    def release_all(self) -> None:
        for vk in list(self.held_keys):
            self._key(vk, up=True)
        self.held_keys.clear()
        if "left" in self.held_buttons:
            self._mouse_flag(MOUSEEVENTF_LEFTUP)
        if "right" in self.held_buttons:
            self._mouse_flag(MOUSEEVENTF_RIGHTUP)
        self.held_buttons.clear()

    def _mouse_flag(self, flag: int, x: int | None = None, y: int | None = None) -> None:
        vx = user32.GetSystemMetrics(76)
        vy = user32.GetSystemMetrics(77)
        vw = user32.GetSystemMetrics(78)
        vh = user32.GetSystemMetrics(79)
        dx = dy = 0
        flags = flag | MOUSEEVENTF_VIRTUALDESK
        if x is not None and y is not None:
            dx = int((x - vx) * 65535 / max(vw - 1, 1))
            dy = int((y - vy) * 65535 / max(vh - 1, 1))
            flags |= MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE
        inp = INPUT(type=INPUT_MOUSE, union=INPUTUNION(mi=MOUSEINPUT(dx, dy, 0, flags, 0, None)))
        user32.SendInput(1, ctypes.byref(inp), ctypes.sizeof(INPUT))

    def _key(self, vk: int, up: bool = False) -> None:
        flags = KEYEVENTF_KEYUP if up else 0
        inp = INPUT(type=INPUT_KEYBOARD, union=INPUTUNION(ki=KEYBDINPUT(vk, 0, flags, 0, None)))
        user32.SendInput(1, ctypes.byref(inp), ctypes.sizeof(INPUT))

    def find_targets(self, name: str) -> list[dict]:
        name_l = name.lower()
        hits = []
        for item in uia_tree():
            if name_l in (item.get("name") or "").lower():
                hits.append(item)
        return hits

    def highlight(self, bbox: list[int]) -> None:
        # Подсветка без клика: кратковременно двигаем курсор к цели.
        x = int((bbox[0] + bbox[2]) / 2)
        y = int((bbox[1] + bbox[3]) / 2)
        self._mouse_flag(MOUSEEVENTF_MOVE, x, y)

    def click_target(self, name: str, button: str = "left", double: bool = False, highlight_only: bool = False) -> dict:
        if looks_like_injection(name):
            return {"ok": False, "detail": "текст цели отклонён"}
        hits = self.find_targets(name)
        if not hits:
            return {"ok": False, "detail": "цель не найдена"}
        if len(hits) > 1:
            variants = [f"{i+1}. {h.get('name')} {h.get('bbox')}" for i, h in enumerate(hits[:5])]
            return {"ok": False, "detail": "несколько похожих целей", "variants": variants}
        bbox = hits[0]["bbox"]
        self.highlight(bbox)
        if highlight_only or self.dry_run:
            return {"ok": True, "detail": "цель подсвечена без нажатия", "bbox": bbox}
        info_before = foreground_info()
        x = int((bbox[0] + bbox[2]) / 2)
        y = int((bbox[1] + bbox[3]) / 2)
        try:
            if button == "right":
                self._mouse_flag(MOUSEEVENTF_RIGHTDOWN, x, y)
                self.held_buttons.add("right")
                self._mouse_flag(MOUSEEVENTF_RIGHTUP, x, y)
                self.held_buttons.discard("right")
            else:
                self._mouse_flag(MOUSEEVENTF_LEFTDOWN, x, y)
                self.held_buttons.add("left")
                self._mouse_flag(MOUSEEVENTF_LEFTUP, x, y)
                self.held_buttons.discard("left")
                if double:
                    time.sleep(0.05)
                    self._mouse_flag(MOUSEEVENTF_LEFTDOWN, x, y)
                    self._mouse_flag(MOUSEEVENTF_LEFTUP, x, y)
        finally:
            self.release_all()
        info_after = foreground_info()
        return {"ok": True, "detail": "клик выполнен", "before": info_before, "after": info_after}

    def type_text(self, text: str) -> dict:
        if self.dry_run:
            return {"ok": True, "detail": f"dry-run ввод: {text}"}
        try:
            for ch in text:
                inp_down = INPUT(type=INPUT_KEYBOARD, union=INPUTUNION(ki=KEYBDINPUT(0, ord(ch), KEYEVENTF_UNICODE, 0, None)))
                inp_up = INPUT(type=INPUT_KEYBOARD, union=INPUTUNION(ki=KEYBDINPUT(0, ord(ch), KEYEVENTF_UNICODE | KEYEVENTF_KEYUP, 0, None)))
                user32.SendInput(1, ctypes.byref(inp_down), ctypes.sizeof(INPUT))
                user32.SendInput(1, ctypes.byref(inp_up), ctypes.sizeof(INPUT))
        finally:
            self.release_all()
        return {"ok": True, "detail": "текст введён"}
