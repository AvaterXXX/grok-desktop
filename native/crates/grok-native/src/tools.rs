//! Port of `renderer/tool-presentation.js`.
//! Named streams `stdout`, `stderr`, and `output` are UTF-8 byte lists.
//! Other integer arrays stay numbers. `0` and `false` stay visible.

use serde_json::{Map, Value};

const PREVIEW_LENGTH: usize = 96;
const BYTE_CAP: usize = 65536;
const STREAMS: [&str; 3] = ["stdout", "stderr", "output"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffStatus {
    pub value: String,
    pub running: bool,
    pub done: bool,
    pub failed: bool,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolActivity {
    pub running: bool,
    pub title: String,
    pub line: String,
    pub sub: String,
    pub verb: String,
    pub target: String,
    pub emoji: String,
}

fn pick(locale: &str, en_text: &str, zh_text: &str) -> String {
    if locale == "en" { en_text.to_string() } else { zh_text.to_string() }
}

pub fn looks_like_compact(raw: &str) -> bool {
    let value = raw.to_lowercase();
    if value.contains("正在压缩上下文") {
        return true;
    }
    if value.contains("压缩上下文") || value.contains("压缩历史") || value.contains("压缩对话") || value.contains("压缩记忆") {
        return true;
    }
    has_affixed(&value, "session", "compact")
        || has_affixed(&value, "context", "compact")
        || word_then_ws(&value, "compact", &["ing", "ion", "ed"], "context")
        || slash_word(&value, "/compact")
        || optional_the(&value, "compress", &["ing", "ed"], "context")
        || optional_the(&value, "summariz", &["e", "ing", "ed"], "context")
}

fn has_affixed(text: &str, left: &str, right: &str) -> bool {
    let mut start = 0;
    while let Some(rel) = text[start..].find(left) {
        let after = start + rel + left.len();
        let rest = text[after..].strip_prefix(['-', '_']).unwrap_or(&text[after..]);
        if rest.starts_with(right) {
            return true;
        }
        start = start + rel + left.len();
        if start >= text.len() {
            break;
        }
    }
    false
}

fn word_then_ws(text: &str, stem: &str, tails: &[&str], next: &str) -> bool {
    let mut start = 0;
    while let Some(rel) = text[start..].find(stem) {
        let after = start + rel + stem.len();
        let mut rest = &text[after..];
        for tail in tails {
            if let Some(stripped) = rest.strip_prefix(tail) {
                rest = stripped;
                break;
            }
        }
        let trimmed = rest.trim_start_matches(|ch: char| ch.is_whitespace());
        if trimmed.len() != rest.len() && trimmed.starts_with(next) {
            return true;
        }
        start = after;
    }
    false
}

fn optional_the(text: &str, stem: &str, tails: &[&str], next: &str) -> bool {
    let mut start = 0;
    while let Some(rel) = text[start..].find(stem) {
        let after = start + rel + stem.len();
        let mut rest = &text[after..];
        for tail in tails {
            if let Some(stripped) = rest.strip_prefix(tail) {
                rest = stripped;
                break;
            }
        }
        let trimmed = rest.trim_start_matches(|ch: char| ch.is_whitespace());
        if trimmed.len() == rest.len() {
            start = after;
            continue;
        }
        let body = if let Some(after) = trimmed.strip_prefix("the") {
            if after.starts_with(|ch: char| ch.is_whitespace()) { after.trim_start() } else { trimmed }
        } else {
            trimmed
        };
        if body.starts_with(next) {
            return true;
        }
        start = after;
    }
    false
}

fn slash_word(text: &str, token: &str) -> bool {
    let mut start = 0;
    while let Some(rel) = text[start..].find(token) {
        let after = start + rel + token.len();
        let next = text[after..].chars().next();
        if next.map(|ch| !(ch.is_ascii_alphanumeric() || ch == '_')).unwrap_or(true) {
            return true;
        }
        start = start + rel + 1;
    }
    false
}

pub fn is_terminal_tool_status(status: &str) -> bool {
    let status = status.to_ascii_lowercase();
    ["complete", "ok", "success", "failed", "error", "cancel", "done", "reject", "denied", "abort", "stop"]
        .iter()
        .any(|token| status.contains(token))
}

pub fn diff_status_presentation(status: &str, locale: &str) -> DiffStatus {
    let value = if status.is_empty() { "running".to_string() } else { status.to_ascii_lowercase() };
    let cancelled = ["cancel", "abort", "stop"].iter().any(|token| value.contains(token));
    let failed = ["fail", "error", "reject", "denied"].iter().any(|token| value.contains(token));
    let done = ["complete", "ok", "success", "done"].iter().any(|token| value.contains(token));
    let running = !cancelled && !failed && !done;
    let label = if cancelled {
        pick(locale, "Cancelled", "已取消")
    } else if failed {
        pick(locale, "Failed", "失败")
    } else {
        String::new()
    };
    DiffStatus { value, running, done, failed: cancelled || failed, label }
}

pub fn default_tool_group_expanded(total: usize, running: usize, failed: usize) -> bool {
    if total < 2 {
        return true;
    }
    running > 0 || failed > 0
}

fn byte_list(value: &Value) -> Option<Vec<u8>> {
    let items = value.as_array()?;
    if items.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let number = item.as_u64()?;
        if number > 255 {
            return None;
        }
        out.push(number as u8);
    }
    Some(out)
}

fn decode_byte_list(bytes: &[u8]) -> String {
    let slice = if bytes.len() > BYTE_CAP { &bytes[..BYTE_CAP] } else { bytes };
    let mut text = String::from_utf8_lossy(slice).into_owned();
    if bytes.len() > slice.len() {
        text.push_str("\n…");
    }
    text
}

pub fn decode_tool_bytes(value: &Value) -> Value {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => value.clone(),
        Value::Array(items) => Value::Array(items.iter().map(decode_tool_bytes).collect()),
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("Buffer") {
                if let Some(data) = map.get("data").and_then(byte_list) {
                    return Value::String(decode_byte_list(&data));
                }
            }
            let mut out = Map::new();
            for (key, child) in map {
                if STREAMS.contains(&key.as_str()) {
                    if let Some(bytes) = byte_list(child) {
                        out.insert(key.clone(), Value::String(decode_byte_list(&bytes)));
                        continue;
                    }
                }
                if child.is_object() || child.is_array() {
                    out.insert(key.clone(), decode_tool_bytes(child));
                } else {
                    out.insert(key.clone(), child.clone());
                }
            }
            Value::Object(out)
        }
    }
}

