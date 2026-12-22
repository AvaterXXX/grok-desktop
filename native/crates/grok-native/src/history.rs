//! Port of the persisted and recovered timelines in `src/sessions.js`.
//! Loads complete recent turns and keeps user, thought, tool, and assistant rows.
//! Interjections stay. Other synthetic user rows are dropped.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use serde_json::Value;

#[path = "history_updates.rs"]
mod updates;
#[path = "history_snapshot.rs"]
mod snapshot;
pub(crate) use snapshot::HistorySnapshot;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum HistorySource { Chat, Updates }

impl HistorySource {
    fn file_name(self) -> &'static str {
        match self { Self::Chat => "chat_history.jsonl", Self::Updates => "updates.jsonl" }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub struct HistoryPosition { pub source: HistorySource, pub offset: u64 }

impl HistoryPosition {
    pub fn before(self, other: Self) -> bool { self.source == other.source && self.offset < other.offset }
    pub fn start(self) -> Self { Self { offset: 0, ..self } }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, serde::Serialize, serde::Deserialize)]
pub enum Role {
    User,
    Assistant,
    Thought,
    Tool,
    System,
    MediaGallery,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct FileEdit {
    pub name: String,
    pub path: String,
    pub key: String,
    pub add: u32,
    pub del: u32,
    pub known: bool,
    pub badge: String,
    pub hunks: Vec<crate::diff::Hunk>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ChatLine {
    pub source_offset: Option<HistoryPosition>,
    pub role: Role,
    #[serde(default)]
    pub interjection: bool,
    pub created_at: String,
    pub usage: Option<crate::live_usage::Measurement>,
    pub body: String,
    pub images: Vec<String>,
    #[serde(skip)]
    pub inline_images: Vec<std::sync::Arc<gpui::Image>>,
    pub files: Vec<String>,
    pub edit: Option<FileEdit>,
    pub tool_kind: String,
    pub tool_input: String,
    pub tool_output: String,
    pub tool_content: Value,
    pub tool_id: String,
    pub tool_status: String,
}

#[derive(Clone, Debug)]
pub struct HistoryView {
    pub lines: Vec<ChatLine>,
    pub truncated: bool,
}

/// Estimate retained allocations without serializing large tool payloads again.
pub fn disk_cache_bytes(lines: &[ChatLine]) -> usize {
    if lines.iter().any(|line| line.source_offset.is_none()) { return 0; }
    resident_bytes(lines)
}

pub fn resident_bytes(lines: &[ChatLine]) -> usize {
    fn json_allocated(value: &Value) -> usize {
        match value {
            Value::String(text) => text.capacity(),
            Value::Array(items) => items.capacity() * size_of::<Value>() + items.iter().map(json_allocated).sum::<usize>(),
            Value::Object(fields) => fields.iter().map(|(key, value)| {
                size_of::<(String, Value)>() + key.capacity() + json_allocated(value)
            }).sum(),
            _ => 0,
        }
    }
    lines.iter().map(|line| {
        let text = [&line.body, &line.created_at, &line.tool_kind, &line.tool_input, &line.tool_output,
            &line.tool_id, &line.tool_status].into_iter().map(String::capacity).sum::<usize>();
        let attachments = [&line.images, &line.files].into_iter().map(|files| {
            files.capacity() * size_of::<String>() + files.iter().map(String::capacity).sum::<usize>()
        }).sum::<usize>() + line.inline_images.iter().map(|img| img.bytes.capacity()).sum::<usize>();
        let edit = line.edit.as_ref().map_or(0, |edit| {
            edit.name.capacity() + edit.path.capacity() + edit.key.capacity() + edit.badge.capacity()
                + edit.hunks.capacity() * size_of::<crate::diff::Hunk>()
                + edit.hunks.iter().map(|hunk| hunk.text.capacity()).sum::<usize>()
        });
        size_of::<ChatLine>() + text + attachments + edit + json_allocated(&line.tool_content)
    }).sum()
}

pub fn cached_history_on_disk(dir: &Path, lines: &[ChatLine]) -> bool {
    let Some(last) = lines.last().and_then(|line| line.source_offset) else { return false; };
    lines.iter().all(|line| line.source_offset.is_some_and(|position| position.source == last.source))
        && dir.join(last.source.file_name()).metadata().is_ok_and(|file| file.is_file() && file.len() > last.offset)
}

const TAIL_BYTES: u64 = 1024 * 1024;
const TURN_CAP: usize = 8;

pub fn pages_for_cached_turns(lines: &[ChatLine]) -> usize {
    lines.iter().filter(|line| line.role == Role::User).count().div_ceil(TURN_CAP).max(1)
}

#[derive(Clone, Debug)]
pub struct QuestionMark { pub position: HistoryPosition, pub text: String }

pub fn question_preview(body: &str) -> String {
    let text = body.lines().map(str::trim).filter(|line| !line.is_empty()).take(4).collect::<Vec<_>>().join("\n");
    let mut units = 0;
    for (at, ch) in text.char_indices() {
        units += ch.len_utf16();
        if units > 280 { return format!("{}…", &text[..at]); }
    }
    text
}

/// The rail indexes the entire session without keeping tool output or decoding images.
pub fn question_marks(dir: &Path) -> Vec<QuestionMark> {
    question_marks_for(dir, None)
}

pub fn question_marks_for(dir: &Path, source: Option<HistorySource>) -> Vec<QuestionMark> {
    updates::history_index(dir, source).marks.clone()
}

pub fn load_history_from(dir: &Path, position: HistoryPosition) -> Result<HistoryView, String> {
    let mut file = File::open(dir.join(position.source.file_name())).map_err(|error| error.to_string())?;
    file.seek(SeekFrom::Start(position.offset)).map_err(|error| error.to_string())?;
    let mut text = String::new(); file.read_to_string(&mut text).map_err(|error| error.to_string())?;
    Ok(parse_source(dir, &text, position, position.offset > 0, None))
}

/// Keep current streaming text, tool states and local-only cards. Paging only
/// prepends rows that were not loaded; it never replaces the current suffix.
pub fn prepend_history(current: &mut Vec<ChatLine>, mut page: HistoryView) -> bool {
    let anchor = current.iter().find_map(|line| line.source_offset);
    page.lines.retain(|line| line.source_offset.is_some_and(|position| anchor.is_none_or(|anchor| position.before(anchor))));
    let changed = !page.lines.is_empty();
    page.lines.append(current); *current = page.lines;
    changed
}

pub fn load_history(dir: &Path) -> HistoryView {
    load_history_page(dir, 1)
}

pub fn load_history_page(dir: &Path, page: usize) -> HistoryView {
    let page = page.max(1);
    let factor = 1u64.checked_shl(page.saturating_sub(1).min(63) as u32).unwrap_or(u64::MAX);
    let bytes = TAIL_BYTES.checked_mul(factor).unwrap_or(u64::MAX);
    load_history_range(dir, bytes, Some(TURN_CAP.saturating_mul(page)))
}

pub fn load_all_history(dir: &Path) -> HistoryView {
    load_history_range(dir, u64::MAX, None)
}

/// Truncate the CLI context and the event stream used for replay and export.
pub fn rewind_last_user_turn(dir: &Path, expected: &ChatLine) -> Result<HistoryView, String> {
    let path = dir.join(HistorySource::Chat.file_name());
    let text = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
    let mut end = text.len();
    let latest = text.rsplit('\n').find_map(|line| {
        let start = end - line.len();
        end = start.saturating_sub(1);
        let row = serde_json::from_str::<Value>(line).ok()?;
        if row["type"].as_str().or_else(|| row["role"].as_str()) != Some("user") { return None; }
        let body = clean_user_text(&stored_user_text(&row)?);
        let interjection = row["synthetic_reason"].as_str() == Some("interjection");
        Some((start, body, row["prompt_index"].as_u64(), interjection))
    });
    let Some((cut, body, prompt_index, interjection)) = latest else { return Err("没有可撤回的历史消息".into()); };
    let same_body = body.trim() == expected.body.trim()
        || (expected.source_offset.is_none() && body.trim() == clean_user_text(&expected.body).trim());
    let same_position = expected.source_offset.filter(|pos| pos.source == HistorySource::Chat)
        .is_none_or(|pos| pos.offset == cut as u64);
    if !same_body || !same_position || interjection != expected.interjection {
        return Err("最新消息与会话历史不一致，请稍后再试".into());
    }

    let events_path = dir.join(HistorySource::Updates.file_name());
    let events = match std::fs::read_to_string(&events_path) {
        Ok(events) => events,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.to_string()),
    };
    let has_events = !events.trim().is_empty()
        || expected.source_offset.is_some_and(|pos| pos.source == HistorySource::Updates);
    if has_events {
        let event_cut = updates::rewind_event_cut(&events, &body, prompt_index, expected)?;
        crate::file_store::write_atomic(&events_path, &events.as_bytes()[..event_cut])
            .map_err(|error| error.to_string())?;
    }
    if let Err(error) = crate::file_store::write_atomic(&path, &text.as_bytes()[..cut]) {
        if has_events {
            crate::file_store::write_atomic(&events_path, events.as_bytes())
                .map_err(|restore| format!("{error}；恢复事件历史失败：{restore}"))?;
        }
        return Err(error.to_string());
    }
    Ok(load_history(dir))
}

fn load_history_range(dir: &Path, max_bytes: u64, turn_cap: Option<usize>) -> HistoryView {
    let index = updates::history_index(dir, None);
    if let Some(first) = turn_cap.and_then(|cap| index.marks.len().checked_sub(cap)).and_then(|at| index.marks.get(at)) {
        return load_history_from(dir, first.position).unwrap_or(HistoryView { lines: Vec::new(), truncated: true });
    }
    let file = dir.join(index.source.file_name());
    // Indexed turns may exceed the byte budget. Keep complete messages, including
    // a single large final response, so paging always has a persisted anchor.
    let max_bytes = if index.marks.is_empty() { max_bytes } else { u64::MAX };
    let Some((text, truncated_file, offset)) = read_tail_with_offset(&file, max_bytes) else {
        let mut lines = Vec::new(); attach_mentioned_assets(dir, &mut lines, false);
        return HistoryView { lines, truncated: false };
    };
    parse_source(dir, &text, HistoryPosition { source: index.source, offset }, truncated_file, turn_cap)
}

fn parse_source(dir: &Path, text: &str, position: HistoryPosition, truncated: bool, cap: Option<usize>) -> HistoryView {
    let cwd = std::fs::read(dir.join("summary.json")).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|v| v.pointer("/info/cwd").and_then(Value::as_str).map(std::path::PathBuf::from));
    let roots: Vec<&Path> = cwd.as_deref().into_iter().chain(std::iter::once(dir)).collect();
    let mut view = match position.source {
        HistorySource::Chat => parse_history(text, position.offset, truncated, cap, &roots),
        HistorySource::Updates => updates::parse_history(text, position.offset, truncated, cap, &roots),
    };
    if position.source == HistorySource::Chat && view.lines.iter().any(|line| line.created_at.is_empty()) {
        updates::enrich_timestamps(dir, &mut view.lines);
    }
    for line in &mut view.lines { if matches!(line.role, Role::User | Role::Assistant) { resolve_markdown_images(line, &roots); } }
    attach_mentioned_assets(dir, &mut view.lines, view.truncated);
    view
}

