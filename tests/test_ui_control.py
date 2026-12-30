import json

import pytest
from PIL import Image, ImageDraw

from jarvis_local import ui_control, ui_shapes
from jarvis_local.agent_tools import ToolRuntime
from jarvis_local.commands import parse_utterance
from jarvis_local.ui_desktop import parse_keys

from test_chat_context import client, model  # noqa: F401


def win(hwnd, title, exe, **kw):
    return {"hwnd": hwnd, "pid": 100000 + hwnd, "host": 100000 + hwnd, "title": title, "cls": "X", "exe": exe, "cmd": "",
            "rect": (0, 0, 600, 500), "minimized": False, **kw}


class FakeDesktop:
    def __init__(self, *wins, ink=True):
        self.wins = {w["hwnd"]: w for w in wins}
        self.fg = wins[0]["hwnd"] if wins else 0
        self.img = Image.new("RGB", (600, 500), "white")
        self.ink = ink
        self.log = []
        self.text = ""
        self.state = "выкл"
        self.rescue = False

    def windows(self):
        return list(self.wins.values())

    def info(self, h):
        return self.wins.get(h)

    def foreground(self):
        return self.fg

    def focus(self, h):
        self.fg = h
        return True

    def restore(self, h):
        pass

    def show_assistant(self):
        pass

    def point_ok(self, h, x, y):
        return True

    def move(self, x, y):
        pass

    def capture(self, h):
        return self.img.copy()

    def tree(self, h):
        return [
            {"type": "Button", "name": "Применить", "aid": "", "rect": (10, 10, 100, 40), "state": self.state},
            {"type": "Edit", "name": "Поле", "aid": "", "rect": (120, 10, 400, 40), "value": self.text, "focus": True},
            {"type": "Group", "name": "Использование инструмента Кисть на холсте", "aid": "image", "rect": (20, 60, 580, 480)},
        ]

    def focused_field(self, h):
        return {"type": "Edit", "name": "Поле", "value": self.text, "mine": True}

    def activate(self, h, item, cancelled=None):
        self.log.append(("activate", h))
        if self.rescue:
            self.state = "вкл"
        return "toggle"

    def set_value(self, h, text, cancelled=None):
        self.log.append(("set_value", h))
        if self.rescue:
            self.text = text
        return True

    def focus_field(self, h, item):
        return True

    def click(self, h, x, y, button="left", double=False, cancelled=None, slow=False):
        self.log.append(("click", h, x, y))
        if y < 50 and self.ink:
            self.state = "вкл" if self.state == "выкл" else "выкл"

    def type(self, h, text, cancelled=None, slow=False):
        self.log.append(("type", h, text))
        if self.ink:
            self.text += text

    def press(self, h, codes, cancelled=None, slow=False):
        self.log.append(("press", h, codes))

    def stroke(self, h, pts, cancelled=None, slow=False):
        self.log.append(("stroke", h))
        if self.ink or (slow and self.rescue):
            ImageDraw.Draw(self.img).line([tuple(p) for p in pts], fill="black", width=3)


@pytest.fixture(autouse=True)
def quiet(monkeypatch, tmp_path):
    monkeypatch.setattr(ui_control.time, "sleep", lambda s: None)
    monkeypatch.setattr(ui_control, "vision_ready", lambda: False)
    monkeypatch.setattr(ui_control, "SHOTS_DIR", tmp_path)
    monkeypatch.setattr(ui_control, "compose", lambda s, c=None: "circle 50 30 15; ellipse 50 65 20 25; dot 45 28 2; line 30 90 70 90")
    ui_control.OWNED.clear()


PAINT = win(1, "Без имени - Paint", "mspaint.exe")
WORD = win(2, "Отчёт.docx - Word", "winword.exe")


def make(text, *wins, ok=True, history=(), ink=True):
    asked = []
    rt = ToolRuntime(None, lambda t, b: asked.append(b) or ok)
    desk = FakeDesktop(*(wins or (PAINT, WORD)), ink=ink)
    rt._ui = ui_control.UiControl(rt, desk)
    rt.ui_begin(text, list(history))
    return rt, desk, asked