fn json_pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| String::new())
}

pub fn stringify_detail(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return text.to_string();
    }
    let decoded = decode_tool_bytes(value);
    if let Some(text) = decoded.as_str() {
        return text.to_string();
    }
    if let Some(map) = decoded.as_object() {
        let mut streams = Vec::new();
        let mut rest = Map::new();
        for (key, child) in map {
            if STREAMS.contains(&key.as_str()) {
                if let Some(text) = child.as_str() {
                    streams.push(text.to_string());
                    continue;
                }
            }
            rest.insert(key.clone(), child.clone());
        }
        if !streams.is_empty() {
            let head = if rest.is_empty() { String::new() } else { json_pretty(&Value::Object(rest)) };
            return [head].into_iter().chain(streams).filter(|item| !item.is_empty()).collect::<Vec<_>>().join("\n");
        }
    }
    json_pretty(&decoded)
}

fn included_part(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::String(text)) if text.is_empty() => false,
        Some(_) => true,
    }
}

pub fn build_tool_detail_text(kind: &str, raw_input: Option<&Value>, raw_output: Option<&Value>, max_length: usize) -> String {
    let mut parts = Vec::new();
    if !kind.is_empty() {
        parts.push(format!("kind: {kind}"));
    }
    if included_part(raw_input) {
        parts.push(stringify_detail(raw_input.unwrap()));
    }
    if included_part(raw_output) {
        parts.push(format!("--- output ---\n{}", stringify_detail(raw_output.unwrap())));
    }
    let joined = parts.join("\n\n");
    let count = joined.chars().count();
    if count <= max_length {
        joined
    } else {
        joined.chars().take(max_length).collect()
    }
}

pub fn tool_preview_line(detail: &str, max_length: usize) -> String {
    if detail.is_empty() {
        return String::new();
    }
    let line = detail.split('\n').map(|item| item.trim_end_matches('\r')).find(|item| !item.trim().is_empty()).unwrap_or("");
    let compact = collapse_ws(line);
    if compact.is_empty() {
        return String::new();
    }
    let stripped = strip_kind_prefix(&compact);
    let cleaned = if stripped.is_empty() { compact } else { stripped };
    if cleaned.chars().count() > max_length {
        format!("{}…", cleaned.chars().take(max_length).collect::<String>())
    } else {
        cleaned
    }
}

fn strip_kind_prefix(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("kind:") else {
        return text.to_string();
    };
    let trimmed = rest.trim_start();
    let whitespace = rest.len() - trimmed.len();
    text[5 + whitespace..].to_string()
}

