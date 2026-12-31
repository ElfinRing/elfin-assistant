# Участие в разработке ELFIN

[English](CONTRIBUTING.md) | **Русский** · [Назад к README](README.ru.md) · [Настольный клиент](gui/README.ru.md)

Спасибо, что помогаете ELFIN. Сообщения об ошибках и запросы на слияние принимаются на русском и английском.

## Сообщения об ошибках

Создайте обращение на [GitHub](https://github.com/ElfinRing/elfin-assistant/issues) и укажите версии ELFIN и Windows, оборудование, модель, шаги воспроизведения и ожидаемый результат. Просмотрите журналы перед отправкой: в них могут быть пути к файлам и фрагменты разговоров. Никогда не прикладывайте папку `secure` и ключи API. Можно также нажать **«Сервис» → «Сообщить об ошибке»** или написать на [ilya_ring@elfsrv.biz](mailto:ilya_ring@elfsrv.biz). О проблемах безопасности сообщайте разработчику лично.

## Устройство проекта

| Путь | Содержимое |
| --- | --- |
| `src\jarvis_local` | Elfin Core на Python: команды, сессии, инструменты, память, навыки, контроль доступа |
| `gui\src` | Настольный клиент (Elfin HUD) на Rust и egui. В `gui\src\setup` лежит установщик |
| `gui\scripts` | Речевые процессы и служебные скрипты клиента |
| `scripts` | Скрипты установки, запуска, диагностики и сборки |
| `scripts\package` | Сборщик пакета, скрипты установщика и исходные тексты лицензий |
| `locales` | Языковые пакеты |
| `config` | Настройки по умолчанию |
| `manifest.json` | Закреплённые версии, адреса и суммы SHA-256 скачиваемых компонентов |
| `tests` | Тесты на Python |

| Компонент | Где находится |
| --- | --- |
| Elfin Core | `session.py`, `bridge.py`, `commands.py` |
| Elfin Agent | `agent_tools.py`, `ui_control.py`, `web_browse.py`, `web_policy.py`, сервер OpenJarvis |
| Elfin Voice | `gui\scripts\*_worker.py`, `gui\src\audio.rs`, `wake.py` |
| Elfin Vision | `vision.py` |
| Elfin Memory | `memory.py`, `chat_memory.py`, `experience.py` |
| Elfin Skills | `skills.py`, `gui\src\app\skills_page.rs` |
| Elfin MCP | `mcp.py`, `gui\src\app\mcp_page.rs` |
| Elfin Dictation | `dictation.py`, `gui\src\app\dictation.rs` |
| Elfin Guard | `access.py`, `gate.py`, `peer.py`, `safety.py` |

Внутренние имена вроде `jarvis_local`, `JARVIS_*` и псевдонима модели `jarvis35` остались от прежнего названия проекта. Многие комментарии в коде написаны по-русски.

## Сборка из чистого клона

Нужны 64-разрядная Windows, Git, [Rust](https://rustup.rs) с набором `x86_64-pc-windows-msvc` и Visual Studio Build Tools с компонентом «Разработка классических приложений на C++». Python ставит скрипт установки. Выберите короткий путь, например `C:\src`.

```powershell
git clone https://github.com/ElfinRing/elfin-assistant.git
cd elfin-assistant

# 1. Установить компоненты и модели. -Check только показывает план.
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Setup.ps1 -Check -Language ru
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Setup.ps1 -Language ru

# 2. Собрать клиент и положить его туда, где ядро ему доверяет.
cargo build --release --locked --manifest-path gui\Cargo.toml
New-Item -ItemType Directory -Force gui\dist | Out-Null
Copy-Item gui\target\release\elfin.exe gui\dist\elfin.exe

# 3. Запустить.
.\gui\dist\elfin.exe
```

`Setup.ps1` ставит uv, llama.cpp, Python 3.11, окружения `.venv-voice` и `.venv-spk` по lock-файлам, OpenJarvis из закреплённого коммита и модели. Повторный запуск безопасен. Полезные ключи: `-Model main` или идентификатор из каталога, например `qwen3.5-4b`, `-SkipModels` — без языковой модели, `-VerifyHashes` вместе с `-Check`, `-AcceptSilero <sha256>`.

Если нужны только тесты и сборка пакета, достаточно `Setup.ps1 -SkipModels`.

## Управление сервисами

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Start.ps1 [-Profile voice|code|vision|fit] [-NoGui] [-DryRun]
powershell -NoProfile -ExecutionPolicy Bypass -File .\gui\scripts\Start-Bridge.ps1 -Restart
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Doctor.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Stop.ps1
```

| Сервис | Адрес |
| --- | --- |
| llama-server | `127.0.0.1:8080` |
| OpenJarvis | `127.0.0.1:8000` |
| Мост Elfin Core | `127.0.0.1:8765` |

- `Start.ps1 -NoGui` запускает только llama-server и OpenJarvis. `gui\scripts\Start.ps1` запускает ядро и окно.
- `Start.ps1` находит дискретную видеокарту и рассчитывает, сколько слоёв поместится в видеопамять. `-DryRun` показывает выбор. `JARVIS_DEVICE` задаёт устройство вручную (`Vulkan1`, часть названия или `cpu`).
- Размеры контекста профилей заданы в `config\profiles.json`. Фиксированное размещение слоёв оттуда действует только для оборудования из `tuned_hardware` в `manifest.json`.
- Текст идёт через OpenJarvis, изображения — напрямую в llama.cpp.
- Для второй, изолированной установки задайте другие порты в `config\ports.json` (`llama`, `openjarvis`, `bridge`).
- `JARVIS_ROOT` переопределяет корень проекта для скриптов. Клиент из `gui\dist` всегда работает со своей установкой.
- Автозапуск: `scripts\Enable-Autostart.ps1` и `scripts\Disable-Autostart.ps1`.

## Тесты

```powershell
.\.venv-voice\Scripts\python.exe -m pytest
cargo test --manifest-path gui\Cargo.toml
```

Тесты работают с временными хранилищами. Вспомогательный код только для тестов лежит в `tests\conftest.py` и `tests\sandbox.py` и в пакет не попадает.

## Внесение изменений

- Посвящайте запрос на слияние одной задаче и добавляйте тесты на изменённое поведение.
- Каждую видимую пользователю строку добавляйте и в `locales\ru.json`, и в `locales\en.json`. Исходный язык — русский, его текст служит ключом. Новый язык добавляется новым пакетом в `locales`, при желании с полем `fallback`. Русские и английские просьбы выйти в интернет распознаёт `web_policy.py`; для других языков фразы перечисляются в `commands.web_search`, `web_site`, `web_download` и `web_fresh`.
- Новые модули ядра вносите в `CORE` в `scripts\package\build_package.py`.
- Сохраняйте скрипты PowerShell в UTF-8 с BOM и сохраняйте совместимость с Windows PowerShell 5.1.
- Обновляйте документацию на обоих языках.
- После изменения `gui\Cargo.lock` или lock-файла Python выполните `.\.venv-voice\Scripts\python.exe scripts\package\gen_notices.py` в полностью установленной копии. С устаревшим `THIRD-PARTY-NOTICES.txt` пакет не соберётся.

### Правила безопасности

- Не добавляйте переключатели, переменные окружения и настройки, отключающие проверку владельца или подтверждения. Сборщик пакета отклоняет известные отладочные переключатели.
- Ядро доверяет только процессу `gui\dist\elfin.exe` в том же сеансе под учётной записью владельца (`peer.py`). Запросы из браузера отклоняются.
- Сохраняйте подтверждения рискованных действий и защиту закрытых окон.
- Не добавляйте в репозиторий секреты, личные пути и данные пользователей.

## Настройки

- `config\settings.toml`: пределы работы в окнах (`max_gui_steps`, `max_gui_seconds`, `max_gui_stalls`) и начальное значение `confirm_text`.
- `config\local.json` (необязательный, в репозиторий не входит): `blocked_dirs`, `blocked_dirs_reason`, `blocked_windows`, `memory_projects` и `private_terms` — строки, которых не должно быть в пакете.
- `config\updates.json`: `repo`, `check_on_start`, `skipped`.
- `config\mcp-servers.json` (необязательно, не коммитится): описания серверов MCP без токенов. Токены лежат в `secure\mcp` и шифруются DPAPI.
- Включение диктовки, горячая клавиша и режим удержания или переключения хранятся в `ui-prefs.json` рядом с клиентом.
- Рабочие данные лежат в `runtime`, `memory`, `skills`, `secure` и `logs`.

## Сборка пакета

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Build-Package.ps1 -Rebuild
```

`scripts\Build-Client.ps1` собирает `elfin.exe` и `elfin-setup.exe` без локальных путей и со встроенной средой C. `scripts\package\build_package.py` упаковывает только разрешённые файлы и ищет в них личные данные, секреты и отладочные переключатели. Единственный адрес почты, исключённый из этой проверки, — публичный адрес для сообщений об ошибках (`BUG_ADDRESS`). Результат — один самораспаковывающийся установщик `dist-package\Elfin-Setup-<версия>.exe` и файл `.sha256`. Это `elfin-setup.exe`, к которому присоединены файлы пакета: блоки, сжатые LZMS (системная `cabinet.dll`), оглавление JSON и 64-байтовый хвост с SHA-256 этих данных. При запуске `gui\src\setup\sfx.rs` проверяет данные и распаковывает только языковые пакеты и лицензии. `splash.rs` сначала предлагает выбрать язык, затем показывает ход распаковки остальных файлов во временную папку. После этого в том же окне открывается установщик на выбранном языке; при выходе временная папка удаляется. Если данные повреждены, экран ошибки берёт переводы, встроенные из `gui\src\setup\fallback.json`, поэтому язык можно переключить и там.

Окно установщика получает план загрузок через `Setup.ps1 -Plan`, а события хода — из файла, указанного в `JARVIS_SETUP_EVENTS`.

Вариант «Будут установлены позднее» на экране выбора модели и ключ `--skip-models` передают в `Setup.ps1` параметр `-SkipModels`. Если модели нет, он записывает `{"later": true}` в `config\selected-model.json`, и следующие запуски установщика сохраняют этот выбор, пока модель не задана явно. `Launch.ps1` вызывает `Start.ps1 -AllowNoModel`: тот пишет `"mode": "none"` в `runtime\launch-plan.json`, после чего запускается одно ядро. Клиент и ядро в этом режиме не опрашивают серверы модели. Раздел «Сервис» получает каталог через `Setup.ps1 -ModelCatalog <файл>` и скачивает модель через `Setup.ps1 -ModelOnly -Model <id>`.

Параметры тихой установки: `--quiet` (или `/S`), `--target` (или `/D=`), `--lang`, `--model`, `--skip-models`, `--no-desktop-shortcut`, `--no-start-menu-shortcut`, `--autostart`, `--shortcut-folder` и `--log`. Журнал по умолчанию — `%TEMP%\elfin-install.log`. Код выхода 0 означает успех. Установщик — оконная программа, поэтому дожидайтесь его через `Start-Process -Wait`.

```powershell
# Проверка без окна и без установки
Start-Process .\Elfin-Setup-<версия>.exe -Wait -ArgumentList '--check report.json [--target C:\Elfin] [--lang ru] [--verify]'
# Тихая установка
Start-Process .\Elfin-Setup-<версия>.exe -Wait -PassThru -ArgumentList '--quiet --target C:\Elfin --lang ru --no-desktop-shortcut --log install.log'
# Только распаковать файлы в пустую папку
Start-Process .\Elfin-Setup-<версия>.exe -Wait -ArgumentList '--extract C:\ElfinFiles'
# Тихая установка и удаление из папки программы
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Install.ps1 -Quiet -Language ru -DesktopShortcut no
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Uninstall.ps1 [-RemoveModels] [-RemoveData] [-DryRun]
```

## Выпуск версии

1. Поднимите версию в `gui\Cargo.toml`, `src\jarvis_local\__init__.py`, `pyproject.toml`, `scripts\language.ps1`, `scripts\package\README.txt`, `scripts\package\README.en.txt`, `README.md` и `README.ru.md`.
2. Выполните `cargo update -p elfin --manifest-path gui\Cargo.toml` и пересоберите `THIRD-PARTY-NOTICES.txt`.
3. Запустите тесты и соберите пакет.
4. Создайте релиз GitHub с тегом `v<версия>` и приложите оба файла: `Elfin-Setup-<версия>.exe` и `Elfin-Setup-<версия>.exe.sha256`. Черновики и предварительные выпуски механизм обновления пропускает.
5. Описание на двух языках разделите строками `<!-- ru -->` и `<!-- en -->`.

### Как работают обновления

`gui\src\update.rs` читает последний релиз `ElfinRing/elfin-assistant` или репозитория из `config\updates.json`. После подтверждения пользователя он скачивает `Elfin-Setup-<версия>.exe`, сверяет SHA-256 с суммой GitHub и файлом `.sha256` и распаковывает вложенные файлы в `downloads\update`, не запуская скачанный EXE. Когда пользователь соглашается на перезапуск, встроенный в клиент `gui\scripts\Apply-Update.ps1` заменяет файлы из `SHA256SUMS.txt` и при ошибке возвращает прежние. Папки с данными пользователя закрыты, а изменённые файлы в `config` сохраняются, поэтому новым настройкам нужны значения по умолчанию в коде. Если изменились зависимости, `scripts\Update-Components.ps1` ставит их при следующем запуске. Копия из исходников показывает обновления, но не устанавливает их.

## Лицензия

Внося изменения, вы соглашаетесь, что они распространяются по лицензии [Apache 2.0](LICENSE).
