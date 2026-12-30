from __future__ import annotations

import ctypes
import os
import subprocess
import time
from ctypes import wintypes
from datetime import datetime
from pathlib import Path

import psutil

from .paths import ROOT

user32 = ctypes.windll.user32
kernel32 = ctypes.windll.kernel32

VK_MEDIA_NEXT_TRACK = 0xB0
VK_MEDIA_PREV_TRACK = 0xB1
VK_MEDIA_PLAY_PAUSE = 0xB3
VOLUME_STEP = 10
KEYEVENTF_KEYUP = 0x0002

APP_COMMANDS = {
    "notepad": ["notepad.exe"],
    "calc": ["calc.exe"],
    "explorer": ["explorer.exe"],
    "taskmgr": ["taskmgr.exe"],
    "settings": ["cmd.exe", "/c", "start", "ms-settings:"],
}


class LASTINPUTINFO(ctypes.Structure):
    _fields_ = [("cbSize", wintypes.UINT), ("dwTime", wintypes.DWORD)]


def _load_settings_apps() -> dict:
    try:
        import tomllib

        data = tomllib.loads((ROOT / "config" / "settings.toml").read_text(encoding="utf-8"))
        return data.get("apps", {})
    except Exception:
        return {}


def open_app(app_id: str) -> dict:
    apps = _load_settings_apps()
    if app_id == "cursor":
        path = apps.get("cursor") or ""
        if not path or not Path(path).exists():
            return {"ok": False, "detail": "путь к Cursor не задан в config/settings.toml"}
        subprocess.Popen([path], close_fds=True)
        return _verify_process(["cursor.exe", "Cursor.exe"], "Cursor")
    if app_id == "onec":
        path = apps.get("onec") or ""
        if not path or not Path(path).exists():
            return {"ok": False, "detail": "путь к 1С не задан в config/settings.toml"}
        subprocess.Popen([path], close_fds=True)
        return {"ok": True, "detail": "запуск 1С инициирован, проверь окно"}
    if app_id == "browser":
        return open_browser()
    cmd = APP_COMMANDS.get(app_id)
    if not cmd:
        return {"ok": False, "detail": "приложение не разрешено"}
    names = {
        "notepad": ["notepad.exe"],
        "calc": ["CalculatorApp.exe", "calc.exe"],
        "explorer": ["explorer.exe"],
        "taskmgr": ["Taskmgr.exe", "taskmgr.exe"],
        "settings": ["SystemSettings.exe"],
    }[app_id]
    if names and _show_app_windows(names):
        visible = [item for item in _app_windows(names, visible_only=True) if _window_on_screen(item["hwnd"])]
        title = visible[0]["title"] if visible else app_id
        return {"ok": True, "detail": f"{app_id} уже открыт, окно показано", "title": title}
    subprocess.Popen(cmd, close_fds=True)
    return _verify_visible_app(names, app_id)


def default_browser() -> str:
    """Исполняемый файл браузера, которым Windows открывает ссылки."""
    for proto in ("https", "http"):
        size = wintypes.DWORD(1024)
        buf = ctypes.create_unicode_buffer(size.value)
        # ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE
        code = ctypes.windll.shlwapi.AssocQueryStringW(0x1000, 2, ctypes.c_wchar_p(proto), ctypes.c_wchar_p("open"), buf, ctypes.byref(size))
        path = buf.value
        if code == 0 and path and Path(path).is_file() and Path(path).name.lower() not in {"openwith.exe", "launchwinapp.exe"}:
            return path
    return ""


def _browser_windows(names: list[str]) -> list[dict]:
    return [w for w in _app_windows(names, visible_only=True) if user32.IsIconic(w["hwnd"]) or _window_on_screen(w["hwnd"])]