fn collapse_ws(text: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            gap = true;
        } else {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            out.push(ch);
        }
    }
    out
}

pub fn extract_tool_target(raw: Option<&Value>, title: &str, locale: &str) -> String {
    let Some(raw) = raw else {
        return title_file(title);
    };
    if raw.is_null() {
        return title_file(title);
    }
    if let Some(text) = raw.as_str() {
        let trimmed = text.trim();
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            return match serde_json::from_str::<Value>(trimmed) {
                Ok(parsed) if parsed.is_object() || parsed.is_array() => extract_tool_target(Some(&parsed), title, locale),
                _ => String::new(),
            };
        }
        let line = text.split('\n').map(|item| item.trim_end_matches('\r')).find(|item| !item.trim().is_empty()).unwrap_or(text);
        return take_chars(&collapse_ws(line), 160);
    }
    if let Some(map) = raw.as_object() {
        for key in [
            "path",
            "file_path",
            "filePath",
            "target_file",
            "target_directory",
            "directory",
            "command",
            "cmd",
            "query",
            "pattern",
            "glob",
            "url",
            "uri",
        ] {
            if let Some(text) = json_display(map.get(key)) {
                if !text.is_empty() {
                    return take_chars(&collapse_ws(&text), 160);
                }
            }
        }
        if let Some(Value::Array(items)) = map.get("todos") {
            return pick(locale, &format!("{} items", items.len()), &format!("{} 项", items.len()));
        }
        if let Some(Value::Array(items)) = map.get("task_ids") {
            return pick(locale, &format!("{} tasks", items.len()), &format!("{} 个任务", items.len()));
        }
        return String::new();
    }
    take_chars(&json_display(Some(raw)).unwrap_or_default(), 120)
}

fn json_display(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(if *flag { "true" } else { "false" }.to_string()),
        other => Some(other.to_string()),
    }
}

fn title_file(title: &str) -> String {
    let chars: Vec<char> = title.chars().collect();
    let mut index = chars.len();
    while index > 0 && !chars[index - 1].is_whitespace() {
        index -= 1;
    }
    if index == 0 || index == chars.len() {
        return String::new();
    }
    let token: String = chars[index..].iter().collect();
    let Some(dot) = token.rfind('.') else {
        return String::new();
    };
    let ext = &token[dot + 1..];
    if (1..=8).contains(&ext.chars().count()) && ext.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
        token
    } else {
        String::new()
    }
}

fn take_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        text.chars().take(max_chars).collect()
    }
}

pub fn short_target_label(target: &str) -> String {
    let value = target.trim();
    if value.is_empty() {
        return String::new();
    }
    if value.contains('/') || value.contains('\\') {
        let slashed = value.replace('\\', "/");
        let parts: Vec<&str> = slashed.split('/').filter(|part| !part.is_empty()).collect();
        if parts.len() >= 2 {
            let base = parts[parts.len() - 1];
            let short = format!("{}/{}", parts[parts.len() - 2], base);
            if short.chars().count() > 48 {
                let tail: String = base.chars().rev().take(40).collect::<String>().chars().rev().collect();
                return format!("…{tail}");
            }
            return short;
        }
    }
    if value.chars().count() > 56 {
        format!("{}…", value.chars().take(54).collect::<String>())
    } else {
        value.to_string()
    }
}

pub fn aggregate_diff_status(statuses: &[&str]) -> &'static str {
    let lowered: Vec<String> = statuses.iter().map(|status| {
        if status.is_empty() { "running".to_string() } else { status.to_ascii_lowercase() }
    }).collect();
    if lowered.iter().any(|status| {
        ["fail", "error", "reject", "denied", "cancel", "abort", "stop"].iter().any(|token| status.contains(token))
    }) {
        return "failed";
    }
    if lowered.iter().any(|status| !is_terminal_tool_status(status)) {
        return "running";
    }
    if lowered.is_empty() { "running" } else { "completed" }
}

fn contains_any(hay: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| hay.contains(needle))
}

fn has_ls_boundary(blob: &str) -> bool {
    let bytes = blob.as_bytes();
    let mut start = 0;
    while let Some(rel) = blob[start..].find("ls") {
        let after = start + rel + 2;
        if after >= bytes.len() || !(bytes[after].is_ascii_alphanumeric() || bytes[after] == b'_') {
            return true;
        }
        start += rel + 1;
    }
    false
}

