"""Разбор простого описания рисунка в штрихи мыши."""

from __future__ import annotations

import json
import math
import re

Point = tuple[float, float]

HELP = (
    "Фигуры через точку с запятой, координаты 0..100, x вправо, y вниз: "
    "line x1 y1 x2 y2; path x1 y1 x2 y2 ... (штрих); curve x1 y1 ... (плавный штрих); poly x1 y1 ... (замкнутая); "
    "circle cx cy r; ellipse cx cy rx ry [наклон]; dot cx cy r; arc cx cy rx ry от до; rect x1 y1 x2 y2."
)

COMPOSER = """You design simple, instantly recognizable line-art icons for a drawing robot.
Canvas 0..100, x right, y down. Keep everything inside 6..94.
Shapes: ellipse cx cy rx ry [tilt]; circle cx cy r; dot cx cy r (filled); arc cx cy rx ry from to (0=right, 90=down, 180=left, 270=up; a smile is 20 160); rect x1 y1 x2 y2; line x1 y1 x2 y2; path x1 y1 x2 y2 ...; poly x1 y1 ... (closed); curve x1 y1 ...; blob x1 y1 ... (closed smooth).
Order matters: list shapes from FRONT to BACK. An earlier closed shape hides the parts of later shapes behind it. So list face details first, then head, then ears, then body, then legs and tail. Let back shapes overlap under front ones so that all parts are connected.
Exaggerate the most characteristic features of the subject. Use 8-14 shapes. One shape per line, no other text.
Example for "bear":
dot 42 32 2
dot 58 32 2
dot 50 38 2
ellipse 50 40 7 5
circle 50 35 16
circle 37 21 6
circle 63 21 6
ellipse 50 70 17 20
ellipse 38 90 8 5
ellipse 62 90 8 5
Example for "house":
rect 44 64 56 88
rect 28 58 38 68
rect 62 58 72 68
poly 50 16 14 50 86 50
rect 22 48 78 88
rect 66 22 74 42
"""

ALIASES = {
    "oval": "ellipse", "овал": "ellipse", "эллипс": "ellipse", "круг": "circle", "точка": "dot", "filled": "dot",
    "fill": "dot", "дуга": "arc", "rectangle": "rect", "square": "rect", "прямоугольник": "rect", "линия": "line",
    "polyline": "path", "stroke": "path", "polygon": "poly", "triangle": "poly", "spline": "curve", "кривая": "curve",
    "shape": "blob", "closed": "blob", "point": "dot",
}
NEED = {"ellipse": 4, "circle": 3, "dot": 2, "arc": 6, "rect": 4, "line": 4, "path": 4, "poly": 6, "curve": 4, "blob": 6}
CLOSED = {"ellipse", "circle", "rect", "poly", "blob"}
MAX_STROKES = 80


def _ellipse(cx, cy, rx, ry, a0=0.0, a1=360.0, tilt=0.0) -> list[Point]:
    n = max(12, min(72, int(abs(a1 - a0) / 360 * max(rx, ry) * 4)))
    t = math.radians(tilt)
    out = []
    for i in range(n + 1):
        a = math.radians(a0 + (a1 - a0) * i / n)
        x, y = rx * math.cos(a), ry * math.sin(a)
        out.append((cx + x * math.cos(t) - y * math.sin(t), cy + x * math.sin(t) + y * math.cos(t)))
    return out


def _spline(pts: list[Point], closed: bool) -> list[Point]:
    if len(pts) < 3:
        return pts
    src = [pts[-1], *pts, pts[0], pts[1]] if closed else [pts[0], *pts, pts[-1]]
    out: list[Point] = []
    for i in range(1, len(src) - 2):
        p0, p1, p2, p3 = src[i - 1:i + 3]
        for k in range(8):
            t = k / 8
            out.append(tuple(
                0.5 * (2 * p1[j] + (p2[j] - p0[j]) * t + (2 * p0[j] - 5 * p1[j] + 4 * p2[j] - p3[j]) * t * t
                       + (3 * p1[j] - p0[j] - 3 * p2[j] + p3[j]) * t ** 3) for j in (0, 1)))
    out.append(pts[0] if closed else pts[-1])
    return out


def _pairs(v: list[float]) -> list[Point]:
    return [(v[i], v[i + 1]) for i in range(0, len(v) - 1, 2)]


