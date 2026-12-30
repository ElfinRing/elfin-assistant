import json
from types import SimpleNamespace

import pytest

from jarvis_local import chat_context, llm
from jarvis_local.agent_tools import ToolRuntime, split_args
from jarvis_local.llm import OpenJarvisClient

from test_chat_context import FakeWindow


def runtime(confirm=True):
    return ToolRuntime(None, lambda _t, _b: confirm)


def test_split_args_keeps_windows_path():
    assert split_args(r'"C:\Users\user\Downloads\compare_xlsx.py"') == [r"C:\Users\user\Downloads\compare_xlsx.py"]
    assert split_args(r"C:\tmp\a.py --flag") == [r"C:\tmp\a.py", "--flag"]


def test_fs_read_xlsx(tmp_path):
    openpyxl = pytest.importorskip("openpyxl")
    path = tmp_path / "det.xlsx"
    book = openpyxl.Workbook()
    sheet = book.active
    sheet.title = "RU"
    sheet.append(["Услуга", "Кол"])
    sheet.append(["Голос", 3])
    book.save(path)
    result = runtime().call("fs_read", {"path": str(path)})
    assert result["ok"] and "Голос" in result["text"] and "непустых строк: 2" in result["text"]


def test_run_script_returns_output(tmp_path):
    script = tmp_path / "hello.py"
    script.write_text("print('код 4815')\n", encoding="utf-8")
    result = runtime().call("run_file", {"path": str(script)})
    assert result["ok"] and result["code"] == 0
    assert "4815" in result["stdout"]


def test_quoted_python_script_runs(tmp_path):
    script = tmp_path / "hello.py"
    script.write_text("print('ok-path')\n", encoding="utf-8")
    import sys

    result = runtime().call("run_file", {"path": sys.executable, "args": f'"{script}"'})
    assert result["ok"] and "ok-path" in result["stdout"]


def test_written_script_survives_history():
    raw = json.dumps({"path": r"C:\tmp\compare_xlsx.py", "content": "print(1)\n" * 80}, ensure_ascii=False)
    kept = json.loads(chat_context.compact_args(raw))
    assert kept["content"].count("print(1)") == 80
    result = json.dumps({"ok": True, "path": r"C:\tmp\det.xlsx", "text": "строка\n" * 200}, ensure_ascii=False)
    assert chat_context.compact_json(result).count("строка") == 200


class Reply:
    def __init__(self, message):
        self.message = message

    def raise_for_status(self):
        pass

    def json(self):
        return {"choices": [{"message": self.message}]}


def test_tool_chain_is_not_cut_at_eight(monkeypatch, tmp_path):
    calls = {"n": 0}

    def post(_url, json, timeout):
        calls["n"] += 1
        if calls["n"] <= 10:
            return Reply({"content": "", "tool_calls": [{"id": f"c{calls['n']}", "type": "function", "function": {"name": "fs_list", "arguments": json_mod.dumps({"path": f"C:/tmp/{calls['n']}"})}}]})
        return Reply({"content": "готово"})

    import json as json_mod

    monkeypatch.setattr(llm, "LOGS_DIR", tmp_path)
    monkeypatch.setattr(llm.httpx, "post", post)
    client = OpenJarvisClient()
    client.window = FakeWindow()
    answer = client.ask_with_tools("покажи файлы", None, SimpleNamespace(call=lambda name, args: {"ok": True, "path": args.get("path"), "items": []}))
    assert answer == "готово" and calls["n"] == 11
