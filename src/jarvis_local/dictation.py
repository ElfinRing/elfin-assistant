"""Диктовка в активное окно: локальная вставка текста без команд ассистента.

Режим не вызывает разбор фраз, не пишет в чат и память и не подтверждает
рискованные действия. Распознавание остаётся на стороне клиента.
"""

from __future__ import annotations

import ctypes
import time
from ctypes import wintypes

from . import i18n
from .gui_exec import GuiExecutor
from .safety import session_locked
from .ui_control import ONEC_RE, SHELL_EXE, SYSTEM_EXE, _settings, norm
from .ui_desktop import Desktop, is_assistant

MAX_SECONDS = 60.0
MAX_CHARS = 8000
CLIPBOARD_WAIT = 0.18

user32 = ctypes.WinDLL("user32", use_last_error=True)
kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
gdi32 = ctypes.WinDLL("gdi32", use_last_error=True)

CF_TEXT = 1
CF_BITMAP = 2
CF_METAFILEPICT = 3
CF_SYLK = 4
CF_DIF = 5
CF_TIFF = 6
CF_OEMTEXT = 7
CF_DIB = 8
CF_PALETTE = 9
CF_PENDATA = 10
CF_RIFF = 11
CF_WAVE = 12
CF_UNICODETEXT = 13
CF_ENHMETAFILE = 14
CF_HDROP = 15
CF_LOCALE = 16
CF_DIBV5 = 17
CF_OWNERDISPLAY = 0x0080
CF_DSPBITMAP = 0x0082
CF_DSPMETAFILEPICT = 0x0083
CF_DSPENHMETAFILE = 0x008E
GMEM_MOVEABLE = 0x0002
BI_RGB = 0
DIB_RGB_COLORS = 0

# Форматы, где буфер обмена хранит объект GDI, а не блок памяти.
HANDLE_FORMATS = {
    CF_BITMAP, CF_PALETTE, CF_METAFILEPICT, CF_ENHMETAFILE, CF_OWNERDISPLAY,
    CF_DSPBITMAP, CF_DSPMETAFILEPICT, CF_DSPENHMETAFILE,
}

HBITMAP = wintypes.HANDLE
HDC = wintypes.HANDLE

user32.OpenClipboard.argtypes = [wintypes.HWND]
user32.OpenClipboard.restype = wintypes.BOOL
user32.CloseClipboard.argtypes = []
user32.CloseClipboard.restype = wintypes.BOOL
user32.EmptyClipboard.argtypes = []
user32.EmptyClipboard.restype = wintypes.BOOL
user32.EnumClipboardFormats.argtypes = [wintypes.UINT]
user32.EnumClipboardFormats.restype = wintypes.UINT
user32.GetClipboardData.argtypes = [wintypes.UINT]
user32.GetClipboardData.restype = wintypes.HANDLE
user32.SetClipboardData.argtypes = [wintypes.UINT, wintypes.HANDLE]
user32.SetClipboardData.restype = wintypes.HANDLE
user32.IsClipboardFormatAvailable.argtypes = [wintypes.UINT]
user32.IsClipboardFormatAvailable.restype = wintypes.BOOL
user32.GetDC.argtypes = [wintypes.HWND]
user32.GetDC.restype = HDC
user32.ReleaseDC.argtypes = [wintypes.HWND, HDC]
user32.ReleaseDC.restype = ctypes.c_int

kernel32.GlobalAlloc.argtypes = [wintypes.UINT, ctypes.c_size_t]
kernel32.GlobalAlloc.restype = wintypes.HGLOBAL
kernel32.GlobalLock.argtypes = [wintypes.HGLOBAL]
kernel32.GlobalLock.restype = ctypes.c_void_p
kernel32.GlobalUnlock.argtypes = [wintypes.HGLOBAL]
kernel32.GlobalUnlock.restype = wintypes.BOOL
kernel32.GlobalSize.argtypes = [wintypes.HGLOBAL]
kernel32.GlobalSize.restype = ctypes.c_size_t
kernel32.GlobalFree.argtypes = [wintypes.HGLOBAL]
kernel32.GlobalFree.restype = wintypes.HGLOBAL

gdi32.GetObjectW.argtypes = [wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p]
gdi32.GetObjectW.restype = ctypes.c_int
gdi32.GetDIBits.argtypes = [HDC, HBITMAP, wintypes.UINT, wintypes.UINT, ctypes.c_void_p, ctypes.c_void_p, wintypes.UINT]
gdi32.GetDIBits.restype = ctypes.c_int
gdi32.DeleteObject.argtypes = [wintypes.HANDLE]
gdi32.DeleteObject.restype = wintypes.BOOL