def _shape(kind: str, v: list[float]) -> list[Point]:
    if kind == "ellipse":
        return _ellipse(v[0], v[1], abs(v[2]), abs(v[3]), tilt=v[4] if len(v) > 4 else 0.0)
    if kind == "circle":
        return _ellipse(v[0], v[1], abs(v[2]), abs(v[2]))
    if kind == "dot":
        r = max(0.4, min(abs(v[2]) if len(v) > 2 else 1.0, 10.0))
        # Зигзаг внутри круга закрашивает точку надёжнее спирали.
        out = _ellipse(v[0], v[1], r, r, 0, 360)
        rows = max(2, int(2 * r / 0.45))
        for i in range(rows + 1):
            dy = -r + 2 * r * i / rows
            dx = math.sqrt(max(0.0, r * r - dy * dy)) * (1 if i % 2 else -1)
            out += [(v[0] - dx, v[1] + dy), (v[0] + dx, v[1] + dy)]
        return out
    if kind == "arc":
        a0, a1 = v[4], v[5]
        if a1 <= a0:
            a1 += 360
        return _ellipse(v[0], v[1], abs(v[2]), abs(v[3]), a0, min(a1, a0 + 360))
    if kind == "rect":
        x1, y1, x2, y2 = v[:4]
        return [(x1, y1), (x2, y1), (x2, y2), (x1, y2), (x1, y1)]
    if kind == "line":
        return _pairs(v[:4])
    pts = _pairs(v)
    if kind == "poly":
        return [*pts, pts[0]]
    if kind in {"curve", "blob"}:
        return _spline(pts, kind == "blob")
    return pts


def _flatten(raw) -> str:
    if isinstance(raw, str):
        s = raw.strip()
        if s[:1] in ("[", "{"):
            try:
                return _flatten(json.loads(s))
            except ValueError:
                return s
        return s
    if isinstance(raw, dict):
        kind = raw.get("type") or raw.get("shape") or raw.get("kind") or "path"
        nums = [str(x) for k, x in raw.items() if isinstance(x, (int, float))]
        for x in raw.values():
            if isinstance(x, list):
                nums += re.findall(r"-?\d+(?:\.\d+)?", json.dumps(x))
        return f"{kind} {' '.join(nums)}"
    if isinstance(raw, list):
        if raw and all(isinstance(p, (list, tuple)) and len(p) == 2 and all(isinstance(c, (int, float)) for c in p) for p in raw):
            return "path " + " ".join(f"{a} {b}" for a, b in raw)
        return "; ".join(_flatten(x) for x in raw)
    return ""


def _dense(pts: list[Point], step: float = 0.8) -> list[Point]:
    out = [pts[0]]
    for (x0, y0), (x1, y1) in zip(pts, pts[1:]):
        n = max(1, int(math.hypot(x1 - x0, y1 - y0) / step))
        out += [(x0 + (x1 - x0) * k / n, y0 + (y1 - y0) * k / n) for k in range(1, n + 1)]
    return out


def _inside(p: Point, poly: list[Point]) -> bool:
    x, y = p
    hit = False
    for (x0, y0), (x1, y1) in zip(poly, poly[1:]):
        if (y0 > y) != (y1 > y) and x < x0 + (y - y0) * (x1 - x0) / (y1 - y0):
            hit = not hit
    return hit


def _box(pts):
    xs, ys = [p[0] for p in pts], [p[1] for p in pts]
    return min(xs), min(ys), max(xs), max(ys)


def _occlude(shapes: list[tuple[str, list[Point]]]) -> list[list[Point]]:
    """Ранние замкнутые фигуры закрывают части поздних. Детали целиком внутри фигуры остаются."""
    fronts: list[tuple[tuple, list[Point]]] = []
    out: list[list[Point]] = []
    for kind, pts in shapes:
        if kind == "dot" or not fronts:
            out.append(pts)
        else:
            dense = _dense(pts)
            box = _box(dense)
            hidden = [False] * len(dense)
            for fb, poly in fronts:
                if fb[0] > box[2] or fb[2] < box[0] or fb[1] > box[3] or fb[3] < box[1]:
                    continue
                mask = [_inside(p, poly) for p in dense]
                share = sum(mask) / len(mask)
                # Большая часть внутри — это деталь (окно, глаз), её не прячем.
                limit = 0.8 if kind in CLOSED else 0.5
                if 0 < share < limit:
                    hidden = [a or b for a, b in zip(hidden, mask)]
            if not any(hidden):
                out.append(pts)
            else:
                run: list[Point] = []
                runs = []
                for p, h in zip(dense, hidden):
                    if h:
                        if run:
                            runs.append(run)
                        run = []
                    else:
                        run.append(p)
                if run:
                    if runs and kind in CLOSED and not hidden[0]:
                        runs[0] = run + runs[0]
                    else:
                        runs.append(run)
                out += [r for r in runs if len(r) >= 4]
        if kind in CLOSED:
            fronts.append((_box(pts), pts))
    return out