fn parse_history(text: &str, mut offset: u64, truncated_file: bool, turn_cap: Option<usize>, roots: &[&Path]) -> HistoryView {
    let mut lines = Vec::new();
    let mut tools: HashMap<String, usize> = HashMap::new();
    for text in text.split_inclusive('\n') {
        if let Ok(row) = serde_json::from_str::<Value>(text) {
            let before = lines.len();
            apply_row(&row, &mut lines, &mut tools, roots);
            for line in &mut lines[before..] { line.source_offset = Some(HistoryPosition { source: HistorySource::Chat, offset }); }
        }
        offset += text.len() as u64;
    }
    let trimmed = turn_cap.is_some_and(|cap| trim_to_recent_turns(&mut lines, cap));
    let truncated = truncated_file || trimmed;
    HistoryView { lines, truncated }
}

fn apply_row(row: &Value, lines: &mut Vec<ChatLine>, tools: &mut HashMap<String, usize>, roots: &[&Path]) {
    let before = lines.len();
    let kind = row
        .get("type")
        .or_else(|| row.get("role"))
        .and_then(Value::as_str)
        .unwrap_or("");
    match kind {
        "system" => {}
        "user" => {
            let Some(stored) = stored_user_text(row) else { return; };
            let (text, files) = clean_user_input(&stored);
            let mut line = chat_line(Role::User, text, row.get("content"), roots);
            line.interjection = row["synthetic_reason"].as_str() == Some("interjection");
            line.files = files;
            if !line.body.is_empty() || !line.images.is_empty() || !line.inline_images.is_empty() || !line.files.is_empty() {
                lines.push(line);
            }
        }
        "reasoning" | "thought" => {
            let text = reasoning_text(row);
            if text.is_empty() {
                return;
            }
            if let Some(last) = lines.last_mut() {
                if last.role == Role::Thought {
                    if !last.body.ends_with(&text) {
                        if !last.body.is_empty() && !last.body.ends_with(' ') { last.body.push_str("\n\n"); }
                        last.body.push_str(&text);
                    }
                    return;
                }
            }
            lines.push(chat_line(Role::Thought, text, row.get("content"), roots));
        }
        "assistant" | "model" => {
            let text = extract_text(row.get("content"));
            let line = chat_line(Role::Assistant, text, row.get("content"), roots);
            if !line.body.trim().is_empty() || !line.images.is_empty() || !line.inline_images.is_empty() {
                lines.push(line);
            }
            if let Some(Value::Array(calls)) = row.get("tool_calls") {
                for call in calls {
                    let name = call
                        .get("name")
                        .or_else(|| call.get("toolName"))
                        .or_else(|| call.pointer("/function/name"))
                        .and_then(Value::as_str)
                        .unwrap_or("工具");
                    let id = call
                        .get("id")
                        .or_else(|| call.get("tool_call_id"))
                        .or_else(|| call.get("toolCallId"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let mut line = bare(Role::Tool, name.to_string());
                    line.edit = file_edit_from_call(name, call);
                    line.tool_kind = name.to_string();
                    line.tool_input = tool_input_json(call);
                    line.tool_content = call.get("content").cloned().unwrap_or(Value::Null);
                    line.tool_id = id.clone();
                    line.tool_status = call.get("status").and_then(Value::as_str).unwrap_or("completed").to_string();
                    lines.push(line);
                    if !id.is_empty() {
                        tools.insert(id, lines.len() - 1);
                    }
                    append_tool_images(lines, call.get("content"), roots);
                }
            }
        }
        "tool_result" | "tool" => {
            let id = row
                .get("tool_call_id")
                .or_else(|| row.get("toolCallId"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let output = saved_tool_output(row);
            if let Some(index) = tools.get(id).copied().filter(|_| !id.is_empty()) {
                if let Some(line) = lines.get_mut(index) {
                    if !output.is_empty() {
                        line.tool_output = output;
                    }
                    line.tool_status = saved_tool_status(row).to_string();
                    if let Some(content) = row.get("content").filter(|value| value.as_array().is_some_and(|items| items.iter().any(|item| item["type"] == "diff")) || value["type"] == "diff") {
                        line.tool_content = content.clone();
                    }
                    line.edit = file_edit_from_call(&line.tool_kind, &serde_json::json!({"id":line.tool_id,
                        "input":line.tool_input, "content":line.tool_content, "status":line.tool_status}));
                }
            } else if !output.is_empty() {
                let detail = first_line(&output, 80);
                let mut line = bare(Role::Tool, detail);
                line.tool_output = output;
                line.tool_status = saved_tool_status(row).to_string();
                lines.push(line);
            }
            append_tool_images(lines, row.get("content"), roots);
        }
        _ => {}
    }
    let timestamp = row.get("created_at").or_else(|| row.get("createdAt")).or_else(|| row.get("timestamp"));
    let stamp = timestamp.and_then(Value::as_str).map(str::to_string).or_else(|| timestamp.and_then(Value::as_f64)
        .and_then(|n| chrono::DateTime::from_timestamp_millis(if n < 1e12 { (n * 1000.) as i64 } else { n as i64 }))
        .map(|time| time.to_rfc3339())).unwrap_or_default();
    for line in &mut lines[before..] { line.created_at = stamp.clone(); }
}

fn reasoning_text(row: &Value) -> String {
    let summary = match row.get("summary") {
        Some(Value::String(text)) => text.trim().to_string(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| {
                item.as_str()
                    .or_else(|| item.get("text").and_then(Value::as_str))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    let mut best = summary;
    for candidate in [
        extract_text(row.get("content")),
        row.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
        row.get("thinking").and_then(Value::as_str).unwrap_or("").to_string(),
    ] {
        if candidate.trim().len() > best.trim().len() {
            best = candidate;
        }
    }
    best.trim().to_string()
}

fn extract_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|block| {
                if let Some(text) = block.as_str() {
                    return Some(text.to_string());
                }
                block.get("text").and_then(Value::as_str).map(str::to_string)
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

pub fn clean_user_text(text: &str) -> String {
    clean_user_input(text).0
}

pub(super) fn stored_user_text(row: &Value) -> Option<String> {
    let synthetic = row["synthetic_reason"].as_str().unwrap_or("");
    if !matches!(synthetic, "" | "interjection") { return None; }
    let content = &row["content"];
    let text = extract_text(Some(content));
    // Grok can save its bootstrap context under type "user" without a prompt index.
    // Require the whole envelope so a real prompt that quotes a rules tag still shows.
    let single_text = content.is_string() || content.as_array()
        .is_some_and(|parts| matches!(parts.as_slice(), [part] if part["type"].as_str() == Some("text")));
    if synthetic.is_empty() && row["prompt_index"].is_null() && single_text && is_session_rules_context(&text) {
        return None;
    }
    Some(text)
}

fn is_session_rules_context(text: &str) -> bool {
    const PREFIX: &str = "<user_info>";
    let text = text.trim();
    if !text.get(..PREFIX.len()).is_some_and(|start| start.eq_ignore_ascii_case(PREFIX)) {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    lower.split_once("</user_info>").and_then(|(_, rest)| rest.trim().strip_prefix("<rules>"))
        .and_then(|rules| rules.strip_suffix("</rules>"))
        .is_some_and(|rules| rules.split_once("<user_rules").is_some_and(|(_, rest)| {
            (rest.starts_with('>') || rest.starts_with(char::is_whitespace)) && rest.contains("</user_rules>")
        }))
}

/// Recover placeholders from stored messages without loading media or the full timeline.
pub fn recover_session_title(dir: &Path) -> Option<String> {
    title_history_rows(dir, HistorySource::Chat).find_map(|row| {
        if row["type"].as_str().or_else(|| row["role"].as_str()) != Some("user") {
            return None;
        }
        let text = clean_user_text(&stored_user_text(&row)?);
        crate::sessions::title_from_user_text(&text)
    }).or_else(|| updates::recover_session_title(dir))
}

fn title_history_rows(dir: &Path, source: HistorySource) -> impl Iterator<Item = Value> {
    const TITLE_SCAN_BYTES: u64 = 1024 * 1024;
    File::open(dir.join(source.file_name())).ok().into_iter()
        .flat_map(|file| BufReader::new(file.take(TITLE_SCAN_BYTES)).split(b'\n'))
        .map_while(Result::ok)
        .filter_map(|row| serde_json::from_slice(&row).ok())
}

/// Search the same recent history window used by the Electron sidebar.
pub fn search_history(dir: &Path, query: &str) -> Option<String> {
    let (text, _) = read_tail(&dir.join("chat_history.jsonl"), 1536 * 1024)?;
    for line in text.lines() {
        let Ok(row) = serde_json::from_str::<Value>(line) else { continue; };
        let role = row.get("type").or_else(|| row.get("role")).and_then(Value::as_str).unwrap_or("");
        if matches!(role, "system" | "tool" | "tool_result") { continue; }
        let body = if role == "user" {
            let Some(stored) = stored_user_text(&row) else { continue; };
            clean_user_text(&stored)
        } else {
            extract_text(row.get("content"))
        };
        let Some(at) = body.to_lowercase().find(query) else { continue; };
        let mut start = at.saturating_sub(48).min(body.len());
        let mut end = (at + query.len() + 100).min(body.len());
        while start > 0 && !body.is_char_boundary(start) { start -= 1; }
        while end < body.len() && !body.is_char_boundary(end) { end += 1; }
        let excerpt = body[start..end].split_whitespace().collect::<Vec<_>>().join(" ");
        return Some(format!("{}{}{}", if start > 0 { "…" } else { "" }, excerpt, if end < body.len() { "…" } else { "" }));
    }
    None
}

fn clean_user_input(text: &str) -> (String, Vec<String>) {
    let mut body = extract_user_query(text).unwrap_or_else(|| text.to_string());
    body = strip_block(&body, "<user_info>", "</user_info>");
    body = strip_system_reminders(&body);
    let (body, files) = crate::attachments::split_attached_files(&body);
    (crate::markdown::compact_blank_lines(&strip_tags(&body)), files)
}

fn extract_user_query(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let start = lower.find("<user_query>")?;
    let from = start + "<user_query>".len();
    let end = lower[from..].find("</user_query>")?;
    Some(text[from..from + end].to_string())
}

fn strip_block(text: &str, open: &str, close: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let open_l = open.to_ascii_lowercase();
    let close_l = close.to_ascii_lowercase();
    let mut out = String::new();
    let mut index = 0;
    while let Some(rel) = lower[index..].find(&open_l) {
        let start = index + rel;
        out.push_str(&text[index..start]);
        let after = start + open_l.len();
        if let Some(end_rel) = lower[after..].find(&close_l) {
            index = after + end_rel + close_l.len();
        } else {
            index = text.len();
            break;
        }
    }
    out.push_str(&text[index..]);
    out
}

fn strip_system_reminders(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::new();
    let mut index = 0;
    while index < text.len() {
        let rest = &lower[index..];
        let hyphen = rest.find("<system-reminder");
        let underscore = rest.find("<system_reminder");
        let rel = match (hyphen, underscore) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let Some(rel) = rel else {
            out.push_str(&text[index..]);
            break;
        };
        let start = index + rel;
        out.push_str(&text[index..start]);
        let Some(tag_end) = lower[start..].find('>') else {
            break;
        };
        let after = start + tag_end + 1;
        let close_hyphen = lower[after..].find("</system-reminder>");
        let close_under = lower[after..].find("</system_reminder>");
        let close = match (close_hyphen, close_under) {
            (Some(a), Some(b)) if a <= b => (a, "</system-reminder>".len()),
            (Some(_a), Some(b)) => (b, "</system_reminder>".len()),
            (Some(a), None) => (a, "</system-reminder>".len()),
            (None, Some(b)) => (b, "</system_reminder>".len()),
            (None, None) => break,
        };
        index = after + close.0 + close.1;
    }
    out
}

fn strip_tags(text: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '<' {
            let next = chars.get(index + 1).copied();
            let name_at = if next == Some('/') { index + 2 } else { index + 1 };
            if chars.get(name_at).map(|ch| ch.is_ascii_alphabetic() || *ch == '_').unwrap_or(false)
            {
                if let Some(end) = chars[name_at..].iter().position(|ch| *ch == '>') {
                    out.push(' ');
                    index = name_at + end + 1;
                    continue;
                }
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

fn trim_to_recent_turns(lines: &mut Vec<ChatLine>, turn_cap: usize) -> bool {
    let users: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.role == Role::User)
        .map(|(index, _)| index)
        .collect();
    if users.len() <= turn_cap {
        return false;
    }
    let start = users[users.len() - turn_cap];
    let kept = lines.split_off(start);
    *lines = kept;
    true
}

pub(super) fn bare(role: Role, body: String) -> ChatLine {
    ChatLine {
        interjection: false,
        source_offset: None, role,
        created_at: String::new(),
        usage: None,
        body,
        images: Vec::new(),
        inline_images: Vec::new(),
        files: Vec::new(),
        edit: None,
        tool_kind: String::new(),
        tool_input: String::new(),
        tool_output: String::new(), tool_content: serde_json::Value::Null,
        tool_id: String::new(),
        tool_status: String::new(),
    }
}

fn saved_tool_status(row: &Value) -> &str {
    if row.get("isError").or_else(|| row.get("is_error")).and_then(Value::as_bool) == Some(true) {
        "failed"
    } else {
        row.get("status").and_then(Value::as_str).unwrap_or("completed")
    }
}

fn tool_input_json(call: &Value) -> String {
    let Some(raw) = call
        .get("arguments")
        .or_else(|| call.get("input"))
        .or_else(|| call.pointer("/function/arguments"))
    else {
        return String::new();
    };
    let text = raw.as_str().map(str::to_owned).unwrap_or_else(|| raw.to_string());
    if text.chars().count() > 8000 {
        text.chars().take(8000).collect()
    } else {
        text
    }
}

fn saved_tool_output(row: &Value) -> String {
    if let Some(raw) = row.get("rawOutput") {
        let text = crate::tools::compact_output(raw, usize::MAX);
        if !text.trim().is_empty() {
            return text;
        }
    }
    row.get("content").map(|value| crate::tools::compact_output(value, usize::MAX)).unwrap_or_default()
}

fn chat_line(role: Role, body: String, content: Option<&Value>, roots: &[&Path]) -> ChatLine {
    let mut line = ChatLine {
        interjection: false,
        source_offset: None, role,
        body,
        images: Vec::new(),
        created_at: String::new(),
        usage: None,
        inline_images: Vec::new(),
        files: Vec::new(),
        edit: None,
        tool_kind: String::new(),
        tool_input: String::new(),
        tool_output: String::new(), tool_content: serde_json::Value::Null,
        tool_id: String::new(),
        tool_status: String::new(),
    };
    if let Some(content) = content { for item in crate::media::extract(content, roots) { merge_media(&mut line, item); } }
    line
}

fn append_tool_images(lines: &mut Vec<ChatLine>, content: Option<&Value>, roots: &[&Path]) {
    let Some(content) = content else { return; };
    let items = crate::media::extract(content, roots);
    if items.is_empty() { return; }
    if !lines.last().is_some_and(|line| line.role == Role::Assistant) { lines.push(bare(Role::Assistant, String::new())); }
    if let Some(line) = lines.last_mut() { for item in items { merge_media(line, item); } }
}

pub(super) fn merge_media(line: &mut ChatLine, media: crate::media::Media) {
    match media {
        crate::media::Media::Path(path) => if !line.images.contains(&path) { line.images.push(path); },
        crate::media::Media::Image(image) => if !line.inline_images.iter().any(|old| old.id() == image.id()) { line.inline_images.push(image); },
    }
}

/// Code examples and unresolved image references remain verbatim. Only strip the
/// syntax when the same message receives a usable preview source.
pub fn resolve_markdown_images(line: &mut ChatLine, roots: &[&Path]) {
    if !line.body.contains("![") { return; }
    static TOKENS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(
        r"`[^`\n]*`|!\[[^\]\n]*\]\((<[^>\n]+>|(?:[^()\n]|\([^()\n]*\))+)\)").unwrap());
    let mut found = Vec::new(); let mut output = String::new(); let mut fenced = false;
    for row in line.body.split_inclusive('\n') {
        if row.trim_start_matches(' ').starts_with("```") && row.len() - row.trim_start_matches(' ').len() <= 3 { fenced = !fenced; output.push_str(row); continue; }
        if fenced { output.push_str(row); continue; }
        let mut start = 0;
        for caps in TOKENS.captures_iter(row) {
            let token = caps.get(0).unwrap();
            let Some(raw) = caps.get(1) else { continue; };
            if row[..token.start()].ends_with('\\') { continue; }
            if let Some(media) = crate::media::reference(raw.as_str().trim_matches(['<','>']), roots) {
                output.push_str(&row[start..token.start()]); start = token.end(); found.push(media);
            }
        }
        output.push_str(&row[start..]);
    }
    if !found.is_empty() { line.body = output; for media in found { merge_media(line, media); } }
}

fn attach_mentioned_assets(dir: &Path, lines: &mut Vec<ChatLine>, truncated: bool) {
    let mut found = Vec::new();
    for sub in ["assets", "images"] {
        let Ok(entries) = std::fs::read_dir(dir.join(sub)) else {
            continue;
        };
        for entry in entries.flatten().take(60) {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if !crate::media::image_extension(&path) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() || meta.len() < 32 || meta.len() > 12_000_000 {
                continue;
            }
            let mtime = meta.modified().ok().and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map(|t| t.as_millis() as i64);
            found.push((mtime, path.display().to_string(), name));
        }
    }
    found.sort_by(|a,b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    if !truncated && lines.is_empty() && !found.is_empty() {
        let mut gallery = bare(Role::MediaGallery, String::new()); gallery.images = found.into_iter().map(|(_,path,_)| path).collect();
        lines.push(gallery); return;
    }
    let users: Vec<_> = lines.iter().enumerate().filter(|(_,line)| line.role == Role::User)
        .map(|(i,line)| (i, crate::time_format::parse_instant(&line.created_at).map(|t| t.timestamp_millis()))).collect();
    for (mtime, path, name) in found {
        if lines.iter().any(|line| line.images.iter().any(|p| Path::new(p) == Path::new(&path))) { continue; }
        let named = users.iter().find(|(i,_)| lines[*i].body.contains(&name));
        let timed = mtime.and_then(|ms| users.iter().rev().find(|(_,at)| at.is_some_and(|t| t <= ms + 2000)));
        // An older screenshot must not be assigned to the first row of a partial page.
        if let Some(&(i,_)) = named.or(timed).or_else(|| if truncated { None } else { users.first() }) { lines[i].images.push(path); }
    }
}

pub fn file_edit_from_call(tool_name: &str, call: &Value) -> Option<FileEdit> {
    let raw = call
        .get("arguments")
        .or_else(|| call.get("input"))
        .or_else(|| call.pointer("/function/arguments")).unwrap_or(&Value::Null);
    let raw_input = match raw {
        Value::String(text) => serde_json::from_str::<Value>(text).unwrap_or(Value::Null),
        other => other.clone(),
    };
    let id = call
        .get("id")
        .or_else(|| call.get("tool_call_id"))
        .or_else(|| call.get("toolCallId"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let message = serde_json::json!({
        "title": tool_name,
        "kindName": tool_name,
        "status": call.get("status").and_then(Value::as_str).unwrap_or("completed"),
        "toolCallId": id,
        "rawInput": raw_input,
        "content": call.get("content"),
    });
    let change = crate::diff::build_history_file_change(&message, "")?;
    let key_src = if change.relative_path.is_empty() { change.path.as_str() } else { change.relative_path.as_str() };
    Some(FileEdit {
        name: crate::diff::diff_path_label(&change),
        path: key_src.to_string(),
        key: crate::diff::normalize_diff_path(key_src),
        add: change.stats.added,
        del: change.stats.deleted,
        known: !change.stats_unknown,
        badge: crate::diff::summary_badge(&change.title),
        hunks: change.hunks,
    })
}

fn first_line(text: &str, max_chars: usize) -> String {
    let line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim();
    truncate(line, max_chars)
}

fn truncate(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let head: String = text.chars().take(max_chars).collect();
    format!("{head}\n…")
}

pub(crate) fn read_tail(path: &Path, max_bytes: u64) -> Option<(String, bool)> {
    read_tail_with_offset(path, max_bytes).map(|(text, truncated, _)| (text, truncated))
}

fn read_tail_with_offset(path: &Path, max_bytes: u64) -> Option<(String, bool, u64)> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 {
        return Some((String::new(), false, 0));
    }
    let start = len.saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let mut offset = start;
    let mut truncated = start > 0;
    if start > 0 {
        if let Some(index) = bytes.iter().position(|byte| *byte == b'\n') {
            offset += (index + 1) as u64;
            bytes.drain(..=index);
        } else {
            return Some((String::new(), true, len));
        }
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if text.len() as u64 > max_bytes {
        truncated = true;
    }
    Some((text, truncated, offset))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_search_finds_conversation_text_without_matching_tool_results() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-native-search-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("chat_history.jsonl");
        std::fs::write(&path, concat!(
            "{\"type\":\"tool_result\",\"content\":\"secret-sentinel\"}\n",
            "{\"type\":\"user\",\"content\":\"<user_query>这是要搜索的对话内容</user_query>\"}\n",
            "{\"type\":\"assistant\",\"content\":\"Another Example\"}\n"
        )).unwrap();
        assert!(search_history(&dir, "搜索").unwrap().contains("搜索"));
        assert!(search_history(&dir, "another example").is_some());
        assert!(search_history(&dir, "secret-sentinel").is_none());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn user_query_is_kept_and_wrappers_drop() {
        let raw = "<user_info>\nOS\n</user_info>\n<user_query>\n你好\n</user_query>";
        assert_eq!(clean_user_text(raw), "你好");
    }

    #[test]
    fn stored_rules_context_is_hidden_from_history_search_and_title() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-history-rules-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("chat_history.jsonl");
        let envelope = "<user_info>OS</user_info>\n<rules>\n<user_rules description=\"示例规则\">初始化规则标记</user_rules>\n</rules>";
        let question = "请帮我整理笔记";
        let bootstrap = serde_json::json!({"type":"user","content":[{"type":"text","text":envelope}]});
        let sent = serde_json::json!({"type":"user","prompt_index":0,"content":format!("{envelope}\n<user_query>{question}</user_query>")});
        let history = format!("{bootstrap}\n{sent}\n");
        std::fs::write(&path, &history).unwrap();

        let view = load_history(&dir);
        assert_eq!(view.lines.len(), 1);
        assert_eq!(view.lines[0].body, question);
        let marks = question_marks(&dir);
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].text, question);
        assert_eq!(recover_session_title(&dir).as_deref(), Some(question));
        assert!(search_history(&dir, "初始化规则标记").is_none());
        assert_eq!(search_history(&dir, question).as_deref(), Some(question));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), history);

        let quoted = serde_json::json!({"type":"user","prompt_index":1,"content":envelope});
        assert_eq!(stored_user_text(&quoted).as_deref(), Some(envelope));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn synthetic_user_rows_drop_except_interjection() {
        let mut lines = Vec::new();
        let mut tools = HashMap::new();
        let row: Value = serde_json::from_str(
            r#"{"type":"user","synthetic_reason":"goal","content":[{"type":"text","text":"<user_query>x</user_query>"}]}"#,
        )
        .unwrap();
        apply_row(&row, &mut lines, &mut tools, &[]);
        assert!(lines.is_empty());
        let row: Value = serde_json::from_str(
            r#"{"type":"user","synthetic_reason":"interjection","content":[{"type":"text","text":"<user_query>接着说</user_query>"}]}"#,
        )
        .unwrap();
        apply_row(&row, &mut lines, &mut tools, &[]);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].body, "接着说");
        assert!(lines[0].interjection);
    }

    #[test]
    fn tool_output_stays_off_the_name() {
        let mut lines = Vec::new();
        let mut tools = HashMap::new();
        let row: Value = serde_json::from_str(
            r#"{"type":"assistant","content":"","tool_calls":[{"id":"t1","name":"run_terminal_command","arguments":"{}"}]}"#,
        )
        .unwrap();
        apply_row(&row, &mut lines, &mut tools, &[]);
        let row: Value = serde_json::from_str(
            r#"{"type":"tool_result","tool_call_id":"t1","content":"映像名称                       PID 会话名              会话#       内存使用\ngrok-native.exe               44848 Console                    1     93,360 K"}"#,
        )
        .unwrap();
        apply_row(&row, &mut lines, &mut tools, &[]);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].body, "run_terminal_command");
        assert!(lines[0].edit.is_none());
        assert!(lines[0].tool_output.contains("grok-native.exe"));
    }

    #[test]
    fn search_replace_becomes_a_file_chip() {
        let mut lines = Vec::new();
        let mut tools = HashMap::new();
        let row: Value = serde_json::from_str(
            r#"{"type":"assistant","content":"改好了","tool_calls":[{"id":"e1","name":"search_replace","arguments":{"path":"src/input.rs","old_string":"a\nb","new_string":"a\nb\nc"}}]}"#,
        )
        .unwrap();
        apply_row(&row, &mut lines, &mut tools, &[]);
        assert_eq!(lines[0].body, "改好了");
        let edit = lines[1].edit.as_ref().unwrap();
        assert_eq!(edit.name, "src/input.rs");
        assert_eq!(edit.add, 1);
        assert_eq!(edit.del, 0);
        assert!(edit.known);
        assert_eq!(edit.badge, "search_replace");
    }

    #[test]
    fn file_chip_counts_like_line_diff() {
        let mut lines = Vec::new();
        let mut tools = HashMap::new();
        let row = serde_json::json!({
            "type": "assistant",
            "content": "",
            "tool_calls": [{
                "id": "e2",
                "name": "search_replace",
                "arguments": {
                    "path": "src/a.txt",
                    "old_string": "line1\nline2\nline3",
                    "new_string": "line3\nline1\nline2"
                }
            }]
        });
        apply_row(&row, &mut lines, &mut tools, &[]);
        let edit = lines[0].edit.as_ref().unwrap();
        assert_eq!(edit.add, 1);
        assert_eq!(edit.del, 1);
        assert_eq!(edit.name, "src/a.txt");
    }

    #[test]
    fn recent_turns_keep_the_question_ahead_of_the_tools() {
        let mut lines = Vec::new();
        for index in 0..12 {
            lines.push(bare(Role::User, format!("问{index}")));
            lines.push(bare(Role::Assistant, format!("答{index}")));
            for tool in 0..30 {
                lines.push(bare(Role::Tool, format!("grep{tool}")));
            }
        }
        assert!(trim_to_recent_turns(&mut lines, TURN_CAP));
        assert_eq!(lines[0].body, "问4");
        assert!(lines.iter().any(|line| line.body == "答11"));
        assert!(!lines.iter().any(|line| line.body == "问3"));
    }

    #[test]
    fn rewind_checks_selected_turn_and_preserves_earlier_history() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-rewind-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap(); let file = dir.join("chat_history.jsonl");
        let earlier = "{\"type\":\"user\",\"content\":\"first\",\"created_at\":\"2026-11-16T01:00:00Z\"}\n{\"type\":\"assistant\",\"content\":\"answer\"}\n";
        let original = format!("{earlier}{{\"type\":\"user\",\"content\":\"最后一个问题\"}}\n{{\"type\":\"user\",\"synthetic_reason\":\"goal_resume\",\"content\":\"continue\"}}\n{{\"type\":\"assistant\",\"content\":\"done\"}}\n");
        std::fs::write(&file, &original).unwrap();
        assert!(rewind_last_user_turn(&dir, &bare(Role::User, "not persisted".into())).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
        let view = rewind_last_user_turn(&dir, &bare(Role::User, "最后一个问题".into())).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), earlier);
        assert_eq!(view.lines.len(), 2); assert_eq!(view.lines[0].created_at, "2026-11-16T01:00:00Z");
        std::fs::remove_file(file).unwrap(); std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn earlier_pages_and_full_messages_remain_available() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-history-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("chat_history.jsonl");
        let long_answer = "完整内容".repeat(600);
        let mut data = String::new();
        for index in 0..12 {
            data.push_str(&format!("{}\n", serde_json::json!({ "type": "user", "content": format!("question {index}") })));
            data.push_str(&format!("{}\n", serde_json::json!({ "type": "assistant", "content": if index == 11 { &long_answer } else { "answer" } })));
        }
        std::fs::write(&file, data).unwrap();
        let recent = load_history(&dir);
        assert!(recent.truncated);
        assert_eq!(recent.lines.first().unwrap().body, "question 4");
        assert_eq!(recent.lines.last().unwrap().body, long_answer);
        let earlier = load_history_page(&dir, 2);
        assert!(!earlier.truncated);
        assert_eq!(earlier.lines.first().unwrap().body, "question 0");
        assert_eq!(load_all_history(&dir).lines.len(), 24);
        let marks = question_marks(&dir);
        assert_eq!(marks.len(), 12);
        assert_eq!(marks[0].text, "question 0");
        let mut current = recent.lines;
        current.last_mut().unwrap().body.push_str(" LIVE");
        current.push(bare(Role::System, "local usage card".into()));
        let from_first = load_history_from(&dir, marks[0].position).unwrap();
        assert!(prepend_history(&mut current, from_first));
        assert_eq!(current.len(), 25);
        assert_eq!(current[0].source_offset, Some(marks[0].position));
        assert!(current[23].body.ends_with(" LIVE"));
        assert_eq!(current[24].body, "local usage card");
        assert!(!prepend_history(&mut current, load_all_history(&dir)));
        let middle = load_history_from(&dir, marks[3].position).unwrap();
        assert_eq!(middle.lines[0].body, "question 3");
        assert_eq!(middle.lines[0].source_offset, Some(marks[3].position));
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
