//! Plan, goal, and subagent files that sit beside a session.
//! Completed subagents stay visible and are not counted.
//! Their log is the saved output text, with its line breaks left as written.

use std::fs;
use std::path::Path;
use std::collections::HashMap;

use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodebaseChange { Index(u64), Delta(usize, usize), Notify, Git, Empty }

impl CodebaseChange {
    pub fn parse(method: &str, payload: &Value) -> Option<Self> {
        let method = method.to_ascii_lowercase();
        if method.contains("fs/index/delta") {
            let (added, removed) = index_delta(&payload["delta"]);
            return Some(if added + removed > 0 { Self::Delta(added, removed) } else { Self::Empty });
        }
        if method.contains("fs/index") {
            let count = payload["totalFiles"].as_u64().or_else(|| payload["totalFiles"].as_str().and_then(|s| s.parse().ok()))
                .unwrap_or_else(|| payload["files"].as_array().map_or(0, |files| files.len() as u64));
            return Some(if count > 0 { Self::Index(count) } else { Self::Empty });
        }
        if method.contains("fs_notify") {
            let event = &payload["event"];
            let count = event["paths"].as_array().map_or(0, Vec::len);
            return Some(match event["kind"].as_str().unwrap_or("").to_ascii_lowercase().as_str() {
                "create" if count > 0 => Self::Delta(count, 0),
                "remove" if count > 0 => Self::Delta(0, count),
                "rename" if count > 0 => Self::Delta(count.saturating_sub(1).max(1), 1),
                _ => Self::Notify,
            });
        }
        method.contains("git_head_changed").then_some(Self::Git)
    }

    pub fn label(&self, zh: bool) -> String {
        match self {
            Self::Index(count) => format!("{} {count}", if zh { "已索引" } else { "Indexed" }),
            Self::Delta(added, removed) => format!("{} +{added} −{removed}", if zh { "工程" } else { "Codebase" }),
            Self::Notify => if zh { "工程有更新" } else { "Codebase" }.into(),
            Self::Git => if zh { "Git 已更新" } else { "Git" }.into(),
            Self::Empty => String::new(),
        }
    }
}

fn index_delta(delta: &Value) -> (usize, usize) {
    match delta["op"].as_str().unwrap_or("") {
        "add" => (delta["entries"].as_array().map_or(0, Vec::len), 0),
        "remove" => (0, delta["paths"].as_array().map_or(0, Vec::len)),
        "batch" => delta["deltas"].as_array().into_iter().flatten().map(index_delta)
            .fold((0, 0), |(a, d), (x, y)| (a + x, d + y)),
        _ => (0, 0),
    }
}

#[derive(Clone, Debug)]
pub struct PlanEntry {
    pub content: String,
    pub status: String,
}

#[derive(Clone, Debug)]
pub struct GoalInfo {
    pub objective: String,
    pub paused: bool,
    pub kind: String,
    pub goal_id: String,
}

impl GoalInfo {
    pub fn restorable(&self) -> bool {
        !self.goal_id.is_empty() || (!self.objective.is_empty()
            && !matches!(self.objective.to_ascii_lowercase().as_str(), "goal" | "resume" | "status"))
    }
}

pub fn goal_absent_reply(text: &str) -> bool {
    let text = text.trim_start().to_ascii_lowercase();
    ["no goal set", "goal cleared"].iter().any(|prefix| text.strip_prefix(prefix)
        .is_some_and(|tail| tail.chars().next().is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '_')))
}

#[derive(Clone, Debug)]
pub struct SubagentCard {
    pub id: String,
    pub name: String,
    pub status_label: String,
    pub running: bool,
    pub log: String,
}

pub fn load_plan(dir: &Path) -> Vec<PlanEntry> {
    let value = read_json(&dir.join("desktop-plan.json"));
    let Some(value) = value else {
        return Vec::new();
    };
    active_plan_entries(&value)
}

