# ELFIN user guide

**English** | [Русский](user-guide.ru.md) · [Back to README](../README.md)

## Installing

Run `Elfin-Setup-<version>.exe` from the releases page. Choose Russian or English on the first screen and click Next. Unpacking progress, error messages, and setup itself use that language. The installer unpacks and checks its files, then opens setup in the same window, where you choose a folder, shortcuts, and a model. If unpacking fails, you can switch the language on the error screen. Temporary files are removed when setup closes.

To install without downloading a language model, choose **Install later** on the model selection screen. Setup installs the other components, and ELFIN starts without a local model. Local commands work, and the chat explains how to add a model. Open **Service**, pick a model from the catalog, and click **Download and start**, or choose a GGUF file on disk. If you stop the download, the downloaded part is kept. Running setup again keeps this choice. A cloud model connected in **Settings** also works without a local one.

To install without a window, run this in PowerShell:

```powershell
Start-Process .\Elfin-Setup-<version>.exe -Wait -ArgumentList '--quiet --target C:\Elfin --lang en'
```

Add `--model <id>`, `--skip-models` to install the model later, `--no-desktop-shortcut`, `--no-start-menu-shortcut`, or `--autostart` if needed. The log is in `%TEMP%\elfin-install.log` unless you set `--log <file>`.

## Starting and stopping

Start ELFIN with the ELFIN shortcut or `gui\dist\elfin.exe`. The window starts the model and services and shows the progress. Starting it again brings up the window that is already open. When you fully exit, the servers stop. You can change this in **Settings > Stop servers on exit**.

Shortcuts: `Ctrl+K` jumps to a section, `F11` toggles full screen, `Ctrl+Shift+Space` switches to the floating orb, `Ctrl+Shift+D` starts dictation while held, `Esc` goes back.

Drag the edges and corners to resize the window; page content fills the whole width. The minimum size is 960×640. Double-click the title bar or use the button in the top right corner to maximize. ELFIN remembers the size and restores it on the next start. **Collapse menu** folds the side menu.

## Language

You choose the language during installation and can change it in **Settings > Language**.

## Owner and voice

The Windows account used to install ELFIN, or to start it for the first time, becomes the owner. Access is closed under other accounts.

Voice enrollment is optional. Until you enroll, ELFIN responds to any voice. To accept only your voice commands, open **Settings > Enroll voice** and say 8 phrases.

Messages typed in the window run immediately. To confirm each one, turn on **Settings > Confirm every message**. Risky actions always require confirmation. If another program on this computer sends ELFIN a request, it runs only after you confirm it in the window. ELFIN never asks for your Windows password or PIN.

## Dictation

Dictation is separate from assistant commands. Hold `Ctrl+Shift+D`, speak, and release the key. A small indicator shows that ELFIN is listening. Speech is recognized locally in the current ELFIN language, and the text is pasted into the window that has focus. The previous clipboard content is restored when Windows allows it.

You can turn dictation off, change the hotkey, or switch to press-to-start and press-to-stop in **Settings**. Available hotkeys are `Ctrl+Shift+D`, `F8`, `Ctrl+Shift+F8`, and Right Ctrl. Recording also stops if the key is released, dictation is turned off, or the recording reaches one minute. If the Windows session is locked, there is no microphone, or speech is not recognized, ELFIN shows an error and pastes nothing. Dictation does not paste into password windows, password stores, terminals, 1C windows, system windows, or other protected windows, and it cannot confirm a pending assistant action. The transcript is not saved to chat or memory.

The spoken command "dictate …" still asks for confirmation before the assistant types the given text.

## Commands

- "Open the browser", "Louder", "Next track"
- "Find the file report". Each result in the chat has **Open** and **Folder** buttons.
- "Show my reminders", "Forget this conversation"
- "Open Calculator, compute 125*8, and copy the result to Character Map"
- "Sum sales by city in C:\data\sales.csv and save the totals to C:\data\totals.xlsx"
- "Go to en.wikipedia.org and find the article about Rome"

Negations and questions such as "Don't open Notepad" or "How do I open Notepad?" don't launch apps. Websites open in a separate browser with a clean profile that runs only during the request. Programs, scripts, and files of unknown types open from the chat only after confirmation.

## Chats and memory

The **Chats** button in the title bar opens your conversations. When a conversation outgrows the model's context, ELFIN recalls relevant earlier turns and keeps a short summary.

### Message menu and selection

Right-click a message:

- **Reply** links your next message to the chosen one. The quote appears above the input and above the sent message, and the model receives it with your question.
- **Reply with quote** sends the model only the selected fragment, or the whole message if nothing is selected.
- **Copy**, **Copy selected text**, and **Select all** work with the text of the message.

Drag to select text, including across several messages. Double-click selects a word, `Shift`+click extends the selection, `Ctrl+C` copies, and `Esc` clears it. When several messages are selected, the menu offers only **Copy**.

In the input field, right-click opens **Paste**, **Copy**, **Cut**, and **Select all**.

### Images in chat

Paste an image from the clipboard with `Ctrl+V` or **Paste**, or attach a file. One message can carry up to three images. If you type nothing, ELFIN asks the model what is in the image.

