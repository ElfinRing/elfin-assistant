from __future__ import annotations

import base64
import ctypes
import io
import time
from ctypes import wintypes

from PIL import Image

from .windows_ops import foreground_info, list_windows

user32 = ctypes.windll.user32
gdi32 = ctypes.windll.gdi32


class RECT(ctypes.Structure):
    _fields_ = [("left", ctypes.c_long), ("top", ctypes.c_long), ("right", ctypes.c_long), ("bottom", ctypes.c_long)]


def monitors() -> list[dict]:
    result = []
    try:
        import mss

        with mss.mss() as sct:
            for i, mon in enumerate(sct.monitors):
                result.append({"index": i, **mon})
    except Exception:
        result.append({"index": 0, "left": 0, "top": 0, "width": user32.GetSystemMetrics(0), "height": user32.GetSystemMetrics(1)})
    return result


def capture_monitor(index: int = 1) -> Image.Image:
    import mss

    with mss.mss() as sct:
        mon = sct.monitors[index]
        raw = sct.grab(mon)
        return Image.frombytes("RGB", raw.size, raw.rgb)


def _window_rect(hwnd: int) -> tuple[int, int, int, int]:
    rect = RECT()
    user32.GetWindowRect(hwnd, ctypes.byref(rect))
    return rect.left, rect.top, rect.right, rect.bottom


def capture_window(hwnd: int | None = None) -> tuple[Image.Image | None, str]:
    if hwnd is None:
        info = foreground_info()
        hwnd = info["hwnd"]
        title = info["title"]
    else:
        title = ""
        for item in list_windows():
            if item["hwnd"] == hwnd:
                title = item["title"]
                break
    if not hwnd:
        return None, "нет активного окна"
    if user32.IsIconic(hwnd):
        return None, "окно свёрнуто, снимок рабочего стола не подставляется"
    left, top, right, bottom = _window_rect(hwnd)
    width, height = right - left, bottom - top
    if width <= 1 or height <= 1:
        return None, "окно недоступно для захвата"
    img = capture_monitor(1)
    # mss monitor 1 is primary; crop using virtual coords relative to primary origin.
    crop = img.crop((max(left, 0), max(top, 0), max(left, 0) + width, max(top, 0) + height))
    return crop, title


def image_to_b64(image: Image.Image, max_side: int = 1280) -> str:
    img = image.copy()
    img.thumbnail((max_side, max_side))
    buf = io.BytesIO()
    img.save(buf, format="PNG")
    return base64.b64encode(buf.getvalue()).decode("ascii")


def load_attachment(path: str) -> dict | None:
    """Изображение, приложенное пользователем в окне. Текст распознаётся только по необходимости."""
    from pathlib import Path

    file = Path(path)
    try:
        if not file.is_absolute() or file.suffix.lower() not in {".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp"}:
            return None
        if file.stat().st_size > 40 * 1024 * 1024:
            return None
        with Image.open(file) as raw:
            image = raw.convert("RGB")
    except Exception:
        return None
    image.thumbnail((2048, 2048))
    read: list[str] = []

    def ocr() -> str:
        if not read:
            read.append("\n".join(str(i["text"]) for i in ocr_image(image)[:200]))
        return read[0]

    return {"b64": image_to_b64(image, 1024), "ocr": ocr}


def ocr_image(image: Image.Image) -> list[dict]:
    try:
        from rapidocr_onnxruntime import RapidOCR

        engine = RapidOCR()
        result, _ = engine(image)
        items = []
        if result:
            for box, text, score in result:
                xs = [p[0] for p in box]
                ys = [p[1] for p in box]
                items.append(
                    {
                        "text": text,
                        "score": float(score),
                        "bbox": [min(xs), min(ys), max(xs), max(ys)],
                    }
                )
        return items
    except Exception:
        return []


def uia_tree(hwnd: int | None = None) -> list[dict]:
    try:
        import uiautomation as auto
    except Exception:
        return []
    root = auto.ControlFromHandle(hwnd) if hwnd else auto.GetForegroundControl()
    items: list[dict] = []

    def walk(ctrl, depth: int) -> None:
        if depth > 6 or len(items) > 200:
            return
        try:
            rect = ctrl.BoundingRectangle
            items.append(
                {
                    "type": ctrl.ControlTypeName,
                    "name": ctrl.Name,
                    "automation_id": ctrl.AutomationId,
                    "state": str(ctrl.GetLegacyIAccessiblePattern().State) if hasattr(ctrl, "GetLegacyIAccessiblePattern") else "",
                    "bbox": [rect.left, rect.top, rect.right, rect.bottom],
                }
            )
        except Exception:
            pass
        try:
            for child in ctrl.GetChildren():
                walk(child, depth + 1)
        except Exception:
            return

    if root:
        walk(root, 0)
    return items


def make_test_shapes() -> Image.Image:
    img = Image.new("RGB", (640, 360), (30, 30, 30))
    from PIL import ImageDraw

    draw = ImageDraw.Draw(img)
    draw.ellipse((40, 40, 180, 180), fill=(220, 40, 40))
    draw.rectangle((260, 80, 420, 240), fill=(40, 180, 70))
    draw.polygon([(500, 60), (600, 280), (430, 280)], fill=(40, 90, 220))
    return img


class WatchSession:
    def __init__(self) -> None:
        self.active = False
        self.hwnd = None
        self.deadline = 0.0
        self.last_hash = None
        self.notified = False

    def start(self, hwnd: int, timeout_s: int = 900) -> None:
        self.active = True
        self.hwnd = hwnd
        self.deadline = time.time() + timeout_s
        self.last_hash = None
        self.notified = False

    def stop(self) -> None:
        self.active = False
        self.hwnd = None
        self.last_hash = None
