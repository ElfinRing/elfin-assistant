import json
import re
import threading
from types import SimpleNamespace

import pytest

from jarvis_local import agent_tools, bridge, chat_context, experience, i18n, llm, llm_stream, skills, windows_ops
from jarvis_local import session as session_mod
from jarvis_local.commands import parse_utterance

CYR = re.compile(r"[А-Яа-яЁё]")
STATUS = {"name": "Состояние компьютера", "description": "Сообщает время и загрузку.",
          "phrases": ["как там компьютер"], "steps": [{"tool": "get_time"}, {"tool": "get_load"}]}
FOCUS = {"name": "Рабочий фокус", "description": "Убавляет звук.", "phrases": ["режим фокуса"],
         "steps": [{"tool": "set_volume", "args": {"percent": 20}}]}


def skill(*steps, **kw):
    return {"name": "Проба", "description": "Пробный навык.", "steps": [{"tool": t, "args": a} for t, a in steps], **kw}


def keep(store, raw):
    return store.accept(store.propose(skills.validate(raw)))


def runtime(ok=True, text=""):
    rt = agent_tools.ToolRuntime(SimpleNamespace(mode="auto"), lambda t, b: rt.asked.append((t, b)) or ok,
                                 lambda e, p: rt.events.append(p))
    rt.asked, rt.events = [], []
    rt.ui_begin(text, [])
    return rt


def call(name, args=None):
    return {"content": "", "tool_calls": [{"id": "c1", "type": "function", "function": {"name": name, "arguments": json.dumps(args or {})}}]}


@pytest.fixture(autouse=True)
def quiet(monkeypatch, tmp_path):
    i18n.activate("ru")
    monkeypatch.setattr(llm, "LOGS_DIR", tmp_path)
    monkeypatch.setattr(windows_ops, "get_load", lambda: {"ok": True, "detail": "Процессор загружен на 7 процентов, память на 40."})
    done = []
    monkeypatch.setattr(windows_ops, "set_volume", lambda v: done.append(v) or {"ok": True, "detail": f"громкость {v}%"})
    yield done
    i18n.activate("ru")


@pytest.fixture
def store():
    return skills.SkillStore()


def make_session(store, monkeypatch, replies=(), ok=True, gate=None):
    s = session_mod.JarvisSession.__new__(session_mod.JarvisSession)
    s.events, s.asked, s.sent, s.replies, s.hello = [], [], [], list(replies), []
    s.emit = lambda e, p: s.events.append((e, p))
    s.confirm = lambda t, b: s.asked.append((t, b)) or ok
    s.speak_enabled, s.private_mode, s.bridge_mode, s.state = False, False, True, ""
    s.reply_cancel = threading.Event()
    s._turn_local = threading.local()
    s.client = llm.OpenJarvisClient()
    s.client.window = chat_context.FixedWindow(12000)
    s.client.health = lambda: True
    s.client.private_turn = s._private
    s.skills = store
    s.memory = SimpleNamespace(search=lambda *a, **k: [], paused=False)
    s.learn = SimpleNamespace(relevant=lambda *a: [])
    s.web = SimpleNamespace(mode="auto")
    s.macros = SimpleNamespace(match=lambda t: None)
    s.owner_ok = True
    s.gate = SimpleNamespace(allow_interactive=lambda **k: gate or {"ok": True},
                             access=SimpleNamespace(hello_or_system=lambda why: s.hello.append(why) or s.owner_ok,
                                                    locked_session=False, owner_sid_ok=lambda: True, confirm_text=lambda: False))

    def stream(payload, event, on_text=None, timeout=180):
        s.sent.append(json.loads(json.dumps(payload)))
        r = s.replies.pop(0) if s.replies else "Готово."
        if isinstance(r, Exception):
            raise r
        return r if isinstance(r, dict) and ("tool_calls" in r or "content" in r) else {"content": r if isinstance(r, str) else json.dumps(r, ensure_ascii=False)}

    monkeypatch.setattr(llm_stream, "stream_chat", stream)
    monkeypatch.setattr(session_mod.experience, "find", lambda *a: None)
    monkeypatch.setattr(session_mod, "session_locked", lambda: False)
    s._turn_local.caller = "window"
    return s