def _raise_window(hwnd: int) -> bool:
    """Выводит окно вперёд, сохраняя его размер."""
    if user32.IsIconic(hwnd):
        user32.ShowWindow(hwnd, 9)
        time.sleep(0.2)
    for attempt in range(3):
        fg = user32.GetForegroundWindow()
        if fg == hwnd:
            return True
        if attempt:
            # Пустое движение мыши снимает ограничение на смену активного окна.
            user32.mouse_event(0x0001, 0, 0, 0, 0)
        me = kernel32.GetCurrentThreadId()
        other = user32.GetWindowThreadProcessId(fg, None) if fg else 0
        attached = bool(other and other != me and user32.AttachThreadInput(me, other, True))
        try:
            user32.BringWindowToTop(hwnd)
            user32.SetForegroundWindow(hwnd)
        finally:
            if attached:
                user32.AttachThreadInput(me, other, False)
        time.sleep(0.25)
    return user32.GetForegroundWindow() == hwnd


def open_browser() -> dict:
    path = default_browser()
    if not path:
        # Браузер из Microsoft Store или не назначен: выбор остаётся за Windows.
        try:
            os.startfile("https://www.bing.com")  # noqa: S606
        except OSError:
            return {"ok": False, "detail": "не удалось найти браузер по умолчанию"}
        return {"ok": True, "detail": "браузер по умолчанию запущен"}
    names = [Path(path).name]
    opened = _browser_windows(names)
    if opened and _raise_window(opened[0]["hwnd"]):
        return {"ok": True, "detail": "браузер уже открыт, окно показано", "title": opened[0]["title"]}
    before = {w["hwnd"] for w in opened}
    try:
        subprocess.Popen([path], close_fds=True)
    except OSError as exc:
        return {"ok": False, "detail": f"не удалось запустить браузер: {exc}"}
    start = time.time()
    while time.time() - start < 10:
        windows = _browser_windows(names)
        fresh = [w for w in windows if w["hwnd"] not in before]
        if fresh or (windows and time.time() - start > 4):
            win = (fresh or windows)[0]
            _raise_window(win["hwnd"])
            return {"ok": True, "detail": "браузер по умолчанию запущен", "title": win["title"]}
        time.sleep(0.25)
    return {"ok": False, "detail": "не удалось подтвердить запуск браузера"}


def _process_pids(names: list[str]) -> set[int]:
    lowered = {n.lower() for n in names}
    found: set[int] = set()
    for proc in psutil.process_iter(["pid", "name"]):
        name = (proc.info.get("name") or "").lower()
        if name in lowered:
            found.add(int(proc.info["pid"]))
    return found


def _app_windows(names: list[str], visible_only: bool = False) -> list[dict]:
    pids = _process_pids(names)
    found: list[dict] = []

    @ctypes.WINFUNCTYPE(ctypes.c_bool, wintypes.HWND, wintypes.LPARAM)
    def callback(hwnd, _lparam):
        pid = wintypes.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        if int(pid.value) not in pids:
            return True
        visible = bool(user32.IsWindowVisible(hwnd))
        if visible_only and not visible:
            return True
        length = user32.GetWindowTextLengthW(hwnd)
        if length <= 0:
            return True
        buf = ctypes.create_unicode_buffer(length + 1)
        user32.GetWindowTextW(hwnd, buf, length + 1)
        title = buf.value
        if title.startswith("GDI+") or title in {"MSCTFIME UI", "Default IME"}:
            return True
        found.append({"hwnd": int(hwnd), "title": title, "pid": int(pid.value), "visible": visible})
        return True

    user32.EnumWindows(callback, 0)
    return found


def _window_on_screen(hwnd: int) -> bool:
    if user32.IsIconic(hwnd):
        return False
    rect = wintypes.RECT()
    user32.GetWindowRect(hwnd, ctypes.byref(rect))
    return (rect.right - rect.left) > 80 and (rect.bottom - rect.top) > 80 and rect.left > -10000 and rect.top > -10000


def _show_app_windows(names: list[str]) -> bool:
    windows = _app_windows(names, visible_only=False)
    shown = False
    for item in windows:
        hwnd = item["hwnd"]
        user32.ShowWindow(hwnd, 9)
        user32.ShowWindow(hwnd, 5)
        user32.SetForegroundWindow(hwnd)
        shown = True
    visible = [item for item in _app_windows(names, visible_only=True) if _window_on_screen(item["hwnd"])]
    return shown and bool(visible)