fn strip_payload_suffix(title: &str) -> String {
    let bytes = title.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'{' || bytes[index] == b'[' {
            let mut start = index;
            while start > 0 && bytes[start - 1].is_ascii_whitespace() {
                start -= 1;
            }
            return title[..start].trim().to_string();
        }
        index += 1;
    }
    title.trim().to_string()
}

pub fn humanize_tool_activity(
    kind: &str,
    title: &str,
    status: &str,
    raw_input: Option<&Value>,
    raw_output: Option<&Value>,
    locale: &str,
) -> ToolActivity {
    let running = !is_terminal_tool_status(status);
    let blob = format!("{} {}", kind.to_ascii_lowercase(), title.to_lowercase());
    let target = short_target_label(&extract_tool_target(raw_input, title, locale));
    let (verb_run_en, verb_done_en, verb_run_zh, verb_done_zh, emoji) =
        if looks_like_compact(kind) || looks_like_compact(title) {
            ("Compacting context", "Context compacted", "正在压缩上下文", "已压缩上下文", "▣")
        } else if contains_any(&blob, &["read", "view", "cat", "open_file", "read_file", "get_file"]) {
            ("Reading", "Read", "正在阅读", "已阅读", "📖")
        } else if contains_any(&blob, &[
            "write", "edit", "create", "str_replace", "search_replace", "apply_patch", "patch", "update_file", "write_file",
        ]) {
            ("Editing", "Edited", "正在修改", "已修改", "✎")
        } else if contains_any(&blob, &[
            "bash", "shell", "terminal", "exec", "command", "run_terminal", "run_command", "powershell",
        ]) {
            ("Running command", "Command done", "正在运行命令", "命令完成", "⌘")
        } else if contains_any(&blob, &["grep", "search", "find", "glob", "rg", "list_dir", "listdir"]) || has_ls_boundary(&blob)
        {
            ("Searching", "Search done", "正在搜索", "搜索完成", "⌕")
        } else if contains_any(&blob, &["web", "fetch", "browse", "http", "download"]) {
            ("Fetching web", "Fetch done", "正在联网查询", "联网完成", "🌐")
        } else if contains_any(&blob, &["diff", "git"]) {
            ("Inspecting changes", "Inspected", "正在查看变更", "已查看变更", "±")
        } else if contains_any(&blob, &["think", "reason"]) {
            ("Thinking", "Thought", "正在思考", "思考完成", "…")
        } else {
            ("Using tool", "Tool done", "正在调用工具", "工具完成", "⚙")
        };
    let verb = match (locale == "en", running) {
        (true, true) => verb_run_en,
        (true, false) => verb_done_en,
        (false, true) => verb_run_zh,
        (false, false) => verb_done_zh,
    };
    let display = strip_payload_suffix(title);
    let head = if !target.is_empty() {
        format!("{verb} · {target}")
    } else if !display.is_empty() {
        format!("{verb} · {display}")
    } else {
        verb.to_string()
    };
    let detail = build_tool_detail_text(kind, raw_input, raw_output, 6000);
    ToolActivity {
        running,
        line: format!("{emoji} {head}"),
        sub: tool_preview_line(&detail, PREVIEW_LENGTH),
        title: head,
        verb: verb.to_string(),
        target,
        emoji: emoji.to_string(),
    }
}

pub fn activity_from_stored(kind: &str, input_json: &str, output: &str, status: &str, locale: &str) -> ToolActivity {
    let input = if input_json.is_empty() {
        None
    } else {
        serde_json::from_str::<Value>(input_json).ok()
    };
    let output_value = if output.is_empty() { None } else { Some(Value::String(output.to_string())) };
    humanize_tool_activity(kind, "", status, input.as_ref(), output_value.as_ref(), locale)
}

/// Prefer decoded stdout / stderr / output. This is what a reopened card shows.
pub fn compact_output(value: &Value, max_chars: usize) -> String {
    let decoded = decode_tool_bytes(value);
    let stream = if let Some(map) = decoded.as_object() {
        STREAMS
            .iter()
            .filter_map(|key| map.get(*key).and_then(Value::as_str))
            .filter(|text| !text.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        String::new()
    };
    let text = if !stream.trim().is_empty() {
        stream
    } else if let Some(text) = decoded.as_str() {
        text.to_string()
    } else if decoded.is_null() {
        String::new()
    } else {
        let flat = flatten_text(&decoded);
        if !flat.trim().is_empty() { flat } else { serde_json::to_string(&decoded).unwrap_or_default() }
    };
    take_chars(&text, max_chars)
}

fn flatten_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(flatten_text).filter(|item| !item.is_empty()).collect::<Vec<_>>().join("\n"),
        Value::Object(map) => map
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| map.get("content").map(flatten_text))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

