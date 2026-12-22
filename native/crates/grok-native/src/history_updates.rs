//! Recover the visible timeline from ACP updates after CLI compaction.
use super::*;
use std::collections::{HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

#[derive(Clone)]
pub(super) struct HistoryIndex {
    pub source: HistorySource,
    pub marks: Vec<QuestionMark>,
    tail_users: VecDeque<String>,
    prompt_hashes: Vec<u64>,
    last_prompt: Option<EventPrompt>,
    compacted: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct EventPrompt { index: Option<u64>, interjection: bool }

fn event_prompt(update: &Value) -> Option<EventPrompt> {
    let meta = &update["_meta"];
    let interjection = meta["interjection"].as_bool() == Some(true);
    if meta["syntheticPrompt"].as_bool() == Some(true) && !interjection { return None; }
    Some(EventPrompt { index: meta["promptIndex"].as_u64(), interjection })
}

#[derive(PartialEq, Eq)]
struct FileStamp { size: u64, modified: Option<SystemTime> }

struct IndexPair {
    primary: Arc<HistoryIndex>,
    recovered: Arc<HistoryIndex>,
    selected: HistorySource,
    times: OnceLock<HashMap<(u64, usize), String>>,
}

struct CachedIndex {
    dir: PathBuf,
    stamps: [Option<FileStamp>; 2],
    indexes: Arc<OnceLock<Arc<IndexPair>>>,
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let metadata = path.metadata().ok()?;
    Some(FileStamp { size: metadata.len(), modified: metadata.modified().ok() })
}

fn indexes_for(dir: &Path) -> Arc<IndexPair> {
    static CACHE: OnceLock<Mutex<VecDeque<CachedIndex>>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(|| Mutex::new(VecDeque::new())).lock().unwrap_or_else(|poison| poison.into_inner());
    let stamps = [file_stamp(&dir.join("chat_history.jsonl")), file_stamp(&dir.join("updates.jsonl"))];
    let empty_primary = stamps[0].as_ref().is_none_or(|stamp| stamp.size == 0);
    let indexes = if let Some(entry) = cache.iter().find(|entry| entry.dir == dir && entry.stamps == stamps) {
        entry.indexes.clone()
    } else {
        cache.retain(|entry| entry.dir != dir);
        let indexes = Arc::new(OnceLock::new());
        cache.push_back(CachedIndex { dir: dir.to_path_buf(), stamps, indexes: indexes.clone() });
        if cache.len() > 24 { cache.pop_front(); }
        indexes
    };
    drop(cache);
    // The question rail and history open on separate workers. Share one cold scan
    // for this revision, while allowing other session directories to load in parallel.
    indexes.get_or_init(|| {
        let primary = Arc::new(scan_index(dir, HistorySource::Chat));
        let recovered = Arc::new(scan_index(dir, HistorySource::Updates));
        let selected = if empty_primary || recovered_covers_chat(&primary, &recovered) {
            HistorySource::Updates
        } else {
            HistorySource::Chat
        };
        Arc::new(IndexPair { primary, recovered, selected, times: OnceLock::new() })
    }).clone()
}

fn recovered_covers_chat(primary: &HistoryIndex, recovered: &HistoryIndex) -> bool {
    if recovered.marks.is_empty() || recovered.marks.len() < primary.marks.len() {
        return false;
    }
    if !primary.compacted {
        let probe = primary.tail_users.len();
        return primary.tail_users.iter().eq(recovered.tail_users.iter().skip(recovered.tail_users.len().saturating_sub(probe)));
    }
    // Compaction can retain nonconsecutive prompts. Require all retained anchors
    // to match in order and the newest prompt to match both files.
    if primary.tail_users.back().is_none_or(|last| last.is_empty())
        || primary.tail_users.back() != recovered.tail_users.back() {
        return false;
    }
    let mut saved = primary.prompt_hashes.iter().rev();
    let mut events = recovered.prompt_hashes.iter().rev();
    saved.all(|prompt| events.any(|candidate| candidate == prompt))
}

pub(super) fn history_index(dir: &Path, source: Option<HistorySource>) -> Arc<HistoryIndex> {
    let pair = indexes_for(dir);
    match source.unwrap_or(pair.selected) {
        HistorySource::Chat => pair.primary.clone(),
        HistorySource::Updates => pair.recovered.clone(),
    }
}

fn comparable(text: &str) -> String { text.split_whitespace().collect::<Vec<_>>().join(" ") }

fn answer_prefix(text: &str) -> Option<&str> {
    let end = text.char_indices().nth(31).map(|(at, ch)| at + ch.len_utf8())?;
    Some(&text[..end])
}

/// Read one complete turn at a time. Do not retain images, tool output, or the
/// entire JSONL text just to reconcile dates.
fn visit_turns(dir: &Path, index: &HistoryIndex, mut visit: impl FnMut(ChatLine, usize)) {
    let Ok(file) = File::open(dir.join(index.source.file_name())) else { return; };
    let Ok(meta) = file.metadata() else { return; };
    let mut reader = BufReader::new(file);
    let mut offset = 0;
    let mut seen = HashSet::new();
    for end in index.marks.iter().map(|mark| mark.position.offset).chain(std::iter::once(meta.len())) {
        if end <= offset { continue; }
        let mut bytes = Vec::new();
        if reader.by_ref().take(end - offset).read_to_end(&mut bytes).is_err() { break; }
        let text = String::from_utf8_lossy(&bytes);
        let view = match index.source {
            HistorySource::Chat => super::parse_history(&text, offset, false, None, &[]),
            HistorySource::Updates => parse_events(&text, offset, false, None, &mut seen, &[]),
        };
        let mut previous = None;
        let mut part = 0;
        for line in view.lines {
            if line.source_offset != previous { previous = line.source_offset; part = 0; }
            visit(line, part);
            part += 1;
        }
        offset = end;
    }
}

/// Match the renderer's per-role cursor on the full primary timeline. Repeated
/// text on a later history page must receive its own occurrence's timestamp.
pub(super) fn enrich_timestamps(dir: &Path, page: &mut [ChatLine]) {
    if !dir.join("updates.jsonl").is_file() { return; }
    let pair = indexes_for(dir);
    let times = pair.times.get_or_init(|| {
        #[derive(Default)]
        struct RoleTimes {
            dates: Vec<String>,
            by_text: HashMap<Arc<str>, Vec<usize>>,
            cursor: usize,
        }
        let mut roles: HashMap<Role, RoleTimes> = HashMap::new();
        let mut tools = HashMap::new();
        let mut answer_prefixes: HashMap<String, Vec<(usize, Arc<str>)>> = HashMap::new();
        visit_turns(dir, &pair.recovered, |line, _| {
            if line.role == Role::Tool && !line.tool_id.is_empty() && !line.created_at.is_empty() {
                tools.entry(line.tool_id).or_insert_with(|| line.created_at.clone());
            }
            let role = roles.entry(line.role).or_default();
            let text: Arc<str> = comparable(&line.body).into();
            let index = role.dates.len();
            if let Some(prefix) = answer_prefix(&text).filter(|_| line.role == Role::Assistant) {
                answer_prefixes.entry(prefix.into()).or_default().push((index, text.clone()));
            }
            role.by_text.entry(text).or_default().push(index);
            role.dates.push(line.created_at);
        });
        let mut dates = HashMap::new();
        if !roles.is_empty() {
            visit_turns(dir, &pair.primary, |line, part| {
                let Some(position) = line.source_offset else { return; };
                let date = if line.role == Role::Tool && !line.tool_id.is_empty() {
                    tools.get(&line.tool_id)
                } else {
                    let Some(role) = roles.get_mut(&line.role) else { return; };
                    let text = comparable(&line.body);
                    let index = if text.is_empty() { role.cursor } else {
                        let exact = role.by_text.get(text.as_str())
                            .and_then(|matches| matches.get(matches.partition_point(|i| *i < role.cursor))).copied();
                        let index = exact.or_else(|| {
                            if line.role != Role::Assistant { return None; }
                            // ACP may record the full saved response with additional trailing text.
                            // Require a unique, substantial prefix match after the last matched answer.
                            let mut matching = answer_prefixes.get(answer_prefix(&text)?)?.iter()
                                .filter(|(at, body)| *at >= role.cursor && body.starts_with(text.as_str())
                                    && body.len() <= text.len().saturating_mul(3));
                            let (index, _) = matching.next()?;
                            matching.next().is_none().then_some(*index)
                        });
                        let Some(index) = index else { return; };
                        index
                    };
                    role.cursor = index + 1;
                    role.dates.get(index)
                };
                if let Some(date) = date.filter(|date| line.created_at.is_empty() && !date.is_empty()) {
                    dates.insert((position.offset, part), date.clone());
                }
            });
        }
        dates
    });
    let mut previous = None;
    let mut part = 0;
    for line in page {
        if line.source_offset != previous { previous = line.source_offset; part = 0; }
        if line.created_at.is_empty() {
            if let Some(date) = line.source_offset.and_then(|pos| times.get(&(pos.offset, part))) { line.created_at.clone_from(date); }
        }
        part += 1;
    }
}

pub(super) fn rewind_event_cut(events: &str, body: &str, prompt_index: Option<u64>, expected: &ChatLine) -> Result<usize, String> {
    // Match the newest real prompt, including every text and media chunk for it.
    // Automated prompts may follow it, and a legacy stream may have no prompt indexes.
    let index = scan_index_rows(events.as_bytes(), HistorySource::Updates);
    let Some(mark) = index.marks.last().filter(|mark| {
        expected.source_offset.filter(|pos| pos.source == HistorySource::Updates)
            .is_none_or(|pos| pos == mark.position)
    }) else { return Err("找不到与最新消息对应的事件记录".into()); };
    let same_prompt = index.last_prompt.is_some_and(|prompt| {
        prompt.interjection == expected.interjection
            && prompt.index.zip(prompt_index).is_none_or(|(event, chat)| event == chat)
    });
    if !same_prompt || index.tail_users.back().is_none_or(|text| text != &comparable(body)) {
        return Err("最新消息与会话事件记录不一致，请稍后再试".into());
    }
    Ok(mark.position.offset as usize)
}

fn preview(text: &str, has_files: bool, content: &Value) -> String {
    let body = question_preview(text);
    if !body.is_empty() { return body; }
    if has_files { return "（附件）".into(); }
    if content.as_array().is_some_and(|parts| parts.iter().any(|part| matches!(part["type"].as_str(), Some("image" | "image_url" | "input_image"))))
        || matches!(content["type"].as_str(), Some("image" | "image_url" | "input_image")) { return "（图片）".into(); }
    String::new()
}

fn scan_index(dir: &Path, source: HistorySource) -> HistoryIndex {
    match File::open(dir.join(source.file_name())) {
        Ok(file) => scan_index_rows(BufReader::new(file), source),
        Err(_) => scan_index_rows(&[][..], source),
    }
}

fn scan_index_rows(mut reader: impl BufRead, source: HistorySource) -> HistoryIndex {
    let mut index = HistoryIndex {
        source, marks: Vec::new(), tail_users: VecDeque::new(), prompt_hashes: Vec::new(), last_prompt: None, compacted: false,
    };
    let mut bytes = Vec::new();
    let mut offset = 0;
    let mut previous_role = None;
    let mut user_text = String::new();
    let mut events = HashSet::new();
    let mut tools = HashSet::new();
    loop {
        bytes.clear();
        let Ok(len) = reader.read_until(b'\n', &mut bytes) else { break; };
        if len == 0 { break; }
        let position = HistoryPosition { source, offset };
        offset += len as u64;
        let Ok(packet) = serde_json::from_slice::<Value>(&bytes) else { continue; };
        let (role, content, prompt) = match source {
            HistorySource::Chat => {
                if packet["type"].as_str().or_else(|| packet["role"].as_str()) != Some("user") { continue; }
                index.compacted |= packet["synthetic_reason"].as_str() == Some("compaction_meta");
                (Role::User, &packet["content"], None)
            }
            HistorySource::Updates => {
                if duplicate_event(&packet, &mut events) { continue; }
                let update = &packet["params"]["update"];
                let mut prompt = None;
                let role = match update_kind(update) {
                    "turn_completed" => { previous_role = None; continue; }
                    "user_message_chunk" => {
                        prompt = event_prompt(update);
                        if prompt.is_none() { previous_role = None; continue; }
                        Role::User
                    }
                    "agent_message_chunk" => Role::Assistant,
                    "agent_thought_chunk" => Role::Thought,
                    "tool_call" => { tools.insert(tool_id(update)); Role::Tool }
                    "tool_call_update" | "diff_review" if tool_id(update).is_empty() || tools.insert(tool_id(update)) => Role::Tool,
                    _ => continue,
                };
                (role, update.get("content").unwrap_or(&update["text"]), prompt)
            }
        };
        if role != Role::User { previous_role = Some(role); continue; }
        let raw = if source == HistorySource::Chat {
            let Some(text) = stored_user_text(&packet) else { continue; };
            text
        } else {
            content_text(content)
        };
        let (text, files) = clean_user_input(&raw);
        let tip = preview(&text, !files.is_empty(), content);
        if tip.is_empty() { continue; }
        if prompt.is_some() && previous_role == Some(Role::User) && prompt == index.last_prompt {
            user_text.push_str(&text);
            if !user_text.is_empty() { index.marks.last_mut().unwrap().text = question_preview(&user_text); }
            index.tail_users.pop_back();
            index.prompt_hashes.pop();
        } else {
            user_text = text;
            index.marks.push(QuestionMark { position, text: tip });
        }
        let normalized = comparable(&user_text);
        let mut hasher = DefaultHasher::new();
        normalized.hash(&mut hasher);
        index.prompt_hashes.push(hasher.finish());
        index.tail_users.push_back(normalized);
        if index.tail_users.len() > 8 { index.tail_users.pop_front(); }
        index.last_prompt = prompt;
        previous_role = Some(Role::User);
    }
    index
}

fn duplicate_event(packet: &Value, events: &mut HashSet<String>) -> bool {
    packet.pointer("/params/_meta/eventId").and_then(Value::as_str)
        .is_some_and(|id| !id.is_empty() && !events.insert(id.to_string()))
}

pub(super) fn recover_session_title(dir: &Path) -> Option<String> {
    let mut events = HashSet::new();
    let mut text = String::new();
    let from_text = |text: &str| crate::sessions::title_from_user_text(&clean_user_text(text));
    for packet in super::title_history_rows(dir, HistorySource::Updates) {
        if duplicate_event(&packet, &mut events) { continue; }
        let update = &packet["params"]["update"];
        match update_kind(update) {
            "user_message_chunk" if event_prompt(update).is_some() => {
                    text.push_str(&content_text(update.get("content").unwrap_or(&update["text"])));
                }
            "user_message_chunk" | "agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "turn_completed" => {
                if !text.is_empty() {
                    if let Some(title) = from_text(&text) { return Some(title); }
                    text.clear();
                }
            }
            _ => {}
        }
    }
    from_text(&text)
}

fn update_kind(update: &Value) -> &str {
    update["sessionUpdate"].as_str().or_else(|| update["type"].as_str()).unwrap_or("")
}

fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(content_text).filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n"),
        Value::Object(_) => content["text"].as_str().map(str::to_string).unwrap_or_else(|| {
            content.get("content").map(content_text).unwrap_or_default()
        }),
        _ => String::new(),
    }
}

