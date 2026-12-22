//! Port of `src/diff.js`.
//! History cards replay the saved old/new text. They do not read today's file.
//! Live `build_file_change` is the path that reads the file and applies one replace.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum HunkKind {
    Same,
    Del,
    Add,
    Meta,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Hunk {
    pub kind: HunkKind,
    pub text: String,
}

impl Hunk {
    fn same(text: &str) -> Self {
        Self { kind: HunkKind::Same, text: text.to_string() }
    }
    fn del(text: &str) -> Self {
        Self { kind: HunkKind::Del, text: text.to_string() }
    }
    fn add(text: &str) -> Self {
        Self { kind: HunkKind::Add, text: text.to_string() }
    }
    fn meta(text: String) -> Self {
        Self { kind: HunkKind::Meta, text }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffStats {
    pub added: u32,
    pub deleted: u32,
}

#[derive(Clone, Debug)]
pub struct FileChange {
    pub tool_call_id: String,
    pub path: String,
    pub relative_path: String,
    pub dir: String,
    pub basename: String,
    pub exists: bool,
    pub hunks: Vec<Hunk>,
    pub stats: DiffStats,
    pub stats_unknown: bool,
    pub lines_truncated: bool,
    pub file_too_large: bool,
    pub before_lines: usize,
    pub after_lines: usize,
    pub max_lines: usize,
    pub file_size: u64,
    pub status: String,
    pub title: String,
}

#[derive(Clone, Debug)]
struct Replace {
    old_s: String,
    new_s: String,
    replace_all: bool,
}

#[derive(Clone, Debug)]
struct WritePayload {
    path: String,
    replace: Option<Replace>,
    after: Option<String>,
}

pub struct LineDiff {
    pub hunks: Vec<Hunk>,
    pub before_lines: usize,
    pub after_lines: usize,
    pub lines_truncated: bool,
    pub max_lines: usize,
}

const MAX_BYTES: u64 = 1_500_000;

/// `String.split("\n")`. Keeps a trailing empty piece and does not strip `\r`.
fn split_newlines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            out.push(&text[start..index]);
            start = index + 1;
        }
    }
    out.push(&text[start..]);
    out
}

pub fn line_diff(before: &str, after: &str, max_lines: usize) -> LineDiff {
    let a_all = split_newlines(before);
    let b_all = split_newlines(after);
    let n = a_all.len().min(max_lines);
    let m = b_all.len().min(max_lines);
    let a = &a_all[..n];
    let b = &b_all[..m];
    let cols = m + 1;
    let mut dp = vec![0u32; (n + 1) * cols];
    let at = |i: usize, j: usize| i * cols + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[at(i, j)] = if a[i] == b[j] {
                dp[at(i + 1, j + 1)] + 1
            } else {
                dp[at(i + 1, j)].max(dp[at(i, j + 1)])
            };
        }
    }
    let mut hunks = Vec::new();
    let mut i = 0;
    let mut j = 0;
    while i < n && j < m {
        if a[i] == b[j] {
            hunks.push(Hunk::same(a[i]));
            i += 1;
            j += 1;
        } else if dp[at(i + 1, j)] >= dp[at(i, j + 1)] {
            hunks.push(Hunk::del(a[i]));
            i += 1;
        } else {
            hunks.push(Hunk::add(b[j]));
            j += 1;
        }
    }
    while i < n {
        hunks.push(Hunk::del(a[i]));
        i += 1;
    }
    while j < m {
        hunks.push(Hunk::add(b[j]));
        j += 1;
    }
    let lines_truncated = a_all.len() > max_lines || b_all.len() > max_lines;
    if lines_truncated {
        hunks.push(Hunk::meta(format!(
            "… 预览截断（前后各最多 {max_lines} 行，原 {} → {} 行）",
            a_all.len(),
            b_all.len()
        )));
    }
    LineDiff {
        hunks,
        before_lines: a_all.len(),
        after_lines: b_all.len(),
        lines_truncated,
        max_lines,
    }
}

fn stats_of(hunks: &[Hunk]) -> DiffStats {
    DiffStats {
        added: hunks.iter().filter(|hunk| hunk.kind == HunkKind::Add).count() as u32,
        deleted: hunks.iter().filter(|hunk| hunk.kind == HunkKind::Del).count() as u32,
    }
}