pub fn output_excerpt(text: &str, max_lines: usize, max_chars: usize) -> String {
    let mut out = String::new();
    let mut lines = 0usize;
    for (index, piece) in text.split('\n').enumerate() {
        if lines >= max_lines || out.chars().count() >= max_chars {
            if !out.is_empty() && !out.ends_with('…') {
                out.push('…');
            }
            break;
        }
        if index > 0 {
            out.push('\n');
        }
        let room = max_chars.saturating_sub(out.chars().count());
        let piece_chars = piece.chars().count();
        if piece_chars > room {
            out.push_str(&piece.chars().take(room).collect::<String>());
            out.push('…');
            break;
        }
        out.push_str(piece);
        lines += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn falsey_values_stay_and_preview_drops_the_kind_prefix() {
        let detail = build_tool_detail_text("flag", Some(&Value::Bool(false)), Some(&json!(0)), 6000);
        assert_eq!(detail, "kind: flag\n\nfalse\n\n--- output ---\n0");
        assert_eq!(tool_preview_line("kind: read_file\nC:/work/file.js", 96), "read_file");
        assert_eq!(extract_tool_target(Some(&json!({"path": "C:/work/src/file.js"})), "", "zh"), "C:/work/src/file.js");
        assert_eq!(extract_tool_target(Some(&Value::String("{ truncated".into())), "", "zh"), "");
    }

    #[test]
    fn diff_status_is_silent_on_success() {
        assert_eq!(
            diff_status_presentation("completed", "zh"),
            DiffStatus { value: "completed".into(), running: false, done: true, failed: false, label: String::new() }
        );
        assert_eq!(diff_status_presentation("failed", "zh").label, "失败");
        assert_eq!(diff_status_presentation("cancelled", "en").label, "Cancelled");
    }

    #[test]
    fn finished_groups_collapse_and_active_groups_stay_open() {
        assert!(!default_tool_group_expanded(4, 0, 0));
        assert!(default_tool_group_expanded(4, 1, 0));
        assert!(default_tool_group_expanded(4, 0, 1));
        assert!(default_tool_group_expanded(1, 0, 0));
    }

    #[test]
    fn activity_uses_the_verb_and_the_short_target() {
        let running = humanize_tool_activity("read_file", "", "running", Some(&json!({"path": "C:/work/src/file.js"})), None, "zh");
        assert!(running.running);
        assert_eq!(running.title, "正在阅读 · src/file.js");
        let done = humanize_tool_activity("apply_patch", "", "completed", Some(&json!({"path": "/repo/app.js"})), None, "en");
        assert!(!done.running);
        assert_eq!(done.title, "Edited · repo/app.js");
    }

    #[test]
    fn paths_group_by_the_full_normalized_path() {
        assert_eq!(
            crate::diff::normalize_diff_path("D:\\Work\\repo\\deploy\\README.md"),
            crate::diff::normalize_diff_path("d:/work/repo/deploy/./README.md"),
        );
        assert_ne!(
            crate::diff::normalize_diff_path("D:/work/repo/deploy/README.md"),
            crate::diff::normalize_diff_path("D:/work/repo/tools/README.md"),
        );
        assert_eq!(crate::diff::diff_path_label_of("deploy\\README.md", "", "README.md"), "deploy/README.md");
        assert_eq!(
            crate::diff::diff_path_label_of("", "D:/work/repo/tools/README.md", "README.md"),
            "tools/README.md",
        );
    }

    #[test]
    fn grouped_edits_stay_running_until_every_one_settles() {
        assert_eq!(aggregate_diff_status(&["completed", "running"]), "running");
        assert_eq!(aggregate_diff_status(&["completed", "done"]), "completed");
        assert_eq!(aggregate_diff_status(&["completed", "failed"]), "failed");
    }

    #[test]
    fn stdout_bytes_render_as_text_and_other_arrays_stay_numbers() {
        let detail = build_tool_detail_text(
            "",
            None,
            Some(&json!({"type": "GrepSearch", "stdout": [60, 119, 228, 184, 173, 10, 230, 150, 135]})),
            6000,
        );
        assert!(detail.contains("<w中\n文"), "{detail}");
        assert!(!detail.contains("[60,"));
        let lines = build_tool_detail_text("", None, Some(&json!({"lines": [60, 119, 111]})), 6000);
        assert!(lines.contains("60"));
        let buffer = decode_tool_bytes(&json!({"type": "Buffer", "data": [60, 119]}));
        assert_eq!(buffer, Value::String("<w".into()));
    }
}