def test_shapes_parse():
    strokes, bad = ui_shapes.parse("line 0 0 100 100; circle 50 50 10; rect 1 2")
    assert len(strokes) == 2 and bad
    assert ui_shapes.parse([[10, 10], [20, 30]])[0] == [[(10, 10), (20, 30)]]
    assert all(0 <= c <= 100 for s in ui_shapes.parse("line 0 0 800 600")[0] for p in s for c in p)
    assert ui_shapes.sketch("зайчика") and ui_shapes.sketch("милого зайчика в Paint")
    assert not ui_shapes.sketch("зайчик на велосипеде")
    for _, s in ui_shapes.SKETCHES:
        strokes, bad = ui_shapes.parse(s, compose=True)
        assert strokes and not bad


def test_confirm_once_and_verify():
    rt, desk, asked = make("в Paint нажми Применить и введи привет")
    r = rt.call("ui_click", {"window": "Paint", "element": "Применить"})
    assert r["ok"] and r["verified"]
    r = rt.call("ui_type", {"window": "Paint", "text": "привет"})
    assert r["ok"] and r["verified"]
    assert len(asked) == 1 and "Paint" in asked[0]


def test_refusal_stops_everything():
    rt, desk, asked = make("нажми Применить в Paint", ok=False)
    assert not rt.call("ui_click", {"window": "Paint", "element": "Применить"})["ok"]
    assert not rt.call("ui_type", {"window": "Paint", "text": "x"})["ok"]
    assert not rt.call("window_list", {})["ok"]
    assert desk.log == [] and len(asked) == 1
    assert "остановился" in rt._ui.final("Готово")


def test_only_requested_window():
    rt, desk, asked = make("нажми Применить в Paint")
    assert not rt.call("ui_click", {"window": "Word", "element": "Применить"})["ok"]
    assert not asked and not desk.log
    assert rt.call("ui_click", {"window": "Paint", "element": "Применить"})["ok"]
    assert not rt.call("ui_click", {"window": "Word", "element": "Применить"})["ok"]
    assert {e[1] for e in desk.log} == {1}


def test_unnamed_window_needs_reference():
    rt, desk, _ = make("нажми Применить")
    assert not rt.call("ui_click", {"element": "Применить"})["ok"]
    rt, desk, _ = make("нажми здесь Применить")
    assert rt.call("ui_click", {"element": "Применить"})["ok"] and desk.log[0][1] == 1


@pytest.mark.parametrize("w,name", [
    (win(4, "Зарплата (1С:Предприятие)", "1cv8c.exe"), "Зарплата"),
    (win(5, "заметки.txt - Блокнот", "notepad.exe"), "Блокнот"),
    (win(6, "Командная строка", "cmd.exe"), "Командная строка"),
])
def test_protected_windows(w, name):
    rt, desk, asked = make(f"введи текст в {name}", w)
    assert not rt.call("ui_type", {"window": name, "text": "x"})["ok"]
    assert not rt.call("ui_inspect", {"window": name})["ok"]
    assert not asked and not desk.log


def test_locally_blocked_window(monkeypatch):
    monkeypatch.setattr(ui_control, "local_list", lambda key: ["Склад_Демо"] if key == "blocked_windows" else [])
    monkeypatch.setattr(ui_control, "ONEC_RE", ui_control._onec_re())
    test_protected_windows(win(3, "Склад_Демо - Cursor", "cursor.exe"), "Склад_Демо")


def test_launched_window_is_target():
    rt, desk, _ = make("открой блокнот и напиши привет", WORD)
    rt._ui.before_launch("Блокнот")
    desk.wins[7] = win(7, "Без имени - Блокнот", "notepad.exe")
    assert rt._ui.after_launch({"ok": True, "name": "Блокнот"})["window"].endswith("Блокнот")
    assert rt.call("ui_type", {"text": "привет"})["ok"] and desk.log[0][1] == 7


@pytest.mark.parametrize("text,first", [("открой Paint и нарисуй линию", "ui_draw"),
                                        ("открой Paint, выбери инструмент «Линия» и нарисуй линию", "ui_steps")])
