//! Slash palette from `src/commands-zh.js`.
//! Picking a command edits the composer. It does not invent an agent reply.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlashHit {
    pub name: String,
    pub title: String,
    pub desc: String,
    pub hint: String,
    pub desktop: bool,
    pub skill: bool,
    pub group: String,
}

impl SlashHit {
    pub fn opens_work_mode(&self) -> bool {
        !self.skill && ["goal", "plan", "loop"].iter().any(|name| self.name.eq_ignore_ascii_case(name))
    }
}

use serde_json::Value;
use std::sync::OnceLock;

fn catalog() -> &'static Value {
    static CATALOG: OnceLock<Value> = OnceLock::new();
    CATALOG.get_or_init(|| serde_json::from_str(include_str!("../resources/slash-catalog.json")).expect("embedded command catalog"))
}

fn string(value: &Value, key: &str) -> String { value.get(key).and_then(Value::as_str).unwrap_or("").to_string() }

fn builtin() -> Vec<SlashHit> {
    catalog()["commands"].as_array().unwrap().iter().map(|cmd| SlashHit {
        name: string(cmd, "name"), title: string(cmd, "titleZh"), desc: string(cmd, "descZh"),
        hint: cmd.pointer("/input/hint").and_then(Value::as_str).unwrap_or("").into(),
        desktop: cmd["desktop"].as_bool().unwrap_or(false), skill: false, group: string(cmd, "group"),
    }).collect()
}

pub fn lookup(name: &str) -> Option<SlashHit> {
    builtin().into_iter().find(|cmd| cmd.name.eq_ignore_ascii_case(name))
}

/// Merge the exact shipped catalog with ACP runtime commands. Skills may shadow
/// a built-in name, but must never inherit that name's desktop-only routing.
pub fn runtime_commands(value: &Value) -> Vec<SlashHit> {
    let mut result = Vec::new();
    for cmd in value.as_array().into_iter().flatten() {
        let name = string(cmd, "name");
        if name.is_empty() || !name.chars().all(command_char) { continue; }
        let skill = cmd.pointer("/_meta/path").is_some() || cmd.pointer("/_meta/scope").is_some()
            || cmd.get("isSkill").and_then(Value::as_bool) == Some(true);
        let base = lookup(&name);
        let description = string(cmd, "description");
        result.push(SlashHit {
            title: base.as_ref().map(|base| base.title.clone()).unwrap_or_else(|| if skill { format!("Skill · {name}") } else { format!("/{name}") }),
            desc: base.as_ref().map(|base| base.desc.clone()).filter(|desc| !desc.is_empty()).unwrap_or(description),
            hint: cmd.pointer("/input/hint").and_then(Value::as_str).map(str::to_string)
                .or_else(|| base.as_ref().map(|base| base.hint.clone())).unwrap_or_default(),
            desktop: !skill && base.as_ref().is_some_and(|base| base.desktop), skill,
            group: if skill { "skill".into() } else { base.map(|base| base.group).unwrap_or_else(|| "system".into()) }, name,
        });
    }
    result
}

/// Exact command at the start of the draft: `/goal` or `/goal …`.
/// A prefix such as `/go` stays a menu query and does not draw the chip.
pub fn command_in_draft(text: &str) -> Option<SlashHit> {
    let rest = text.strip_prefix('/')?;
    let (name, _) = match rest.find(char::is_whitespace) {
        Some(index) => (&rest[..index], true),
        None => (rest.trim_end_matches(['\r', '\n']), false),
    };
    if name.is_empty() || !name.chars().all(command_char) {
        return None;
    }
    lookup(name)
}

pub fn strip_command(text: &str) -> String {
    let Some(rest) = text.strip_prefix('/') else {
        return text.to_string();
    };
    match rest.find(char::is_whitespace) {
        Some(index) => rest[index..].trim_start().to_string(),
        None => String::new(),
    }
}

fn command_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == ':' || ch == '-'
}

