//! Port of the session index in `src/sessions.js`.
//! Sidebar time comes from the last real conversation event in `updates.jsonl`.
//! `summary.json` `updated_at` also moves when a session is merely opened, so it is not the clock.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::paths::sessions_root;

const CONVERSATION_KINDS: &[&str] = &[
    "user_message_chunk",
    "agent_message_chunk",
    "agent_thought_chunk",
    "tool_call",
    "tool_call_update",
    "plan",
    "goal_updated",
    "turn_completed",
    "subagent_spawned",
    "subagent_finished",
];

const MAX_SESSION_DIR_DEPTH: u8 = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRow {
    pub id: String,
    pub cwd: String,
    pub title: String,
    pub summary: String,
    #[allow(dead_code)]
    pub created_at: String,
    pub updated_at: String,
    pub model: String,
    pub effort: String,
    /// Saved per-chat window in tokens, or zero if the chat has no preference.
    pub context_cap: u64,
    #[allow(dead_code)]
    pub messages: u64,
    pub dir: PathBuf,
}

impl SessionRow {
    pub fn needs_title(&self) -> bool {
        is_placeholder_title(&self.title)
            || (self.summary.trim().is_empty() && self.title.chars().eq(self.id.chars().take(8)))
    }

    pub fn set_title(&mut self, title: String) {
        self.summary.clone_from(&title);
        self.title = title;
    }
}

pub fn is_placeholder_title(title: &str) -> bool {
    let title = title.trim();
    matches!(title, "" | "新对话" | "新会话" | "新對話" | "新會話")
        || ["Untitled", "New chat", "New session", "New conversation"].iter().any(|label| title.eq_ignore_ascii_case(label))
}

/// Mirrors the readable, 36-UTF-16-unit title made by the Electron composer.
pub fn title_from_user_text(text: &str) -> Option<String> {
    let text = collapse_ws(text);
    let text = text.trim_start_matches(|ch: char| {
        ch.is_ascii_digit() || ch.is_ascii_whitespace() || matches!(ch, '#' | '>' | '*' | '-' | '.' | '、')
    });
    let first = text.split(['。', '！', '？']).next().unwrap_or_default();
    let text = if first.is_empty() { text } else { first.trim_end() };
    if is_placeholder_title(text) { return None; }
    let mut utf16 = 0;
    for (offset, ch) in text.char_indices() {
        utf16 += ch.len_utf16();
        if utf16 > 36 {
            let prefix = &text[..offset];
            return Some(prefix.rsplit_once(' ').map_or(prefix, |(head, _)| head).to_string());
        }
    }
    Some(text.to_string())
}

pub fn title_from_summary(data: &Value) -> &str {
    let titles = [
        data["generated_title"].as_str().unwrap_or(""),
        data["session_summary"].as_str().unwrap_or(""),
    ];
    titles.into_iter().find(|title| !is_placeholder_title(title))
        .or_else(|| titles.into_iter().find(|title| !title.trim().is_empty())).unwrap_or("")
}

/// Refresh from disk without undoing edits, deletions or new chats made while the scan was running.
pub fn merge_refresh(current: &[SessionRow], baseline: &[SessionRow], loaded: Vec<SessionRow>) -> Vec<SessionRow> {
    let baseline: std::collections::HashMap<_, _> = baseline.iter().map(|row| (row.id.as_str(), row)).collect();
    let current_by_id: std::collections::HashMap<_, _> = current.iter().map(|row| (row.id.as_str(), row)).collect();
    let mut seen = std::collections::HashSet::new();
    let mut merged = Vec::new();
    for row in loaded {
        let before = baseline.get(row.id.as_str()).copied();
        let now = current_by_id.get(row.id.as_str()).copied();
        if before.is_some() && now.is_none() { continue; }
        seen.insert(row.id.clone());
        merged.push(match now { Some(now) if Some(now) != before => now.clone(), _ => row });
    }
    for row in current {
        if !seen.contains(&row.id) && baseline.get(row.id.as_str()).copied() != Some(row) {
            merged.push(row.clone());
        }
    }
    merged.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
    merged
}

