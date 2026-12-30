"""Определяет, пришёл ли запрос к мосту из окна Элфина под учётной записью владельца.

Процесс на другом конце TCP-соединения сообщает сама Windows. Поля и заголовки запроса
на это решение не влияют.
"""

from __future__ import annotations

import ctypes
import os
import socket
import struct
from ctypes import wintypes
from pathlib import Path

from .access import process_sid
from .paths import ROOT

# Единственное доверенное место клиента: только его окно защищено от управления агентом.
CLIENT_EXE = ROOT / "gui" / "dist" / "elfin.exe"

_AF_INET = 2
_TCP_TABLE_OWNER_PID_ALL = 5
_ERROR_INSUFFICIENT_BUFFER = 122
_PROCESS_QUERY_LIMITED_INFORMATION = 0x1000


class _Row(ctypes.Structure):
    _fields_ = [(name, wintypes.DWORD) for name in ("state", "laddr", "lport", "raddr", "rport", "pid")]


def _port(raw: int) -> int:
    return socket.ntohs(raw & 0xFFFF)


def _addr(raw: int) -> str:
    return socket.inet_ntoa(struct.pack("<I", raw))


def connection_pid(client: tuple[str, int], server: tuple[str, int]) -> int:
    """PID процесса, которому принадлежит клиентский конец соединения."""
    iphlpapi = ctypes.WinDLL("iphlpapi")
    size = wintypes.DWORD(0)
    for _ in range(5):
        buf = ctypes.create_string_buffer(max(size.value, 4))
        size = wintypes.DWORD(len(buf))
        code = iphlpapi.GetExtendedTcpTable(buf, ctypes.byref(size), False, _AF_INET, _TCP_TABLE_OWNER_PID_ALL, 0)
        if code == _ERROR_INSUFFICIENT_BUFFER:
            size = wintypes.DWORD(size.value + 4096)
            continue
        if code != 0:
            return 0
        count = ctypes.cast(buf, ctypes.POINTER(wintypes.DWORD))[0]
        rows = (_Row * count).from_buffer(buf, 4)
        for row in rows:
            if (_port(row.lport) == client[1] and _port(row.rport) == server[1]
                    and _addr(row.laddr) == client[0] and _addr(row.raddr) == server[0]):
                return int(row.pid)
        return 0
    return 0


def _kernel32():
    k = ctypes.WinDLL("kernel32", use_last_error=True)
    k.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    k.OpenProcess.restype = wintypes.HANDLE
    k.CloseHandle.argtypes = [wintypes.HANDLE]
    k.QueryFullProcessImageNameW.argtypes = [wintypes.HANDLE, wintypes.DWORD, wintypes.LPWSTR, ctypes.POINTER(wintypes.DWORD)]
    k.QueryFullProcessImageNameW.restype = wintypes.BOOL
    k.ProcessIdToSessionId.argtypes = [wintypes.DWORD, ctypes.POINTER(wintypes.DWORD)]
    return k


def _session(k, pid: int) -> int:
    out = wintypes.DWORD(0)
    return out.value if k.ProcessIdToSessionId(pid, ctypes.byref(out)) else -1


def _same_file(a: str, b: Path) -> bool:
    try:
        return os.path.samefile(a, b)
    except OSError:
        return False


def is_owner_client(client: tuple[str, int], server: tuple[str, int], owner_sid: str) -> bool:
    if not owner_sid:
        return False
    try:
        pid = connection_pid(client, server)
        if not pid or pid == os.getpid():
            return False
        k = _kernel32()
        mine = _session(k, os.getpid())
        if mine < 0 or _session(k, pid) != mine:
            return False
        handle = k.OpenProcess(_PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
        if not handle:
            return False
        try:
            size = wintypes.DWORD(32768)
            name = ctypes.create_unicode_buffer(size.value)
            if not k.QueryFullProcessImageNameW(handle, 0, name, ctypes.byref(size)):
                return False
            if not _same_file(name.value, CLIENT_EXE):
                return False
            if process_sid(handle) != owner_sid:
                return False
            # Пока дескриптор открыт, PID не переиспользуется: сверяем, что соединение всё ещё его.
            return connection_pid(client, server) == pid
        finally:
            k.CloseHandle(handle)
    except Exception:
        return False