def parse(raw, compose: bool = False) -> tuple[list[list[Point]], list[str]]:
    """Возвращает (штрихи в координатах 0..100, непонятые фрагменты).

    compose=True — цельный рисунок: передние фигуры закрывают задние, рисунок вписывается в поле.
    """
    text = _flatten(raw).lower()
    names = "|".join(sorted([*NEED, *ALIASES], key=len, reverse=True))
    text = re.sub(rf"(?<![a-zа-я])({names})(?![a-zа-я])", r";\1", text)
    shapes, bad = [], []
    for part in re.split(r"[;\n|]", text):
        part = part.strip(" ,:\"'`*")
        if not part:
            continue
        m = re.match(r"([a-zа-я]+)", part)
        kind = ALIASES.get(m.group(1), m.group(1)) if m else "path"
        # Пояснения после чисел отбрасываем.
        body = re.split(r"[a-zа-я]{2,}|#|//", part[m.end():])[0] if m else part
        nums = [float(x) for x in re.findall(r"-?\d+(?:\.\d+)?", body)]
        if not nums:
            if m and kind in NEED:
                nums = [float(x) for x in re.findall(r"-?\d+(?:\.\d+)?", part)]
            if not nums:
                continue
        if kind not in NEED or len(nums) < NEED[kind]:
            bad.append(part[:60])
            continue
        shapes.append((kind, _shape(kind, nums)))
    shapes = shapes[:MAX_STROKES]
    coords = [c for _, s in shapes for p in s for c in p]
    if coords and (compose or max(coords) > 100.5 or min(coords) < -0.5):
        x0, y0, x1, y1 = _box([p for _, s in shapes for p in s])
        k = 92 / max(x1 - x0, y1 - y0, 1)
        if compose:
            k = min(k, 2.5)
        ox, oy = 50 - (x0 + x1) / 2 * k, 50 - (y0 + y1) / 2 * k
        shapes = [(kind, [(x * k + ox, y * k + oy) for x, y in s]) for kind, s in shapes]
    strokes = _occlude(shapes) if compose else [s for _, s in shapes]
    strokes = [[(min(100.0, max(0.0, x)), min(100.0, max(0.0, y))) for x, y in s] for s in strokes]
    return strokes[:MAX_STROKES * 2], bad