pub fn list_sessions() -> Vec<SessionRow> {
    list_sessions_at(&sessions_root())
}

fn list_sessions_at(root: &Path) -> Vec<SessionRow> {
    let mut rows = Vec::new();
    collect(root, 0, &mut rows);
    rows = dedupe(rows);
    for row in rows.iter_mut().filter(|row| row.needs_title()) {
        if let Some(title) = crate::history::recover_session_title(&row.dir) { row.set_title(title); }
    }
    rows.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
    rows
}

pub fn ensure_new_session(id: &str, cwd: &Path, title: &str) -> Result<SessionRow, String> {
    ensure_new_session_at(&sessions_root(), id, cwd, title)
}

fn ensure_new_session_at(root: &Path, id: &str, cwd: &Path, title: &str) -> Result<SessionRow, String> {
    if id.is_empty() || id.len() > 128 || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')) {
        return Err("CLI 返回的会话编号无效".into());
    }
    let cwd = cwd.to_string_lossy();
    let dir = session_dirs_for_id_at(root, id).into_iter().max_by_key(|dir| session_dir_rank(dir, &cwd))
        .unwrap_or_else(|| root.join(session_group_name(&cwd)).join(id));
    let summary = dir.join("summary.json");
    if !summary.is_file() {
        let now = Utc::now().to_rfc3339();
        let data = serde_json::json!({
            "info": { "id": id, "cwd": cwd },
            "generated_title": title, "session_summary": title,
            "created_at": now, "updated_at": now, "last_active_at": now,
            "num_messages": 0, "num_chat_messages": 0
        });
        match crate::file_store::write_new_atomic(&summary, data.to_string().as_bytes()) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("无法保存新会话摘要：{error}")),
        }
    }
    let data = std::fs::read_to_string(&summary).map_err(|err| err.to_string())?;
    let mut data: Value = serde_json::from_str(&data).map_err(|err| err.to_string())?;
    let missing_title = ["generated_title", "session_summary"].iter()
        .all(|key| data[*key].as_str().is_none_or(|text| text.trim().is_empty()));
    let wrong_cwd = data.pointer("/info/cwd").and_then(Value::as_str) != Some(cwd.as_ref());
    if missing_title { data["generated_title"] = title.into(); data["session_summary"] = title.into(); }
    if wrong_cwd { data["info"]["cwd"] = Value::String(cwd.into_owned()); }
    if missing_title || wrong_cwd {
        crate::file_store::write_atomic(&summary, data.to_string().as_bytes()).map_err(|err| err.to_string())?;
    }
    row_from_summary_data(&summary, &data).ok_or("无法读取新会话摘要".into())
}

fn collect(dir: &Path, depth: u8, out: &mut Vec<SessionRow>) {
    if depth > MAX_SESSION_DIR_DEPTH {
        return;
    }
    let summary = dir.join("summary.json");
    if summary.is_file() {
        out.extend(row_from_summary(&summary));
        return;
    }
    if depth == MAX_SESSION_DIR_DEPTH { return; }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.ends_with(".sqlite") {
            continue;
        }
        let path = entry.path();
        let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
        if is_dir {
            collect(&path, depth + 1, out);
        }
    }
}

fn row_from_summary(file: &Path) -> Option<SessionRow> {
    let text = std::fs::read_to_string(file).ok()?;
    let data: Value = serde_json::from_str(&text).ok()?;
    row_from_summary_data(file, &data)
}

