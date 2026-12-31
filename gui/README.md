# Elfin HUD: desktop client

**English** | [Русский](README.ru.md) · [Back to README](../README.md)

The desktop client is written in Rust with egui. Data, models, and the Python stack live in the project root. The client finds the root by walking up from its executable. For builds outside `dist`, `JARVIS_ROOT` overrides the path. Check it with `elfin.exe --print-root out.txt` (the file must not exist yet).

## Building

```powershell
cargo build --release --locked
```

Copy `target\release\elfin.exe` to `dist`: the core accepts commands only from the client there. `..\scripts\Build-Client.ps1` builds the client and the installer `elfin-setup.exe` (sources in `src\setup`) for the package. In `Elfin-Setup-<version>.exe`, the installer asks for the language and then unpacks the appended files (`sfx.rs`, `splash.rs`). After changing the texts of these screens, update `src\setup\fallback.json`.

## Running

`dist\elfin.exe` starts the servers and the core itself (`src\launcher.rs`, `src\app\startup.rs`). `--no-start` turns that off.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File ..\scripts\Start.ps1   # servers, core, and client
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Start.ps1    # core and client
.\target\release\elfin.exe --demo
.\target\release\elfin.exe --visual chat
```

Visual scenes: `command`, `chat`, `actions`, `chats`, `collapsed`, `private`, `orb`, `tray`. Demo mode uses sample data and doesn't connect to services.

## Main parts

- **Chats** (`src\chats.rs`, `src\app\chat_panel.rs`). Each chat is a file in `..\runtime\chats` with the feed and the model's context. For long chats the core retrieves earlier turns by meaning and builds a summary stored in the `summary` field.
- **Chat menu and images** (`src\app\chat_menu.rs`, `src\clipboard.rs`, `src\app\gallery.rs`). Text selection in the feed is custom so that it spans several messages. Quotes and image paths go to the core with the request. Sent images are copied to `..\runtime\chat-attachments\<chat>` and removed with the chat.
- **Window size** (`src\window_frame.rs`, `src\app\overview.rs`). Edge resizing, the 960×640 minimum, and the size saved in `ui-prefs.json`.
- **Bug reports** (`src\app\bug_report.rs`) open a `mailto:` draft and never send email.
- **Skills** (`src\app\skills_page.rs`) talk to the core through `/v1/skill`.
- **Models** (`src\app\models.rs`, `src\app\local_models.rs`, `src\gguf.rs`): cloud connections and local GGUF files.
- **No local model** (`src\app\no_model.rs`, `src\model_download.rs`): the explanation in chat and catalog downloads in Service.
- **Updates** (`src\update.rs`, `src\app\updates.rs`, `scripts\Apply-Update.ps1`).
- **Dictation** (`src\app\dictation.rs`) records while the dictation hotkey is held, or until a second press in toggle mode, recognizes speech with the local STT worker, and asks the core to paste the text into the focused window. Protected windows stay closed to this paste.
- **MCP** (`src\app\mcp_page.rs`) lists local command servers and HTTP servers, keeps tokens out of the list, and sends connect and tool calls to the core.
- **Localization** (`src\i18n.rs`) reads packs from `..\locales`.
- **Graphics.** `scripts\make_icon.py` draws the icon, `paint_mark` in `src\draw.rs` draws the mark in the window. The land map comes from Natural Earth 110m (`assets\LICENSE-NaturalEarth.txt`).

Copyright 2026 Ilya Ring. [Apache License 2.0](../LICENSE). Third-party licenses: [THIRD-PARTY-NOTICES.txt](../THIRD-PARTY-NOTICES.txt).
