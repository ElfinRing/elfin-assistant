"""Решение задач кодом: изолированный JavaScript без доступа к файлам, сети и процессам.

Файл на вход читает и результат записывает сам Элфин по общим правилам доступа.
"""

from __future__ import annotations

import csv
import io
import json
import re
from datetime import date, datetime, time as dtime
from pathlib import Path

TIME_LIMIT = 5
MEMORY_LIMIT = 128 * 1024 * 1024
MAX_INPUT = 20 * 1024 * 1024
MAX_ROWS = 50000
MAX_OUT = 6000
HELP = ("data — массив объектов-строк. sum(data,'Кол'), avg, min, max; sumBy(data,'Группа','Кол') и avgBy, countBy(data,'Кол') "
        "возвращают объект {ключ: число}; groupBy(data,'Кол') — объект {ключ: [строки]}; sortBy(data,'Кол',true).")
SAVE_TYPES = {".txt", ".md", ".csv", ".tsv", ".json", ".xlsx"}

PRELUDE = r"""
var __out = [];
function __fmt(v) { return typeof v === 'string' ? v : (v === undefined ? 'undefined' : JSON.stringify(v)); }
function print() { if (__out.length < 500) __out.push(Array.prototype.map.call(arguments, __fmt).join(' ')); }
var log = print;
var console = { log: print, info: print, warn: print, error: print };
function num(v) {
  if (typeof v === 'number') return v;
  var n = parseFloat(String(v == null ? '' : v).replace(/[\s\u00a0]/g, '').replace(',', '.'));
  return isNaN(n) ? 0 : n;
}
function __get(x, k) { return k == null ? x : (typeof k === 'function' ? k(x) : x[k]); }
function __hid(o, n, v) { Object.defineProperty(o, n, { value: v, enumerable: false, configurable: true, writable: true }); }
// Модель ждёт от группировки то объект, то массив, поэтому результат умеет и то и другое.
function __both(g, groups) {
  function list() { return Object.keys(g).map(function (k) {
    var e = { key: k, name: k, group: k, value: g[k] };
    if (groups) { e.items = e.rows = e.values = e.data = g[k]; e.count = g[k].length; if (groups !== true) e[groups] = k; }
    return e; }); }
  ['map', 'forEach', 'filter', 'sort', 'slice', 'reduce', 'find'].forEach(function (m) {
    if (!(m in g)) __hid(g, m, function () { var l = list(); return l[m].apply(l, arguments); }); });
  __hid(g, Symbol.iterator, function () { return list()[Symbol.iterator](); });
  return g;
}
function sum(a, k) { return a.reduce(function (s, x) { return s + num(__get(x, k)); }, 0); }
function avg(a, k) { return a.length ? sum(a, k) / a.length : 0; }
function min(a, k) { return Math.min.apply(null, a.map(function (x) { return num(__get(x, k)); })); }
function max(a, k) { return Math.max.apply(null, a.map(function (x) { return num(__get(x, k)); })); }
function round(v, d) { var m = Math.pow(10, d === undefined ? 2 : d); return Math.round(v * m) / m; }
function __group(a, k) {
  var g = {};
  a.forEach(function (x) { var key = __get(x, k); (g[key] = g[key] || []).push(x); });
  return g;
}
function groupBy(a, k) { return __both(__group(a, k), typeof k === 'string' ? k : true); }
function __agg(a, k, v, f) {
  if (k == null) return f(a, v);
  if (v === undefined) return f(a, k);
  var g = __group(a, k), r = {}; Object.keys(g).forEach(function (key) { r[key] = round(f(g[key], v), 6); }); return __both(r);
}
function sumBy(a, k, v) { return __agg(a, k, v, sum); }
function avgBy(a, k, v) { return __agg(a, k, v, avg); }
function countBy(a, k) { var g = __group(a, k), r = {}; Object.keys(g).forEach(function (key) { r[key] = g[key].length; }); return __both(r); }
function sortBy(a, k, desc) {
  var down = desc === true || /^(desc|убыв)/i.test(String(desc));
  if (!Array.isArray(a)) { var o = {}; Object.keys(a).sort(function (x, y) { var c = a[x] < a[y] ? -1 : a[x] > a[y] ? 1 : 0; return (k === false || desc === false) ? c : -c; }).forEach(function (key) { o[key] = a[key]; }); return __both(o); }
  return a.slice().sort(function (x, y) {
    var p = __get(x, k), q = __get(y, k);
    var c = p < q ? -1 : p > q ? 1 : 0; return down ? -c : c;
  });
}
function __row(o) {
  var low = {};
  Object.keys(o).forEach(function (k) { low[k.toLowerCase()] = k; });
  return new Proxy(o, { get: function (t, p) {
    if (typeof p !== 'string' || p in t) return t[p];
    var k = low[p.toLowerCase()]; return k === undefined ? undefined : t[k]; } });
}
function __wrap(a) { return Array.isArray(a) ? a.map(function (x) { return x && typeof x === 'object' && !Array.isArray(x) ? __row(x) : x; }) : a; }
function daysBetween(a, b) { return Math.round((new Date(b) - new Date(a)) / 86400000); }
"""