fn row_from_summary_data(file: &Path, data: &Value) -> Option<SessionRow> {
    if !is_user_visible(data) {
        return None;
    }
    let id = data.pointer("/info/id").and_then(Value::as_str)?.to_string();
    if id.is_empty() {
        return None;
    }
    let cwd = data
        .pointer("/info/cwd")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let summary_text = data
        .get("session_summary")
        .and_then(Value::as_str)
        .unwrap_or("");
    let fallback: String = id.chars().take(8).collect();
    let stored_title = title_from_summary(data);
    let title_source = if stored_title.trim().is_empty() { fallback.as_str() } else { stored_title };
    let title = collapse_ws(title_source);
    let summary: String = summary_text.chars().take(200).collect();
    let created_at = data
        .get("created_at")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let dir = file.parent().unwrap_or(Path::new("")).to_path_buf();
    let updated_at = conversation_activity(&dir).unwrap_or_else(|| created_at.clone());
    let model = data
        .get("current_model_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let effort = data
        .get("reasoning_effort")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    // CLI summaries store actual window sizes. The old desktop-only cap
    // represented early compaction at 256K, never an opt-in to 500K.
    let context_cap = data.get("context_window").and_then(Value::as_u64)
        .filter(|size| matches!(*size, crate::live_usage::CONTEXT_CAP_256K | crate::live_usage::CONTEXT_WINDOW_500K))
        .or_else(|| data.get("context_cap").and_then(Value::as_u64)
            .filter(|&size| size == crate::live_usage::CONTEXT_CAP_256K))
        .unwrap_or(0);
    let messages = data
        .get("num_chat_messages")
        .or_else(|| data.get("num_messages"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Some(SessionRow {
        id,
        cwd,
        title,
        summary,
        created_at,
        updated_at,
        model,
        effort,
        context_cap,
        messages,
        dir,
    })
}

fn is_user_visible(data: &Value) -> bool {
    let kind = data
        .get("session_kind")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if kind.starts_with("subagent") {
        return false;
    }
    let messages = data
        .get("num_chat_messages")
        .or_else(|| data.get("num_messages"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if messages == 0 {
        if let Some(created) = data.get("created_at").and_then(Value::as_str) {
            if let Some(created) = parse_time(created) {
                if Utc::now().signed_duration_since(created).num_minutes() > 30 {
                    return false;
                }
            }
        }
    }
    true
}

fn dedupe(rows: Vec<SessionRow>) -> Vec<SessionRow> {
    let mut best: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        let kept = best.entry(&row.id).or_insert(index);
        if *kept != index && session_dir_rank(&row.dir, &row.cwd) > session_dir_rank(&rows[*kept].dir, &rows[*kept].cwd) { *kept = index; }
    }
    let indices: std::collections::HashSet<_> = best.into_values().collect();
    rows.into_iter()
        .enumerate()
        .filter_map(|(index, row)| {
            indices.contains(&index).then_some(row)
        })
        .collect()
}

fn session_dir_rank(dir: &Path, cwd: &str) -> i32 {
    let mut rank = 0;
    if dir.join("chat_history.jsonl").is_file() {
        rank += 8;
    }
    if dir.join("updates.jsonl").is_file() {
        rank += 8;
    }
    if !cwd.is_empty() {
        if let Some(parent) = dir.parent().and_then(|path| path.file_name()) {
            if parent.to_string_lossy() == session_group_name(cwd) {
                rank += 2;
            }
        }
    }
    rank
}

/// Directory name Grok CLI 1.0.73 uses for one cwd.
/// `encodeURIComponent` leaves `! ' ( ) *` raw. The CLI percent-encodes them.
pub fn session_group_name(cwd: &str) -> String {
    let mut out = String::new();
    for ch in encode_uri_component(cwd).chars() {
        match ch {
            '!' => out.push_str("%21"),
            '\'' => out.push_str("%27"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '*' => out.push_str("%2A"),
            other => out.push(other),
        }
    }
    out
}

/// Session folders use encoded workspace paths on disk. Only their labels are decoded.
pub fn display_session_paths(text: &str) -> std::borrow::Cow<'_, str> {
    static GROUP: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)([\\/]\.grok[\\/]sessions[\\/])([a-z0-9_.~%-]*%[a-f0-9]{2}[a-z0-9_.~%-]*)([\\/])").unwrap()
    });
    if !text.contains('%') { return text.into(); }
    GROUP.replace_all(text, |parts: &regex::Captures<'_>| {
        let encoded = &parts[2];
        // The bucket uses URI-component encoding and encodes '+' and '&' as well.
        let decoded = url::form_urlencoded::parse(encoded.as_bytes()).next().map(|(path, _)| path);
        if let Some(path) = decoded.filter(|path| session_group_name(path).eq_ignore_ascii_case(encoded)) {
            format!("{}〈{path}〉{}", &parts[1], &parts[3])
        } else {
            parts[0].to_string()
        }
    })
}

