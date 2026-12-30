"""Только для тестов: уводит ярлыки и запись реестра копий скриптов в отдельное место.

В поставляемых скриптах такого переключателя нет, правки вносятся во временные копии.
"""

import os
from pathlib import Path

KEY = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ELFIN-Sandbox"

_PATCHES = {
    "scripts/registration.ps1": [(
        "    $menu = Join-Path $env:APPDATA 'Microsoft\\Windows\\Start Menu\\Programs'\n",
        "    $box = $env:ELFIN_TEST_BOX\n"
        "    return [pscustomobject]@{ Desktop = Join-Path $box 'Desktop'; StartMenu = Join-Path $box 'StartMenu'; "
        "Startup = Join-Path $box 'Startup'; Registry = \"$uninstall\\ELFIN-Sandbox\" }\n",
    )],
    "scripts/Enable-Autostart.ps1": [(
        "$startup = Join-Path $env:APPDATA 'Microsoft\\Windows\\Start Menu\\Programs\\Startup'\n",
        "$startup = Join-Path $env:ELFIN_TEST_BOX 'Startup'; New-Item -ItemType Directory -Force -Path $startup | Out-Null\n",
    )],
    "gui/scripts/Install-Shortcut.ps1": [
        ('$desktop = [Environment]::GetFolderPath("Desktop")\n', "$desktop = Join-Path $env:ELFIN_TEST_BOX 'Desktop'\n"),
        ('$startMenu = Join-Path $env:APPDATA "Microsoft\\Windows\\Start Menu\\Programs"\n',
         "$startMenu = Join-Path $env:ELFIN_TEST_BOX 'StartMenu'\n"),
    ],
}


def isolate(name: str, data: bytes) -> bytes:
    if name not in _PATCHES:
        return data
    text = data.decode("utf-8-sig").replace("\r\n", "\n")
    for old, new in _PATCHES[name]:
        assert text.count(old) == 1, f"{name}: {old}"
        text = text.replace(old, new)
    return b"\xef\xbb\xbf" + text.replace("\n", "\r\n").encode()


def env(box: Path, **extra) -> dict:
    return {**os.environ, "ELFIN_TEST_BOX": str(box), **extra}
