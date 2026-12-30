"""Загрузка моделей библиотеками, которые не открывают пути с нелатинскими символами."""

from __future__ import annotations

import os
import threading
from pathlib import Path
from typing import Callable, TypeVar

T = TypeVar("T")
_CWD_LOCK = threading.Lock()


def _ascii(text: str) -> bool:
    return text.isascii()


def load_native(path: str | os.PathLike, loader: Callable[[str], T]) -> T:
    """Вызывает loader с путём, который понимает библиотека на C.

    Для нелатинского пути модель открывается по относительному имени из соседнего каталога.
    """
    full = os.path.abspath(os.fspath(path))
    if os.name != "nt" or _ascii(full):
        return loader(os.fspath(path))
    target = Path(full)
    if _ascii(target.name):
        base, rel = target.parent, target.name
    elif target.is_dir():
        base, rel = target, "."
    else:
        return loader(full)
    with _CWD_LOCK:
        before = os.getcwd()
        os.chdir(base)
        try:
            return loader(rel)
        finally:
            os.chdir(before)
