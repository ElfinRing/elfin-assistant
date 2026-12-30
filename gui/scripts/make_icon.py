"""Знак ELFIN: буква E в шестиугольнике внутри прерывистого кольца."""
from __future__ import annotations

import math
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "assets"
PREVIEW = ROOT / "artifacts" / "ui-icons"

BG = (10, 16, 28, 255)
CYAN = (34, 211, 238, 255)
ARCS = [(-112, 44), (-62, 16), (-40, 62), (28, 14), (48, 36), (90, 44), (140, 62), (208, 16), (230, 12)]


def render_mark(size: int, filled: bool) -> Image.Image:
    scale = 8 if size <= 64 else 4
    n = size * scale
    c = n / 2
    small = size < 64
    img = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    if filled:
        ImageDraw.Draw(img).ellipse([n * 0.01, n * 0.01, n * 0.99, n * 0.99], fill=BG)
    layer = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    unit = n * (0.46 if filled else 0.49)

    def pt(r, deg):
        a = math.radians(deg)
        return (c + math.cos(a) * r, c + math.sin(a) * r)

    def dot(p, r, color=CYAN):
        d.ellipse([p[0] - r, p[1] - r, p[0] + r, p[1] + r], fill=color)

    def line(a, b, w, color=CYAN):
        d.line([a, b], fill=color, width=max(1, round(w)))
        dot(a, w / 2, color)
        dot(b, w / 2, color)

    def arc(r, a0, span, w, color=CYAN):
        steps = max(4, int(span))
        pts = [pt(r, a0 + span * i / steps) for i in range(steps + 1)]
        d.line(pts, fill=color, width=max(1, round(w)), joint="curve")
        dot(pts[0], w / 2, color)
        dot(pts[-1], w / 2, color)

    px = scale
    if small:
        ring_w = max(unit * 0.09, 1.3 * px)
        ring_r = unit - ring_w / 2
        for i in range(4):
            arc(ring_r, -80 + i * 90, 70, ring_w)
        hex_r, hex_w = unit * 0.70, max(unit * 0.07, 1.0 * px)
        e_w = max(unit * 0.15, 1.8 * px)
        hex_color = (34, 211, 238, 150)
    else:
        arc(unit * 0.99, 0, 360, unit * 0.012, (34, 211, 238, 70))
        for a0, span in ARCS:
            arc(unit * 0.88, a0, span, unit * 0.045)
        for i in range(40):
            dot(pt(unit * 0.75, i * 9), unit * 0.011, (34, 211, 238, 150))
        hex_r, hex_w, e_w, hex_color = unit * 0.64, unit * 0.04, unit * 0.085, CYAN

    hexagon = [pt(hex_r, -90 + 60 * i) for i in range(6)]
    for i in range(6):
        line(hexagon[i], hexagon[(i + 1) % 6], hex_w, hex_color)

    left, right, half = c - hex_r * 0.40, c + hex_r * 0.36, hex_r * 0.46
    mid = c + hex_r * 0.20
    line((left, c - half), (left, c + half), e_w)
    for y, x in ((c - half, right), (c, mid), (c + half, right)):
        line((left, y), (x, y), e_w)
        dot((x, y), e_w * (0.6 if small else 0.78))

    if not small:
        glow = layer.filter(ImageFilter.GaussianBlur(radius=unit * 0.05))
        glow.putalpha(glow.getchannel("A").point(lambda v: int(v * 0.55)))
        img = Image.alpha_composite(img, glow)
    img = Image.alpha_composite(img, layer)
    return img.resize((size, size), Image.Resampling.LANCZOS)


def main() -> None:
    ASSETS.mkdir(parents=True, exist_ok=True)
    PREVIEW.mkdir(parents=True, exist_ok=True)
    sizes = [16, 24, 32, 48, 64, 128, 256]
    frames = [render_mark(size, filled=True) for size in sizes]
    ico = ASSETS / "elfin.ico"
    frames[-1].save(ico, format="ICO", sizes=[(s, s) for s in sizes], append_images=frames[:-1])
    frames[-1].save(ASSETS / "elfin-256.png")
    render_mark(32, filled=False).save(ASSETS / "elfin-tray-32.png")
    sheet = Image.new("RGBA", (720, 300), (8, 16, 28, 255))
    x = 16
    for size, frame in zip(sizes, frames):
        sheet.paste(frame, (x, 20), frame)
        x += size + 16
    tray = render_mark(32, filled=False)
    sheet.paste(tray, (16, 200), tray)
    sheet.save(PREVIEW / "app-icon-preview.png")
    print("wrote", ico)


if __name__ == "__main__":
    main()