def test_launch_hint_keeps_tool_choice(text, first):
    rt, desk, _ = make(text, WORD)
    rt._ui.before_launch("Paint")
    desk.wins[7] = win(7, "Без имени - Paint", "mspaint.exe")
    hint = rt._ui.after_launch({"ok": True, "name": "Paint"})["next"]
    assert hint[hint.index("ui_"):].startswith(first)


def test_followup_uses_previous_window():
    hist = [{"role": "user", "content": "x"},
            {"role": "assistant", "content": "", "tool_calls": [{"id": "1", "function": {"name": "ui_draw", "arguments": "{}"}}]},
            {"role": "tool", "tool_call_id": "1", "content": json.dumps({"ok": True, "hwnd": 2, "pid": WORD["pid"]})},
            {"role": "assistant", "content": "ok"}]
    rt, desk, _ = make("теперь нажми Применить", history=hist)
    assert rt.call("ui_click", {"element": "Применить"})["ok"] and desk.log[0][1] == 2


def test_inspect_and_click_by_number():
    rt, desk, asked = make("посмотри окно Paint и нажми кнопку")
    r = rt.call("ui_inspect", {"window": "Paint"})
    assert "1. Button «Применить»" in r["elements"] and not asked
    assert rt._ui.take_image() is None
    assert rt.call("ui_click", {"element": "1"})["ok"]
    assert not rt.call("ui_click", {"x": 5000, "y": 10})["ok"]


def test_inspect_with_vision(monkeypatch):
    monkeypatch.setattr(ui_control, "vision_ready", lambda: True)
    rt, _, _ = make("что в окне Paint?")
    assert rt.call("ui_inspect", {"window": "Paint"})["ok"]
    assert rt._ui.take_image()


def test_draw_verified_and_not():
    rt, desk, _ = make("нарисуй зайчика в Paint")
    r = rt.call("ui_draw", {"window": "Paint", "subject": "зайчик"})
    assert r["verified"] and r["coverage"] > 0.9
    assert rt._ui.final("Нарисовал зайчика.") == "Нарисовал зайчика."
    rt, desk, _ = make("нарисуй зайчика в Paint", ink=False)
    r = rt.call("ui_draw", {"window": "Paint", "subject": "зайчик"})
    assert not r["ok"] and not r["verified"]
    assert "холст не изменился" in rt._ui.final("Нарисовал зайчика.")
    rt, _, _ = make("открой Paint и нарисуй зайчика")
    assert "не сделан" in rt._ui.final("Нарисовал!")


def test_vision_judge_can_reject(monkeypatch):
    monkeypatch.setattr(ui_control, "vision_ready", lambda: True)
    monkeypatch.setattr(ui_control, "judge", lambda s, i, c=None: (False, "каракули"))
    rt, _, _ = make("нарисуй дракона в Paint")
    r = rt.call("ui_draw", {"window": "Paint", "subject": "дракон"})
    assert not r["verified"] and r["seen"] == "каракули"


def test_unverified_typing():
    rt, _, _ = make("введи привет в Paint", ink=False)
    assert not rt.call("ui_type", {"window": "Paint", "text": "привет"})["verified"]
    assert "поле ввода не изменилось" in rt._ui.final("Ввёл.")


def call(name, **args):
    return {"content": "", "tool_calls": [{"id": "c", "type": "function", "function": {"name": name, "arguments": json.dumps(args)}}]}


def test_loop_stops_on_refusal(model):  # noqa: F811
    rt, desk, _ = make("нажми Применить в Paint", ok=False)
    model.replies = [call("ui_click", window="Paint", element="Применить"), call("ui_click", window="Paint", x=5, y=5)]
    answer = client().ask_with_tools("нажми Применить в Paint", None, rt)
    assert "остановился" in answer and len(model.sent) == 1 and not desk.log


def test_loop_attaches_image(model, monkeypatch):  # noqa: F811
    monkeypatch.setattr(ui_control, "vision_ready", lambda: True)
    rt, _, _ = make("что в окне Paint?")
    model.replies = [call("ui_inspect", window="Paint"), {"content": "Пустой холст."}]
    c = client()
    assert c.ask_with_tools("что в окне Paint?", None, rt) == "Пустой холст."
    assert model.sent[1]["messages"][-1]["content"][1]["type"] == "image_url"
    assert "base64" not in json.dumps(c.dialog())