def _cell(v):
    if isinstance(v, (datetime, date, dtime)):
        return v.isoformat()
    return v


def _scalar(s: str):
    t = s.strip()
    if re.fullmatch(r"-?(0|[1-9]\d{0,14})", t):
        return int(t)
    if re.fullmatch(r"-?(0|[1-9]\d{0,14})[.,]\d+", t):
        return float(t.replace(",", "."))
    return s


def _table(rows: list[list]) -> tuple[list[dict], list[list]]:
    rows = [r for r in rows if any(c not in (None, "") for c in r)]
    if not rows:
        return [], []
    head, seen = [], {}
    for i, c in enumerate(rows[0]):
        name = str(c).strip() if c not in (None, "") else f"col{i + 1}"
        seen[name] = seen.get(name, 0) + 1
        head.append(name if seen[name] == 1 else f"{name}_{seen[name]}")
    return [{h: (r[i] if i < len(r) else None) for i, h in enumerate(head)} for r in rows[1:]], rows


def load(path: Path, sheet: str = "") -> dict:
    """Данные файла для кода: data, rows, sheets, text."""
    if path.stat().st_size > MAX_INPUT:
        raise ValueError("файл больше 20 МБ")
    suffix = path.suffix.lower()
    out = {"data": None, "rows": [], "sheets": {}, "text": ""}
    if suffix in {".xlsx", ".xlsm"}:
        import openpyxl

        book = openpyxl.load_workbook(path, read_only=True, data_only=True)
        try:
            tables = {}
            for ws in book.worksheets:
                raw = []
                for r in ws.iter_rows(values_only=True):
                    raw.append([_cell(c) for c in r])
                    if len(raw) >= MAX_ROWS:
                        break
                tables[ws.title] = _table(raw)
        finally:
            book.close()
        if sheet and sheet not in tables:
            match = [n for n in tables if sheet.lower() in n.lower()]
            if not match:
                raise ValueError(f"листа «{sheet}» нет. Есть: {', '.join(tables)}")
            sheet = match[0]
        name = sheet or next((n for n, t in tables.items() if t[1]), next(iter(tables), ""))
        out["sheets"] = {n: t[0] for n, t in tables.items()}
        if name:
            out["data"], out["rows"] = tables[name]
        return out
    if suffix == ".docx":
        from .docs import _read_docx

        out["text"] = out["data"] = _read_docx(path)
        out["rows"] = out["text"].splitlines()
        return out
    blob = path.read_bytes()
    if b"\x00" in blob[:4096]:
        raise ValueError("бинарный файл кодом не обработать")
    try:
        text = blob.decode("utf-8-sig")
    except UnicodeDecodeError:
        text = blob.decode("cp1251", errors="replace")
    out["text"] = text
    out["data"] = text
    if suffix == ".json":
        out["data"] = json.loads(text)
    elif suffix in {".csv", ".tsv"}:
        first = text.split("\n", 1)[0]
        delim = "\t" if suffix == ".tsv" else max(",;\t|", key=first.count)
        raw = [[_scalar(c) for c in r] for r in csv.reader(io.StringIO(text), delimiter=delim)][:MAX_ROWS]
        out["data"], out["rows"] = _table(raw)
    else:
        out["rows"] = text.splitlines()
    return out


def describe(inp: dict) -> dict:
    data = inp.get("data")
    if isinstance(data, list) and data and isinstance(data[0], dict):
        out = {"columns": list(data[0])[:40], "rows": len(data), "sample": data[:3]}
        if len(inp.get("sheets") or {}) > 1:
            out["sheets"] = list(inp["sheets"])[:20]
        return out
    if isinstance(data, dict):
        return {"keys": list(data)[:40]}
    if isinstance(data, list):
        return {"items": len(data), "sample": data[:2]}
    return {"sample": str(data or "")[:300]}


def _clean(code: str) -> str:
    code = (code or "").strip()
    m = re.fullmatch(r"```[\w]*\n?(.*?)```", code, re.S)
    return (m.group(1) if m else code).strip()


def _last_expr(code: str) -> str | None:
    """Модель часто забывает return: пробуем вернуть последнюю строку."""
    lines = code.rstrip().rstrip(";").split("\n")
    last = lines[-1].strip()
    if not last or re.match(r"(const|let|var|for|if|while|function|return|print|log|console)\b|[{}]", last):
        return None
    return "\n".join(lines[:-1]) + f"\nreturn ({last});"