pub fn bare_token(text: &str) -> Option<String> {
    let text = text.trim_end_matches(['\r', '\n']);
    let rest = text.strip_prefix('/')?;
    if rest.chars().any(char::is_whitespace) {
        return None;
    }
    Some(rest.to_string())
}

#[cfg(test)]
pub fn filter(token: &str) -> Vec<SlashHit> { filter_with(token, &[]) }

pub fn filter_with(token: &str, extra: &[SlashHit]) -> Vec<SlashHit> {
    let query = token.trim().trim_start_matches('/').to_lowercase();
    let mut hits = builtin();
    for cmd in extra {
        if let Some(old) = hits.iter_mut().find(|hit| hit.name == cmd.name) { *old = cmd.clone(); }
        else { hits.push(cmd.clone()); }
    }
    let order = catalog()["order"].as_array().unwrap();
    hits.sort_by(|a, b| {
        let group = |hit: &SlashHit| order.iter().position(|v| v.as_str() == Some(&hit.group)).unwrap_or(99);
        group(a).cmp(&group(b)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    hits.retain(|cmd| query.is_empty() || format!("{} {} {} {}", cmd.name, cmd.title, cmd.desc, cmd.group).to_lowercase().contains(&query));
    if !query.is_empty() {
        if let Some(index) = hits.iter().position(|hit| hit.name.eq_ignore_ascii_case(&query)) {
            let exact = hits.remove(index); hits.insert(0, exact);
        } else if query.starts_with(|ch: char| ch.is_ascii_alphanumeric()) && query.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-') {
            hits.insert(0, SlashHit { name: query, title: "发送到 CLI".into(), desc: "任意官方斜杠，回车发出".into(),
                hint: String::new(), desktop: false, skill: false, group: "agent".into() });
        }
    }
    hits.truncate(40);
    hits
}

pub fn group_label(group: &str, zh: bool) -> String {
    catalog()["groups"][group][if zh { "titleZh" } else { "titleEn" }].as_str().unwrap_or(group).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_and_runtime_commands_preserve_skill_routing() {
        assert!(lookup("resume-codex").is_some());
        assert!(lookup("privacy").is_some());
        assert!(lookup("settings").unwrap().desktop);
        assert_eq!(filter("").len(), 40);
        let live = runtime_commands(&serde_json::json!([
            {"name":"settings", "description":"project skill", "_meta":{"path":"project/SKILL.md"}, "input":{"hint":"task"}},
            {"name":"custom-check", "description":"Runtime command"}
        ]));
        let settings = filter_with("settings", &live).remove(0);
        assert!(settings.skill); assert!(!settings.desktop); assert_eq!(settings.hint, "task");
        assert_eq!(filter_with("custom-check", &live)[0].desc, "Runtime command");
        assert_eq!(group_label("extensions", false), "Extensions");
    }

    #[test]
    fn goal_token_opens_the_goal_command() {
        assert_eq!(bare_token("/goal"), Some("goal".into()));
        assert_eq!(bare_token("/goal 上线"), None);
        let hits = filter("goal");
        assert_eq!(hits[0].name, "goal");
        assert_eq!(hits[0].title, "目标模式");
        assert!(!hits[0].hint.is_empty());
    }

    #[test]
    fn a_finished_goal_token_is_the_purple_chip() {
        let hit = command_in_draft("/goal").unwrap();
        assert_eq!(hit.name, "goal");
        assert_eq!(hit.title, "目标模式");
        assert_eq!(command_in_draft("/goal 上线").unwrap().name, "goal");
        assert_eq!(command_in_draft("/Goal ").unwrap().title, "目标模式");
        assert!(command_in_draft("/go").is_none());
        assert!(command_in_draft("goal").is_none());
        assert_eq!(strip_command("/goal"), "");
        assert_eq!(strip_command("/goal 上线"), "上线");
        assert_eq!(strip_command("/goal  上线了"), "上线了");
    }
}
