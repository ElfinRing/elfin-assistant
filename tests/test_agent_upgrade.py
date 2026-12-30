import json
from datetime import datetime
from types import SimpleNamespace

import pytest

from jarvis_local import code_exec, experience, learn, quick, schedule, ui_control, web_browse
from jarvis_local.agent_tools import ToolRuntime
from jarvis_local.commands import parse_utterance, validate_action
from jarvis_local.llm import looks_like_action

from test_ui_control import PAINT, WORD, FakeDesktop, make, quiet, win  # noqa: F401


def test_parse_steps():
    plan = ui_control.parse_steps("click Линия; type Имя = «Анна; Б»; key enter\n3. draw линия\nwindow Word")
    assert [p["do"] for p in plan] == ["click", "type", "key", "draw", "window"]
    assert plan[1] == {"do": "type", "arg": "Анна; Б", "element": "Имя"}
    assert ui_control.parse_steps([{"action": "click", "element": "OK"}]) == [{"do": "click", "arg": "OK"}]


def test_chain_in_one_call():
    rt, desk, asked = make("в Paint нажми Применить, введи привет и нарисуй линию")
    r = rt.call("ui_steps", {"window": "Paint", "steps": "click Применить; type привет; draw линия"})
    assert r["ok"] and len(r["done"]) == 3 and r["coverage"] > 0.9
    assert [e[0] for e in desk.log][:2] == ["click", "type"]
    assert len(asked) == 1 and "нарисовать" in asked[0]


def test_chain_opens_app():
    rt, desk, _ = make("открой Paint и нажми Применить", WORD)

    def launch(name, args=""):
        desk.wins[9] = win(9, "Без имени - Paint", "mspaint.exe")
        return {"ok": True, "name": "Paint"}

    rt.app_launch = launch
    r = rt.call("ui_steps", {"window": "Paint", "steps": "click Применить"})
    assert r["ok"] and desk.log[0][1] == 9


def test_chain_stops_and_reports_rest():
    rt, desk, _ = make("нажми в Paint")
    r = rt.call("ui_steps", {"window": "Paint", "steps": "click Применить; click Нету; type x"})
    assert not r["ok"] and len(r["done"]) == 1 and r["left"] == "click Нету; type x"
    assert [e[0] for e in desk.log] == ["click"]
    r = rt.call("ui_steps", {"window": "Paint", "steps": "click Применить; click Удалить"})
    assert not r["ok"] and "отдельно" in r["detail"]


def test_two_windows_transfer():
    rt, desk, asked = make("возьми текст из Paint и впиши его в Word")
    desk.text = "42"
    r = rt.call("ui_steps", {"window": "Paint", "steps": "click Применить; read Поле; window Word; type Итог {value}"})
    assert r["ok"] and r["value"] == "42" and len(r["windows"]) == 2
    assert desk.log[-1] == ("type", 2, "Итог 42") and len(asked) == 2
    assert rt.call("ui_click", {"window": "Paint", "element": "Применить"})["ok"] and len(asked) == 2


def test_second_window_still_guarded():
    rt, desk, _ = make("нажми Применить в Paint и в Командная строка", PAINT, win(6, "Командная строка", "cmd.exe"))
    r = rt.call("ui_steps", {"window": "Paint", "steps": "click Применить; window Командная строка; type x"})
    assert not r["ok"] and "терминала" in r["detail"]
    rt, desk, _ = make("нажми Применить в Paint")
    r = rt.call("ui_steps", {"window": "Paint", "steps": "click Применить; window Word; type x"})
    assert not r["ok"] and {e[1] for e in desk.log} == {1}


def test_limits_and_stall():
    rt, desk, _ = make("введи текст в Paint")
    for i in range(15):
        assert rt.call("ui_type", {"window": "Paint", "text": f"a{i}"})["ok"]
    for i in range(4):
        assert not rt.call("ui_click", {"window": "Paint", "element": f"нету{i}"})["ok"]
    assert "застопорилась" in rt._ui.halted
    rt, desk, _ = make("нажми Применить в Paint")
    for _ in range(10):
        rt.call("ui_click", {"window": "Paint", "element": "Применить"})
    assert "по кругу" in rt._ui.halted