def said(s):
    return [p["text"] for e, p in s.events if (e == "chat" and p["role"] == "assistant" and p["text"]) or e == "stream_done"][-1]


def tools(payload):
    return [t["function"]["name"] for t in payload.get("tools") or []]


# ---------- команды ----------

@pytest.mark.parametrize("text,task", [
    ("Разработай навык, который открывает блокнот", "который открывает блокнот"),
    ("Элфин, создай мне новый навык: громкость 20", "громкость 20"),
    ("разработай навык", ""),
    ("научись делать это сам", ""),
])
def test_create_command(text, task):
    intent = parse_utterance(text)
    assert intent.action == "develop_skill" and intent.arguments["task"] == task


def test_list_and_plain_chat():
    assert parse_utterance("Покажи мои навыки").action == "list_skills"
    assert parse_utterance("какие у тебя есть навыки?").action == "list_skills"
    assert parse_utterance("как развить навык чтения").kind == "chat"


# ---------- проверка ----------

@pytest.mark.parametrize("raw", [
    skill(("run_file", {"path": "a.exe"})),
    skill(("app_launch", {"name": r"C:\x\a.exe"})),
    skill(("app_launch", {"name": "PowerShell"})),
    skill(("app_launch", {"name": "notepad", "args": "/c"})),
    skill(("ui_click", {"window": "1С:Предприятие", "element": "OK"})),
    skill(("window_focus", {"title": "KeePass"})),
    skill(("fs_write", {"path": "desktop/a.bat", "content": "x"})),
    skill(("fs_write", {"path": r"C:\Windows\a.txt", "content": "x"})),
    skill(("fs_read", {"path": str(agent_tools.SECURE_DIR / "a")})),
    skill(("web_fetch", {"url": "http://127.0.0.1:8765/"})),
    skill(("set_volume", {"percent": 300})),
    skill(("web_search", {"query": "{city}"})),
    skill(("web_search", {"query": "{result}"})),
    skill(("web_search", {"query": "мой пароль"})),
    skill(("app_launch", {"name": "{app}"}), params=["app"]),
    skill(("web_fetch", {"url": "https://{host}/x"}), params=["host"]),
    {"name": "Проба", "description": "x", "steps": []},
    {**STATUS, "description": ""},
])
def test_unsafe_or_broken_rejected(raw):
    with pytest.raises(skills.SkillError):
        skills.validate(raw)


def test_every_tool_exists():
    specs = skills._specs()
    assert set(skills.TOOLS) - set(skills.LOCAL) <= set(specs)
    assert set(specs) - set(skills.TOOLS) == {"run_file"}
    for name, spec in specs.items():
        if name in skills.TOOLS:
            assert set(spec["parameters"].get("required") or ()) <= set(skills.TOOLS[name][1]), name


def test_draft_retries_and_reports():
    answers = iter(["не знаю", json.dumps(skill(("run_file", {"path": "x"}))), "```json\n" + json.dumps(STATUS) + "\n```"])
    seen = []
    out = skills.draft("время", lambda m: seen.append(list(m)) or next(answers), name="Своё имя")
    assert out["name"] == "Своё имя" and len(seen) == 3 and "run_file" in seen[2][-1]["content"]
    with pytest.raises(skills.SkillError, match="опасно"):
        skills.draft("x", lambda m: '{"error": "опасно"}')
    with pytest.raises(skills.SkillError):
        skills.draft("x", lambda m: json.dumps(skill(("run_code", {"code": "return nope.x"}))))


def test_trial_result_is_reviewed_and_shown(store):
    bad, good = skill(("run_code", {"code": "return -5"})), skill(("run_code", {"code": "return 5"}))
    answers = iter([json.dumps(bad), json.dumps(good)])
    seen = []
    out = skills.draft("x", lambda m: seen.append(m[-1]["content"]) or next(answers))
    assert "1: -5" in seen[1] and "Пробный результат: 5" in skills.describe(out)
    assert "Пробный результат: 5" in skills.view(out)["lines"][0]["line"]
    saved = store.accept(store.propose(out))
    assert "trials" not in saved and "return 5" in saved["steps"][0]["args"]["code"]
    answers = iter([json.dumps(bad), ""])
    assert skills.draft("x", lambda m: next(answers))["trials"] == {"1": "-5"}