def _verify_visible_app(names: list[str], label: str) -> dict:
    deadline = time.time() + 6
    while time.time() < deadline:
        _show_app_windows(names)
        visible = [item for item in _app_windows(names, visible_only=True) if _window_on_screen(item["hwnd"])]
        if visible:
            return {"ok": True, "detail": f"{label} запущен", "title": visible[0]["title"]}
        time.sleep(0.2)
    if _process_pids(names):
        return {"ok": False, "detail": f"{label} запущен, но видимое окно не появилось"}
    return {"ok": False, "detail": f"не удалось подтвердить запуск {label}"}


def _verify_process(names: list[str], label: str) -> dict:
    deadline = time.time() + 5
    lowered = {n.lower() for n in names}
    while time.time() < deadline:
        for proc in psutil.process_iter(["name"]):
            name = (proc.info.get("name") or "").lower()
            if name in lowered:
                return {"ok": True, "detail": f"{label} запущен"}
        time.sleep(0.2)
    return {"ok": False, "detail": f"не удалось подтвердить запуск {label}"}


def _endpoint_volume():
    from ctypes import POINTER, cast

    from comtypes import CLSCTX_ALL, CoInitialize
    from pycaw.pycaw import AudioUtilities, IAudioEndpointVolume

    try:
        CoInitialize()
    except Exception:
        pass
    device = AudioUtilities.GetSpeakers()
    if hasattr(device, "EndpointVolume"):
        return device.EndpointVolume
    interface = device.Activate(IAudioEndpointVolume._iid_, CLSCTX_ALL, None)
    return cast(interface, POINTER(IAudioEndpointVolume))


def set_volume(percent: int) -> dict:
    try:
        volume = _endpoint_volume()
    except Exception as exc:
        return {"ok": False, "detail": f"Core Audio недоступен: {exc}"}
    previous = round(volume.GetMasterVolumeLevelScalar() * 100)
    volume.SetMasterVolumeLevelScalar(percent / 100.0, None)
    current = round(volume.GetMasterVolumeLevelScalar() * 100)
    if abs(current - percent) > 2:
        return {"ok": False, "detail": f"громкость не подтверждена, сейчас {current}%", "previous": previous}
    return {"ok": True, "detail": f"громкость {current}%", "previous": previous, "current": current}


def step_volume(delta: int) -> dict:
    try:
        volume = _endpoint_volume()
        current = round(volume.GetMasterVolumeLevelScalar() * 100)
        if delta > 0 and volume.GetMute():
            volume.SetMute(0, None)
    except Exception as exc:
        return {"ok": False, "detail": f"Core Audio недоступен: {exc}"}
    return set_volume(max(0, min(100, current + delta)))


def get_volume() -> int | None:
    try:
        volume = _endpoint_volume()
        return round(volume.GetMasterVolumeLevelScalar() * 100)
    except Exception:
        return None


def mute(flag: bool) -> dict:
    try:
        volume = _endpoint_volume()
        volume.SetMute(1 if flag else 0, None)
        state = bool(volume.GetMute())
        if state != flag:
            return {"ok": False, "detail": "состояние mute не подтверждено"}
        return {"ok": True, "detail": "звук выключен" if flag else "звук включён"}
    except Exception as exc:
        return {"ok": False, "detail": str(exc)}


def media_play_pause() -> dict:
    user32.keybd_event(VK_MEDIA_PLAY_PAUSE, 0, 0, 0)
    user32.keybd_event(VK_MEDIA_PLAY_PAUSE, 0, KEYEVENTF_KEYUP, 0)
    return {"ok": True, "detail": "отправлена команда паузы/продолжения"}


def _media_key(vk: int) -> None:
    user32.keybd_event(vk, 0, 0, 0)
    user32.keybd_event(vk, 0, KEYEVENTF_KEYUP, 0)


def media_next() -> dict:
    _media_key(VK_MEDIA_NEXT_TRACK)
    return {"ok": True, "detail": "отправлена команда «следующий трек»"}


def media_prev() -> dict:
    _media_key(VK_MEDIA_PREV_TRACK)
    return {"ok": True, "detail": "отправлена команда «предыдущий трек»"}


def media_action(action: str) -> dict:
    return {
        "volume_down": lambda: step_volume(-VOLUME_STEP),
        "volume_up": lambda: step_volume(VOLUME_STEP),
        "media_prev": media_prev,
        "media_next": media_next,
    }[action]()