def test_run_code(tmp_path):
    src = tmp_path / "s.csv"
    src.write_text("Город;Сумма\nМинск;10\nБрест;5,5\nМинск;2\n", encoding="utf-8")
    rt = ToolRuntime(None, lambda t, b: False)
    assert rt.call("run_code", {"path": str(src)})["columns"] == ["Город", "Сумма"]
    dst = tmp_path / "o.xlsx"
    r = rt.call("run_code", {"path": str(src), "code": "return sumBy(data, 'Город', 'Сумма')", "save": str(dst)})
    assert json.loads(r["stdout"]) == {"Минск": 12, "Брест": 5.5} and dst.exists()
    assert rt.call("run_code", {"path": str(dst), "code": "sum(data, 'значение')"})["stdout"] == "17.5"
    assert json.loads(rt.call("run_code", {"path": str(src), "code": "sumBy(rows, 'город', 'сумма')"})["stdout"])["Минск"] == 12
    assert rt.call("run_code", {"path": str(src), "code": "groupBy(data, 'Город').map(g => g.count)"})["ok"]
    assert not rt.call("run_code", {"path": str(src), "code": "return {}", "save": str(tmp_path / "e.csv")})["ok"]
    assert "Город" in rt._advice(f"Посчитай сумму по городам в файле {src}")
    rt = ToolRuntime(None, lambda t, b: False)
    assert not rt.call("run_code", {"code": "1", "save": str(dst)})["ok"]
    assert not rt.call("run_code", {"code": "1", "save": str(tmp_path / "x.bat")})["ok"]
    assert "input" in rt.call("run_code", {"path": str(src), "code": "nope()"})
    assert rt.call("run_code", {"code": "[typeof require, typeof fetch, typeof process]"})["stdout"].count("undefined") == 3
    with pytest.raises(ValueError):
        code_exec.run("while(true){}")


def test_browser_helpers():
    assert web_browse.html_text("<html><head><title>T</title><style>x{}</style></head><body><p>Привет</p><script>1</script></body></html>") == ("T", "Привет")
    items = [{"id": "1", "kind": "link", "label": "Главная"}, {"id": "2", "kind": "link", "label": "Документация"}]
    assert web_browse.pick(items, "документацию")[0]["id"] == "2" and web_browse.pick(items, "[1]")[0]["id"] == "1"
    b = web_browse.Browser(lambda t, x: False)
    assert not b.act("open", "http://127.0.0.1:8080")["ok"] and not b.act("open", "file:///C:/Windows/win.ini")["ok"]
    b.page = object()
    b.state = {"url": "https://example.com/", "title": "", "text": "", "items": [
        {"id": "1", "kind": "button", "label": "Оплатить", "href": ""},
        {"id": "2", "kind": "input", "label": "Пароль", "type": "password", "hint": "password"}]}
    assert "не разрешил" in b.act("click", target="Оплатить")["detail"]
    assert "пароли" in b.act("type", target="2", text="x")["detail"]
    rt = ToolRuntime(SimpleNamespace(mode="offline"), lambda t, b: False)
    assert not rt.call("browser", {"action": "open", "url": "example.com"})["ok"]


def test_routing():
    assert looks_like_action("зайди на сайт example.com и нажми Подробнее")
    assert not ui_control.wants_ui("зайди на сайт example.com и нажми Подробнее")
    assert looks_like_action(r"посчитай сумму по городам в C:\data\s.csv")
    assert not looks_like_action("сколько будет 2+2")
    assert parse_utterance("открой калькулятор, посчитай 2+2").kind == "chat"


@pytest.mark.parametrize("text,action", [
    ("поставь таймер на 5 минут", "timer_set"), ("Элфин, засеки полчаса", "timer_set"),
    ("напомни через 10 минут выключить чайник", "reminder_set"), ("через час напомни мне не забыть зонт", "reminder_set"),
    ("напомни позвонить маме завтра в 9:30", "reminder_set"), ("какие у меня напоминания?", "timer_list"),
    ("сколько времени осталось на таймере", "timer_list"), ("отмени таймер", "timer_cancel"),
    ("закрой калькулятор", "close_app"), ("закрой окно Отчёт", "close_app"),
    ("запомни этот способ", "save_way"), ("покажи сохранённые способы", "list_ways"),
])
def test_quick_parse(text, action):
    intent = parse_utterance(text)
    assert intent.action == action and validate_action(action, intent.arguments)[0]


