import json
import re
import threading
from types import SimpleNamespace

import pytest

from jarvis_local import agent_tools, chat_context, i18n, llm, llm_stream, skills, web_browse, web_policy
from jarvis_local import session as session_mod
from jarvis_local.commands import Intent
from jarvis_local.webmod import WebModule

CYR = re.compile(r"[А-Яа-яЁё]")
CALLS = {
    "web_search": {"query": "погода"},
    "web_fetch": {"url": "https://example.com/"},
    "browser": {"action": "open", "url": "https://example.com/"},
    "download_file": {"url": "https://example.com/a.txt"},
}


@pytest.fixture(autouse=True)
def net(monkeypatch, tmp_path):
    """Подменяет все выходы в сеть и запоминает обращения."""
    i18n.activate("ru")
    hits = []
    monkeypatch.setattr(llm, "LOGS_DIR", tmp_path)
    monkeypatch.setattr(agent_tools, "is_public_http_url", lambda url: hits.append(url) or False)

    class Browser:
        def __init__(self, *a, **k):
            pass

        def act(self, action, url, target, text):
            hits.append(url)
            return {"ok": True, "url": url}

        def close(self):
            pass

    monkeypatch.setattr(web_browse, "Browser", Browser)
    yield hits
    i18n.activate("ru")


def web(mode, hits):
    w = WebModule()
    w.set_mode(mode)
    real = w.search

    def search(query, explicit=True):
        if not w.allowed(explicit):
            return real(query, explicit)
        hits.append(query)
        return {"ok": True, "query": query, "summary": "ясно", "sources": [{"title": "T", "url": "https://example.com/", "fragment": "ясно"}]}

    w.search = search
    return w


def runtime(mode, hits, text, history=()):
    rt = agent_tools.ToolRuntime(web(mode, hits), lambda *_: True)
    rt.ui_begin(text, list(history))
    return rt


def reached(rt, hits, tool):
    hits.clear()
    rt.call(tool, CALLS[tool])
    return bool(hits)


def turn(text, answer="Готово.", tool=None, result=None, interrupted=False):
    out = [{"role": "user", "content": text}]
    if tool:
        out += [{"role": "assistant", "content": "", "tool_calls": [{"id": "c", "type": "function", "function": {"name": tool, "arguments": "{}"}}]},
                {"role": "tool", "tool_call_id": "c", "name": tool, "content": json.dumps(result or {"ok": True})}]
    return [*out, {"role": "assistant", "content": answer, **({"interrupted": True} if interrupted else {})}]


@pytest.mark.parametrize("text", [
    "Найди в интернете последний релиз llama.cpp", "Элфин, загугли рецепт борща", "посмотри в сети курс доллара",
    "Зайди на Википедию и найди статью про Рим", "открой example.com", "что на https://example.com/news?",
    "https://example.com/a", "найди последний релиз llama.cpp", "можешь поискать отзывы о наушниках?",
    "Search the web for the latest llama.cpp release", "google the capital of Peru", "look up this error",
    "Go to Wikipedia and find the article about Rome", "check the exchange rate online", "find a recipe for borscht",
    "Can you search for reviews of these headphones?",
])
def test_direct_request(text, net):
    rt = runtime("on_request", net, text)
    for tool in ("web_search", "web_fetch", "browser"):
        assert reached(rt, net, tool), tool
    assert not reached(rt, net, "download_file")


@pytest.mark.parametrize("text", [
    "Какая сегодня погода в Риме?", "Кто такой Алан Тьюринг?", "Расскажи анекдот", "Найди файл отчёт",
    "найди отчёт на компьютере", "как работает интернет?", "как скачать видео?", "как создать сайт?",
    "What's the weather in Rome today?", "Who was Alan Turing?", "find the file report", "how does the internet work?",
    "how do I download a video?", "I find this hard", "how to build a website",
])
def test_no_request(text, net):
    rt = runtime("on_request", net, text)
    for tool in CALLS:
        assert not reached(rt, net, tool), tool
    assert rt.call("web_search", CALLS["web_search"])["detail"] == web_policy.NO_REQUEST


@pytest.mark.parametrize("mode", ["on_request", "auto"])
@pytest.mark.parametrize("text", ["Скачай 7-Zip", "можешь скачать этот архив?", "найди и скачай драйвер",
                                  "Download 7-Zip", "could you download the manual?", "save https://example.com/a.txt"])
def test_download_on_request(mode, text, net):
    rt = runtime(mode, net, text)
    assert reached(rt, net, "download_file") and reached(rt, net, "web_search")


def test_auto_and_offline(net):
    rt = runtime("auto", net, "Какая погода в Риме?")
    assert reached(rt, net, "web_search") and reached(rt, net, "web_fetch") and reached(rt, net, "browser")
    assert not reached(rt, net, "download_file")
    assert not reached(runtime("auto", net, "Ответь без интернета: какая погода?"), net, "web_search")
    rt = runtime("offline", net, "Найди в интернете и скачай 7-Zip")
    for tool in CALLS:
        assert not reached(rt, net, tool)
        assert rt.call(tool, CALLS[tool])["detail"] == "сеть выключена"