fn json_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(if *flag { "true" } else { "false" }.to_string()),
        _ => None,
    }
}

fn field_string(obj: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(value) = obj.get(*key) {
            if let Some(text) = json_text(value) {
                return Some(text);
            }
        }
    }
    None
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().unwrap_or(0.0) != 0.0,
        Some(Value::String(text)) => !text.is_empty(),
        _ => false,
    }
}

fn as_object(raw: Option<&Value>) -> Option<Value> {
    match raw? {
        Value::String(text) => serde_json::from_str(text).ok(),
        other => Some(other.clone()),
    }
}

fn extract_content_diff(payload: &Value) -> Option<(Option<String>, String, String)> {
    let content = payload.get("content")?;
    let list: Vec<&Value> = if let Some(items) = content.as_array() {
        items.iter().collect()
    } else {
        vec![content]
    };
    for block in list {
        let kind = block
            .get("type")
            .or_else(|| block.get("kind"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let old_s = field_string(block, &["oldText", "old_text", "oldString"]);
        let new_s = field_string(block, &["newText", "new_text", "newString"]);
        let file_path = field_string(block, &["path", "filePath", "file_path"]);
        if kind == "diff" || (old_s.is_some() && new_s.is_some()) {
            return Some((file_path, old_s.unwrap_or_default(), new_s.unwrap_or_default()));
        }
    }
    None
}

fn extract_write_payload(raw_input: Option<&Value>) -> Option<WritePayload> {
    let obj = as_object(raw_input)?;
    let file_path = field_string(&obj, &["path", "file_path", "filePath", "file", "target_file"])?;
    if file_path.is_empty() {
        return None;
    }
    let old_s = field_string(&obj, &["old_string", "oldString", "old_str"]);
    let new_s = field_string(&obj, &["new_string", "newString", "new_str"]);
    if let (Some(old_s), Some(new_s)) = (old_s, new_s) {
        return Some(WritePayload {
            path: file_path,
            replace: Some(Replace {
                old_s,
                new_s,
                replace_all: truthy(obj.get("replace_all")) || truthy(obj.get("replaceAll")),
            }),
            after: None,
        });
    }
    let after = field_string(&obj, &["contents", "content"]);
    after.map(|after| WritePayload { path: file_path, replace: None, after: Some(after) })
}

fn apply_replace(before: &str, replace: &Replace) -> Option<String> {
    if replace.old_s.is_empty() {
        return Some(before.to_string());
    }
    if replace.replace_all {
        return Some(before.replace(&replace.old_s, &replace.new_s));
    }
    let index = before.find(&replace.old_s)?;
    let mut out = String::with_capacity(before.len() - replace.old_s.len() + replace.new_s.len());
    out.push_str(&before[..index]);
    out.push_str(&replace.new_s);
    out.push_str(&before[index + replace.old_s.len()..]);
    Some(out)
}

fn contains_any(hay: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| hay.contains(needle))
}

fn is_write_like_tool(payload: &Value) -> bool {
    let kind = payload.get("kind").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let title = payload.get("title").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    if contains_any(&kind, &["edit", "write", "create", "patch", "str_replace", "search_replace"]) {
        return true;
    }
    if contains_any(&title, &["write", "edit", "create", "replace", "patch", "save"]) {
        return true;
    }
    extract_write_payload(payload.get("rawInput")).is_some()
}

fn node_is_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.first() == Some(&b'/') || bytes.first() == Some(&b'\\') {
        return true;
    }
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn resolve_path(cwd: &str, file_path: &str) -> PathBuf {
    if node_is_absolute(file_path) || cwd.is_empty() {
        PathBuf::from(file_path)
    } else {
        Path::new(cwd).join(file_path)
    }
}

fn basename_of(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn string_field(payload: &Value, key: &str) -> String {
    payload.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

pub fn format_bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    if n < 1024 * 1024 {
        return format!("{} KB", fixed1(n as f64 / 1024.0));
    }
    format!("{} MB", fixed1(n as f64 / (1024.0 * 1024.0)))
}

fn fixed1(value: f64) -> String {
    let scaled = (value.abs() * 10.0).round() as i64;
    format!("{}.{}", scaled / 10, scaled % 10)
}

fn official_change(payload: &Value, cwd: &str, file_path: &str, before: &str, after: &str) -> FileChange {
    let abs = resolve_path(cwd, file_path);
    let diff = line_diff(before, after, 200);
    let stats = stats_of(&diff.hunks);
    FileChange {
        tool_call_id: string_field(payload, "toolCallId"),
        path: abs.to_string_lossy().into_owned(),
        relative_path: file_path.to_string(),
        dir: abs.parent().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default(),
        basename: basename_of(&abs),
        exists: true,
        stats,
        hunks: diff.hunks,
        lines_truncated: diff.lines_truncated,
        file_too_large: false,
        before_lines: diff.before_lines,
        after_lines: diff.after_lines,
        max_lines: diff.max_lines,
        file_size: 0,
        stats_unknown: false,
        status: payload.get("status").and_then(Value::as_str).unwrap_or("running").to_string(),
        title: payload.get("title").and_then(Value::as_str).filter(|text| !text.is_empty()).unwrap_or("Edit").to_string(),
    }
}

pub fn build_file_change(payload: &Value, cwd: &str) -> Option<FileChange> {
    let official = extract_content_diff(payload);
    if !is_write_like_tool(payload) && official.is_none() {
        return None;
    }
    let write = extract_write_payload(payload.get("rawInput"));
    if let Some((path, old_s, new_s)) = official.clone() {
        let file_path = path.or_else(|| write.as_ref().map(|item| item.path.clone()))?;
        return Some(official_change(payload, cwd, &file_path, &old_s, &new_s));
    }
    let write = write?;
    let abs = resolve_path(cwd, &write.path);
    let mut before = String::new();
    let mut exists = false;
    let mut file_too_large = false;
    let mut file_size = 0u64;
    if let Ok(meta) = fs::metadata(&abs) {
        if meta.is_file() {
            exists = true;
            file_size = meta.len();
            if meta.len() < MAX_BYTES {
                if let Ok(bytes) = fs::read(&abs) {
                    before = String::from_utf8_lossy(&bytes).into_owned();
                }
            } else {
                file_too_large = true;
            }
        }
    }
    let mut after = write.after.clone();
    if let Some(replace) = &write.replace {
        match apply_replace(&before, replace) {
            Some(applied) => after = Some(applied),
            None => {
                after = Some(replace.new_s.clone());
                before = replace.old_s.clone();
            }
        }
    }
    let after = after?;
    let (hunks, stats, lines_truncated, before_lines, after_lines, max_lines) = if file_too_large {
        let after_lines = split_newlines(&after).len();
        let hunks = vec![
            Hunk::meta(format!("文件过大（{}），跳过全文 diff 预览", format_bytes(file_size))),
            Hunk::meta(format!("写入约 {after_lines} 行 · 可用下方按钮打开文件查看")),
        ];
        (hunks, DiffStats { added: after_lines as u32, deleted: 0 }, false, 0, after_lines, 200)
    } else {
        let diff = line_diff(&before, &after, 200);
        let stats = stats_of(&diff.hunks);
        (diff.hunks, stats, diff.lines_truncated, diff.before_lines, diff.after_lines, diff.max_lines)
    };
    Some(FileChange {
        tool_call_id: string_field(payload, "toolCallId"),
        path: abs.to_string_lossy().into_owned(),
        relative_path: write.path,
        dir: abs.parent().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default(),
        basename: basename_of(&abs),
        exists,
        hunks,
        stats,
        stats_unknown: false,
        lines_truncated,
        file_too_large,
        before_lines,
        after_lines,
        max_lines,
        file_size,
        status: payload.get("status").and_then(Value::as_str).unwrap_or("running").to_string(),
        title: payload.get("title").and_then(Value::as_str).filter(|text| !text.is_empty()).unwrap_or("write").to_string(),
    })
}

fn status_blocks_history(status: &str) -> bool {
    let status = status.to_ascii_lowercase();
    status.contains("fail")
        || status.contains("error")
        || status.contains("cancel")
        || status.contains("running")
        || status.contains("pending")
}

pub fn build_history_file_change(message: &Value, cwd: &str) -> Option<FileChange> {
    let mut payload = message.clone();
    let kind = message
        .get("kindName")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .or_else(|| message.get("title").and_then(Value::as_str))
        .unwrap_or("");
    payload["kind"] = Value::String(kind.to_string());
    let status = payload.get("status").and_then(Value::as_str).unwrap_or("");
    if status_blocks_history(status) {
        return None;
    }
    if extract_content_diff(&payload).is_some() {
        return build_file_change(&payload, cwd);
    }
    if !is_write_like_tool(&payload) {
        return None;
    }
    let write = extract_write_payload(payload.get("rawInput"))?;
    if write.replace.is_some() {
        let replace = write.replace.as_ref()?;
        payload["content"] = serde_json::json!([{
            "type": "diff",
            "path": write.path,
            "oldText": replace.old_s,
            "newText": replace.new_s,
        }]);
        return build_file_change(&payload, cwd);
    }
    let full = resolve_path(cwd, &write.path);
    Some(FileChange {
        tool_call_id: string_field(&payload, "toolCallId"),
        path: full.to_string_lossy().into_owned(),
        relative_path: write.path,
        dir: full.parent().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default(),
        basename: basename_of(&full),
        exists: true,
        title: string_field(&payload, "title"),
        status: string_field(&payload, "status"),
        stats: DiffStats { added: 0, deleted: 0 },
        stats_unknown: true,
        hunks: vec![Hunk::meta("已记录文件写入；历史未保存原内容，无法计算增删行数。".into())],
        lines_truncated: false,
        file_too_large: false,
        before_lines: 0,
        after_lines: 0,
        max_lines: 0,
        file_size: 0,
    })
}

/// Turn-summary label. The rule lives in `diffPathLabel` (`renderer/tool-presentation.js`).
pub fn diff_path_label_of(relative: &str, path: &str, basename: &str) -> String {
    let relative = relative.trim().replace('\\', "/");
    let absolute = path.trim().replace('\\', "/");
    if !relative.is_empty() && !label_is_absolute(&relative) {
        return collapse_slashes(relative.trim_start_matches("./"));
    }
    let source = if absolute.is_empty() { relative } else { absolute };
    let parts: Vec<&str> = source.split('/').filter(|part| !part.is_empty()).collect();
    if parts.len() >= 2 {
        return format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1]);
    }
    if !basename.is_empty() {
        return basename.to_string();
    }
    parts.last().copied().unwrap_or("").to_string()
}