fn encode_uri_component(input: &str) -> String {
    let mut out = String::new();
    for ch in input.chars() {
        if is_uri_unreserved(ch) {
            out.push(ch);
            continue;
        }
        let mut buf = [0u8; 4];
        for byte in ch.encode_utf8(&mut buf).as_bytes() {
            out.push('%');
            out.push(hex(byte >> 4));
            out.push(hex(byte & 0x0f));
        }
    }
    out
}

fn is_uri_unreserved(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '!' | '~' | '*' | '\'' | '(' | ')')
}

fn hex(nibble: u8) -> char {
    b"0123456789ABCDEF"[nibble as usize] as char
}

fn conversation_activity(dir: &Path) -> Option<String> {
    let file = dir.join("updates.jsonl");
    let text = read_tail(&file, 64 * 1024)?;
    if text.is_empty() {
        return None;
    }
    for line in text.lines().rev() {
        if let Some(iso) = activity_from_line(line) {
            return Some(iso);
        }
    }
    None
}

pub fn activity_from_line(line: &str) -> Option<String> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let packet: Value = serde_json::from_str(line).ok()?;
    let update = packet.pointer("/params/update")?;
    let kind = update
        .get("sessionUpdate")
        .or_else(|| update.get("type"))
        .and_then(Value::as_str)?;
    if !CONVERSATION_KINDS.contains(&kind) {
        return None;
    }
    event_time(&packet, Some(update))
}

fn event_time(packet: &Value, update: Option<&Value>) -> Option<String> {
    pick_time(packet).or_else(|| update.and_then(pick_time))
}

fn pick_time(value: &Value) -> Option<String> {
    for key in ["timestamp", "createdAt", "time"] {
        if let Some(found) = value.get(key).and_then(time_value) {
            return Some(found);
        }
    }
    if let Some(found) = value.pointer("/params/timestamp").and_then(time_value) {
        return Some(found);
    }
    value.pointer("/params/_meta/timestamp").and_then(time_value)
}

fn time_value(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        if let Some(parsed) = parse_time(text) {
            return Some(parsed.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
        }
        if let Ok(number) = text.parse::<f64>() {
            return iso_from_unix(number);
        }
        return None;
    }
    if let Some(number) = value.as_f64() {
        return iso_from_unix(number);
    }
    if let Some(number) = value.as_i64() {
        return iso_from_unix(number as f64);
    }
    None
}

fn iso_from_unix(number: f64) -> Option<String> {
    if !number.is_finite() {
        return None;
    }
    let millis = if number < 1e12 {
        (number * 1000.0) as i64
    } else {
        number as i64
    };
    let parsed = DateTime::<Utc>::from_timestamp_millis(millis)?;
    Some(parsed.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

pub fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    let text = text.trim();
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|value| value.with_timezone(&Utc))
}

fn collapse_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn read_tail(path: &Path, max_bytes: u64) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 {
        return Some(String::new());
    }
    let start = len.saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if start > 0 {
        if let Some(index) = text.find('\n') {
            text = text[index + 1..].to_string();
        } else {
            return Some(String::new());
        }
    }
    Some(text)
}