def get_time() -> dict:
    now = datetime.now().strftime("%H:%M")
    return {"ok": True, "detail": f"сейчас {now}", "spoken": f"Сейчас {now}."}


def get_load() -> dict:
    cpu = psutil.cpu_percent(interval=0.4)
    ram = psutil.virtual_memory().percent
    spoken = f"Процессор загружен на {cpu:.0f} процентов, память на {ram:.0f}."
    return {"ok": True, "detail": spoken, "spoken": spoken}


def list_windows() -> list[dict]:
    result: list[dict] = []

    @ctypes.WINFUNCTYPE(ctypes.c_bool, wintypes.HWND, wintypes.LPARAM)
    def callback(hwnd, _lparam):
        if not user32.IsWindowVisible(hwnd):
            return True
        length = user32.GetWindowTextLengthW(hwnd)
        if length == 0:
            return True
        buf = ctypes.create_unicode_buffer(length + 1)
        user32.GetWindowTextW(hwnd, buf, length + 1)
        pid = wintypes.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        result.append({"hwnd": int(hwnd), "title": buf.value, "pid": int(pid.value)})
        return True

    user32.EnumWindows(callback, 0)
    return result


def switch_window(title: str) -> dict:
    title_l = title.lower()
    for item in list_windows():
        if title_l in item["title"].lower():
            user32.ShowWindow(item["hwnd"], 9)
            user32.SetForegroundWindow(item["hwnd"])
            time.sleep(0.2)
            fg = user32.GetForegroundWindow()
            if int(fg) == item["hwnd"]:
                return {"ok": True, "detail": f"окно «{item['title']}» активно"}
            return {"ok": False, "detail": "фокус не подтверждён"}
    return {"ok": False, "detail": "окно не найдено"}


def minimize_foreground() -> dict:
    hwnd = user32.GetForegroundWindow()
    if not hwnd:
        return {"ok": False, "detail": "нет активного окна"}
    user32.ShowWindow(hwnd, 6)
    return {"ok": True, "detail": "окно свёрнуто"}


def _load_search_roots() -> list[str]:
    try:
        import tomllib

        data = tomllib.loads((ROOT / "config" / "settings.toml").read_text(encoding="utf-8"))
        from .paths import resolve_path

        roots = data.get("search", {}).get("allowed_roots") or []
        return [str(resolve_path(str(item))) for item in roots if item]
    except Exception:
        return []


def snap_window(side: str) -> dict:
    hwnd = user32.GetForegroundWindow()
    if not hwnd:
        return {"ok": False, "detail": "нет активного окна"}
    width = user32.GetSystemMetrics(0)
    height = user32.GetSystemMetrics(1)
    if side == "left":
        user32.MoveWindow(hwnd, 0, 0, width // 2, height, True)
    elif side == "right":
        user32.MoveWindow(hwnd, width // 2, 0, width // 2, height, True)
    elif side == "max":
        user32.ShowWindow(hwnd, 3)
    else:
        return {"ok": False, "detail": "нужна сторона left/right/max"}
    return {"ok": True, "detail": f"окно поставлено: {side}"}


def search_files(query: str, roots: list[str], limit: int = 20) -> dict:
    if not roots:
        roots = _load_search_roots()
    if not roots:
        return {"ok": False, "detail": "папки поиска не выбраны пользователем"}
    hits: list[str] = []
    q = query.lower()
    for root in roots:
        root_path = Path(root)
        if not root_path.exists():
            continue
        for dirpath, _dirnames, filenames in os.walk(root_path):
            for name in filenames:
                if q in name.lower():
                    hits.append(str(Path(dirpath) / name))
                    if len(hits) >= limit:
                        return {"ok": True, "detail": "найдены файлы", "files": hits}
    return {"ok": True, "detail": f"найдено {len(hits)}", "files": hits}


def foreground_info() -> dict:
    hwnd = user32.GetForegroundWindow()
    length = user32.GetWindowTextLengthW(hwnd)
    buf = ctypes.create_unicode_buffer(length + 1)
    user32.GetWindowTextW(hwnd, buf, length + 1)
    pid = wintypes.DWORD()
    user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    return {"hwnd": int(hwnd), "title": buf.value, "pid": int(pid.value)}
