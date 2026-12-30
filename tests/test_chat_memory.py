import json
import threading
import time

import numpy as np
import pytest

from jarvis_local import chat_context, embeddings
from jarvis_local.chat_memory import ChatMemory, MemoryKeeper, Preempted
from jarvis_local.llm import OpenJarvisClient

from test_chat_context import FakeWindow, make_state

TOPICS = [
    ("Как варить гречку?", "Промойте крупу и варите пятнадцать минут под крышкой. "),
    ("Что такое инфляция?", "Инфляция означает устойчивый рост общего уровня цен. "),
    ("Опиши строение вулкана", "Вулкан состоит из очага, жерла и кратера на вершине. "),
    ("Как работает компас?", "Стрелка компаса указывает на магнитный север. "),
]


def dialog(n=40, first="Кличка моего кота — Барсик."):
    out = [{"role": "user", "content": first}, {"role": "assistant", "content": "Милое имя."}]
    for i in range(n):
        q, a = TOPICS[i % 4]
        out += [{"role": "user", "content": f"{q} {i}"}, {"role": "assistant", "content": a * 8}]
    return out


class FakeEmbedder:
    name = "fake"
    ready = True

    def __init__(self):
        self.calls = 0

    def load(self):
        return True

    def encode(self, texts):
        self.calls += len(texts)
        out = []
        for t in texts:
            t = t.lower()
            pet = any(w in t for w in ("кот", "питом", "мяук"))
            v = np.array([1.0, 0.6 if pet else -0.6, 0.0], np.float32)
            out.append(v / np.linalg.norm(v))
        return np.array(out)


class FakeSummarizer:
    def __init__(self):
        self.calls = []
        self.block = None
        self.aborted = False

    def arm(self):
        self.aborted = False

    def abort(self):
        self.aborted = True

    def __call__(self, previous, batch):
        self.calls.append((previous, batch))
        if self.block is not None:
            self.block.set()
            while not self.aborted:
                time.sleep(0.01)
            raise Preempted
        return f"Факты:\n- сводка номер {len(self.calls)}"


def plan(turns):
    start, _, budget, _, _, _, costs = chat_context.layout(turns, 3000, True)
    return start, budget, costs


@pytest.fixture
def keeper(tmp_path):
    chats = tmp_path / "chats"
    chats.mkdir()
    (chats / "c1.json").write_text("{}")
    k = MemoryKeeper(plan, embedder=FakeEmbedder(), summarizer=FakeSummarizer(), cache_dir=tmp_path / "cache", chats_dir=chats, delay=0)
    k._started = True  # шаги выполняются вручную
    k.sent = []
    k.on_summary = lambda cid, s: k.sent.append((cid, s))
    return k


def finish(k, mem):
    while k.summarize(mem):
        pass


def test_semantic_search_finds_paraphrase(keeper):
    mem = keeper.attach("c1", dialog(), private=False)
    keeper.embed(mem)
    query = "Как зовут моего питомца?"
    assert 0 not in chat_context.rank(mem.turns[:20], query)
    assert mem.search(mem.turns[:20], query)[0][0] == 0
    assert "Барсик" in chat_context.recall(mem.turns[:20], query, 1500, memory=mem)


def test_embeddings_are_cached_on_disk(keeper):
    mem = keeper.attach("c1", dialog(), private=False)
    keeper.embed(mem)
    assert (keeper.cache_dir / "c1.npz").is_file()
    keeper.embedder.calls = 0
    keeper.chats.clear()
    again = keeper.attach("c1", dialog(), private=False)
    keeper.embed(again)
    assert keeper.embedder.calls == 0
    again.search(again.turns[:20], "питомец")
    assert keeper.embedder.calls == 1  # в запросе считается только вопрос
    keeper.update("c1", [])
    assert not (keeper.cache_dir / "c1.npz").exists()


def test_fallback_to_words(keeper, tmp_path):
    keeper.embedder = embeddings.Embedder(tmp_path / "нет")
    assert not keeper.embedder.load()
    mem = keeper.attach("c1", dialog(), private=False)
    early = mem.turns[:20]
    assert mem.search(early, "кличка кота") is None
    assert chat_context.recall(early, "кличка кота", 1500, memory=mem) == chat_context.recall(early, "кличка кота", 1500)