pub fn load_goal(dir: &Path) -> Option<GoalInfo> {
    let saved = read_json(&dir.join("desktop-goal.json"));
    let saved_goal = saved.as_ref().and_then(|value| goal_from_update(value, None));
    let saved_at = saved.as_ref().and_then(|value| value.get("savedAt")).and_then(Value::as_i64).unwrap_or(0);
    let latest = latest_goal_update(dir);
    let selected = match latest {
        Some((update, event_at)) if saved.is_none() || event_at >= saved_at => goal_from_update(&update, saved_goal.as_ref()),
        _ => saved_goal,
    };
    selected.filter(GoalInfo::restorable)
}

fn latest_goal_update(dir: &Path) -> Option<(Value, i64)> {
    let (tail, _) = crate::history::read_tail(&dir.join("updates.jsonl"), 2 * 1024 * 1024)?;
    for line in tail.lines().rev() {
        let lowered = line.to_ascii_lowercase();
        if !lowered.contains("goal_updated") && !lowered.contains("/goal clear") && !lowered.contains("goal cleared") && !lowered.contains("no goal set") { continue; }
        let Ok(packet) = serde_json::from_str::<Value>(line) else { continue; };
        let Some(update) = packet.pointer("/params/update") else { continue; };
        let kind = text_of(update, &["sessionUpdate", "type"]);
        let text = update.pointer("/content/text").or_else(|| update.get("text")).and_then(Value::as_str).unwrap_or("").trim();
        let cleared = (kind == "user_message_chunk" && text.eq_ignore_ascii_case("/goal clear"))
            || (kind == "agent_message_chunk" && (text.to_ascii_lowercase().starts_with("goal cleared") || text.to_ascii_lowercase().starts_with("no goal set")));
        if kind != "goal_updated" && !cleared { continue; }
        let timestamp = packet.get("timestamp").or_else(|| packet.get("createdAt")).or_else(|| packet.get("time"))
            .or_else(|| packet.pointer("/params/timestamp")).or_else(|| packet.pointer("/params/_meta/timestamp"))
            .or_else(|| update.get("timestamp")).or_else(|| update.get("createdAt"));
        let event_at = timestamp.and_then(timestamp_ms).unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
        return Some((if cleared { json!({ "status": "cleared", "completed": true, "lastEvent": "goal_cleared" }) } else { update.clone() }, event_at));
    }
    None
}

fn timestamp_ms(value: &Value) -> Option<i64> {
    if let Some(number) = value.as_f64() {
        if !number.is_finite() { return None; }
        return Some(if number < 1e12 { (number * 1000.) as i64 } else { number as i64 });
    }
    let text = value.as_str()?;
    chrono::DateTime::parse_from_rfc3339(text).ok().map(|date| date.timestamp_millis())
}

fn goal_from_update(value: &Value, previous: Option<&GoalInfo>) -> Option<GoalInfo> {
    if goal_terminal(value) { return None; }
    let kind = text_of(&value, &["kind"]);
    let mut objective = text_of(&value, &["objective", "label"]);
    if objective.is_empty() { objective = previous.map(|goal| goal.objective.clone()).unwrap_or_default(); }
    let replacing = previous.is_some_and(|goal| goal.objective != objective);
    let mut goal_id = text_of(value, &["goalId", "goal_id"]);
    if goal_id.is_empty() && !replacing { goal_id = previous.map(|goal| goal.goal_id.clone()).unwrap_or_default(); }
    let has_id = !goal_id.is_empty();
    if objective.is_empty() && kind != "goal" && !has_id {
        return None;
    }
    let status = text_of(value, &["status"]).to_ascii_lowercase();
    Some(GoalInfo {
        objective,
        paused: value.get("paused").and_then(Value::as_bool)
            .unwrap_or_else(|| status.ends_with("paused") || text_of(value, &["lastEvent", "last_event"]) == "goal_paused"
                || (status.is_empty() && !replacing && previous.is_some_and(|goal| goal.paused))),
        kind: if kind.is_empty() { "goal".into() } else { kind },
        goal_id,
    })
}