A model with vision receives the image itself. For the local model, turn on the **Vision** profile in **Service**. A cloud model with vision also receives attached images. Without vision, ELFIN warns you. Text recognized in the image still goes to the model; if there is no text, ELFIN replies that vision is unavailable.

Images appear in the feed as thumbnails. Click one to open a separate viewer: `←` and `→` or the side buttons move through the images of that chat, and `Esc` or the close button closes it. Sent images are kept with the chat history and deleted with the chat. They aren't saved in private mode.

### Memory

- **Facts:** "Remember that …" adds a fact to memory.
- **Methods:** after a successful task, say "Remember this method as sales summary", and later "Do the sales summary as usual". Also "Show saved methods" and "Forget the method sales summary".
- **Rules:** "Next time do it like this: save reports to the Reports folder". Phrase rules without "not" or "no".

## Skills

A skill is a saved sequence of steps built from ELFIN's tools. Create one in the **Skills** section or say "Develop a skill that shows the time and computer load". The model drafts the name, description, trigger phrases, and steps, and the skill is saved only after you confirm. Say "Run the … skill" or "Show my skills". You can disable and delete skills in the same section.

Writing, copying, moving, and deleting files, downloads, closing windows, and actions in windows and on websites are confirmed on every run, and saving such a skill requires an owner check. Skills can't run arbitrary files or use terminals and protected windows.

## Local models

If no local model is installed, the **Service** page starts with the catalog, where you can download one.

In **Service > Model and profile** you can run any GGUF language model: pick a file, drag it into the window, or put it in the `models` folder. Files outside `models` are used in place. If a model doesn't support tool calling, only chat works. If memory is short, ELFIN offers a smaller context. The profile you choose is remembered.

## Cloud models

The local model answers by default. Add cloud models in **Settings > Models**:

- **Gemini** or **Groq:** click **Get key**, create a key, paste it into **API key**, choose a model, and click **Save**.
- **Other OpenAI-compatible services:** click **Add connection** and enter the API address, model name, context size, and key.

Keys are encrypted with Windows DPAPI. Switch models with the button under the chat title. Before the first request to each provider, ELFIN asks for consent once: the provider receives your request, the chat history, tool results, and relevant facts from memory. If a cloud model is unavailable, the local model answers that request.

## MCP servers

Add a server in **Settings > MCP**. Choose **Local command** and enter the program and arguments, or **HTTP address**. A server on this computer may use `http://`. A remote server needs `https://`. An optional token is encrypted with Windows DPAPI and is not stored in the server list or logs.

After you save, ELFIN asks before the first connection, then shows whether the server connected and which tools it exposed. You can enable, disable, connect again, and remove a server. A broken server does not stop the assistant or the built-in tools.

The model sees MCP tool names, descriptions, and schemas when the selected model supports tool calling. If the model cannot call tools, ELFIN says so and does not pretend a call happened. A remote tool, or a local tool that writes files, sends data, or otherwise looks risky, asks for confirmation. MCP tools are never approved in advance.

In **Offline** mode, remote MCP servers are not started and tool traffic is not sent off the machine. Local command servers and servers on this computer may still run. In **On request** and **Auto search**, a remote server can be used after the first connection is confirmed.

## Internet access and private mode

**Settings > Internet access** has three modes:

- **Offline**: ELFIN doesn't search the web, open websites, or download files. Cloud models aren't used, remote MCP servers aren't started, and the startup update check is skipped.
- **On request** (default): ELFIN goes online only when you directly ask it to search, open a website, or download a file, for example "Search the web for …", "Go to the website …", or "Download …". If an answer needs current information, it offers to search and you can reply "yes".
- **Auto search**: ELFIN may search the web and read pages on its own when an answer needs current information. It downloads files only when you ask.

Skills and saved methods that you run can carry out their web steps in both online modes. Cloud models you agreed to use and update checks work in both online modes. Images from the internet are shown in chat only in **Auto search**; in the other modes a link is shown instead.

In **Private mode**, replies aren't spoken and new messages aren't saved. A cloud model receives only the current request and the tool results of that turn. Skills aren't created in this mode.

## Updates

When a new version is out, ELFIN shows its number and release notes with two choices: **Download and update** or **Keep** your current version. After you decline, ELFIN won't remind you about that version again, but you can still install it from **Service**.

After confirmation, ELFIN downloads the installer of the new version and verifies it with SHA-256. ELFIN then asks before restarting. Your chats, memory, models, and changed settings are kept. If the new version changes components, they are downloaded on the next start.

## Troubleshooting

- Logs are in the `logs` folder. Use **Service > Open logs**.
- Check installed components: `powershell -NoProfile -ExecutionPolicy Bypass -File scripts\Setup.ps1 -Check -Language en`
- Run setup again to resume an interrupted download or repair components.
- If the Silero voice changed at its source, ELFIN uses a Windows voice until you accept the new file in setup.

### Reporting a bug

Click **Service > Report a bug**. Your mail app opens a draft to [ilya_ring@elfsrv.biz](mailto:ilya_ring@elfsrv.biz) with the ELFIN version, Windows version, and interface language. Describe what happened and send it yourself: ELFIN never sends email.

Logs, chats, and file paths aren't attached automatically. You may attach them yourself after checking them for personal data. Never attach the `secure` folder or API keys. If you have no mail app, click **Copy address** and write from any email service.