# Готовые эскизы частых предметов: локальная модель без рассуждений расставляет части неточно.
# Порядок — от переднего плана к заднему.
SKETCHES = [
    (r"заяц|зайц|зайч|зайк|заюш|кролик|крольч|bunny|rabbit|hare",
     "dot 43 40 2.2; dot 57 40 2.2; dot 50 46 1.8; line 50 47.5 50 50; arc 47 50 3 2.5 0 160; arc 53 50 3 2.5 20 180;"
     "line 38 46 27 44; line 38 49 27 50; line 62 46 73 44; line 62 49 73 50;"
     "ellipse 50 44 16 13.5; ellipse 42 17 2 9 -8; ellipse 58 17 2 9 8; ellipse 42 19 5.5 16 -8; ellipse 58 19 5.5 16 8;"
     "ellipse 40 91 10 5; ellipse 60 91 10 5; ellipse 50 74 15 17; circle 67 80 5"),
    (r"кот(?:а|у|ик\w*)?|кошк|кошеч|котен|cat|kitty|kitten",
     "dot 42 38 2.3; dot 58 38 2.3; poly 47 44 53 44 50 47; arc 47 47 3 3 0 160; arc 53 47 3 3 20 180;"
     "line 38 45 22 42; line 38 48 22 50; line 62 45 78 42; line 62 48 78 50; ellipse 50 41 18 15;"
     "poly 34 36 34 14 48 28; poly 66 36 66 14 52 28; ellipse 43 90 6 4; ellipse 57 90 6 4; ellipse 50 72 15 19;"
     "curve 62 82 78 84 84 72 80 60"),
    (r"собак|собач|пес|псик|щен|dog|puppy",
     "dot 43 34 2.2; dot 57 34 2.2; dot 50 42 3; ellipse 50 44 8 6; ellipse 33 40 6 13 12; ellipse 67 40 6 13 -12;"
     "circle 50 38 16; ellipse 42 90 7 4; ellipse 58 90 7 4; ellipse 50 72 15 19; curve 63 76 76 72 80 60"),
    (r"медвед|мишк|мишут|bear",
     "dot 43 34 2.2; dot 57 34 2.2; dot 50 40 2.5; ellipse 50 42 7 5.5; circle 50 37 17; circle 36 23 7; circle 64 23 7;"
     "ellipse 50 74 9 11; ellipse 38 91 8 5; ellipse 62 91 8 5; ellipse 50 72 18 20"),
    (r"дом(?:а|ик\w*)?|избуш|house",
     "rect 44 66 56 90; dot 53 79 1; rect 28 58 39 69; line 33.5 58 33.5 69; line 28 63.5 39 63.5; rect 61 58 72 69;"
     "line 66.5 58 66.5 69; line 61 63.5 72 63.5; circle 50 38 5; poly 50 14 12 50 88 50; rect 22 48 78 90; rect 66 18 75 42"),
    (r"солн|солныш|sun",
     "dot 44 46 2; dot 56 46 2; arc 50 52 8 7 20 160; circle 50 50 18;" + ";".join(
         f"line {50 + 25 * math.cos(a * math.pi / 6):.1f} {50 + 25 * math.sin(a * math.pi / 6):.1f} "
         f"{50 + 40 * math.cos(a * math.pi / 6):.1f} {50 + 40 * math.sin(a * math.pi / 6):.1f}" for a in range(12))),
    (r"сердц|сердеч|heart",
     "path " + " ".join(
         f"{50 + 2.5 * 16 * math.sin(t):.1f} {46 - 2.5 * (13 * math.cos(t) - 5 * math.cos(2 * t) - 2 * math.cos(3 * t) - math.cos(4 * t)):.1f}"
         for t in (i * math.pi / 30 for i in range(61)))),
    (r"звезд|star",
     "poly " + " ".join(
         f"{50 + (42 if i % 2 == 0 else 17) * math.sin(i * math.pi / 5):.1f} {54 - (42 if i % 2 == 0 else 17) * math.cos(i * math.pi / 5):.1f}"
         for i in range(10))),
    (r"цвет(?:ок|оч\w*)|ромашк|flower",
     "circle 50 32 9;" + ";".join(f"circle {50 + 15 * math.cos(a * math.pi / 3):.1f} {32 + 15 * math.sin(a * math.pi / 3):.1f} 9" for a in range(6))
     + ";line 50 40 50 94;ellipse 40 76 10 4.5 25;ellipse 60 68 10 4.5 -25"),
    (r"дерев|tree",
     "blob 30 58 18 46 22 30 34 24 42 12 58 12 66 24 78 30 82 46 70 58 50 62; rect 44 55 56 94"),
    (r"елк|елоч|christmas tree",
     "poly 50 8 32 36 68 36; poly 50 22 26 58 74 58; poly 50 40 20 80 80 80; rect 44 78 56 94"),
    (r"снеговик|snowman",
     "dot 46 27 1.6; dot 54 27 1.6; poly 50 30 60 32 50 33; rect 40 6 60 19; line 35 19 65 19; circle 50 30 11;"
     "dot 50 47 1.5; dot 50 55 1.5; circle 50 52 14; circle 50 78 17; path 37 48 22 38 18 32; path 63 48 78 38 82 32"),
    (r"машин|автомоб|car",
     "circle 30 68 4; circle 70 68 4; circle 30 68 10; circle 70 68 10; poly 32 46 38 34 48 34 48 46; poly 52 46 52 34 62 34 70 46;"
     "poly 10 68 10 52 26 48 35 30 65 30 76 48 90 52 90 68"),
    (r"рыб|fish",
     "dot 30 46 2.5; arc 26 50 14 14 -50 50; arc 52 50 5 6 -60 60; arc 60 50 5 6 -60 60; ellipse 44 50 28 17; poly 66 50 90 34 90 66;"
     "poly 38 36 50 22 56 38"),
    (r"смайл|улыбк|smiley|smile",
     "dot 38 40 4; dot 62 40 4; arc 50 52 22 20 20 160; circle 50 50 40"),
    (r"свин|поросен|хрюш|pig",
     "dot 46 50 1.8; dot 54 50 1.8; ellipse 50 50 11 8; dot 40 38 2.5; dot 60 38 2.5; arc 50 60 7 4 20 160; circle 50 48 26;"
     "poly 30 34 28 16 44 26; poly 70 34 72 16 56 26; ellipse 50 78 20 14"),
]


def sketch(subject: str) -> str:
    """Готовый эскиз, если просят один знакомый предмет без особых пожеланий."""
    text = (subject or "").lower().replace("ё", "е")
    text = re.sub(r"\s+(в|на|in|on)\s+(ms)?(paint|пэйнт\w*|пейнт\w*|холст\w*|окн\w*)\s*$", "", text.strip(" .!"))
    ws = [w for w in re.findall(r"[a-zа-я]+", text) if not re.match(
        r"(мил|прост|пушист|маленьк|больш|красив|смешн|весел|забавн|контурн|мультяшн|новогодн|рисун|картин|cute|simple|little|small|a$|an$|the$|мне$)", w)]
    if not ws or len(ws) > 2:
        return ""
    joined = " ".join(ws)
    for pattern, shapes in SKETCHES:
        if " " in pattern and pattern in joined:
            return shapes
        tail = "s?" if joined.isascii() else "[а-я]{0,4}"
        if len(ws) == 1 and re.fullmatch(rf"(?:{pattern}){tail}", joined):
            return shapes
    return ""