pub fn diff_path_label(change: &FileChange) -> String {
    diff_path_label_of(&change.relative_path, &change.path, &change.basename)
}

fn label_is_absolute(path: &str) -> bool {
    if path.starts_with("//") || path.starts_with('/') {
        return true;
    }
    let bytes = path.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/'
}

fn collapse_slashes(path: &str) -> String {
    let mut out = String::new();
    let mut slash = false;
    for ch in path.chars() {
        if ch == '/' {
            if !slash {
                out.push('/');
            }
            slash = true;
        } else {
            slash = false;
            out.push(ch);
        }
    }
    out
}

pub fn normalize_diff_path(value: &str) -> String {
    let raw = value.trim().replace('\\', "/");
    if raw.is_empty() {
        return String::new();
    }
    let prefix = if raw.starts_with("//") {
        "//"
    } else if raw.starts_with('/') {
        "/"
    } else {
        ""
    };
    let mut settled = Vec::new();
    for part in raw.trim_start_matches('/').split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." && settled.last().copied().is_some_and(|item: &str| item != "..") {
            settled.pop();
        } else {
            settled.push(part);
        }
    }
    let mut normalized = format!("{prefix}{}", settled.join("/"));
    if normalized.ends_with('/') {
        normalized.pop();
    }
    normalized.to_lowercase()
}

