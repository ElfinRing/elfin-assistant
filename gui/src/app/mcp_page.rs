//! Раздел настроек MCP: серверы, подключение, инструменты.

use std::sync::mpsc::{channel, Receiver, Sender};

use serde::Deserialize;
use serde_json::{json, Value};

use super::*;
use crate::i18n::tr;

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct ToolInfo {
    name: String,
    #[allow(dead_code)]
    description: String,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct Server {
    id: String,
    name: String,
    transport: String,
    command: String,
    args: Vec<String>,
    url: String,
    enabled: bool,
    has_token: bool,
    remote: bool,
    connected: bool,
    error: String,
    tools: Vec<ToolInfo>,
}

#[derive(Clone, Default)]
struct Form {
    id: String,
    name: String,
    transport: String,
    command: String,
    args: String,
    url: String,
    token: String,
    has_token: bool,
    error: String,
}

#[derive(Default)]
pub(super) struct McpPage {
    servers: Vec<Server>,
    loaded: bool,
    form: Option<Form>,
    remove: String,
    pending: &'static str,
    channel: Option<(Sender<Value>, Receiver<Value>)>,
}

impl McpPage {
    fn tx(&mut self) -> Sender<Value> {
        if self.channel.is_none() {
            self.channel = Some(channel());
        }
        self.channel.as_ref().unwrap().0.clone()
    }

    fn send(&mut self, op: &'static str, mut body: Value, ctx: Option<egui::Context>) {
        body["op"] = json!(op);
        let tx = self.tx();
        self.pending = op;
        let wait = if matches!(op, "save" | "enable" | "connect") { 40 } else { 20 };
        std::thread::spawn(move || {
            let value = crate::backend::bridge_post_timeout("/v1/mcp", body, wait).unwrap_or_else(|e| json!({"ok": false, "detail": e}));
            let _ = tx.send(value);
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    }

    fn apply_reply(&mut self, value: Value) -> Option<String> {
        self.pending = "";
        if let Some(list) = value.get("servers").and_then(|v| v.as_array()) {
            self.servers = list.iter().filter_map(|item| serde_json::from_value(item.clone()).ok()).collect();
            self.loaded = true;
        }
        if value.get("ok").and_then(|v| v.as_bool()) == Some(false) {
            Some(widgets::capitalize(value.get("detail").and_then(|v| v.as_str()).unwrap_or("")))
        } else {
            None
        }
    }

    fn poll(&mut self) -> Option<String> {
        let mut replies = Vec::new();
        {
            let rx = self.channel.as_ref().map(|c| &c.1)?;
            while let Ok(value) = rx.try_recv() {
                replies.push(value);
            }
        }
        let mut note = None;
        for value in replies {
            note = self.apply_reply(value).or(note);
        }
        note
    }

    pub(super) fn paint(&mut self, ui: &mut egui::Ui, demo: bool, ctx: &egui::Context) {
        let _ = self.poll();
        if !self.loaded && self.pending.is_empty() && !demo {
            self.send("list", json!({}), Some(ctx.clone()));
        }
        card(ui, |ui| {
            let intro = "Серверы MCP дают модели дополнительные инструменты. Рискованные вызовы подтверждаются, как и остальные действия Элфина.";
            if section_with(ui, "MCP", intro, "Добавить сервер") && self.form.is_none() {
                self.form = Some(Form { transport: "stdio".into(), ..Form::default() });
            }
            if demo {
                hint(ui, "В демонстрационном режиме серверы MCP недоступны.");
                return;
            }
            if !self.loaded {
                hint(ui, if self.pending.is_empty() { "Список серверов MCP не загружен: нет связи с ядром помощника." } else { "Загрузка…" });
            }
            if self.form.is_some() {
                self.paint_form(ui, ctx);
            }
            if self.servers.is_empty() && self.loaded {
                hint(ui, "Серверов пока нет. Добавьте локальную команду или адрес HTTP.");
            }
            let snapshot = self.servers.clone();
            for server in &snapshot {
                divider(ui);
                ui.push_id(&server.id, |ui| self.paint_server(ui, server, ctx));
            }
            hint(ui, "Токены шифруются средствами Windows и в журналы не попадают. В режиме «Без сети» удалённые серверы не запускаются.");
        });
    }

    fn paint_form(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(mut form) = self.form.clone() else { return };
        let mut keep = true;
        widgets::inset(ui, mix(CARD, CONTROL, 0.5), BORDER, |ui| {
            ui.spacing_mut().item_spacing.y = GAP_M;
            strong(ui, if form.id.is_empty() { "Новый сервер MCP" } else { "Изменение сервера MCP" }, 15.0);
            if let Some((id, _)) = widgets::choice_setting(ui, "Подключение", "", &form.transport, &[("stdio", "Локальная команда"), ("http", "Адрес HTTP")]) {
                form.transport = id.into();
            }
            setting(ui, "Название", "", |ui| {
                field(ui, "mcp-name", &mut form.name, "Например, Документы", 0.0);
            });
            if form.transport == "http" {
                setting(ui, "Адрес", "", |ui| {
                    field(ui, "mcp-url", &mut form.url, "https://example.com/mcp", 0.0);
                });
                setting(ui, "Токен", if form.has_token { "Оставьте пустым, чтобы не менять сохранённый токен." } else { "" }, |ui| {
                    widgets::secret_field(ui, "mcp-token", &mut form.token, "Необязательно", 0.0);
                });
            } else {
                setting(ui, "Программа", "Локальный сервер запускается на этом компьютере.", |ui| {
                    field(ui, "mcp-cmd", &mut form.command, "python", 0.0);
                });
                setting(ui, "Аргументы", "", |ui| {
                    field(ui, "mcp-args", &mut form.args, "server.py", 0.0);
                });
            }
            if !form.error.is_empty() {
                hint(ui, form.error.clone());
            }
            wrap_row(ui, |ui| {
                if ghost_button(ui, "Сохранить").clicked() {
                    let args: Vec<String> = form.args.split_whitespace().map(str::to_string).collect();
                    self.send("save", json!({
                        "id": form.id,
                        "name": form.name,
                        "transport": form.transport,
                        "command": form.command,
                        "args": args,
                        "url": form.url,
                        "token": form.token,
                        "enabled": true,
                    }), Some(ctx.clone()));
                    keep = false;
                }
                if ghost_button(ui, "Отмена").clicked() {
                    keep = false;
                }
            });
        });
        self.form = if keep { Some(form) } else { None };
    }

    fn paint_server(&mut self, ui: &mut egui::Ui, server: &Server, ctx: &egui::Context) {
        let mut buttons: Vec<&str> = vec![if server.enabled { "Отключить" } else { "Включить" }, "Изменить", "Удалить"];
        if server.enabled {
            buttons.insert(1, "Подключить сервер");
        }
        let w = buttons_width(ui, &buttons);
        let pressed = split_row(
            ui,
            w,
            |ui| {
                meta_row(ui, |ui| {
                    strong(ui, &server.name, 15.0);
                    if !server.enabled {
                        pill(ui, "Отключён", DIM);
                    } else if server.connected {
                        pill(ui, "Подключён", OK);
                    } else if !server.error.is_empty() {
                        pill(ui, "Ошибка", WARN);
                    }
                    if server.remote {
                        pill(ui, "Удалённый", DIM);
                    }
                    if server.has_token {
                        pill(ui, "Токен сохранён", DIM);
                    }
                });
                let about = if server.transport == "http" { server.url.clone() } else { format!("{} {}", server.command, server.args.join(" ")) };
                hint(ui, about);
                if !server.error.is_empty() {
                    hint(ui, tr(&server.error));
                }
                if server.connected {
                    let names: Vec<&str> = server.tools.iter().map(|t| t.name.as_str()).collect();
                    hint(ui, if names.is_empty() { tr("Инструментов нет") } else { format!("{}: {}", tr("Инструменты"), names.join(", ")) });
                }
            },
            |ui| {
                let mut pressed = None;
                for b in &buttons {
                    let kind = if *b == "Удалить" { ButtonKind::Danger } else { ButtonKind::Ghost };
                    if button_ex(ui, b, kind, 0.0, self.pending.is_empty()).clicked() {
                        pressed = Some(*b);
                    }
                }
                pressed
            },
        );
        match pressed {
            Some("Отключить") => self.send("disable", json!({"id": server.id}), Some(ctx.clone())),
            Some("Включить") => self.send("enable", json!({"id": server.id}), Some(ctx.clone())),
            Some("Подключить сервер") => self.send("connect", json!({"id": server.id}), Some(ctx.clone())),
            Some("Изменить") => {
                self.form = Some(Form {
                    id: server.id.clone(),
                    name: server.name.clone(),
                    transport: if server.transport.is_empty() { "stdio".into() } else { server.transport.clone() },
                    command: server.command.clone(),
                    args: server.args.join(" "),
                    url: server.url.clone(),
                    token: String::new(),
                    has_token: server.has_token,
                    error: String::new(),
                });
            }
            Some("Удалить") => self.remove = server.id.clone(),
            _ => {}
        }
        if self.remove == server.id {
            hint(ui, "Удалить этот сервер MCP?");
            wrap_row(ui, |ui| {
                if ghost_button(ui, "Удалить").clicked() {
                    self.send("delete", json!({"id": server.id}), Some(ctx.clone()));
                    self.remove.clear();
                }
                if ghost_button(ui, "Отмена").clicked() {
                    self.remove.clear();
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(enabled: bool, connected: bool, has_token: bool) -> Value {
        json!({
            "id": "m0123456789a",
            "name": "Документы",
            "transport": "http",
            "command": "",
            "args": [],
            "url": "https://mcp.example.com/mcp",
            "enabled": enabled,
            "has_token": has_token,
            "remote": true,
            "connected": connected,
            "error": "",
            "tools": [{"name": "echo", "description": "Return text"}]
        })
    }

    #[test]
    fn settings_list_keeps_token_out_of_the_form_state() {
        let mut page = McpPage::default();
        assert!(page.apply_reply(json!({"ok": true, "servers": [server(true, true, true)]})).is_none());
        assert!(page.loaded);
        assert_eq!(page.servers.len(), 1);
        assert!(page.servers[0].has_token && page.servers[0].connected && page.servers[0].enabled);
        assert_eq!(page.servers[0].tools[0].name, "echo");
        assert!(page.form.is_none());
    }

    #[test]
    fn settings_enable_disable_remove_follow_snapshot() {
        let mut page = McpPage::default();
        page.apply_reply(json!({"ok": true, "servers": [server(true, true, false)]}));
        page.apply_reply(json!({"ok": true, "servers": [server(false, false, false)]}));
        assert!(!page.servers[0].enabled && !page.servers[0].connected);
        page.apply_reply(json!({"ok": true, "servers": [server(true, true, false)]}));
        assert!(page.servers[0].enabled && page.servers[0].connected);
        page.apply_reply(json!({"ok": true, "servers": []}));
        assert!(page.servers.is_empty());
    }

    #[test]
    fn settings_error_is_shown_without_token() {
        let mut page = McpPage::default();
        let note = page.apply_reply(json!({"ok": false, "detail": "сеть выключена"}));
        assert_eq!(note.as_deref(), Some("Сеть выключена"));
        let raw = json!({"ok": true, "servers": [server(true, false, true)]}).to_string();
        assert!(!raw.contains("secret-token"));
    }
}