# ---------- хранение ----------

def test_store_lifecycle(store):
    token = store.propose(skills.validate(STATUS))
    assert store.list() == []
    store.discard(token)
    with pytest.raises(skills.SkillError):
        store.accept(token)
    saved = keep(store, STATUS)
    assert saved["enabled"] and saved["tool"] == "skill_sostoyanie_kompyutera"
    assert skills.SkillStore().get(saved["id"])["steps"] == saved["steps"]
    with pytest.raises(skills.SkillError):
        store.propose(skills.validate(STATUS))
    store.set_enabled(saved["id"], False)
    assert store.active() == [] and "(отключён)" in skills.listing(store)
    store.set_enabled(saved["id"], True)
    store.delete(saved["id"])
    assert store.list() == []


def test_matching(store):
    a, b = keep(store, STATUS), keep(store, FOCUS)
    assert skills.match(store, "Как там компьютер?") == (a, "exact")
    assert skills.match(store, "включи режим фокуса") == (b, "exact")
    assert skills.match(store, "Запусти навык «Рабочий фокус»") == (b, "exact")
    assert skills.match(store, "запусти навык погода") == (None, "missing")
    for text in ("не включай режим фокуса", "что такое рабочий фокус", "расскажи анекдот", "открой блокнот"):
        assert skills.match(store, text) == (None, ""), text
    store.set_enabled(b["id"], False)
    assert skills.match(store, "режим фокуса") == (None, "")
    assert skills.match(store, "запусти навык рабочий фокус")[1] == "off"


# ---------- выполнение ----------

def test_runs_steps_with_params_and_results(tmp_path):
    out = tmp_path / "out.txt"
    raw = skill(("run_code", {"code": "return Number(n) * 2"}), ("run_code", {"code": "return prev + 1"}),
                ("fs_write", {"path": str(out), "content": "итог {result}"}), params=[{"name": "n", "description": "число"}])
    rt = runtime()
    assert skills.run(rt, raw)["missing"] == "n"
    res = skills.run(rt, raw, {"n": "5"})
    assert res["ok"], res
    assert out.read_text("utf-8") == "итог 11"
    assert [t for t, _ in rt.asked] == ["Действие навыка"]
    assert rt.events[0]["name"] == "run_skill" and rt.events[-1] == {"name": "run_skill", "stage": "готово", "target": "Проба"}
    assert skills.run(rt, raw, {"n": "1"})["ok"] and len(rt.asked) == 2


def test_declined_step_stops_skill(store, tmp_path, quiet):
    out = tmp_path / "a.txt"
    saved = keep(store, skill(("fs_write", {"path": str(out), "content": "x"}), ("set_volume", {"percent": 5})))
    rt = runtime(ok=False)
    rt.skills = skills.Turn(store, "проба", saved, "exact")
    res = rt.call(saved["tool"], {})
    assert res["cancelled"] and not out.exists() and not quiet
    assert not rt.call("fs_mkdir", {"path": str(tmp_path / "d")})["ok"]
    out.write_text("x")
    rt = runtime(ok=False)
    assert skills.run(rt, skill(("fs_delete", {"path": str(out)})))["cancelled"] and out.exists()
    assert skills.run(rt, skill(("app_close", {"name": "Калькулятор"})))["cancelled"]
    assert skills.run(rt, skill(("browser", {"action": "click", "url": "https://example.com", "target": "Далее"})))["cancelled"]


def test_params_are_checked_at_run(tmp_path):
    raw = skill(("fs_write", {"path": str(tmp_path) + "/{file}", "content": "x"}), params=["file"])
    rt = runtime()
    for bad in ("../x.txt", "x.bat"):
        assert not skills.run(rt, raw, {"file": bad})["ok"]
    assert not rt.asked