@pytest.mark.parametrize("text", ["напомни, о чём мы говорили", "напомни столицу Франции", "закрой тему", "не закрывай калькулятор",
                                  "как поставить таймер в python?", "запомни что я люблю чай"])
def test_quick_leaves_other(text):
    assert quick.parse(text) is None and experience.parse(text) is None


def test_when():
    now = datetime(2026, 12, 30, 15, 0)
    assert quick.duration("час 20 минут") == 4800 and quick.duration("двадцать пять минут") == 1500
    assert quick.when("в 18:30", now) == datetime(2026, 12, 30, 18, 30)
    assert quick.when("в 9 утра", now) == datetime(2026, 12, 31, 9, 0)
    assert quick.when("завтра в 7 вечера", now) == datetime(2026, 12, 31, 19, 0)
    assert quick.parse("напомни мне через 10 минут, что надо позвонить")[1]["text"] == "надо позвонить"


def test_reminders(tmp_path, monkeypatch):
    monkeypatch.setattr(schedule, "DB", tmp_path / "s.sqlite")
    sch = schedule.Scheduler()
    store = quick.Reminders(sch)
    assert quick.run_timer(store, "timer_set", {"seconds": 60})["ok"]
    assert quick.run_timer(store, "reminder_set", {"when": "через 5 минут", "text": "чай"}, private=True)["ok"]
    assert len(sch.list_rules()) == 1 and "чай" in quick.run_timer(store, "timer_list", {})["detail"]
    fired = sch.due(9e9) + store.due_private(9e9)
    assert quick.fired_text(fired[0], fired[0]["next_utc"]) == "Время вышло. Таймер на 1 минуту."
    assert quick.fired_text(fired[1], fired[1]["next_utc"]) == "Напоминаю: чай."
    quick.run_timer(store, "timer_set", {"seconds": 60})
    assert quick.run_timer(store, "timer_cancel", {"kind": "таймер"})["ok"] and not store.active()


def test_close_app():
    desk = FakeDesktop(PAINT, win(6, "Командная строка", "cmd.exe"))
    desk.close = lambda h: desk.wins.pop(h) and True
    desk.alive = lambda h: h in desk.wins
    assert quick.close_app("Paint", lambda t, b: False, desktop=desk)["cancelled"]
    assert not quick.close_app("Командная строка", lambda t, b: True, desktop=desk)["ok"]
    ui_control.OWNED[1] = PAINT["pid"]
    assert quick.close_app("Paint", lambda t, b: False, desktop=desk)["ok"] and 1 not in desk.wins
    rt, _, _ = make("что открыто?")
    assert not rt.call("app_close", {"name": "Paint"})["ok"]


def turn(q, name, args, res):
    return [{"role": "user", "content": q},
            {"role": "assistant", "content": "", "tool_calls": [{"id": "1", "function": {"name": name, "arguments": json.dumps(args)}}]},
            {"role": "tool", "tool_call_id": "1", "content": json.dumps(res)}, {"role": "assistant", "content": "ok"}]


def test_experience(tmp_path, monkeypatch):
    monkeypatch.setattr(learn, "MEMORY_DIR", tmp_path)
    store = learn.LearningStore()
    hist = turn("посчитай продажи по городам", "run_code", {"code": "sum(data,'x')"}, {"ok": True})
    assert experience.save(store, hist)["ok"]
    way = experience.find(store, "посчитай продажи по городам за март")
    assert way and "run_code" in experience.hint(way)
    assert experience.find(store, "привет как дела") is None and not store.relevant("посчитай продажи", "общее")
    assert not experience.save(store, turn("x", "fs_delete", {}, {"ok": True}))["ok"]
    assert not experience.save(store, turn("x", "run_code", {}, {"ok": False}))["ok"]
    assert experience.forget(store, "продажи")["ok"] and not experience.ways(store)