/// Badge on one diff card. Several edits of one file display `N次` in the shell.
pub fn summary_badge(title: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        return "Edit".into();
    }
    let mut end = 0usize;
    for (index, ch) in title.char_indices() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            end = index + ch.len_utf8();
        } else {
            break;
        }
    }
    if end > 0 {
        let word = &title[..end];
        let lower = word.to_ascii_lowercase();
        if matches!(lower.as_str(), "write" | "edit" | "create" | "read" | "delete" | "patch") {
            return word.to_string();
        }
    }
    if title.chars().count() <= 16 { title.to_string() } else { "Edit".into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(raw: serde_json::Value) -> Value {
        raw
    }

    #[test]
    fn history_replays_the_snippet_and_skips_failed_and_reads() {
        let cwd = std::env::current_dir().unwrap();
        let message = message(serde_json::json!({
            "title": "search_replace",
            "kindName": "search_replace",
            "toolCallId": "edit-1",
            "status": "completed",
            "rawInput": { "file_path": "资料/清单.md", "old_string": "旧内容", "new_string": "新内容" }
        }));
        let change = build_history_file_change(&message, &cwd.to_string_lossy()).unwrap();
        assert!(change.path.replace('/', "\\").ends_with("资料\\清单.md"));
        assert_eq!(change.stats, DiffStats { added: 1, deleted: 1 });
        assert_eq!(change.hunks.iter().find(|hunk| hunk.kind == HunkKind::Del).unwrap().text, "旧内容");
        assert!(build_history_file_change(
            &serde_json::json!({
                "title": "search_replace",
                "status": "failed",
                "rawInput": { "file_path": "资料/清单.md", "old_string": "旧内容", "new_string": "新内容" }
            }),
            ".",
        ).is_none());
        assert!(build_history_file_change(
            &serde_json::json!({ "title": "read_file", "rawInput": { "target_file": "资料/清单.md" } }),
            ".",
        ).is_none());
        let write = build_history_file_change(
            &serde_json::json!({
                "title": "write_file",
                "status": "completed",
                "rawInput": { "path": "new.txt", "content": "body" }
            }),
            ".",
        )
        .unwrap();
        assert!(write.stats_unknown);
        assert!(write.hunks.iter().all(|hunk| hunk.kind == HunkKind::Meta));
        assert_eq!(diff_path_label(&change), "资料/清单.md");
    }

    #[test]
    fn moved_lines_count_as_line_diff_not_a_multiset() {
        let diff = line_diff("line1\nline2\nline3", "line3\nline1\nline2", 200);
        assert_eq!(stats_of(&diff.hunks), DiffStats { added: 1, deleted: 1 });
    }

    #[test]
    fn split_keeps_the_trailing_empty_line() {
        let diff = line_diff("a\n", "a", 200);
        assert_eq!(stats_of(&diff.hunks), DiffStats { added: 0, deleted: 1 });
    }

    #[test]
    fn preview_cap_ignores_lines_past_200() {
        let before = "x\n".repeat(201);
        let after = "y\n".repeat(201);
        let diff = line_diff(&before, &after, 200);
        let stats = stats_of(&diff.hunks);
        assert_eq!(stats.added, 200);
        assert_eq!(stats.deleted, 200);
        assert!(diff.hunks.iter().any(|hunk| hunk.kind == HunkKind::Meta));
    }

    #[test]
    fn live_replace_all_counts_the_file_and_a_miss_uses_the_snippet() {
        let dir = std::env::temp_dir().join(format!("grok-diff-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.txt");
        fs::write(&file, "a\na\n").unwrap();
        let payload = serde_json::json!({
            "title": "search_replace",
            "kind": "search_replace",
            "status": "completed",
            "rawInput": {
                "path": file.to_string_lossy(),
                "old_string": "a",
                "new_string": "b",
                "replace_all": true
            }
        });
        let live = build_file_change(&payload, "").unwrap();
        assert_eq!(live.stats, DiffStats { added: 2, deleted: 2 });
        let history = build_history_file_change(&payload, "").unwrap();
        assert_eq!(history.stats, DiffStats { added: 1, deleted: 1 });
        let missing = serde_json::json!({
            "title": "search_replace",
            "kind": "search_replace",
            "rawInput": {
                "path": file.to_string_lossy(),
                "old_string": "不在文件里",
                "new_string": "新的一行"
            }
        });
        let change = build_file_change(&missing, "").unwrap();
        assert_eq!(change.stats, DiffStats { added: 1, deleted: 1 });
        assert_eq!(
            change.hunks.iter().find(|hunk| hunk.kind == HunkKind::Del).unwrap().text,
            "不在文件里"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