class BITMAP(ctypes.Structure):
    _fields_ = [
        ("bmType", wintypes.LONG),
        ("bmWidth", wintypes.LONG),
        ("bmHeight", wintypes.LONG),
        ("bmWidthBytes", wintypes.LONG),
        ("bmPlanes", wintypes.WORD),
        ("bmBitsPixel", wintypes.WORD),
        ("bmBits", ctypes.c_void_p),
    ]


class BITMAPINFOHEADER(ctypes.Structure):
    _fields_ = [
        ("biSize", wintypes.DWORD),
        ("biWidth", wintypes.LONG),
        ("biHeight", wintypes.LONG),
        ("biPlanes", wintypes.WORD),
        ("biBitCount", wintypes.WORD),
        ("biCompression", wintypes.DWORD),
        ("biSizeImage", wintypes.DWORD),
        ("biXPelsPerMeter", wintypes.LONG),
        ("biYPelsPerMeter", wintypes.LONG),
        ("biClrUsed", wintypes.DWORD),
        ("biClrImportant", wintypes.DWORD),
    ]


def clean_transcript(text: str) -> str:
    """Сжимает пробелы и обрезает слишком длинный текст распознавания."""
    cleaned = " ".join(str(text or "").replace("\r", "\n").split())
    if len(cleaned) > MAX_CHARS:
        return cleaned[:MAX_CHARS].rstrip()
    return cleaned


def paste_block_reason(window: dict | None, *, confirm_open: bool = False) -> str:
    """Почему в это окно нельзя вставить надиктованный текст. Пустая строка — можно."""
    if not window:
        return "нет активного окна"
    if confirm_open and is_assistant(window):
        return "сейчас открыто подтверждение, диктовка его не закрывает"
    exe = (window.get("exe") or "").lower()
    title = norm(window.get("title"))
    cmd = norm(window.get("cmd"))
    if exe.startswith("1cv") or ONEC_RE.search(title) or ONEC_RE.search(cmd):
        return "окна 1С закрыты для диктовки"
    if exe in SHELL_EXE or window.get("cls") in {"ConsoleWindowClass", "CASCADIA_HOSTING_WINDOW_CLASS"}:
        return "в окна терминала диктовка не вставляет текст"
    if exe in SYSTEM_EXE:
        return "системные окна и хранилища паролей закрыты для диктовки"
    excluded = (_settings().get("vision") or {}).get("exclude_windows") or []
    protected = ["пароль", "учетные данные", "учётные данные", "безопасность windows",
                 "password", "credentials", "windows security",
                 *i18n.words("commands", "protected_windows")]
    if any(norm(x) and norm(x) in title for x in [*excluded, *protected]):
        return "окно с паролями закрыто для диктовки"
    return ""


def _open_clipboard() -> bool:
    for _ in range(12):
        if user32.OpenClipboard(None):
            return True
        time.sleep(0.02)
    return False


def _copy_global(handle) -> bytes | None:
    if not handle:
        return None
    size = int(kernel32.GlobalSize(handle) or 0)
    if size <= 0:
        return None
    ptr = kernel32.GlobalLock(handle)
    if not ptr:
        return None
    try:
        return ctypes.string_at(ptr, size)
    finally:
        kernel32.GlobalUnlock(handle)


def _bitmap_to_dib(handle) -> bytes | None:
    bmp = BITMAP()
    if not handle or gdi32.GetObjectW(handle, ctypes.sizeof(bmp), ctypes.byref(bmp)) == 0:
        return None
    width, height = int(bmp.bmWidth), abs(int(bmp.bmHeight))
    if width <= 0 or height <= 0 or width > 30000 or height > 30000:
        return None
    header = BITMAPINFOHEADER()
    header.biSize = ctypes.sizeof(BITMAPINFOHEADER)
    header.biWidth = width
    header.biHeight = height
    header.biPlanes = 1
    header.biBitCount = 32
    header.biCompression = BI_RGB
    stride = width * 4
    pixels = (ctypes.c_char * (stride * height))()
    hdc = user32.GetDC(None)
    if not hdc:
        return None
    try:
        got = gdi32.GetDIBits(hdc, handle, 0, height, pixels, ctypes.byref(header), DIB_RGB_COLORS)
    finally:
        user32.ReleaseDC(None, hdc)
    if not got:
        return None
    header.biSizeImage = stride * height
    return bytes(header) + bytes(pixels)