def run(code: str, inp: dict | None = None) -> dict:
    import quickjs

    code = _clean(code)
    if not code:
        raise ValueError("пустой код")
    payload = json.dumps(inp or {"data": None, "rows": [], "sheets": {}, "text": ""}, ensure_ascii=False, default=str)

    def attempt(body: str):
        ctx = quickjs.Context()
        ctx.set_memory_limit(MEMORY_LIMIT)
        ctx.set_time_limit(TIME_LIMIT)
        ctx.set("__in", payload)
        ctx.eval(PRELUDE)
        ctx.eval("var __d = JSON.parse(__in); var data = __d.data, rows = __d.rows, sheets = __d.sheets, text = __d.text;"
                 " var table = rows, columns = []; if (rows.length && Array.isArray(rows[0])) { data = rows = __wrap(data); columns = data.length ? Object.keys(data[0]) : table[0]; Object.keys(sheets).forEach(function (k) { sheets[k] = __wrap(sheets[k]); }); }")
        ctx.eval("var __r = (function () {\n" + body + "\n})();")
        return json.loads(ctx.eval("JSON.stringify({r: __r === undefined ? null : __r, none: __r === undefined, out: __out})"))

    try:
        res = attempt(code)
    except quickjs.JSException as exc:
        msg = str(exc).strip()
        if "interrupted" in msg:
            raise ValueError(f"код не уложился в {TIME_LIMIT} с")
        raise ValueError("ошибка в коде (нужен JavaScript): " + msg.split("\n")[0][:300])
    if res["none"] and not res["out"]:
        try:
            return attempt("return (\n" + code.rstrip().rstrip(";") + "\n);")
        except quickjs.JSException:
            pass
        alt = _last_expr(code)
        if alt:
            try:
                res = attempt(alt)
            except quickjs.JSException:
                pass
    return res


def empty(value) -> bool:
    """Похоже, что код обратился не к тем столбцам."""
    if isinstance(value, dict):
        return all(v in (None, 0, "", [], {}) for v in value.values())
    if isinstance(value, list):
        return not value or all(v in (None, 0, "") or (isinstance(v, dict) and empty(v)) for v in value[:50])
    return value in (None, 0, "")


def preview(text: str, resolve, guard) -> str:
    """Столбцы файла из просьбы, чтобы код сразу обращался к ним по имени."""
    for m in re.finditer(r"[A-Za-z]:[\\/][^\n\"'«»<>|?*]+?\.(?:csv|tsv|xlsx|xlsm|json)\b", text or "", re.I):
        path = resolve(m.group(0))
        try:
            if guard(path) or not path.is_file() or path.stat().st_size > 5 * 1024 * 1024:
                continue
            info = describe(load(path))
        except Exception:
            continue
        return f"Файл {path.name}: " + json.dumps(info, ensure_ascii=False, default=str)[:900] + "\n" + HELP
    return ""


def show(value) -> str:
    if isinstance(value, str):
        return value
    if isinstance(value, float):
        return repr(round(value, 10))
    return json.dumps(value, ensure_ascii=False)


def _grid(value) -> list[list]:
    if isinstance(value, dict):
        if value and all(isinstance(v, dict) for v in value.values()):
            value = [{"ключ": k, **v} for k, v in value.items()]
        else:
            return [["ключ", "значение"], *[[k, v] for k, v in value.items()]]
    if not isinstance(value, list):
        return [[value]]
    if value and all(isinstance(r, dict) for r in value):
        head = list(dict.fromkeys(k for r in value for k in r))
        return [head, *[[r.get(h) for h in head] for r in value]]
    return [r if isinstance(r, list) else [r] for r in value]


def _plain(v):
    if isinstance(v, (dict, list)):
        return json.dumps(v, ensure_ascii=False)
    return v


def save(path: Path, value) -> None:
    suffix = path.suffix.lower()
    path.parent.mkdir(parents=True, exist_ok=True)
    if suffix == ".xlsx":
        import openpyxl

        book = openpyxl.Workbook()
        ws = book.active
        for n, r in enumerate(_grid(value), 1):
            ws.append([_plain(c) for c in r])
            for k, v in enumerate(r, 1):
                if isinstance(v, str) and v.startswith("="):
                    ws.cell(n, k).data_type = "s"  # данные из файла не должны превращаться в формулы
        for col in ws.columns:
            ws.column_dimensions[col[0].column_letter].width = min(60, max(10, *(len(str(c.value or "")) + 2 for c in col[:200])))
        book.save(path)
    elif suffix in {".csv", ".tsv"} and not isinstance(value, str):
        buf = io.StringIO()
        w = csv.writer(buf, delimiter="\t" if suffix == ".tsv" else ";", lineterminator="\n")
        for r in _grid(value):
            w.writerow(["" if c is None else ("'" + c if isinstance(c, str) and c[:1] in "=+@" and c else _plain(c)) for c in r])
        path.write_text(buf.getvalue(), encoding="utf-8-sig")
    elif suffix == ".json" and not isinstance(value, str):
        path.write_text(json.dumps(value, ensure_ascii=False, indent=2), encoding="utf-8")
    else:
        path.write_text(show(value), encoding="utf-8")
