"""Низкоуровневый доступ к окнам Windows для инструментов управления окном."""

from __future__ import annotations

import ctypes
import math
import os
import threading
import time
from ctypes import wintypes

import psutil
from PIL import Image

from .gui_exec import (
    INPUT,
    INPUT_KEYBOARD,
    INPUTUNION,
    KEYBDINPUT,
    KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE,
    MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP,
    GuiExecutor,
)

user32 = ctypes.WinDLL("user32", use_last_error=True)
gdi32 = ctypes.WinDLL("gdi32")
dwmapi = ctypes.WinDLL("dwmapi")
kernel32 = ctypes.WinDLL("kernel32")

H = wintypes.HANDLE
for _name, _res, _args in (
    ("GetForegroundWindow", H, []),
    ("SetForegroundWindow", wintypes.BOOL, [H]),
    ("BringWindowToTop", wintypes.BOOL, [H]),
    ("ShowWindow", wintypes.BOOL, [H, ctypes.c_int]),
    ("IsWindow", wintypes.BOOL, [H]),
    ("IsWindowVisible", wintypes.BOOL, [H]),
    ("IsIconic", wintypes.BOOL, [H]),
    ("IsWindowEnabled", wintypes.BOOL, [H]),
    ("GetWindowRect", wintypes.BOOL, [H, ctypes.POINTER(wintypes.RECT)]),
    ("GetWindowTextW", ctypes.c_int, [H, wintypes.LPWSTR, ctypes.c_int]),
    ("GetClassNameW", ctypes.c_int, [H, wintypes.LPWSTR, ctypes.c_int]),
    ("GetWindowThreadProcessId", wintypes.DWORD, [H, ctypes.POINTER(wintypes.DWORD)]),
    ("GetWindowLongW", wintypes.LONG, [H, ctypes.c_int]),
    ("GetWindow", H, [H, wintypes.UINT]),
    ("GetAncestor", H, [H, wintypes.UINT]),
    ("WindowFromPoint", H, [wintypes.POINT]),
    ("AttachThreadInput", wintypes.BOOL, [wintypes.DWORD, wintypes.DWORD, wintypes.BOOL]),
    ("GetWindowDC", H, [H]),
    ("ReleaseDC", ctypes.c_int, [H, H]),
    ("PrintWindow", wintypes.BOOL, [H, H, wintypes.UINT]),
    ("SetWindowPos", wintypes.BOOL, [H, H, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int, wintypes.UINT]),
    ("PostMessageW", wintypes.BOOL, [H, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]),
    ("GetAsyncKeyState", ctypes.c_short, [ctypes.c_int]),
):
    _fn = getattr(user32, _name)
    _fn.restype, _fn.argtypes = _res, _args
for _name, _res, _args in (
    ("CreateCompatibleDC", H, [H]),
    ("CreateCompatibleBitmap", H, [H, ctypes.c_int, ctypes.c_int]),
    ("SelectObject", H, [H, H]),
    ("DeleteObject", wintypes.BOOL, [H]),
    ("DeleteDC", wintypes.BOOL, [H]),
    ("GetDIBits", ctypes.c_int, [H, H, wintypes.UINT, wintypes.UINT, ctypes.c_void_p, ctypes.c_void_p, wintypes.UINT]),
):
    _fn = getattr(gdi32, _name)
    _fn.restype, _fn.argtypes = _res, _args
dwmapi.DwmGetWindowAttribute.argtypes = [H, wintypes.DWORD, ctypes.c_void_p, wintypes.DWORD]

ENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, H, wintypes.LPARAM)
SKIP_CLASSES = {"Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd", "Windows.UI.Core.CoreWindow"}

KEYS = {
    "enter": 0x0D, "return": 0x0D, "ввод": 0x0D, "энтер": 0x0D, "tab": 0x09, "esc": 0x1B, "escape": 0x1B,
    "backspace": 0x08, "delete": 0x2E, "del": 0x2E, "space": 0x20, "пробел": 0x20, "up": 0x26, "down": 0x28,
    "left": 0x25, "right": 0x27, "вверх": 0x26, "вниз": 0x28, "влево": 0x25, "вправо": 0x27, "home": 0x24,
    "end": 0x23, "pageup": 0x21, "pagedown": 0x22, "ctrl": 0x11, "control": 0x11, "shift": 0x10, "alt": 0x12,
    **{f"f{i}": 0x6F + i for i in range(1, 13)},
}