fn goal_terminal(value: &Value) -> bool {
    let status = text_of(value, &["status"]).to_ascii_lowercase();
    let event = text_of(value, &["lastEvent", "last_event"]).to_ascii_lowercase();
    ["completed", "terminal", "cleared"].iter().any(|key| value.get(*key).and_then(Value::as_bool) == Some(true))
        || matches!(status.as_str(), "complete" | "completed" | "done" | "success" | "succeeded" | "clear" | "cleared" | "cancelled" | "canceled" | "aborted" | "no_goal" | "not_set")
        || matches!(event.as_str(), "goal_completed" | "goal_cleared" | "goal_cancelled" | "goal_canceled" | "goal_aborted")
}

fn goal_cleared(value: &Value) -> bool {
    value.get("cleared").and_then(Value::as_bool) == Some(true)
        || matches!(text_of(value, &["status"]).to_ascii_lowercase().as_str(), "clear" | "cleared" | "no_goal" | "not_set")
        || text_of(value, &["lastEvent", "last_event"]).eq_ignore_ascii_case("goal_cleared")
}

pub fn load_subagents(dir: &Path) -> Vec<SubagentCard> {
    let root = dir.join("subagents");
    let Ok(entries) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut cards = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(meta) = read_json(&path.join("meta.json")) else {
            continue;
        };
        let id = text_of(&meta, &["subagent_id", "child_session_id"]);
        let description = text_of(&meta, &["description"]);
        let kind = text_of(&meta, &["subagent_type"]);
        let status = text_of(&meta, &["status"]);
        let completed = text_of(&meta, &["completed_at"]);
        let running = is_running(&status, &completed);
        let name = card_name(&description, &kind, &id);
        let mut log = output_text(&path.join("output.json"));
        if log.trim().is_empty() {
            log = text_of(&meta, &["error"]);
        }
        cards.push((
            text_of(&meta, &["started_at"]),
            SubagentCard {
                id,
                name,
                status_label: status_label(&status, running).to_string(),
                running,
                log,
            },
        ));
    }
    cards.sort_by(|left, right| left.0.cmp(&right.0));
    cards.into_iter().map(|(_, card)| card).collect()
}

#[derive(Clone, Debug)]
pub struct WorkState {
    pub plan: Vec<PlanEntry>,
    pub goal: Option<GoalInfo>,
    pub subagents: Vec<SubagentCard>,
    aliases: HashMap<String, String>,
}

impl WorkState {
    pub fn load(dir: &Path) -> Self {
        Self { plan: load_plan(dir), goal: load_goal(dir), subagents: load_subagents(dir), aliases: HashMap::new() }
    }

    pub fn apply_plan(&mut self, dir: &Path, update: &Value) -> Result<(), String> {
        let plan = active_plan_entries(update);
        let entries: Vec<_> = plan.iter().map(|entry| json!({ "content": entry.content, "status": entry.status })).collect();
        let value = json!({ "entries": entries, "status": update.get("status"), "savedAt": chrono::Utc::now().timestamp_millis() });
        save_json(&dir.join("desktop-plan.json"), &value)?;
        self.plan = plan;
        Ok(())
    }

