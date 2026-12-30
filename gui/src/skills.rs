//! Навыки, которые хранит и выполняет ядро.

use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct SkillLine {
    pub line: String,
    pub risky: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct SkillParam {
    pub name: String,
    pub description: String,
    pub default: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct SkillItem {
    pub id: String,
    pub tool: String,
    pub name: String,
    pub description: String,
    pub phrases: Vec<String>,
    pub params: Vec<SkillParam>,
    pub lines: Vec<SkillLine>,
    pub enabled: bool,
    pub risky: bool,
    pub runs: u64,
}

impl SkillItem {
    /// Без обязательных значений навык запускается из чата, где их можно назвать.
    pub fn needs_input(&self) -> bool {
        self.params.iter().any(|p| p.default.is_empty())
    }
}

pub fn parse_list(value: &Value) -> Option<Vec<SkillItem>> {
    serde_json::from_value(value.get("items")?.clone()).ok()
}

pub fn demo() -> Vec<SkillItem> {
    let line = |text: &str| SkillLine { line: crate::i18n::tr(text), risky: false };
    vec![SkillItem {
        id: "demo".into(),
        tool: "skill_demo".into(),
        name: crate::i18n::tr("Состояние компьютера"),
        description: crate::i18n::tr("Сообщает время и загрузку процессора и памяти."),
        phrases: vec![crate::i18n::tr("как там компьютер")],
        lines: vec![line("Узнать время"), line("Проверить загрузку компьютера")],
        enabled: true,
        ..Default::default()
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_core_list() {
        let value = json!({"ok": true, "items": [{"id": "a", "tool": "skill_a", "name": "A", "description": "d",
            "phrases": ["go"], "params": [{"name": "city", "description": "City", "default": ""}],
            "steps": [{"tool": "get_time", "args": {}}], "lines": [{"line": "x", "risky": true}],
            "enabled": true, "risky": true, "runs": 2, "created_at": 1.5, "last_run": 0}]});
        let list = parse_list(&value).unwrap();
        assert!(list[0].enabled && list[0].lines[0].risky && list[0].needs_input());
        assert_eq!(list[0].runs, 2);
        assert!(parse_list(&json!({"ok": false})).is_none());
    }
}
