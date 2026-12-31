# Elfin HUD: настольный клиент

[English](README.md) | **Русский** · [Назад к README](../README.ru.md)

Настольный клиент написан на Rust с egui. Данные, модели и стек Python лежат в корне проекта. Клиент находит корень, поднимаясь от расположения exe. Для сборок вне `dist` путь переопределяет `JARVIS_ROOT`. Проверить можно командой `elfin.exe --print-root out.txt` (файла ещё не должно быть).

## Сборка

```powershell
cargo build --release --locked
```

Скопируйте `target\release\elfin.exe` в `dist`: ядро принимает команды только от клиента оттуда. `..\scripts\Build-Client.ps1` собирает клиент и установщик `elfin-setup.exe` (исходники в `src\setup`) для пакета. В `Elfin-Setup-<версия>.exe` установщик предлагает выбрать язык, а затем распаковывает присоединённые файлы (`sfx.rs`, `splash.rs`). После правки текстов этих экранов обновите `src\setup\fallback.json`.

## Запуск

`dist\elfin.exe` сам запускает серверы и ядро (`src\launcher.rs`, `src\app\startup.rs`). Ключ `--no-start` это отключает.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File ..\scripts\Start.ps1   # серверы, ядро и клиент
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\Start.ps1    # ядро и клиент
.\target\release\elfin.exe --demo
.\target\release\elfin.exe --visual chat
```

Визуальные сцены: `command`, `chat`, `actions`, `chats`, `collapsed`, `private`, `orb`, `tray`. Демонстрационный режим использует примерные данные и не подключается к сервисам.

## Основные части

- **Чаты** (`src\chats.rs`, `src\app\chat_panel.rs`). Каждый чат — файл в `..\runtime\chats` с лентой и контекстом модели. В длинных чатах ядро подбирает ранние реплики по смыслу и строит сводку, которая хранится в поле `summary`.
- **Меню чата и изображения** (`src\app\chat_menu.rs`, `src\clipboard.rs`, `src\app\gallery.rs`). Выделение текста в ленте собственное, чтобы охватывать несколько сообщений. Цитата и пути к изображениям уходят в ядро вместе с запросом. Отправленные изображения копируются в `..\runtime\chat-attachments\<чат>` и удаляются вместе с чатом.
- **Размер окна** (`src\window_frame.rs`, `src\app\overview.rs`). Изменение за края, минимум 960×640 и сохранение размера в `ui-prefs.json`.
- **Сообщения об ошибках** (`src\app\bug_report.rs`) открывают черновик `mailto:` и сами писем не отправляют.
- **Навыки** (`src\app\skills_page.rs`) обращаются к ядру через `/v1/skill`.
- **Модели** (`src\app\models.rs`, `src\app\local_models.rs`, `src\gguf.rs`): облачные подключения и локальные файлы GGUF.
- **Без локальной модели** (`src\app\no_model.rs`, `src\model_download.rs`): пояснение в чате и загрузка модели из каталога в разделе «Сервис».
- **Обновления** (`src\update.rs`, `src\app\updates.rs`, `scripts\Apply-Update.ps1`).
- **Диктовка** (`src\app\dictation.rs`) записывает речь, пока удерживается горячая клавиша или до второго нажатия в режиме переключения, распознаёт её локальным процессом STT и просит ядро вставить текст в окно с фокусом. В защищённые окна эта вставка не проходит.
- **MCP** (`src\app\mcp_page.rs`) показывает локальные серверы-команды и серверы по адресу HTTP, не выводит токены в список и передаёт подключение и вызовы инструментов ядру.
- **Локализация** (`src\i18n.rs`) читает пакеты из `..\locales`.
- **Графика.** Значок рисует `scripts\make_icon.py`, знак в окне — `paint_mark` в `src\draw.rs`. Карта суши взята из Natural Earth 110m (`assets\LICENSE-NaturalEarth.txt`).

Copyright 2026 Ilya Ring. [Лицензия Apache 2.0](../LICENSE). Лицензии сторонних компонентов: [THIRD-PARTY-NOTICES.txt](../THIRD-PARTY-NOTICES.txt).
