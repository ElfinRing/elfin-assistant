from __future__ import annotations

import subprocess
import sys


def hidden_kwargs() -> dict:
    """Не создавать окно консоли у служебных процессов Windows."""
    if sys.platform != "win32":
        return {}
    startupinfo = subprocess.STARTUPINFO()
    startupinfo.dwFlags |= subprocess.STARTF_USESHOWWINDOW
    startupinfo.wShowWindow = 0
    flags = getattr(subprocess, "CREATE_NO_WINDOW", 0x08000000)
    return {"startupinfo": startupinfo, "creationflags": flags}