    pub fn apply_goal(&mut self, dir: &Path, update: &Value) -> Result<(), String> {
        let terminal = goal_terminal(update);
        let cleared = goal_cleared(update);
        self.goal = goal_from_update(update, self.goal.as_ref());
        let objective = self.goal.as_ref().map(|goal| goal.objective.as_str())
            .unwrap_or_else(|| update.get("objective").or_else(|| update.get("label")).and_then(Value::as_str).unwrap_or(""));
        let paused = self.goal.as_ref().is_some_and(|goal| goal.paused);
        let status = update.get("status").and_then(Value::as_str).filter(|s| !s.is_empty())
            .unwrap_or(if terminal { "completed" } else if paused { "user_paused" } else { "active" });
        let value = json!({
            "kind": "goal", "goalId": self.goal.as_ref().map(|goal| goal.goal_id.as_str()).filter(|id| !id.is_empty()),
            "label": if objective.is_empty() { "goal" } else { objective }, "objective": objective,
            "status": status, "paused": paused, "completed": terminal,
            "lastEvent": update.get("lastEvent").or_else(|| update.get("last_event")),
            "savedAt": chrono::Utc::now().timestamp_millis()
        });
        save_json(&dir.join("desktop-goal.json"), &value)?;
        if cleared {
            self.plan.clear();
            save_json(&dir.join("desktop-plan.json"), &json!({"entries": [], "savedAt": chrono::Utc::now().timestamp_millis()}))?;
        }
        Ok(())
    }

    pub fn apply_subagent(&mut self, update: &Value) {
        let ids: Vec<_> = ["childSessionId", "subagentId", "agentId", "taskId", "toolCallId"]
            .iter().map(|key| text_of(update, &[*key]))
            .filter(|id| !id.is_empty() && !matches!(id.to_ascii_lowercase().as_str(), "agent" | "task" | "subagent" | "sa"))
            .collect();
        let Some(first) = ids.first() else { return; };
        let id = ids.iter().find_map(|id| self.aliases.get(id).cloned().or_else(|| self.subagents.iter().find(|card| card.id == *id).map(|card| card.id.clone())))
            .unwrap_or_else(|| first.clone());
        for alias in ids { self.aliases.insert(alias, id.clone()); }
        let kind = text_of(update, &["sessionUpdate", "type", "kind"]).to_ascii_lowercase();
        let raw_status = text_of(update, &["status"]);
        let status = if ["fail", "error"].iter().any(|word| kind.contains(word)) { "failed" }
            else if ["cancel", "stop", "abort", "interrupt"].iter().any(|word| kind.contains(word)) { "cancelled" }
            else if ["finish", "complete", "exit"].iter().any(|word| kind.contains(word)) && raw_status.is_empty() { "completed" }
            else if raw_status.is_empty() { "running" } else { &raw_status };
        let description = text_of(update, &["title", "name", "label", "description", "task"]);
        if let Some(card) = self.subagents.iter_mut().find(|card| card.id == id) {
            if !description.is_empty() { card.name = card_name(&description, "", &id); }
            let running = is_running(status, "");
            // A later generic finish event carries less information than an explicit error or cancellation.
            if card.running || (!running && (card.status_label == "完成" || status_label(status, running) == "失败")) {
                card.running = running;
                card.status_label = status_label(status, running).to_string();
            }
        } else {
            let running = is_running(status, "");
            self.subagents.push(SubagentCard { id: id.clone(), name: card_name(&description, "", &id),
                status_label: status_label(status, running).into(), running, log: String::new() });
        }
    }

    pub fn apply_child_stream(&mut self, child_id: &str, update: &Value) {
        let id = self.aliases.get(child_id).map(String::as_str).unwrap_or(child_id);
        let Some(card) = self.subagents.iter_mut().find(|card| card.id == id) else { return; };
        let kind = text_of(update, &["sessionUpdate", "type"]);
        let text = match kind.as_str() {
            "agent_message_chunk" | "agent_thought_chunk" => update.pointer("/content/text").or_else(|| update.get("text")).and_then(Value::as_str).unwrap_or(""),
            "tool_call" | "tool_call_update" => update.get("title").or_else(|| update.get("kind")).and_then(Value::as_str).unwrap_or(""),
            _ => "",
        };
        if !text.is_empty() {
            if kind.starts_with("tool_") && !card.log.is_empty() { card.log.push('\n'); }
            card.log.push_str(text);
            if card.log.chars().count() > 8000 { card.log = card.log.chars().rev().take(8000).collect::<String>().chars().rev().collect(); }
        }
    }
}