def test_summary_grows_in_steps_and_survives_restart(keeper):
    mem = keeper.attach("c1", dialog(4), private=False)
    finish(keeper, mem)
    assert not keeper.sent  # всё помещается в окно

    history = dialog(40)
    keeper.update("c1", history)
    finish(keeper, mem)
    first = dict(mem.summary)
    assert first["until_turn"] >= plan(mem.turns)[0]

    more = history + dialog(41)[-2:]
    keeper.update("c1", more)
    count = len(keeper.sent)
    finish(keeper, mem)
    assert len(keeper.sent) == count  # не на каждом сообщении

    grown = dialog(60)
    keeper.update("c1", grown)
    finish(keeper, mem)
    assert mem.summary["until_turn"] > first["until_turn"]
    assert keeper.summarizer.calls[count][0] == first["text"]

    saved = json.loads(json.dumps(mem.summary))
    keeper.chats.clear()
    assert keeper.attach("c1", grown, saved, private=False).summary == saved
    keeper.chats.clear()
    assert keeper.attach("c1", dialog(60, "другое начало"), saved, private=False).summary is None


def test_summary_goes_to_single_system_message(keeper):
    history = dialog(120)
    mem = keeper.attach("c1", history, private=False)
    keeper.embed(mem)
    c = OpenJarvisClient()
    c.window = FakeWindow(8192)
    c.load_history(history)
    c.memory = mem
    before, _, data = c._compose("Как зовут питомца?", None)
    assert "Другие темы ранней части" in data and "Сводка" not in before[0]["content"]
    finish(keeper, mem)
    messages, _, data = c._compose("Как зовут питомца?", None)
    assert [m["role"] for m in messages].count("system") == 1
    assert "сводка номер" in messages[0]["content"]
    assert "Барсик" in data and "Барсик" not in messages[0]["content"]
    # Другой вопрос и следующий ход не трогают начало запроса.
    assert c._compose("Что такое инфляция и почему растут цены?", None)[0] == messages
    c.load_history(history + dialog(121)[-2:])
    assert c._compose("Как зовут питомца?", None)[0][: len(messages)] == messages


@pytest.mark.parametrize("flag", [True, None])
def test_private_chat_writes_nothing(keeper, flag):
    mem = keeper.attach("c1", dialog(), private=flag)
    keeper.embed(mem)
    finish(keeper, mem)
    assert mem.vectors and not keeper.cache_dir.exists()
    assert keeper.sent and all(s.get("private") for _, s in keeper.sent)


def test_private_turn_taints_chat(keeper):
    mem = keeper.attach("c1", dialog(), private=False)
    keeper.set_private("c1", True)
    keeper.update("c1", dialog(41))
    keeper.set_private("c1", False)
    keeper.update("c1", dialog(42))
    keeper.embed(mem)
    finish(keeper, mem)
    assert not keeper.cache_dir.exists()
    assert mem.summary.get("private")


def test_user_turn_preempts_summary(keeper):
    keeper._started = False
    keeper.summarizer.block = threading.Event()
    mem = keeper.attach("c1", dialog(), private=False)
    assert keeper.summarizer.block.wait(5)
    keeper.begin_turn()
    deadline = time.time() + 5
    while keeper._running is not None and time.time() < deadline:
        time.sleep(0.01)
    assert keeper._running is None and mem.summary is None
    keeper.summarizer.block = None
    keeper.end_turn()
    while mem.summary is None and time.time() < deadline:
        time.sleep(0.01)
    assert mem.summary is not None


def test_bridge_attaches_memory(keeper):
    state = make_state()
    state.keeper = keeper
    state.select_chat({"chat_id": "c1", "history": dialog(), "private": False})
    mem = state.session.client.memory
    assert isinstance(mem, ChatMemory) and not mem.private
    state.run_turn("c1", lambda: state.session.client._remember("x", "y"))
    assert len(mem.turns) == 42 and keeper._busy == 0


@pytest.mark.skipif(not embeddings.Embedder().present(), reason="модель эмбеддингов не установлена")
def test_real_model_catches_paraphrase(keeper):
    keeper.embedder = embeddings.Embedder()
    assert keeper.embedder.load()
    for fact, query in [
        ("Кличка моего кота — Барсик.", "Как звали кота?"),
        ("Мой пёс откликается на имя Рекс.", "Какая кличка у собаки?"),
        ("Мою супругу зовут Алевтина.", "Как имя моей жены?"),
    ]:
        keeper.chats.clear()
        mem = keeper.attach("c1", dialog(12, fact), private=True)
        keeper.embed(mem)
        assert mem.search(mem.turns, query)[0][0] == 0, query