pub fn delete_session(id: &str) -> Result<(), String> {
    if id.is_empty() || id.contains(['/', '\\']) || id.contains("..") {
        return Err("会话编号不对".into());
    }
    let root = crate::paths::sessions_root();
    let dirs = session_dirs_for_id(id);
    if dirs.is_empty() {
        return Err("会话不存在".into());
    }
    let root_real = std::fs::canonicalize(&root).unwrap_or(root);
    for dir in dirs {
        let real = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if real == root_real || !real.starts_with(&root_real) {
            return Err("拒绝删除：路径不在会话目录内".into());
        }
        std::fs::remove_dir_all(&dir).map_err(|err| err.to_string())?;
    }
    Ok(())
}

fn session_dirs_for_id(id: &str) -> Vec<PathBuf> {
    session_dirs_for_id_at(&sessions_root(), id)
}

fn session_dirs_for_id_at(root: &Path, id: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let direct = root.join(id);
    if direct.join("summary.json").is_file() {
        out.push(direct);
    }
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(_) => return out,
    };
    for entry in entries.flatten() {
        if !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
            continue;
        }
        let dir = entry.path().join(id);
        if dir.join("summary.json").is_file() {
            out.push(dir);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_title_uses_the_first_phrase_and_keeps_unicode_whole() {
        assert_eq!(title_from_user_text("##  检查当前项目。再看结果"), Some("检查当前项目".into()));
        assert_eq!(title_from_user_text("Review the build report and write a brief summary"), Some("Review the build report and write a".into()));
        let prompt = format!("{}😀extra", "a".repeat(35));
        assert_eq!(title_from_user_text(&prompt), Some("a".repeat(35)));
        assert_eq!(title_from_user_text(" \n "), None);
    }

    #[test]
    fn session_title_recovery_uses_chat_or_events_and_preserves_saved_names() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("grok-title-index-{}-{unique}", std::process::id()));
        let chat = ensure_new_session_at(&root, "chat", &root, "新對話").unwrap();
        let events = ensure_new_session_at(&root, "events", &root, "New chat").unwrap();
        std::fs::write(chat.dir.join("chat_history.jsonl"), concat!(
            "{\"type\":\"user\",\"synthetic_reason\":\"goal\",\"content\":\"后台续接\"}\n",
            "{\"type\":\"user\",\"content\":\"<user_info>元数据</user_info><user_query>核对项目状态。后续</user_query>\"}\n",
        )).unwrap();
        std::fs::write(events.dir.join("updates.jsonl"), concat!(
            "{\"params\":{\"update\":{\"sessionUpdate\":\"user_message_chunk\",\"_meta\":{\"syntheticPrompt\":true},\"content\":{\"text\":\"后台继续\"}}}}\n",
            "{\"params\":{\"update\":{\"sessionUpdate\":\"user_message_chunk\",\"content\":{\"text\":\"检查\"}}}}\n",
            "{\"params\":{\"update\":{\"sessionUpdate\":\"user_message_chunk\",\"content\":{\"text\":\"工作目录。\"}}}}\n",
            "{\"params\":{\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"text\":\"完成\"}}}}\n",
        )).unwrap();
        let rows = list_sessions_at(&root);
        assert_eq!(rows.iter().find(|row| row.id == "chat").unwrap().title, "核对项目状态");
        assert_eq!(rows.iter().find(|row| row.id == "events").unwrap().title, "检查工作目录");
        crate::desktop::rename_session_title(&chat.dir, "A carefully chosen English session title").unwrap();
        let preserved = crate::desktop::save_automatic_session_title(&chat.dir, "chat", "another title").unwrap();
        assert_eq!(preserved, "A carefully chosen English session title");
        assert!(list_sessions_at(&root).iter().any(|row| row.id == "chat" && row.title == preserved));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn new_session_is_indexed_before_the_cli_saves_a_summary() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("grok-new-session-{}-{unique}", std::process::id()));
        let cwd = root.join("工作目录");
        let row = ensure_new_session_at(&root, "test-session", &cwd, "新对话").unwrap();
        assert_eq!(row.title, "新对话");
        assert_eq!(row.context_cap, 0);
        assert_eq!(row.cwd, cwd.to_string_lossy());
        let summary = row.dir.join("summary.json");
        let saved = row_from_summary(&summary).unwrap();
        assert_eq!(saved, row);
        assert_eq!(ensure_new_session_at(&root, "test-session", &cwd, "another title").unwrap(), row);
        let mut cli_summary: Value = serde_json::from_str(&std::fs::read_to_string(&summary).unwrap()).unwrap();
        cli_summary.as_object_mut().unwrap().remove("generated_title");
        cli_summary.as_object_mut().unwrap().remove("session_summary");
        cli_summary["current_model_id"] = "grok-4.7".into();
        std::fs::write(&summary, cli_summary.to_string()).unwrap();
        let row = ensure_new_session_at(&root, "test-session", &cwd, "新对话").unwrap();
        assert_eq!(row.title, "新对话");
        assert_eq!(row.model, "grok-4.7");
        assert_eq!(row_from_summary(&summary).unwrap(), row);
        let mut with_cap: Value = serde_json::from_str(&std::fs::read_to_string(&summary).unwrap()).unwrap();
        with_cap["context_cap"] = serde_json::json!(256_000);
        std::fs::write(&summary, with_cap.to_string()).unwrap();
        assert_eq!(row_from_summary(&summary).unwrap().context_cap, 256_000);
        with_cap["context_window"] = serde_json::json!(500_000);
        assert_eq!(row_from_summary_data(&summary, &with_cap).unwrap().context_cap, 500_000);
        with_cap["context_window"] = serde_json::json!(256_000);
        assert_eq!(row_from_summary_data(&summary, &with_cap).unwrap().context_cap, 256_000);
        with_cap["context_window"] = serde_json::json!(0);
        with_cap["context_cap"] = serde_json::json!(1);
        std::fs::write(&summary, with_cap.to_string()).unwrap();
        assert_eq!(row_from_summary(&summary).unwrap().context_cap, 0);
        std::fs::remove_file(summary).unwrap();
        std::fs::remove_dir(&row.dir).unwrap();
        std::fs::remove_dir(row.dir.parent().unwrap()).unwrap();
        std::fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn group_name_encodes_windows_parens() {
        assert_eq!(
            session_group_name(r"C:\Program Files (x86)"),
            "C%3A%5CProgram%20Files%20%28x86%29"
        );
    }

    #[test]
    fn activity_ignores_bookkeeping() {
        let line = r#"{"params":{"update":{"sessionUpdate":"background_tasks","timestamp":1700000000}}}"#;
        assert!(activity_from_line(line).is_none());
        let line = r#"{"params":{"update":{"sessionUpdate":"user_message_chunk","timestamp":1700000000}}}"#;
        let iso = activity_from_line(line).unwrap();
        assert!(iso.starts_with("2023-11-14"));
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::*;
    #[test]
    fn background_refresh_preserves_new_renamed_and_deleted_chats() {
        let row = |id: &str, title: &str| SessionRow { id: id.into(), title: title.into(), cwd: String::new(), summary: String::new(),
            created_at: String::new(), updated_at: String::new(), model: String::new(), effort: String::new(), context_cap: 0, messages: 0, dir: PathBuf::new() };
        let baseline = vec![row("a", "old"), row("b", "delete"), row("c", "unchanged")];
        let current = vec![row("a", "renamed"), row("c", "unchanged"), row("new", "created")];
        let loaded = vec![row("a", "old"), row("b", "delete"), row("c", "disk update"), row("external", "external")];
        let merged = merge_refresh(&current, &baseline, loaded);
        assert_eq!(merged.len(), 4);
        assert!(merged.iter().any(|row| row.id == "a" && row.title == "renamed"));
        assert!(merged.iter().any(|row| row.id == "c" && row.title == "disk update"));
        assert!(merged.iter().any(|row| row.id == "new"));
        assert!(!merged.iter().any(|row| row.id == "b"));
    }
}