class Interrupted(RuntimeError):
    pass


def parse_keys(raw: str) -> list[int]:
    """Сочетание клавиш внутри окна. Системные сочетания и переключение окон запрещены."""
    parts = [p.strip().lower() for p in (raw or "").replace(" ", "+").split("+") if p.strip()]
    if not parts or len(parts) > 3:
        raise ValueError(f"непонятная клавиша: {raw}")
    codes = []
    for p in parts:
        if p in KEYS:
            codes.append(KEYS[p])
        elif len(p) == 1 and p.isascii() and p.isalnum():
            codes.append(ord(p.upper()))
        else:
            raise ValueError(f"клавиша «{p}» не поддерживается")
    mods = set(codes)
    if 0x12 in mods and mods & {0x09, 0x1B, 0x20}:
        raise ValueError("сочетания переключения окон недоступны")
    if 0x11 in mods and 0x1B in mods:
        raise ValueError("системное сочетание недоступно")
    if {0x11, 0x12} <= mods or ({0x11, 0x10} <= mods and codes[-1] in (ord("S"), ord("J"), ord("X"))):
        raise ValueError("системное сочетание недоступно")
    if 0x11 in mods and codes[-1] == ord("V"):
        raise ValueError("вставка из буфера обмена недоступна, передай текст")
    if 0x10 in mods and codes[-1] == 0x2E:
        raise ValueError("безвозвратное удаление недоступно")
    return codes


def _text(hwnd) -> str:
    buf = ctypes.create_unicode_buffer(512)
    user32.GetWindowTextW(hwnd, buf, 512)
    return buf.value


def _cls(hwnd) -> str:
    buf = ctypes.create_unicode_buffer(256)
    user32.GetClassNameW(hwnd, buf, 256)
    return buf.value


def _pid(hwnd) -> int:
    pid = wintypes.DWORD()
    user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    return int(pid.value)


def _rect(hwnd) -> tuple[int, int, int, int]:
    r = wintypes.RECT()
    user32.GetWindowRect(hwnd, ctypes.byref(r))
    return r.left, r.top, r.right, r.bottom


def _enum(parent=None) -> list[int]:
    out: list[int] = []

    @ENUMPROC
    def cb(hwnd, _):
        out.append(int(hwnd))
        return True

    if parent:
        user32.EnumChildWindows(H(parent), cb, 0)
    else:
        user32.EnumWindows(cb, 0)
    return out


def _cloaked(hwnd) -> bool:
    v = ctypes.c_int(0)
    dwmapi.DwmGetWindowAttribute(hwnd, 14, ctypes.byref(v), 4)
    return bool(v.value)


def _root(hwnd) -> int:
    return int(user32.GetAncestor(hwnd, 3) or hwnd or 0) if hwnd else 0


class _BMI(ctypes.Structure):
    _fields_ = [("size", wintypes.DWORD), ("w", wintypes.LONG), ("h", wintypes.LONG), ("planes", wintypes.WORD),
                ("bits", wintypes.WORD), ("comp", wintypes.DWORD), ("img", wintypes.DWORD), ("xp", wintypes.LONG),
                ("yp", wintypes.LONG), ("used", wintypes.DWORD), ("imp", wintypes.DWORD), ("colors", wintypes.DWORD * 3)]


def _in_thread(fn, timeout: float, default):
    box: dict = {}

    def run():
        try:
            import uiautomation as auto

            with auto.UIAutomationInitializerInThread():
                box["v"] = fn(auto)
        except Exception:
            box["v"] = default

    t = threading.Thread(target=run, daemon=True)
    t.start()
    t.join(timeout)
    return box.get("v", default)


def _clean(s: str) -> str:
    s = "".join(ch for ch in (s or "") if not ("\ue000" <= ch <= "\uf8ff") and ch not in "\u200e\u200f\u202a\u202c")
    return " ".join(s.split())