def test_protected_windows_hidden(monkeypatch):
    monkeypatch.setattr(skills, "_windows", lambda rt: iter([({"title": "Отчёт"}, ""), ({"title": "Секрет"}, "закрыто")]))
    rt = runtime()
    res = skills.run(rt, skill(("window_list", {})))
    assert res["steps"][0]["output"] == "Отчёт"
    assert not skills.run(rt, skill(("window_focus", {"title": "Секрет"})))["ok"]


def test_unasked_skill_needs_confirmation(store, quiet):
    saved = keep(store, FOCUS)
    rt = runtime(ok=False)
    rt.skills = skills.Turn(store, "прочитай новости")
    assert rt.call(saved["tool"], {})["cancelled"] and rt.asked[0][0] == "Запуск навыка" and not quiet
    rt = runtime()
    rt.private = True
    rt.skills = skills.Turn(store, "режим фокуса", saved, "exact")
    assert rt.call(saved["tool"], {})["ok"] and quiet == [20] and store.get(saved["id"])["runs"] == 0
    rt.skills = skills.Turn(store, "режим фокуса", saved, "exact")
    store.set_enabled(saved["id"], False)
    assert not rt.call(saved["tool"], {})["ok"] and quiet == [20]


# ---------- сессия ----------

def test_chat_creation_needs_confirmation(store, monkeypatch):
    s = make_session(store, monkeypatch, [STATUS], ok=False)
    s.handle_utterance("Разработай навык, который показывает время", source="text")
    assert s.asked[0][0] == "Новый навык" and "Узнать время" in s.asked[0][1]
    assert store.list() == [] and said(s) == "Навык не сохранён."
    s = make_session(store, monkeypatch, [STATUS])
    s.handle_utterance("Разработай навык, который показывает время", source="voice")
    assert len(store.list()) == 1 and "как там компьютер" in said(s) and not s.hello
    s.handle_utterance("покажи навыки", source="text")
    assert "Состояние компьютера" in said(s)


def test_risky_skill_needs_owner(store, monkeypatch, tmp_path):
    raw = skill(("fs_write", {"path": str(tmp_path / "a.txt"), "content": "x"}))
    s = make_session(store, monkeypatch, [raw, raw])
    s.owner_ok = False
    s.handle_utterance("разработай навык записи файла", source="text")
    assert s.hello and store.list() == []
    s.owner_ok = True
    s.handle_utterance("разработай навык записи файла", source="text")
    assert len(store.list()) == 1


def test_gates_apply_to_skills(store, monkeypatch, quiet):
    keep(store, FOCUS)
    s = make_session(store, monkeypatch, [STATUS], gate={"ok": False, "state": "Заблокировано"})
    s.handle_utterance("режим фокуса", source="voice")
    s.handle_utterance("разработай навык времени", source="voice")
    assert not quiet and not s.sent

    s = make_session(store, monkeypatch, [STATUS])
    s.private_mode = True
    s.handle_utterance("разработай навык времени", source="text")
    assert "приватном" in said(s) and not s.sent
    s.private_mode = False
    s._turn_local.caller = "external"
    s.handle_utterance("разработай навык времени", source="text")
    assert not s.sent and len(store.list()) == 1
    s.handle_utterance("режим фокуса", source="text")
    assert not quiet and not any(t.startswith("skill_") for p in s.sent for t in tools(p))