fn tool_id(update: &Value) -> String {
    update["toolCallId"].as_str().map(str::to_string)
        .or_else(|| update["toolCallId"].as_u64().map(|id| id.to_string())).unwrap_or_default()
}

fn timestamp(packet: &Value, update: &Value) -> String {
    let params = &packet["params"];
    for value in [&packet["timestamp"], &packet["createdAt"], &packet["time"], &params["timestamp"],
        &params["_meta"]["timestamp"], &update["timestamp"], &update["createdAt"], &packet["created_at"],
        &params["createdAt"], &params["created_at"], &update["created_at"], &update["ts"], &packet["ts"]] {
        if let Some(text) = value.as_str().filter(|text| !text.is_empty()) { return text.to_string(); }
        if let Some(number) = value.as_f64() {
            let millis = if number < 1e12 { number * 1000. } else { number };
            if let Some(time) = chrono::DateTime::from_timestamp_millis(millis as i64) { return time.to_rfc3339(); }
        }
    }
    String::new()
}

pub(super) fn parse_history(text: &str, offset: u64, truncated: bool, cap: Option<usize>, roots: &[&Path]) -> HistoryView {
    parse_events(text, offset, truncated, cap, &mut HashSet::new(), roots)
}

fn parse_events(text: &str, mut offset: u64, truncated: bool, cap: Option<usize>, events: &mut HashSet<String>, roots: &[&Path]) -> HistoryView {
    let mut lines: Vec<ChatLine> = Vec::new();
    let mut tools: HashMap<String, usize> = HashMap::new();
    let mut new_turn = true;
    let mut prior_prompt = None;
    for row in text.split_inclusive('\n') {
        let position = HistoryPosition { source: HistorySource::Updates, offset };
        offset += row.len() as u64;
        let Ok(packet) = serde_json::from_str::<Value>(row) else { continue; };
        if duplicate_event(&packet, events) { continue; }
        let update = &packet["params"]["update"];
        let kind = update_kind(update);
        if kind == "turn_completed" {
            new_turn = true;
            continue;
        }
        let mut prompt = None;
        let role = match kind {
            "user_message_chunk" => {
                prompt = event_prompt(update);
                if prompt.is_none() { new_turn = true; continue; }
                Some(Role::User)
            }
            "agent_message_chunk" => Some(Role::Assistant),
            "agent_thought_chunk" => Some(Role::Thought),
            _ => None,
        };
        if let Some(role) = role {
            let content = update.get("content").unwrap_or(&update["text"]);
            let body = content_text(content);
            let (body, files) = if role == Role::User { clean_user_input(&body) } else { (body, Vec::new()) };
            let mut line = chat_line(role, body, Some(content), roots);
            line.interjection = prompt.is_some_and(|prompt| prompt.interjection);
            line.files = files;
            line.source_offset = Some(position);
            line.created_at = timestamp(&packet, update);
            if line.body.is_empty() && line.images.is_empty() && line.inline_images.is_empty() && line.files.is_empty() { continue; }
            if let Some(last) = lines.last_mut().filter(|last| {
                !new_turn && last.role == role && (prompt.is_none() || prior_prompt == prompt)
            }) {
                last.body.push_str(&line.body);
                for path in line.images { merge_media(last, crate::media::Media::Path(path)); }
                for image in line.inline_images { merge_media(last, crate::media::Media::Image(image)); }
                last.files.extend(line.files);
                if last.created_at.is_empty() { last.created_at = line.created_at; }
            } else { lines.push(line); }
            prior_prompt = prompt;
            new_turn = false;
        } else if matches!(kind, "tool_call" | "tool_call_update" | "diff_review") {
            let id = tool_id(update);
            let at = if kind != "tool_call" { tools.get(&id).copied() } else { None };
            let at = at.unwrap_or_else(|| {
                let mut line = bare(Role::Tool, "工具".into());
                line.tool_id = id.clone(); line.source_offset = Some(position); line.created_at = timestamp(&packet, update);
                lines.push(line);
                let at = lines.len() - 1;
                if !id.is_empty() { tools.insert(id, at); }
                at
            });
            let line = &mut lines[at];
            if let Some(title) = update["title"].as_str().filter(|title| !title.is_empty()) { line.body = title.to_string(); }
            if let Some(kind) = update["kind"].as_str() { line.tool_kind = kind.to_string(); }
            if let Some(input) = update.get("rawInput").or_else(|| update.get("input")) {
                line.tool_input = if let Some(text) = input.as_str() { text.to_string() } else { input.to_string() };
            }
            if let Some(content) = update.get("content").filter(|value| !value.is_null()) { line.tool_content = content.clone(); }
            let output = saved_tool_output(update);
            if !output.is_empty() { line.tool_output = output; }
            if let Some(status) = update["status"].as_str() { line.tool_status = status.to_string(); }
            else if line.tool_status.is_empty() { line.tool_status = if kind == "tool_call" { "running" } else { "updated" }.into(); }
            line.edit = file_edit_from_call(&line.tool_kind, &serde_json::json!({"id":line.tool_id,
                "input":line.tool_input, "content":line.tool_content, "status":line.tool_status}));
            let before = lines.len(); append_tool_images(&mut lines, update.get("content"), roots);
            for media in &mut lines[before..] { media.source_offset = Some(position); media.created_at = timestamp(&packet, update); }
        }
    }
    let trimmed = cap.is_some_and(|cap| trim_to_recent_turns(&mut lines, cap));
    HistoryView { lines, truncated: truncated || trimmed }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(name: &str) -> PathBuf {
        let unique = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-history-{name}-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn image_previews_survive_history_replay_and_page_boundaries() {
        let dir = fixture("preview"); let assets = dir.join("assets"); std::fs::create_dir(&assets).unwrap();
        let file = assets.join("示例 (1).png"); let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";
        use base64::Engine;
        std::fs::write(&file, base64::engine::general_purpose::STANDARD.decode(png).unwrap()).unwrap();
        let url = url::Url::from_file_path(&file).unwrap().to_string();
        let mut stream = event("u", json!({"sessionUpdate":"user_message_chunk","content":{"text":"question"}}));
        for (id, content) in [("a", json!({"text":"![a](<assets/示例 "})), ("b", json!({"text":"(1).png>)"})),
            ("c", json!({"type":"resource","resource":{"uri":url}})), ("d", json!({"type":"image_url", "image_url":{"url":format!("data:image/png;base64,{png}")}})),
            ("e", json!({"type":"image", "source":{"type":"base64","media_type":"image/png","data":png}}))] {
            stream.push_str(&event(id, json!({"sessionUpdate":"agent_message_chunk", "content":content})));
        }
        stream.push_str(&event("tool", json!({"sessionUpdate":"tool_call", "toolCallId":"image", "content":[{"type":"image", "data":png}]})));
        std::fs::write(dir.join("updates.jsonl"), stream).unwrap(); let view = load_history(&dir);
        let answer = &view.lines[1]; assert_eq!(answer.role, Role::Assistant); assert!(answer.body.trim().is_empty());
        assert_eq!(answer.images, vec![file.to_string_lossy()]); assert_eq!(answer.inline_images.len(), 1);
        assert_eq!(view.lines.last().unwrap().inline_images.len(), 1); assert!(view.lines[0].images.is_empty());
        let mut user = bare(Role::User, "newer question".into()); user.created_at = "2099-01-03T00:00:00Z".into();
        let mut page = vec![user]; attach_mentioned_assets(&dir, &mut page, true); assert!(page[0].images.is_empty());
        let mut empty = Vec::new(); attach_mentioned_assets(&dir, &mut empty, false);
        assert_eq!(empty[0].role, Role::MediaGallery); assert_eq!(empty[0].images.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn event(id: &str, update: Value) -> String {
        format!("{}\n", json!({"params":{"_meta":{"eventId":id}, "update":update}, "timestamp":"2026-11-18T01:00:00Z"}))
    }

    #[test]
    fn compacted_chat_recovers_complete_turns_tools_and_question_positions() {
        let dir = fixture("compaction");
        let mut events = String::new();
        for at in 0..12 {
            events.push_str(&event(&format!("u-{at}"), json!({"sessionUpdate":"user_message_chunk", "content":{"type":"text", "text":format!("question {at}")}})));
            events.push_str(&event(&format!("a-{at}"), json!({"sessionUpdate":"agent_message_chunk", "content":{"text":"answer "}})));
            events.push_str(&event(&format!("b-{at}"), json!({"sessionUpdate":"agent_message_chunk", "content":{"text":at.to_string()}})));
        }
        let call = event("tool", json!({"sessionUpdate":"tool_call", "toolCallId":"t1", "title":"Read file", "kind":"read", "rawInput":{"path":"notes.txt"}}));
        events.push_str(&call); events.push_str(&call);
        events.push_str(&event("tool-done", json!({"sessionUpdate":"tool_call_update", "toolCallId":"t1", "status":"completed", "rawOutput":"file body"})));
        std::fs::write(dir.join("updates.jsonl"), events).unwrap();
        let saved = [
            json!({"type":"user","synthetic_reason":"compaction_meta","content":"summary"}),
            json!({"type":"user","content":"question 2"}),
            json!({"type":"assistant","content":"answer 2"}),
            json!({"type":"user","content":"question 11"}),
            json!({"type":"assistant","content":"answer 11"}),
        ];
        let chat = saved.iter().map(|row| format!("{row}\n")).collect::<String>();
        std::fs::write(dir.join("chat_history.jsonl"), chat).unwrap();
        let marks = question_marks(&dir);
        assert_eq!(marks.len(), 12);
        assert_eq!(marks[0].position.source, HistorySource::Updates);
        let mut current = load_history(&dir);
        assert!(current.truncated);
        assert_eq!(current.lines[0].body, "question 4");
        assert_eq!(current.lines[1].body, "answer 4");
        assert!(!current.lines[0].created_at.is_empty());
        let tool = current.lines.last().unwrap();
        assert_eq!(tool.tool_status, "completed");
        assert_eq!(tool.tool_output, "file body");
        assert_eq!(tool.tool_input, "{\"path\":\"notes.txt\"}");
        current.lines[1].body.push_str(" LIVE");
        assert!(prepend_history(&mut current.lines, load_history_from(&dir, marks[0].position).unwrap()));
        assert_eq!(current.lines.len(), 25);
        assert_eq!(current.lines[0].source_offset, Some(marks[0].position));
        assert!(current.lines[9].body.ends_with(" LIVE"));
        std::fs::remove_file(dir.join("updates.jsonl")).unwrap();
        std::fs::remove_file(dir.join("chat_history.jsonl")).unwrap(); std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn rejected_turns_keep_separate_questions_in_event_history() {
        let dir = fixture("rejected-turns");
        let mut events = String::new();
        for attempt in 0..2 {
            events.push_str(&event(&format!("u-{attempt}"), json!({"sessionUpdate":"user_message_chunk",
                "content":{"text":"same question"}})));
            events.push_str(&event(&format!("failed-{attempt}"), json!({"sessionUpdate":"turn_completed",
                "stop_reason":"error","error":{"data":{"http_status":403}}})));
        }
        let path = dir.join("updates.jsonl");
        std::fs::write(&path, events).unwrap();
        assert_eq!(question_marks(&dir).len(), 2);
        let view = load_history(&dir);
        assert_eq!(view.lines.len(), 2);
        assert!(view.lines.iter().all(|line| line.role == Role::User && line.body == "same question"));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn stale_events_cannot_replace_newer_chat_and_cache_observes_rewrites() {
        let dir = fixture("stale");
        let chat = dir.join("chat_history.jsonl");
        let events = dir.join("updates.jsonl");
        std::fs::write(&events, event("u1", json!({"sessionUpdate":"user_message_chunk","content":{"text":"old question"}}))).unwrap();
        std::fs::write(&chat, format!("{}\n", json!({"type":"user","content":"new question"}))).unwrap();
        assert_eq!(load_history(&dir).lines[0].body, "new question");
        assert_eq!(question_marks(&dir)[0].position.source, HistorySource::Chat);
        std::fs::write(&events, event("u2", json!({"sessionUpdate":"user_message_chunk","content":{"text":"new question"}}))).unwrap();
        assert_eq!(question_marks(&dir)[0].position.source, HistorySource::Updates);
        // A zero-length chat file can be the result of rewind. Clear matching
        // recovery events with it, so reopening cannot resurrect the last turn.
        rewind_last_user_turn(&dir, &bare(Role::User, "new question".into())).unwrap();
        assert!(load_history(&dir).lines.is_empty());
        assert!(question_marks(&dir).is_empty());
        std::fs::remove_file(events).unwrap(); std::fs::remove_file(chat).unwrap(); std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn retained_chat_gets_matching_event_dates_even_on_a_later_page() {
        let dir = fixture("dates");
        let mut chat = String::new();
        let mut updates = String::new();
        for turn in 1..=10 {
            let date = format!("2026-11-{turn:02}T01:00:00Z");
            let question = format!("question {turn}");
            chat.push_str(&format!("{}\n{}\n", json!({"type":"user","content":question}),
                json!({"type":"assistant","content":"same answer","tool_calls":[{"id":format!("tool-{turn}"),"name":"Read"}]})));
            if turn == 10 { break; }
            for update in [json!({"sessionUpdate":"user_message_chunk","content":{"text":question}}),
                json!({"sessionUpdate":"agent_message_chunk","content":{"text":"same answer"}}),
                json!({"sessionUpdate":"tool_call","toolCallId":format!("tool-{turn}"),"kind":"Read"})] {
                updates.push_str(&format!("{}\n", json!({"params":{"_meta":{"timestamp":date},"update":update}})));
            }
        }
        let primary = dir.join("chat_history.jsonl");
        let recovered = dir.join("updates.jsonl");
        std::fs::write(&primary, chat).unwrap();
        std::fs::write(&recovered, updates).unwrap();
        let page = load_history(&dir);
        assert!(page.truncated);
        assert_eq!(page.lines[0].body, "question 3");
        assert!(page.lines[..3].iter().all(|row| row.created_at == "2026-11-03T01:00:00Z"));
        assert!(page.lines[21..].iter().all(|row| row.created_at.is_empty()));
        std::fs::remove_file(primary).unwrap();
        std::fs::write(&recovered, event("orphan", json!({"sessionUpdate":"agent_message_chunk","content":{"text":"event-only reply"}}))).unwrap();
        assert_eq!(load_history(&dir).lines[0].body, "event-only reply");
        std::fs::remove_file(recovered).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn rewind_removes_the_indexed_turn_and_synthetic_followup_from_both_logs() {
        let dir = fixture("rewind-indexed");
        let chat = dir.join("chat_history.jsonl");
        let updates = dir.join("updates.jsonl");
        let keep_chat = "{\"type\":\"user\",\"content\":\"同一个问题\",\"prompt_index\":4}\n";
        let chat_before = format!("{keep_chat}{}\n{}\n",
            json!({"type":"user", "prompt_index":5, "content":"<user_query>同一个问题</user_query>"}),
            json!({"type":"assistant", "content":"要撤回的回复"}));
        let prompt = |id: &str, index| event(id, json!({
            "sessionUpdate":"user_message_chunk", "_meta":{"promptIndex":index}, "content":{"text":"同一个问题"}
        }));
        let keep_events = prompt("previous", 4);
        let current_events = |index| format!("{}{}{}{}", event("image", json!({
            "sessionUpdate":"user_message_chunk", "_meta":{"promptIndex":index},
            "content":{"type":"image","mimeType":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII="}
        })), prompt("current", index), event("answer", json!({
            "sessionUpdate":"agent_message_chunk","content":{"text":"要撤回的回复"}
        })), event("synthetic", json!({
            "sessionUpdate":"user_message_chunk", "_meta":{"promptIndex":6,"syntheticPrompt":true},
            "content":{"text":"自动续接"}
        })));
        std::fs::write(&chat, &chat_before).unwrap();
        let mismatched = format!("{keep_events}{}", current_events(3));
        std::fs::write(&updates, &mismatched).unwrap();
        let expected = bare(Role::User, "同一个问题".into());
        assert!(rewind_last_user_turn(&dir, &expected).is_err());
        assert_eq!(std::fs::read_to_string(&chat).unwrap(), chat_before);
        assert_eq!(std::fs::read_to_string(&updates).unwrap(), mismatched);

        std::fs::write(&updates, format!("{keep_events}{}", current_events(5))).unwrap();
        let view = load_history(&dir);
        let mut prompts = view.lines.iter().filter(|line| line.role == Role::User);
        prompts.next().unwrap();
        let latest = prompts.next().unwrap();
        assert_eq!(latest.source_offset.unwrap().offset, keep_events.len() as u64);
        assert!(prompts.next().is_none());
        rewind_last_user_turn(&dir, latest).unwrap();
        assert_eq!(std::fs::read_to_string(&chat).unwrap(), keep_chat);
        assert_eq!(std::fs::read_to_string(&updates).unwrap(), keep_events);
        let reopened = load_all_history(&dir);
        assert_eq!(reopened.lines.len(), 1);
        assert_eq!(reopened.lines[0].body, "同一个问题");
        std::fs::remove_file(updates).unwrap();
        std::fs::remove_file(chat).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn retained_answer_recovers_its_date_when_the_event_has_extra_text() {
        let dir = fixture("extended-answer-date");
        let saved = "文件修复已经验证，历史记录里的这份回答应当显示对应的原始时间。接下来继续检查文件审阅台。";
        let ambiguous = "这是一段足够长的回答，但事件流内存在两个可能对应的版本，因此不能把其中的时间随便填入。";
        let chat = [
            json!({"type":"user","content":"first question"}),
            json!({"type":"assistant","content":saved}),
            json!({"type":"user","content":"question missing from the event log"}),
            json!({"type":"assistant","content":ambiguous}),
        ];
        let event = |kind, body: String, timestamp| json!({
            "timestamp": timestamp, "params": {"update": {"sessionUpdate": kind, "content":{"text":body}}}
        });
        let events = [
            event("user_message_chunk", "first question".into(), 1795459792),
            event("agent_message_chunk", format!("{saved}事件尾部还保留了额外内容。"), 1795459798),
            event("user_message_chunk", "another question".into(), 1795459800),
            event("agent_message_chunk", format!("{ambiguous}第一个版本。"), 1795459801),
            event("user_message_chunk", "different question".into(), 1795459802),
            event("agent_message_chunk", format!("{ambiguous}第二个版本。"), 1795459803),
        ];
        let jsonl = |rows: &[Value]| rows.iter().map(Value::to_string).collect::<Vec<_>>().join("\n") + "\n";
        std::fs::write(dir.join("chat_history.jsonl"), jsonl(&chat)).unwrap();
        std::fs::write(dir.join("updates.jsonl"), jsonl(&events)).unwrap();
        let view = load_history(&dir);
        assert_eq!(view.lines[1].body, saved);
        assert_eq!(crate::time_format::parse_instant(&view.lines[1].created_at).unwrap().timestamp(), 1795459798);
        assert_eq!(view.lines[3].body, ambiguous);
        assert!(view.lines[3].created_at.is_empty());
        std::fs::remove_file(dir.join("chat_history.jsonl")).unwrap();
        std::fs::remove_file(dir.join("updates.jsonl")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn oversized_final_message_remains_complete_and_pageable() {
        let dir = fixture("large-row");
        let answer = "完整正文".repeat(180_000);
        std::fs::write(dir.join("chat_history.jsonl"), format!("{}\n{}\n",
            json!({"type":"user","content":"large answer"}), json!({"type":"assistant","content":answer}))).unwrap();
        let view = load_history(&dir);
        assert!(!view.truncated);
        assert_eq!(view.lines.len(), 2);
        assert_eq!(view.lines[1].body, answer);
        assert_eq!(view.lines[0].source_offset, Some(question_marks(&dir)[0].position));
        std::fs::remove_file(dir.join("chat_history.jsonl")).unwrap(); std::fs::remove_dir(dir).unwrap();
    }
}
