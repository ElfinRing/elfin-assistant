ELFIN 0.1.1 (Elfin AI): a local voice assistant for Windows
Executive Local Framework for Intelligent Navigation
Autonomous Desktop Intelligence. Local. Private. Intelligent. Autonomous.

Installation
1. Double-click Elfin-Setup-0.1.1.exe.
2. Choose a language and click Next. You can change the language later
   in Settings.
3. Wait while the files unpack and the setup window opens.
4. Choose the installation folder and the shortcuts you want.
5. Choose a model or keep the recommended one, then click Install.
   Install later skips the language model download. You can download one
   later in the Service section or choose your own GGUF file.

Setup downloads Python, llama.cpp, OpenJarvis, and the models on its own and
verifies their checksums. No Git, compilers, or PowerShell configuration needed.
If a download is interrupted, run setup again and it will resume.

Unattended installation (in PowerShell):
  Start-Process .\Elfin-Setup-0.1.1.exe -Wait -ArgumentList '--quiet --target C:\Elfin --lang en'
Log: %TEMP%\elfin-install.log
Add --skip-models to install the language model later.

Requirements: 64-bit Windows 10 (1809 or later) or 11, internet during setup,
from 6 GB of disk space for the lightest model to about 50 GB for the largest.

Starting
Use the ELFIN shortcut or gui\dist\elfin.exe. The window starts the model and
services itself and shows the progress. Clicking the shortcut again opens the
window that is already running. Servers stop when you fully exit; you can turn
this off in Settings. The profile chosen in the Service section is remembered.
You can also add your own GGUF model from disk there.
To talk to the assistant, say "Elfin" followed by a command.
To dictate into the focused window, hold Ctrl+Shift+D by default, speak,
and release the key. Change the hotkey or the hold and toggle modes in
Settings. Dictation does not run assistant commands and does not paste
into password windows, terminals, or other protected windows.

MCP
In Settings > MCP you can add a local command or an HTTP address.
A remote server needs https://. ELFIN asks before the first connection.
Risky tool calls also ask for confirmation. In Offline mode, remote MCP
servers are not started.

Updates
On startup, Elfin checks GitHub for a new version and shows the release notes.
You can download and install the update or keep your current version. Nothing
is downloaded without your consent. Your data, models, and settings are kept.
To check manually, turn off the check, or change the source, open Service.

Components
Elfin Core runs commands, Elfin Agent handles actions and tools, Elfin Voice
handles speech, Elfin Vision analyzes the screen, Elfin Memory keeps facts,
Elfin Skills holds skills, Elfin MCP connects local and remote MCP servers,
Elfin Dictation pastes recognized speech into the focused window, Elfin Guard
protects access, and Elfin HUD is the interface.

Access
The Windows account used for installation becomes the owner.
Messages typed in the window run immediately. To confirm each one, turn on
Settings > "Confirm every message".
Owner voice enrollment is optional. Once enrolled, voice commands run only for
the owner.

Troubleshooting
Logs are in the logs folder. To check components:
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts\Setup.ps1 -Check -Language en
To report a bug, use Service > Report a bug or email ilya_ring@elfsrv.biz.

Uninstalling
Use Windows Settings > Apps > ELFIN > Uninstall, or run elfin-uninstall.exe
in the program folder. Shortcuts are removed with the program. You can keep
or delete downloaded models and your data.

License
Copyright 2026 Ilya Ring
ELFIN is licensed under the Apache License 2.0 (see LICENSE and NOTICE).
Licenses of third-party libraries and fonts are in THIRD-PARTY-NOTICES.txt.
The programs and models that setup downloads keep their own licenses.
The Silero voices and the Piper voice "ryan" are for non-commercial use only.