def _value(auto, c, kind: str, limit: int = 4000) -> str | None:
    try:
        if c.IsPassword:
            return None
        if kind in {"Edit", "ComboBox", "Document", "Spinner"}:
            p = c.GetPattern(auto.PatternId.ValuePattern)
            if p is not None:
                v = p.Value
                if v or kind != "Document":
                    return str(v or "")[-limit:] if limit > 4000 else str(v or "")[:limit]
        if kind in {"Edit", "Document"}:
            p = c.GetPattern(auto.PatternId.TextPattern)
            if p is not None:
                return str(p.DocumentRange.GetText(limit) or "")
        if kind == "Slider":
            p = c.GetPattern(auto.PatternId.RangeValuePattern)
            if p is not None:
                return f"{p.Value:g}"
    except Exception:
        return None
    return None


def _state(auto, c, kind: str) -> str:
    try:
        if kind in {"CheckBox", "Button", "RadioButton", "ListItem", "TabItem", "MenuItem", "TreeItem"}:
            if kind in {"CheckBox", "Button"}:
                p = c.GetPattern(auto.PatternId.TogglePattern)
                if p is not None:
                    return "вкл" if p.ToggleState == 1 else "выкл"
            if kind != "CheckBox":
                p = c.GetPattern(auto.PatternId.SelectionItemPattern)
                if p is not None and p.IsSelected:
                    return "выбран"
        if kind in {"ComboBox", "MenuItem", "TreeItem"}:
            p = c.GetPattern(auto.PatternId.ExpandCollapsePattern)
            if p is not None and p.ExpandCollapseState == 1:
                return "раскрыт"
    except Exception:
        pass
    return ""


CONTAINERS = {"Pane", "Group", "Custom", "ToolBar", "MenuBar", "List", "Tree", "Table", "Tab", "TitleBar", "StatusBar",
              "Header", "DataGrid", "Window", "Menu", "AppBar", "Thumb", "Separator", "Image"}