def test_follow_ups():
    done = turn("найди в интернете кошек", tool="web_search")
    assert web_policy.Access("а теперь подробнее", done).web
    assert web_policy.Access("open the second result", done).web
    assert not web_policy.Access("расскажи анекдот", done).web
    assert web_policy.Access("сохрани его", done).download
    denied = turn("погода?", tool="web_search", result={"ok": False, "detail": web_policy.NO_REQUEST})
    assert not web_policy.Access("подробнее", denied).web
    offer = turn("погода в Риме?", "Для этого нужны свежие данные. Поискать в интернете?")
    assert web_policy.Access("да", offer).web and not web_policy.Access("нет", offer).web
    assert web_policy.needs_fresh("Какая сейчас последняя стабильная версия Python?")
    assert web_policy.Access("да, найди", turn("версия Python?", "Скажите — найти актуальную версию?")).web
    assert web_policy.Access("sure", turn("weather?", "Should I search the web?")).web
    cut = turn("скачай 7-Zip", interrupted=True)
    assert web_policy.Access("только 64-битную версию", cut).download
    assert web_policy.Access("про собак", turn("найди в интернете кошек"), followup=True).web


def test_launch_with_link(net, monkeypatch):
    rt = runtime("on_request", net, "расскажи анекдот")
    monkeypatch.setattr(rt, "_load_apps", lambda: pytest.fail("запуск не должен начаться"))
    assert rt.app_launch("chrome", "https://example.com/")["detail"] == web_policy.NO_REQUEST


def test_skills_and_saved_ways(net):
    store = skills.SkillStore()
    raw = {"name": "Утренняя сводка", "description": "Собирает новости.", "phrases": ["утренняя сводка"],
           "steps": [{"tool": "web_search", "args": {"query": "новости"}}]}
    saved = store.accept(store.propose(skills.validate(raw)))
    rt = runtime("on_request", net, "утренняя сводка")
    rt.skills = skills.Turn(store, "утренняя сводка", *skills.match(store, "утренняя сводка"))
    assert rt.call(saved["tool"], {})["ok"] and net
    assert not reached(rt, net, "web_search")
    rt = runtime("on_request", net, "расскажи анекдот")
    rt.skills = skills.Turn(store, "расскажи анекдот")
    assert not rt.call(saved["tool"], {})["ok"] and not net
    rt.access.grant(["web_search"])
    assert reached(rt, net, "web_search") and not reached(rt, net, "download_file")


def converse(monkeypatch, rt, text):
    sent = []

    def stream(payload, event, on_text=None, timeout=180):
        sent.append(json.loads(json.dumps(payload)))
        if len(sent) == 1:
            return {"content": "", "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "web_search", "arguments": '{"query": "q"}'}}]}
        return {"content": "Ответ."}

    monkeypatch.setattr(llm_stream, "stream_chat", stream)
    client = llm.OpenJarvisClient()
    client.window = chat_context.FixedWindow(12000)
    assert client.ask_with_tools(text, None, rt, cancel_event=threading.Event())
    return sent


def test_model_loop(monkeypatch, net):
    q = "Какая сегодня погода в Риме?"
    sent = converse(monkeypatch, runtime("on_request", net, q), q)
    assert web_policy.HOLD_NOTE in sent[0]["messages"][-1]["content"] and not net
    sent = converse(monkeypatch, runtime("auto", net, q), q)
    assert web_policy.AUTO_NOTE in sent[0]["messages"][-1]["content"] and net == ["q"]
    assert sent[0]["tool_choice"] == "auto"
    q = "загугли кошек"
    sent = converse(monkeypatch, runtime("on_request", net, q), q)
    assert web_policy.ASK_NOTE in sent[0]["messages"][-1]["content"] and sent[0]["tool_choice"] == "required"
    q = "сколько будет 2+2"
    sent = converse(monkeypatch, runtime("auto", net, q), q)
    assert "Служебная пометка" not in sent[0]["messages"][-1]["content"]


def test_github_command_offline(monkeypatch):
    monkeypatch.setattr(session_mod, "github_search", lambda q: pytest.fail("сеть выключена"))
    s = session_mod.JarvisSession.__new__(session_mod.JarvisSession)
    said = []
    s.emit, s.confirm, s.speak_enabled, s.reply_cancel = (lambda e, p: None), (lambda *_: True), False, threading.Event()
    s.reply = said.append
    s.web = SimpleNamespace(mode="offline")
    s.execute(Intent(kind="command", action="github_search", arguments={"query": "ripgrep"}))
    assert said and "сеть" in said[0]


def test_strings_translated():
    i18n.activate("en")
    for s in (web_policy.NO_REQUEST, web_policy.NO_DOWNLOAD, web_policy.REFUSED, web_policy.ASK_NOTE,
              web_policy.AUTO_NOTE, web_policy.HOLD_NOTE):
        assert not CYR.search(i18n.prompt(s)), s
    assert web_policy.needs_fresh("What's the weather in Rome?") and not web_policy.needs_fresh("how much is 2+2")