fn save_json(path: &Path, value: &Value) -> Result<(), String> {
    let data = serde_json::to_vec(value).map_err(|err| err.to_string())?;
    crate::file_store::write_atomic(path, &data).map_err(|err| err.to_string())
}

pub fn running_count(cards: &[SubagentCard]) -> usize {
    cards.iter().filter(|card| card.running).count()
}

pub fn plan_done(entries: &[PlanEntry]) -> usize {
    entries.iter().filter(|entry| plan_step(&entry.status) == PlanStep::Done).count()
}

#[derive(PartialEq, Eq)]
pub enum PlanStep { Todo, Current, Done }

pub fn plan_step(status: &str) -> PlanStep {
    let status = status.to_ascii_lowercase().split_whitespace().collect::<Vec<_>>().join("_");
    if matches!(status.as_str(), "complete" | "completed" | "done" | "success" | "succeeded") { PlanStep::Done }
    else if ["in_progress", "inprogress", "running", "active"].iter().any(|word| status.contains(word)) { PlanStep::Current }
    else { PlanStep::Todo }
}

fn active_plan_entries(value: &Value) -> Vec<PlanEntry> {
    let entries = normalize_entries(value);
    if plan_done(&entries) == entries.len() { Vec::new() } else { entries }
}

fn normalize_entries(value: &Value) -> Vec<PlanEntry> {
    let list = value
        .get("entries")
        .or_else(|| value.get("plan"))
        .or_else(|| value.get("items"))
        .or_else(|| value.get("steps"))
        .or_else(|| value.as_array().map(|_| value));
    let Some(list) = list.and_then(Value::as_array) else {
        let content = text_of(value, &["content", "text"]);
        if content.is_empty() {
            return Vec::new();
        }
        return vec![PlanEntry {
            content,
            status: {
                let status = text_of(value, &["status"]);
                if status.is_empty() { "pending".into() } else { status }
            },
        }];
    };
    list.iter()
        .map(|entry| {
            if let Some(text) = entry.as_str() {
                return PlanEntry {
                    content: text.to_string(),
                    status: "pending".into(),
                };
            }
            PlanEntry {
                content: {
                    let content = text_of(entry, &["content", "text", "title", "description"]);
                    if content.is_empty() { entry.to_string() } else { content }
                },
                status: {
                    let status = text_of(entry, &["status", "state"]);
                    if status.is_empty() { "pending".into() } else { status }
                },
            }
        })
        .collect()
}

fn card_name(description: &str, kind: &str, id: &str) -> String {
    let desc = description.trim();
    let lowered = desc.to_lowercase();
    if lowered.contains("goal plan writer") {
        return "写计划".into();
    }
    if desc.len() > 80 && (desc.starts_with("You are the") || lowered.contains("goal plan writer")) {
        return "子代理".into();
    }
    if !desc.is_empty() && desc.chars().count() <= 80 && !desc.starts_with("You are the") {
        return desc.to_string();
    }
    if kind.to_lowercase().contains("goal") {
        return "写计划".into();
    }
    let id = id.trim();
    if id.is_empty() {
        "子代理".into()
    } else {
        id.chars().take(8).collect()
    }
}

fn stopped(status: &str) -> bool {
    ["cancel", "stop", "abort", "interrupt", "terminated"].iter().any(|word| status.contains(word))
}

fn is_running(status: &str, completed_at: &str) -> bool {
    if !completed_at.trim().is_empty() {
        return false;
    }
    let status = status.to_ascii_lowercase();
    if (status.contains("complete") && !status.contains("incomplete"))
        || status.contains("done")
        || status.contains("finish")
        || status.contains("success")
        || stopped(&status)
        || status.contains("fail")
        || status.contains("error")
    {
        return false;
    }
    true
}