def test_agent_calls_skill_tool(store, monkeypatch, quiet):
    saved = keep(store, FOCUS)
    other = keep(store, STATUS)
    s = make_session(store, monkeypatch, [call(saved["tool"]), "Звук тише."])
    s.handle_utterance("Режим фокуса", source="text")
    assert tools(s.sent[0]) == [saved["tool"]] and s.sent[0]["tool_choice"] == "required"
    assert {saved["tool"], other["tool"], "fs_read"} <= set(tools(s.sent[1]))
    assert quiet == [20] and said(s) == "Звук тише." and store.get(saved["id"])["runs"] == 1
    assert "навыком" in experience.extract(s.client.dialog())[2]

    # Модель промолчала или упала после выполнения.
    s.replies = ["Сейчас.", RuntimeError("down")]
    s.handle_utterance("режим фокуса", source="text")
    assert quiet == [20, 20] and "громкость 20%" in said(s)

    # Модель выбрала навык сама.
    s.replies = [call(other["tool"]), "Всё в порядке."]
    s.handle_utterance("расскажи, что с машиной", source="text")
    assert other["tool"] in tools(s.sent[-2]) and store.get(other["id"])["runs"] == 1

    store.set_enabled(saved["id"], False)
    s.sent.clear()
    s.handle_utterance("режим фокуса", source="text")
    assert saved["tool"] not in tools(s.sent[0]) and quiet == [20, 20]
    s.handle_utterance("запусти навык рабочий фокус", source="text")
    assert "отключён" in said(s)


def test_skill_overrides_command_and_works_offline(store, monkeypatch, quiet):
    keep(store, {**FOCUS, "phrases": ["который час"]})
    s = make_session(store, monkeypatch)
    s.client.health = lambda: False
    s.handle_utterance("который час", source="text")
    assert quiet == [20] and "выполнен" in said(s)


def test_bridge_ops(store, monkeypatch):
    s = make_session(store, monkeypatch, [STATUS])
    monkeypatch.setattr(bridge, "STATE", SimpleNamespace(session=s))
    monkeypatch.setattr(bridge, "session_locked", lambda: False)
    op = lambda name, **kw: bridge.Handler._skill(None, {"op": name, **kw})  # noqa: E731
    assert not op("propose", task="время", private=True)["ok"]
    got = op("propose", task="покажи время и загрузку")
    assert got["ok"] and got["items"] == [] and got["skill"]["lines"][0]["line"] == "Узнать время"
    sid = op("save", token=got["token"])["items"][0]["id"]
    assert not op("disable", id=sid)["items"][0]["enabled"]
    assert op("enable", id=sid)["items"][0]["enabled"]
    assert op("delete", id=sid)["items"] == []
    assert not op("delete", id=sid)["ok"]
    s.gate.access.locked_session = True
    assert not op("list")["ok"]


# ---------- язык ----------

def test_english(store, monkeypatch, tmp_path):
    i18n.activate("en")
    intent = parse_utterance("Develop a skill that opens Notepad")
    assert intent.action == "develop_skill" and intent.arguments["task"] == "that opens Notepad"
    assert parse_utterance("show my skills").action == "list_skills"
    assert not CYR.search(i18n.tr(skills.listing(store)))
    assert not CYR.search(i18n.prompt(skills.DRAFT_PROMPT))
    for label, _ in skills.TOOLS.values():
        assert not CYR.search(i18n.tr(label)), label
    raw = {"name": "Focus mode", "description": "Lowers the volume.", "phrases": ["start focusing"],
           "steps": [{"tool": "set_volume", "args": {"percent": 20}}, {"tool": "fs_write", "args": {"path": str(tmp_path / "a.txt"), "content": "x"}}]}
    s = make_session(store, monkeypatch, [raw])
    s.handle_utterance("Create a skill for focus mode", source="text")
    assert not CYR.search(s.sent[0]["messages"][0]["content"])
    assert not CYR.search(i18n.confirm_body(s.asked[0][1])) and not CYR.search(said(s))
    saved = store.list()[0]
    assert skills.match(store, "Run the skill “Focus mode”") == (saved, "exact")
    assert skills.match(store, "don't start focusing") == (None, "")
    assert not CYR.search(json.dumps(skills.spec(saved), ensure_ascii=False) + skills.hint(saved, "exact") + skills.hint(saved, "likely"))
    rt = runtime(ok=False)
    res = skills.run(rt, saved)
    assert not CYR.search(skills.report(res) + i18n.confirm_body(rt.asked[0][1]) + i18n.tr(res["next"]))
    with pytest.raises(skills.SkillError) as err:
        skills.validate({**raw, "steps": [{"tool": "run_file"}]})
    assert not CYR.search(str(err.value))
