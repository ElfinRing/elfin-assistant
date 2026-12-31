# Contributing to ELFIN

**English** | [Русский](CONTRIBUTING.ru.md) · [Back to README](README.md) · [Desktop client](gui/README.md)

Thanks for helping with ELFIN. Issues and pull requests are welcome in English and Russian.

## Reporting issues

Open an issue on [GitHub](https://github.com/ElfinRing/elfin-assistant/issues) with your ELFIN and Windows versions, your hardware, the model, steps to reproduce, and what you expected. Check logs before attaching them: they may contain file paths and parts of conversations. Never attach the `secure` folder or API keys. You can also use **Service > Report a bug** or email [ilya_ring@elfsrv.biz](mailto:ilya_ring@elfsrv.biz). Please report security problems privately to the developer.

## Project layout

| Path | Contents |
| --- | --- |
| `src\jarvis_local` | Elfin Core in Python: commands, sessions, tools, memory, skills, access control |
| `gui\src` | Desktop client (Elfin HUD) in Rust with egui. `gui\src\setup` is the installer |
| `gui\scripts` | Speech workers and service scripts used by the client |
| `scripts` | Setup, startup, diagnostics, and build scripts |
| `scripts\package` | Package builder, installer scripts, and license sources |
| `locales` | Language packs |
| `config` | Default settings |
| `manifest.json` | Pinned versions, URLs, and SHA-256 checksums of downloaded components |
| `tests` | Python tests |

| Component | Where |
| --- | --- |
| Elfin Core | `session.py`, `bridge.py`, `commands.py` |
| Elfin Agent | `agent_tools.py`, `ui_control.py`, `web_browse.py`, `web_policy.py`, the OpenJarvis server |
| Elfin Voice | `gui\scripts\*_worker.py`, `gui\src\audio.rs`, `wake.py` |
| Elfin Vision | `vision.py` |
| Elfin Memory | `memory.py`, `chat_memory.py`, `experience.py` |
| Elfin Skills | `skills.py`, `gui\src\app\skills_page.rs` |
| Elfin MCP | `mcp.py`, `gui\src\app\mcp_page.rs` |
| Elfin Dictation | `dictation.py`, `gui\src\app\dictation.rs` |
| Elfin Guard | `access.py`, `gate.py`, `peer.py`, `safety.py` |

Internal names such as `jarvis_local`, `JARVIS_*`, and the model alias `jarvis35` come from the project's former name. Many comments in the code are in Russian.

## Building from a clean clone

You need 64-bit Windows, Git, [Rust](https://rustup.rs) with the `x86_64-pc-windows-msvc` toolchain, and Visual Studio Build Tools with the "Desktop development with C++" workload. Python is installed by the setup script. Choose a short path, for example `C:\src`.

```powershell
git clone https://github.com/ElfinRing/elfin-assistant.git
cd elfin-assistant

# 1. Install components and models. -Check only shows the plan.
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Setup.ps1 -Check -Language en
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Setup.ps1 -Language en

# 2. Build the client and put it where the core trusts it.
cargo build --release --locked --manifest-path gui\Cargo.toml
New-Item -ItemType Directory -Force gui\dist | Out-Null
Copy-Item gui\target\release\elfin.exe gui\dist\elfin.exe

# 3. Run.
.\gui\dist\elfin.exe
```

`Setup.ps1` installs uv, llama.cpp, Python 3.11, the `.venv-voice` and `.venv-spk` environments from lock files, OpenJarvis from a pinned commit, and the models. Rerunning it is safe. Useful options: `-Model main` or a catalog id such as `qwen3.5-4b`, `-SkipModels` to skip the language model, `-VerifyHashes` with `-Check`, `-AcceptSilero <sha256>`.

If you only need to run tests and build the package, `Setup.ps1 -SkipModels` is enough.

## Running services

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Start.ps1 [-Profile voice|code|vision|fit] [-NoGui] [-DryRun]
powershell -NoProfile -ExecutionPolicy Bypass -File .\gui\scripts\Start-Bridge.ps1 -Restart
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Doctor.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Stop.ps1
```

| Service | Address |
| --- | --- |
| llama-server | `127.0.0.1:8080` |
| OpenJarvis | `127.0.0.1:8000` |
| Elfin Core bridge | `127.0.0.1:8765` |

- `Start.ps1 -NoGui` starts only llama-server and OpenJarvis. `gui\scripts\Start.ps1` starts the core and the window.
- `Start.ps1` finds a discrete GPU and decides how many layers fit in video memory. `-DryRun` shows the choice. `JARVIS_DEVICE` forces a device (`Vulkan1`, part of the name, or `cpu`).
- Context sizes per profile are in `config\profiles.json`. The fixed layer placement there applies only to the hardware listed in `tuned_hardware` in `manifest.json`.
- Text goes through OpenJarvis. Images go directly to llama.cpp.
- For a second, isolated installation, set other ports in `config\ports.json` (`llama`, `openjarvis`, `bridge`).
- `JARVIS_ROOT` overrides the project root for scripts. A client in `gui\dist` always uses its own installation.
- Autostart: `scripts\Enable-Autostart.ps1` and `scripts\Disable-Autostart.ps1`.

## Tests

```powershell
.\.venv-voice\Scripts\python.exe -m pytest
cargo test --manifest-path gui\Cargo.toml
```

Tests use temporary stores. `tests\conftest.py` and `tests\sandbox.py` hold test-only helpers; the package never ships them.

## Making changes

- Keep each pull request focused and add tests for changed behavior.
- Add every user-visible string to both `locales\ru.json` and `locales\en.json`. Russian is the source language and its text is the key. A new language is a new pack in `locales`, optionally with a `fallback`. Russian and English web requests are recognized in `web_policy.py`; other languages list their phrases in `commands.web_search`, `web_site`, `web_download`, and `web_fresh`.
- Add new core modules to `CORE` in `scripts\package\build_package.py`.
- Save PowerShell scripts as UTF-8 with BOM and keep them compatible with Windows PowerShell 5.1.
- Update documentation in both languages.
- After changing `gui\Cargo.lock` or a Python lock file, run `.\.venv-voice\Scripts\python.exe scripts\package\gen_notices.py` on a fully set up checkout. The package won't build with an outdated `THIRD-PARTY-NOTICES.txt`.

### Security rules

- Don't add switches, environment variables, or settings that disable owner checks or confirmations. The package builder rejects known debug switches.
- The core trusts only the `gui\dist\elfin.exe` process in the same session under the owner's account (`peer.py`). Browser requests are rejected.
- Keep confirmations for risky actions and keep protected windows protected.
- Never commit secrets, personal paths, or user data.

## Configuration

- `config\settings.toml`: limits for window automation (`max_gui_steps`, `max_gui_seconds`, `max_gui_stalls`) and the default for `confirm_text`.
- `config\local.json` (optional, not committed): `blocked_dirs`, `blocked_dirs_reason`, `blocked_windows`, `memory_projects`, and `private_terms` that the package scan must reject.
- `config\updates.json`: `repo`, `check_on_start`, `skipped`.
- `config\mcp-servers.json` (optional, not committed): MCP server definitions without tokens. Tokens live in `secure\mcp` and are encrypted with DPAPI.
- Dictation on/off, hotkey, and hold or toggle mode are stored in `ui-prefs.json` next to the client.
- Runtime data lives in `runtime`, `memory`, `skills`, `secure`, and `logs`.

## Building the package

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Build-Package.ps1 -Rebuild
```

`scripts\Build-Client.ps1` builds `elfin.exe` and `elfin-setup.exe` without local paths and with a static C runtime. `scripts\package\build_package.py` packs only allow-listed files and scans them for personal data, secrets, and debug switches. The public bug report address (`BUG_ADDRESS`) is the only email address exempt from that scan. The result is a single self-extracting installer `dist-package\Elfin-Setup-<version>.exe` and a `.sha256` file. It is `elfin-setup.exe` with the package files appended: LZMS-compressed blocks (Windows `cabinet.dll`), a JSON index, and a 64-byte trailer with the SHA-256 of that data. On start, `gui\src\setup\sfx.rs` verifies the data and unpacks only the language packs and licenses. `splash.rs` asks for the language first, then shows the progress while the rest is unpacked to a temporary folder. The installer then opens in the same window in the chosen language, and the temporary folder is removed on exit. If the data is damaged, the error screen uses the translations built in from `gui\src\setup\fallback.json`, so the language can still be switched.

The installer window gets the download plan from `Setup.ps1 -Plan` and progress events from the file named in `JARVIS_SETUP_EVENTS`.

**Install later** on the model screen and `--skip-models` both pass `-SkipModels` to `Setup.ps1`. If no model exists, it writes `{"later": true}` to `config\selected-model.json`, and later runs of setup keep that choice until a model is given explicitly. `Launch.ps1` calls `Start.ps1 -AllowNoModel`, which writes `"mode": "none"` to `runtime\launch-plan.json` and lets the core start alone. The client and the core then skip probing the model servers. The Service page gets the catalog with `Setup.ps1 -ModelCatalog <file>` and downloads a model with `Setup.ps1 -ModelOnly -Model <id>`.

Unattended options: `--quiet` (or `/S`), `--target` (or `/D=`), `--lang`, `--model`, `--skip-models`, `--no-desktop-shortcut`, `--no-start-menu-shortcut`, `--autostart`, `--shortcut-folder`, and `--log`. The default log is `%TEMP%\elfin-install.log`. Exit code 0 means success. The installer is a GUI program, so use `Start-Process -Wait` to wait for it.

```powershell
# Check without a window or installation
Start-Process .\Elfin-Setup-<version>.exe -Wait -ArgumentList '--check report.json [--target C:\Elfin] [--lang en] [--verify]'
# Unattended installation
Start-Process .\Elfin-Setup-<version>.exe -Wait -PassThru -ArgumentList '--quiet --target C:\Elfin --lang en --no-desktop-shortcut --log install.log'
# Only unpack the files to an empty folder
Start-Process .\Elfin-Setup-<version>.exe -Wait -ArgumentList '--extract C:\ElfinFiles'
# Unattended installation and removal from the program folder
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Install.ps1 -Quiet -Language en -DesktopShortcut no
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Uninstall.ps1 [-RemoveModels] [-RemoveData] [-DryRun]
```

## Releasing

1. Raise the version in `gui\Cargo.toml`, `src\jarvis_local\__init__.py`, `pyproject.toml`, `scripts\language.ps1`, `scripts\package\README.txt`, `scripts\package\README.en.txt`, `README.md`, and `README.ru.md`.
2. Run `cargo update -p elfin --manifest-path gui\Cargo.toml` and regenerate `THIRD-PARTY-NOTICES.txt`.
3. Run the tests and build the package.
4. Create a GitHub release tagged `v<version>` and attach both `Elfin-Setup-<version>.exe` and `Elfin-Setup-<version>.exe.sha256`. Drafts and pre-releases are ignored by the updater.
5. Split bilingual release notes with the lines `<!-- ru -->` and `<!-- en -->`.

### How updates work

`gui\src\update.rs` reads the latest release of `ElfinRing/elfin-assistant` or the repository set in `config\updates.json`. After the user confirms, it downloads `Elfin-Setup-<version>.exe`, checks SHA-256 against the GitHub digest and the `.sha256` file, and unpacks the files inside it to `downloads\update` without running the downloaded EXE. After the user agrees to restart, `gui\scripts\Apply-Update.ps1`, embedded in the client, replaces the files listed in `SHA256SUMS.txt` and rolls back on failure. User data folders are off limits, and changed files in `config` are kept, so new settings need defaults in code. If dependencies changed, `scripts\Update-Components.ps1` installs them on the next start. A source checkout shows updates but doesn't install them.

## License

By contributing, you agree that your contributions are licensed under the [Apache License 2.0](LICENSE).