fn status_label(status: &str, running: bool) -> &'static str {
    if running {
        return "进行中";
    }
    let status = status.to_ascii_lowercase();
    if stopped(&status) {
        "已取消"
    } else if status.contains("fail") || status.contains("error") {
        "失败"
    } else {
        "完成"
    }
}

fn output_text(path: &Path) -> String {
    let Some(value) = read_json(path) else {
        return String::new();
    };
    let text = match value.get("output") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    take_chars(&text, 8000)
}

fn take_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

fn text_of(value: &Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(text) = value.get(*key).and_then(Value::as_str) {
            let text = text.trim();
            if !text.is_empty() {
                return text.to_string();
            }
        }
    }
    String::new()
}

fn read_json(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codebase_events_keep_original_counts_and_labels() {
        let delta = CodebaseChange::parse("_x.ai/fs/index/delta", &json!({"delta":{"op":"batch", "deltas":[
            {"op":"add", "entries":[{}, {}]}, {"op":"remove", "paths":["a"]}
        ]}})).unwrap();
        assert_eq!(delta.label(true), "工程 +2 −1");
        assert_eq!(CodebaseChange::parse("fs_notify", &json!({"event":{"kind":"Rename", "paths":["a", "b"]}})), Some(CodebaseChange::Delta(1, 1)));
        assert_eq!(CodebaseChange::parse("fs/index", &json!({"totalFiles":12})).unwrap().label(false), "Indexed 12");
        assert!(CodebaseChange::parse("session/update", &json!({})).is_none());
    }

    #[test]
    fn live_work_is_isolated_restorable_and_terminal_goals_do_not_resume() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-native-live-work-{}-{unique}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut work = WorkState::load(&dir);
        work.apply_plan(&dir, &json!({ "entries": [{ "content": "finish", "state": "in progress" }] })).unwrap();
        assert!(plan_step(&work.plan[0].status) == PlanStep::Current);
        work.apply_goal(&dir, &json!({ "objective": "ship it", "goalId": "goal-1", "status": "user_paused" })).unwrap();
        work.apply_goal(&dir, &json!({ "objective": "ship it" })).unwrap();
        assert!(work.goal.as_ref().unwrap().paused);
        assert_eq!(work.goal.as_ref().unwrap().goal_id, "goal-1");
        work.apply_subagent(&json!({ "sessionUpdate": "subagent_spawned", "subagentId": "task-1", "childSessionId": "child-1", "description": "review" }));
        work.apply_child_stream("child-1", &json!({ "sessionUpdate": "agent_message_chunk", "content": { "text": "hello" } }));
        work.apply_subagent(&json!({ "sessionUpdate": "subagent_finished", "childSessionId": "child-1" }));
        assert_eq!(work.subagents.len(), 1);
        assert!(!work.subagents[0].running);
        assert_eq!(work.subagents[0].log, "hello");
        for (id, status, expected) in [("a", "stopped", "已取消"), ("b", "failed", "失败")] {
            work.apply_subagent(&json!({"subagentId":id, "status":status}));
            work.apply_subagent(&json!({"subagentId":id, "sessionUpdate":"subagent_finished"}));
            assert_eq!(work.subagents.last().unwrap().status_label, expected);
        }
        assert_eq!(running_count(&work.subagents), 0);
        let restored = WorkState::load(&dir);
        assert_eq!(restored.plan[0].content, "finish");
        work.apply_plan(&dir, &json!({ "entries": [] })).unwrap();
        assert!(load_plan(&dir).is_empty());
        assert!(restored.goal.as_ref().unwrap().paused);
        assert_eq!(restored.goal.unwrap().goal_id, "goal-1");
        work.apply_goal(&dir, &json!({ "objective": "another task", "status": "active" })).unwrap();
        assert!(!work.goal.as_ref().unwrap().paused);
        assert!(work.goal.as_ref().unwrap().goal_id.is_empty());
        assert!(goal_absent_reply("\nNo goal set. Start one with /goal"));
        assert!(goal_absent_reply("Goal cleared"));
        assert!(!goal_absent_reply("No goal setting was changed"));
        work.apply_goal(&dir, &json!({ "status": "cleared", "last_event": "goal_cleared" })).unwrap();
        assert!(work.goal.is_none());
        assert!(WorkState::load(&dir).goal.is_none());
        assert!(load_plan(&dir).is_empty());
        fs::remove_file(dir.join("desktop-goal.json")).unwrap();
        fs::remove_file(dir.join("desktop-plan.json")).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn completed_plan_is_cleared_on_update_and_restore() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-native-plan-{}-{unique}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("desktop-plan.json");
        let mut work = WorkState::load(&dir);
        let mut update = json!({ "entries": [
            { "content": "first", "status": "completed" },
            { "content": "second", "status": "incomplete" }
        ] });
        work.apply_plan(&dir, &update).unwrap();
        assert_eq!(work.plan.len(), 2);
        assert_eq!(plan_done(&work.plan), 1);
        assert_eq!(WorkState::load(&dir).plan.len(), 2);

        update["entries"][1]["status"] = json!("completed");
        work.apply_plan(&dir, &update).unwrap();
        assert!(work.plan.is_empty());
        assert_eq!(read_json(&file).unwrap()["entries"], json!([]));
        assert!(WorkState::load(&dir).plan.is_empty());

        // A file written by an earlier version may still contain every completed step.
        save_json(&file, &update).unwrap();
        assert!(WorkState::load(&dir).plan.is_empty());
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn latest_goal_clear_event_overrides_an_older_active_sidecar() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-native-goal-{}-{unique}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let sidecar = dir.join("desktop-goal.json");
        let updates = dir.join("updates.jsonl");
        fs::write(&sidecar, r#"{"kind":"goal","objective":"finish","status":"active","savedAt":1000}"#).unwrap();
        fs::write(&updates, "{\"timestamp\":2,\"params\":{\"update\":{\"sessionUpdate\":\"goal_updated\",\"status\":\"cleared\"}}}\n").unwrap();
        assert!(load_goal(&dir).is_none());
        fs::write(&sidecar, r#"{"kind":"goal","objective":"new","status":"active","savedAt":3000}"#).unwrap();
        assert_eq!(load_goal(&dir).unwrap().objective, "new");
        fs::remove_file(sidecar).unwrap();
        fs::remove_file(updates).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn finished_subagents_stay_visible_and_are_not_counted() {
        let dir = std::env::temp_dir().join(format!("grok-work-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let one = dir.join("subagents").join("aa");
        let two = dir.join("subagents").join("bb");
        fs::create_dir_all(&one).unwrap();
        fs::create_dir_all(&two).unwrap();
        fs::write(
            one.join("meta.json"),
            r#"{"subagent_id":"aa","description":"Replay shard","status":"completed","completed_at":"2026-11-09T00:00:00Z","started_at":"1"}"#,
        )
        .unwrap();
        fs::write(
            one.join("output.json"),
            "{\"output\":\"第一行\\n第二行  保留空格\"}",
        )
        .unwrap();
        fs::write(
            two.join("meta.json"),
            r#"{"subagent_id":"bb","description":"Goal Plan Writer","status":"running","started_at":"2"}"#,
        )
        .unwrap();
        fs::write(
            dir.join("desktop-plan.json"),
            r#"{"entries":[{"content":"看目录","status":"completed"},{"content":"改页面","status":"pending"}]}"#,
        )
        .unwrap();
        let cards = load_subagents(&dir);
        assert_eq!(cards.len(), 2);
        assert_eq!(running_count(&cards), 1);
        assert_eq!(cards[0].name, "Replay shard");
        assert!(!cards[0].name.contains('/'));
        assert!(cards[0].log.contains("第一行\n第二行  保留空格"));
        assert_eq!(cards[1].name, "写计划");
        let plan = load_plan(&dir);
        assert_eq!(plan.len(), 2);
        assert_eq!(plan_done(&plan), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