class Desktop:
    def __init__(self) -> None:
        self.gui = GuiExecutor()
        self._names: dict[int, tuple[str, str]] = {}

    def _proc(self, pid: int) -> tuple[str, str]:
        if pid not in self._names:
            try:
                p = psutil.Process(pid)
                name = p.name().lower()
                try:
                    cmd = " ".join(p.cmdline())
                except Exception:
                    cmd = ""
                self._names[pid] = (name, cmd)
            except Exception:
                return "", ""
        return self._names[pid]

    def info(self, hwnd: int) -> dict | None:
        if not hwnd or not user32.IsWindow(hwnd):
            return None
        cls = _cls(hwnd)
        pid = _pid(hwnd)
        app_pid = pid
        if cls == "ApplicationFrameWindow":
            for child in _enum(hwnd):
                cp = _pid(child)
                if cp != pid:
                    app_pid = cp
                    break
        exe, cmd = self._proc(app_pid)
        return {"hwnd": int(hwnd), "pid": app_pid, "host": pid, "title": _clean(_text(hwnd)), "cls": cls, "exe": exe,
                "cmd": cmd, "rect": _rect(hwnd), "minimized": bool(user32.IsIconic(hwnd))}

    def windows(self) -> list[dict]:
        out = []
        for hwnd in _enum():
            if not user32.IsWindowVisible(hwnd) or _cloaked(hwnd):
                continue
            title = _text(hwnd)
            if not title.strip():
                continue
            ex = user32.GetWindowLongW(hwnd, -20)
            if ex & 0x80 and not ex & 0x40000:
                continue
            if user32.GetWindow(hwnd, 4) and not ex & 0x40000:
                continue
            l, t, r, b = _rect(hwnd)
            if not user32.IsIconic(hwnd) and (r - l < 120 or b - t < 80):
                continue
            if _cls(hwnd) in SKIP_CLASSES:
                continue
            item = self.info(hwnd)
            if item:
                out.append(item)
        return out

    def foreground(self) -> int:
        return _root(user32.GetForegroundWindow())

    def family(self, hwnd: int) -> list[int]:
        """Само окно и принадлежащие ему диалоги и всплывающие меню."""
        out = [hwnd]
        host = _pid(hwnd)
        for h in _enum():
            if h == hwnd or not user32.IsWindowVisible(h) or _pid(h) != host:
                continue
            if _root(h) == hwnd:
                out.append(h)
            elif not user32.GetWindow(h, 4) and not _text(h).strip() and _cls(h) not in SKIP_CLASSES:
                l, t, r, b = _rect(h)
                L, T, R, B = _rect(hwnd)
                if r - l > 10 and b - t > 10 and l < R and r > L and t < B and b > T and (r - l) * (b - t) < (R - L) * (B - T):
                    out.append(h)
        return out

    def owns(self, hwnd: int, other: int) -> bool:
        return bool(other) and (other == hwnd or _root(other) == hwnd or other in self.family(hwnd))

    def focused(self, hwnd: int) -> bool:
        fg = user32.GetForegroundWindow()
        return bool(fg) and self.owns(hwnd, int(fg))

    def focus(self, hwnd: int) -> bool:
        if user32.IsIconic(hwnd):
            user32.ShowWindow(hwnd, 9)
            time.sleep(0.3)
        for attempt in range(4):
            if self.focused(hwnd):
                return True
            target = hwnd
            if not user32.IsWindowEnabled(hwnd):
                target = next((h for h in self.family(hwnd)[1:] if user32.IsWindowEnabled(h)), hwnd)
            fg = user32.GetForegroundWindow()
            me = kernel32.GetCurrentThreadId()
            other = user32.GetWindowThreadProcessId(fg, None) if fg else 0
            if attempt >= 1:
                # Пустое движение мыши снимает ограничение на смену активного окна.
                self.gui._mouse_flag(MOUSEEVENTF_MOVE)
            attached = bool(other and other != me and user32.AttachThreadInput(me, other, True))
            try:
                user32.BringWindowToTop(target)
                user32.SetForegroundWindow(target)
            finally:
                if attached:
                    user32.AttachThreadInput(me, other, False)
            time.sleep(0.25)
        return self.focused(hwnd)

    def close(self, hwnd: int) -> bool:
        """Обычное закрытие окна: программа сама спросит о несохранённом."""
        return bool(user32.PostMessageW(hwnd, 0x0010, 0, 0))

    def alive(self, hwnd: int) -> bool:
        return bool(user32.IsWindow(hwnd) and user32.IsWindowVisible(hwnd))

    def restore(self, hwnd: int) -> None:
        if user32.IsIconic(hwnd):
            user32.ShowWindow(hwnd, 4)
            time.sleep(0.5)

    def point_ok(self, hwnd: int, x: int, y: int) -> bool:
        hit = user32.WindowFromPoint(wintypes.POINT(int(x), int(y)))
        if not hit:
            return False
        top = int(user32.GetAncestor(hit, 2) or hit)
        return self.owns(hwnd, top)

    # ---------- дерево ----------

    def tree(self, hwnd: int, limit: int = 700, seconds: float = 6.0) -> list[dict]:
        fam = self.family(hwnd)

        def walk(auto):
            items: list[dict] = []
            end = time.time() + seconds
            # Диалоги и меню идут первыми: они поверх окна.
            for h in [*fam[1:], hwnd]:
                root = auto.ControlFromHandle(h)
                if not root:
                    continue
                for c, depth in auto.WalkControl(root, includeTop=h != hwnd, maxDepth=24):
                    if len(items) >= limit or time.time() > end:
                        return items
                    try:
                        kind = c.ControlTypeName.replace("Control", "")
                        if kind == "ScrollBar":
                            continue
                        name = _clean(c.Name)
                        aid = c.AutomationId or ""
                        if not name and kind in CONTAINERS and not (kind in {"Pane", "Custom", "Image", "Group"}):
                            continue
                        if c.IsOffscreen:
                            continue
                        r = c.BoundingRectangle
                        if r.right - r.left < 2 or r.bottom - r.top < 2:
                            continue
                        cls = c.ClassName or ""
                        if cls == "RepeatButton":
                            continue
                        item = {"type": kind, "name": name[:160], "aid": aid, "cls": cls, "depth": depth,
                                "rect": (r.left, r.top, r.right, r.bottom), "popup": h != hwnd}
                        if kind in {"Edit", "Document", "ComboBox"} and c.IsPassword:
                            item["password"] = True
                        else:
                            v = _value(auto, c, kind)
                            if v is not None:
                                item["value"] = v
                        if name or kind == "CheckBox":
                            st = _state(auto, c, kind)
                            if st:
                                item["state"] = st
                        if kind in {"Edit", "Document", "ComboBox"} and c.HasKeyboardFocus:
                            item["focus"] = True
                        if not name and kind in CONTAINERS and (r.right - r.left) * (r.bottom - r.top) < 40000:
                            continue
                        if name and kind in {"Button", "MenuItem", "SplitButton"} and not c.IsEnabled:
                            item["disabled"] = True
                        items.append(item)
                    except Exception:
                        continue
            return items

        return _in_thread(walk, seconds + 4, [])

    def focused_field(self, hwnd: int) -> dict | None:
        pids = {_pid(hwnd), (self.info(hwnd) or {}).get("pid")}

        def get(auto):
            c = auto.GetFocusedControl()
            if not c:
                return None
            kind = c.ControlTypeName.replace("Control", "")
            r = c.BoundingRectangle
            cx, cy = (r.left + r.right) // 2, (r.top + r.bottom) // 2
            mine = c.ProcessId in pids or self.point_ok(hwnd, cx, cy)
            out = {"type": kind, "name": _clean(c.Name), "mine": bool(mine), "rect": (r.left, r.top, r.right, r.bottom)}
            if c.IsPassword:
                out["password"] = True
                return out
            v = _value(auto, c, "Edit" if kind in {"Custom", "Group", "Pane"} else kind, 200000)
            if v is not None:
                out["value"] = v
            return out

        return _in_thread(get, 5, None)

    def _locate(self, auto, hwnd, item):
        """Находит живой элемент дерева по описанию из tree()."""
        fam = self.family(hwnd)
        l, t, r, b = item["rect"]
        end = time.time() + 5
        for h in [*fam[1:], hwnd]:
            root = auto.ControlFromHandle(h)
            if not root:
                continue
            for c, _ in auto.WalkControl(root, includeTop=h != hwnd, maxDepth=24):
                if time.time() > end:
                    return None
                try:
                    if c.ControlTypeName.replace("Control", "") != item["type"]:
                        continue
                    q = c.BoundingRectangle
                    if abs(q.left - l) <= 6 and abs(q.top - t) <= 6 and abs(q.right - r) <= 6 and _clean(c.Name)[:160] == item.get("name", ""):
                        return c
                except Exception:
                    continue
        return None

    def activate(self, hwnd, item, cancelled=lambda: False) -> str:
        """Нажимает элемент средствами дерева, без мыши. Возвращает способ или пустую строку."""
        self._guard(hwnd, cancelled)
        kind = item["type"]
        sent: list[str] = []

        def run(auto):
            c = self._locate(auto, hwnd, item)
            if c is None or cancelled():
                return ""
            P = auto.PatternId
            if kind in {"Edit", "Document"}:
                return "focus" if c.SetFocus() else ""
            order = [("toggle", P.TogglePattern), ("select", P.SelectionItemPattern), ("invoke", P.InvokePattern),
                     ("expand", P.ExpandCollapsePattern)]
            if kind in {"MenuItem", "ComboBox"}:
                order = [order[3], order[2], order[0], order[1]]
            elif kind in {"ListItem", "TreeItem", "TabItem", "RadioButton", "DataItem"}:
                order = [order[1], order[2], order[0], order[3]]
            elif kind != "CheckBox":
                order = [order[0], order[2], order[1], order[3]]
            for name, pid in order:
                p = c.GetPattern(pid)
                if p is None:
                    continue
                if name == "expand" and p.ExpandCollapseState == 3:
                    continue
                try:
                    sent.append(name)
                    {"toggle": lambda: p.Toggle(0), "select": lambda: p.Select(0), "invoke": lambda: p.Invoke(0),
                     "expand": lambda: p.Expand(0)}[name]()
                    return name
                except Exception:
                    sent.pop()
                    continue
            return ""

        # Модальный диалог может задержать ответ: считаем, что вызов ушёл.
        res = _in_thread(run, 8, None)
        return (sent[-1] if sent else "") if res is None else res

    def set_value(self, hwnd, text: str, cancelled=lambda: False) -> bool:
        """Дописывает текст в пустое поле через дерево элементов."""
        self._guard(hwnd, cancelled)

        def run(auto):
            c = auto.GetFocusedControl()
            if not c or c.IsPassword or c.ControlTypeName != "EditControl":
                return False
            p = c.GetPattern(auto.PatternId.ValuePattern)
            if p is None or p.IsReadOnly or p.Value:
                return False
            p.SetValue(text, 0)
            return True

        return bool(_in_thread(run, 5, False))

    def focus_field(self, hwnd, item) -> bool:
        def run(auto):
            c = self._locate(auto, hwnd, item)
            return bool(c and c.SetFocus())

        return bool(_in_thread(run, 6, False))

    # ---------- снимок ----------

    def capture(self, hwnd: int) -> Image.Image | None:
        if not user32.IsWindow(hwnd) or user32.IsIconic(hwnd):
            return None
        l, t, r, b = _rect(hwnd)
        w, h = r - l, b - t
        if w < 2 or h < 2:
            return None
        if self.focused(hwnd):
            img = self._screen(l, t, w, h)
            if img is not None:
                return img
        return self._print(hwnd, w, h)

    def _screen(self, l, t, w, h):
        try:
            import mss

            with mss.mss() as sct:
                raw = sct.grab({"left": l, "top": t, "width": w, "height": h})
                return Image.frombytes("RGB", raw.size, raw.rgb)
        except Exception:
            return None

    def _print(self, hwnd, w, h):
        dc = user32.GetWindowDC(hwnd)
        mem = gdi32.CreateCompatibleDC(dc)
        bmp = gdi32.CreateCompatibleBitmap(dc, w, h)
        old = gdi32.SelectObject(mem, bmp)
        try:
            ok = user32.PrintWindow(hwnd, mem, 2)
            bmi = _BMI(size=40, w=w, h=-h, planes=1, bits=32)
            buf = ctypes.create_string_buffer(w * h * 4)
            gdi32.SelectObject(mem, old)
            gdi32.GetDIBits(mem, bmp, 0, h, buf, ctypes.byref(bmi), 0)
            img = Image.frombuffer("RGB", (w, h), buf.raw, "raw", "BGRX", 0, 1)
            if not ok or not any(hi for _, hi in img.getextrema()):
                return None
            return img
        finally:
            gdi32.DeleteObject(bmp)
            gdi32.DeleteDC(mem)
            user32.ReleaseDC(hwnd, dc)

    # ---------- ввод ----------

    def _guard(self, hwnd, cancelled, point=None):
        if cancelled():
            raise Interrupted("действие остановлено пользователем")
        if not self.focused(hwnd):
            raise Interrupted("активное окно сменилось, действие остановлено")
        if point is not None and not self.point_ok(hwnd, *point):
            raise Interrupted("точку перекрывает другое окно, действие остановлено")

    def move(self, x, y):
        self.gui._mouse_flag(MOUSEEVENTF_MOVE, int(x), int(y))

    def click(self, hwnd, x, y, button="left", double=False, cancelled=lambda: False, slow=False):
        x, y = int(x), int(y)
        self._guard(hwnd, cancelled, (x, y))
        down, up = (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP) if button == "right" else (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
        key = "right" if button == "right" else "left"
        try:
            if slow:
                # Повтор: подводим курсор сбоку и дольше держим кнопку.
                user32.SetCursorPos(x - 3, y)
                self.gui._mouse_flag(MOUSEEVENTF_MOVE)
                time.sleep(0.1)
                user32.SetCursorPos(x, y)
                self.gui._mouse_flag(MOUSEEVENTF_MOVE)
                time.sleep(0.25)
                at = (None, None)
            else:
                self.move(x, y)
                time.sleep(0.08)
                at = (x, y)
            for i in range(2 if double else 1):
                self.gui.held_buttons.add(key)
                self.gui._mouse_flag(down, *at)
                time.sleep(0.15 if slow and not double else 0.05)
                self.gui._mouse_flag(up, *at)
                self.gui.held_buttons.discard(key)
                if double and i == 0:
                    time.sleep(0.06)
        finally:
            self.gui.release_all()

    def stroke(self, hwnd, points, cancelled=lambda: False, slow=False):
        pts = [(int(round(x)), int(round(y))) for x, y in points]
        if not pts:
            return
        self._guard(hwnd, cancelled, pts[0])
        def glide(x, y):
            # Абсолютные события SendInput Paint получает вразнобой; перенос курсора с пустым сдвигом идёт ровно.
            user32.SetCursorPos(x, y)
            self.gui._mouse_flag(MOUSEEVENTF_MOVE)

        xs, ys = [p[0] for p in pts], [p[1] for p in pts]
        small = max(max(xs) - min(xs), max(ys) - min(ys)) < 60
        pace = 2.5 if slow else 1.0
        try:
            glide(pts[0][0] + 2, pts[0][1])
            time.sleep(0.03 * pace)
            glide(*pts[0])
            time.sleep(0.08 * pace)
            self.gui.held_buttons.add("left")
            self.gui._mouse_flag(MOUSEEVENTF_LEFTDOWN)
            time.sleep(0.06 * pace)
            px, py = pts[0]
            n = 0
            for idx, (x, y) in enumerate(pts[1:], 1):
                dist = math.hypot(x - px, y - py)
                if dist < (1.5 if small else 5) and idx < len(pts) - 1:
                    continue
                steps = max(1, int(dist // (6 if slow else 12)))
                for k in range(1, steps + 1):
                    cx, cy = round(px + (x - px) * k / steps), round(py + (y - py) * k / steps)
                    n += 1
                    if n % 6 == 0:
                        self._guard(hwnd, cancelled, (cx, cy))
                    glide(cx, cy)
                    time.sleep(0.012 * pace)
                px, py = x, y
            time.sleep(0.05 * pace)
        finally:
            self.gui.release_all()
        time.sleep(0.04)

    def _unicode(self, unit: int):
        for flag in (KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP):
            inp = INPUT(type=INPUT_KEYBOARD, union=INPUTUNION(ki=KEYBDINPUT(0, unit, flag, 0, None)))
            ctypes.windll.user32.SendInput(1, ctypes.byref(inp), ctypes.sizeof(INPUT))

    def type(self, hwnd, text: str, cancelled=lambda: False, slow=False):
        try:
            for i, ch in enumerate(text.replace("\r\n", "\n")):
                if i % 5 == 0:
                    self._guard(hwnd, cancelled)
                if ch in "\n\t":
                    self.press(hwnd, [0x0D if ch == "\n" else 0x09], cancelled)
                    continue
                data = ch.encode("utf-16-le")
                for j in range(0, len(data), 2):
                    self._unicode(int.from_bytes(data[j:j + 2], "little"))
                time.sleep(0.05 if slow else 0.012)
        finally:
            self.gui.release_all()

    def press(self, hwnd, codes: list[int], cancelled=lambda: False, slow=False):
        self._guard(hwnd, cancelled)
        try:
            for vk in codes:
                self.gui.held_keys.add(vk)
                self.gui._key(vk)
                time.sleep(0.15 if slow else 0.02)
            for vk in reversed(codes):
                self.gui._key(vk, up=True)
                self.gui.held_keys.discard(vk)
                time.sleep(0.01)
        finally:
            self.gui.release_all()

    def show_assistant(self) -> None:
        """Поднимает окно Элфина, чтобы запрос подтверждения не остался под другим окном."""
        for w in self.windows():
            if is_assistant(w):
                self.focus(w["hwnd"])
                return


def is_assistant(w: dict) -> bool:
    if w.get("pid") == os.getpid():
        return True
    exe, cmd = w.get("exe", ""), (w.get("cmd") or "").lower().replace("/", "\\")
    return (exe == "elfin.exe" and "gui\\dist\\elfin.exe" in cmd) or "jarvis_local" in cmd
