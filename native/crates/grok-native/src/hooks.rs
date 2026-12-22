//! Discover configured hooks without executing them.

use std::path::{Path, PathBuf};
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct Hook {
    pub name: String,
    pub scope: String,
    pub events: Vec<String>,
    pub path: PathBuf,
    pub valid: bool,
    pub compat: bool,
}

pub fn list(cwd: Option<&Path>) -> Vec<Hook> {
    let mut hooks = Vec::new();
    scan_directory(&crate::paths::grok_home().join("hooks"), "user", &mut hooks);
    if let Some(cwd) = cwd { scan_directory(&cwd.join(".grok").join("hooks"), "project", &mut hooks); }
    for (scope, path) in [("cursor", crate::paths::home_dir().join(".cursor").join("hooks.json")),
        ("claude", crate::paths::home_dir().join(".claude").join("settings.json"))] {
        if path.is_file() {
            let hook = read_hook(path, scope);
            if hook.valid || !hook.events.is_empty() { hooks.push(hook); }
        }
    }
    hooks.sort_by(|left, right| left.scope.cmp(&right.scope).then(left.name.cmp(&right.name)));
    hooks
}

fn scan_directory(dir: &Path, scope: &str, output: &mut Vec<Hook>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return; };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_file()) && path.extension().is_some_and(|ext| ext == "json") {
            output.push(read_hook(path, scope));
        }
    }
}

fn read_hook(path: PathBuf, scope: &str) -> Hook {
    let value = std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok());
    let events = value.as_ref().map(events_from).unwrap_or_default();
    let compat = matches!(scope, "cursor" | "claude");
    let name = (if compat { path.file_name() } else { path.file_stem() }).map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
    let valid = value.as_ref().is_some_and(|value| match value {
        Value::Null => false, Value::Bool(value) => *value, Value::String(value) => !value.is_empty(),
        Value::Number(value) => value.as_f64() != Some(0.), _ => true,
    });
    Hook { name, scope: scope.to_string(), events, path, valid, compat }
}

fn events_from(value: &Value) -> Vec<String> {
    let root = value.get("hooks").filter(|hooks| hooks.is_object() || hooks.is_array()).unwrap_or(value);
    root.as_object().map(|map| map.iter().filter(|(key, value)| key.as_str() != "hooks" && key.as_str() != "matcher"
        && (value.is_object() || value.is_array())).map(|(key, _)| key.clone()).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extracts_hook_event_names_without_running_scripts() {
        let value = serde_json::json!({ "hooks": { "PreToolUse": [{ "command": "never-run" }], "SessionStart": [], "matcher": {} } });
        assert_eq!(events_from(&value), vec!["PreToolUse", "SessionStart"]);
        assert_eq!(events_from(&serde_json::from_str::<Value>(r#"{"hooks":{"SessionStart":[],"PreToolUse":[]}}"#).unwrap()), vec!["SessionStart", "PreToolUse"]);
        assert!(events_from(&serde_json::json!({"hooks": [], "other": {}})).is_empty());
    }
}