def snapshot_clipboard() -> list[tuple[int, bytes]] | None:
    """Копия содержимого буфера: блоки памяти и растр, если отдельного DIB нет."""
    if not _open_clipboard():
        return None
    saved: list[tuple[int, bytes]] = []
    saw_dib = False
    bitmap = None
    try:
        fmt = 0
        while True:
            fmt = int(user32.EnumClipboardFormats(fmt) or 0)
            if not fmt:
                break
            handle = user32.GetClipboardData(fmt)
            if fmt in {CF_DIB, CF_DIBV5}:
                saw_dib = True
            if fmt == CF_BITMAP:
                bitmap = handle
                continue
            if fmt in HANDLE_FORMATS:
                continue
            data = _copy_global(handle)
            if data is not None:
                saved.append((fmt, data))
        if bitmap and not saw_dib:
            dib = _bitmap_to_dib(bitmap)
            if dib:
                saved.append((CF_DIB, dib))
    finally:
        user32.CloseClipboard()
    return saved


def _set_global(fmt: int, data: bytes) -> bool:
    handle = kernel32.GlobalAlloc(GMEM_MOVEABLE, len(data))
    if not handle:
        return False
    ptr = kernel32.GlobalLock(handle)
    if not ptr:
        kernel32.GlobalFree(handle)
        return False
    ctypes.memmove(ptr, data, len(data))
    kernel32.GlobalUnlock(handle)
    if not user32.SetClipboardData(fmt, handle):
        kernel32.GlobalFree(handle)
        return False
    return True


def restore_clipboard(saved: list[tuple[int, bytes]]) -> bool:
    if not _open_clipboard():
        return False
    try:
        user32.EmptyClipboard()
        ok = True
        for fmt, data in saved:
            if not _set_global(fmt, data):
                ok = False
        return ok
    finally:
        user32.CloseClipboard()


def set_clipboard_text(text: str) -> bool:
    payload = (text + "\0").encode("utf-16-le")
    if not _open_clipboard():
        return False
    try:
        user32.EmptyClipboard()
        return _set_global(CF_UNICODETEXT, payload)
    finally:
        user32.CloseClipboard()


def _wait_modifiers_up(timeout: float = 0.6) -> None:
    """Пока зажаты Ctrl или Shift, Ctrl+V превращается в другую команду."""
    deadline = time.time() + timeout
    while time.time() < deadline:
        ctrl = user32.GetAsyncKeyState(0x11) & 0x8000
        shift = user32.GetAsyncKeyState(0x10) & 0x8000
        alt = user32.GetAsyncKeyState(0x12) & 0x8000
        if not (ctrl or shift or alt):
            return
        time.sleep(0.02)


def send_paste() -> None:
    gui = GuiExecutor()
    _wait_modifiers_up()
    gui._key(0x11, up=False)
    gui._key(0x56, up=False)
    gui._key(0x56, up=True)
    gui._key(0x11, up=True)


def foreground_window(desktop: Desktop | None = None) -> dict | None:
    desk = desktop or Desktop()
    hwnd = desk.foreground()
    return desk.info(hwnd) if hwnd else None


def insert_text(
    text: str,
    *,
    confirm_open: bool = False,
    desktop: Desktop | None = None,
    locked=session_locked,
    snapshot=snapshot_clipboard,
    restore=restore_clipboard,
    put_text=set_clipboard_text,
    paste=send_paste,
    window=None,
) -> dict:
    """Вставляет текст в окно с фокусом и возвращает буфер обмена как был."""
    cleaned = clean_transcript(text)
    if not cleaned:
        return {"ok": False, "detail": "Речь не распознана, текст не вставлен."}
    if locked():
        return {"ok": False, "detail": "Сессия заблокирована, диктовка остановлена."}
    target = window if window is not None else foreground_window(desktop)
    reason = paste_block_reason(target, confirm_open=confirm_open)
    if reason:
        return {"ok": False, "detail": reason[0].upper() + reason[1:] + "."}
    saved = snapshot()
    if saved is None:
        saved = []
    mutated = False
    try:
        if not put_text(cleaned):
            return {"ok": False, "detail": "Не удалось положить текст в буфер обмена."}
        mutated = True
        paste()
        time.sleep(CLIPBOARD_WAIT)
        return {"ok": True, "detail": "Текст вставлен."}
    except Exception:
        return {"ok": False, "detail": "Не удалось вставить текст в активное окно."}
    finally:
        if mutated:
            restore(saved)
