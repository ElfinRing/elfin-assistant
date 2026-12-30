# Third-party components

**English** | [Русский](third-party.ru.md) · [Back to README](../README.md)

ELFIN itself is licensed under the [Apache License 2.0](../LICENSE). Third-party components remain under their own licenses. This page is a summary; the original license texts prevail.

## Included with ELFIN

[THIRD-PARTY-NOTICES.txt](../THIRD-PARTY-NOTICES.txt) lists:

1. Fonts built into `elfin.exe`. System fonts such as Segoe UI and Consolas are read from Windows and aren't distributed.
2. Rust libraries built into `elfin.exe`.
3. The Rust standard library.
4. Other components built into `elfin.exe`.
5. Python libraries that setup installs.
6. The numbered license texts that each entry refers to.

The land map in the client comes from [Natural Earth](https://www.naturalearthdata.com/) 110m data, which is in the public domain. The map is bundled and isn't fetched at runtime.

## Downloaded by setup

Programs and models such as uv, llama.cpp, OpenJarvis, Whisper, Vosk, Silero, Piper, and Qwen are downloaded from their publishers. Exact versions and sources are in [manifest.json](../manifest.json) and the language packs.

Terms to keep in mind:

- The Silero `v5_6_ru` voice model is licensed under CC BY-NC-SA 4.0 (non-commercial).
- The Piper `ryan` voice was trained on a dataset under CC BY-NC-SA 4.0 (non-commercial).
- The `piper-tts` engine is licensed under GPL-3.0.
- Commercial use of `Qwen4-35B-A3B-Uncensored-HauhauCS-Aggressive` requires crediting the author and giving the file's SHA-256.