def test_keys_and_routing():
    assert parse_keys("ctrl+a") == [0x11, 65]
    for bad in ("alt+tab", "win+r", "ctrl+esc"):
        with pytest.raises(ValueError):
            parse_keys(bad)
    assert parse_utterance("открой калькулятор и посчитай 2+2").kind == "chat"
    assert parse_utterance("напиши в блокноте привет").kind == "chat"
    assert parse_utterance("открой Paint и нарисуй зайчика").kind == "chat"
    assert parse_utterance("открой калькулятор").action == "open_app"


def test_element_beats_coordinates():
    rt, desk, _ = make("нажми в Paint")
    r = rt.call("ui_click", {"window": "Paint", "element": "Применить", "x": 300, "y": 300})
    assert r["via"] == "element" and desk.log[-1][2:] == (55, 25)
    r = rt.call("ui_click", {"window": "Paint", "x": 15, "y": 15})
    assert r["element"] == "Применить" and desk.log[-1][2:] == (55, 25)
    r = rt.call("ui_click", {"window": "Paint", "element": "Неизвестное", "x": 300, "y": 300})
    assert r["via"] == "point"


@pytest.mark.parametrize("tool,args,method", [
    ("ui_click", {"element": "Применить"}, "activate"),
    ("ui_type", {"text": "привет"}, "set_value"),
    ("ui_draw", {"subject": "линия"}, "stroke"),
])
def test_one_retry_then_stop(tool, args, method):
    rt, desk, _ = make("нажми в Paint", ink=False)
    desk.rescue = True
    r = rt.call(tool, {"window": "Paint", **args})
    assert r["verified"] and r["retry"] and not rt._ui.halted

    rt, desk, _ = make("нажми в Paint", ink=False)
    r = rt.call(tool, {"window": "Paint", **args})
    assert not r["verified"] and len(desk.log) == 2 and desk.log[1][0] == method
    assert "Остановился" in rt._ui.final("Готово") and "тоже не помог" in rt._ui.halted
    assert not rt.call("ui_click", {"window": "Paint", "element": "Применить"})["ok"] and len(desk.log) == 2


def test_step_notes_window_and_change():
    rt, _, _ = make("нажми Применить в Paint")
    events = []
    rt.emit = lambda e, p: events.append(p)
    r = rt.call("ui_click", {"window": "Paint", "element": "Применить"})
    assert "step" not in r and "change" not in r
    assert "Paint" in events[1]["note"] and events[1]["stage"] == "исполнение"
    assert events[-1] == {"name": "ui_click", "stage": "готово", "target": "Применить", "note": "Без имени - Paint · Применить: вкл"}


def test_batch_runs_until_failure(model):  # noqa: F811
    rt, desk, _ = make("нажми Применить в Paint")
    two = call("ui_click", window="Paint", element="Применить")
    two["tool_calls"].append({**call("ui_type", window="Paint", text="x")["tool_calls"][0], "id": "d"})
    model.replies = [two, {"content": "Нажал."}]
    client().ask_with_tools("нажми Применить в Paint", None, rt)
    assert [e[0] for e in desk.log] == ["click", "type"]

    rt, desk, _ = make("нажми Применить в Paint")
    two = call("ui_click", window="Paint", element="Нет такого")
    two["tool_calls"].append({**call("ui_type", window="Paint", text="x")["tool_calls"][0], "id": "d"})
    model.replies = [two, {"content": "Не нашёл."}]
    client().ask_with_tools("нажми Применить в Paint", None, rt)
    assert desk.log == []
    assert "не выполнено" in model.sent[-1]["messages"][-1]["content"]


def test_store_app_frame_fills_late():
    frame = win(5, "Калькулятор", "applicationframehost.exe", cls="ApplicationFrameWindow")
    rt, desk, asked = make("Нажми Применить в калькуляторе", frame)
    ui_control.OWNED[5] = frame["pid"]

    def confirm(title, body):
        desk.wins[5] = {**frame, "pid": 777, "exe": "calculatorapp.exe"}
        return True

    rt.confirm = confirm
    assert rt.call("ui_steps", {"window": "Калькулятор", "steps": "click Применить; click Применить"})["ok"]
    assert ui_control.OWNED[5] == 777
