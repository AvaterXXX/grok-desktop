//! Memory entries and skill names.
//! `src/memory.js` stores notes in `~/.grok/memory/entries.json`.
//! `src/skills.js` lists `SKILL.md` directories, higher-priority scope wins.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::paths::{grok_home, home_dir, memory_entries_path};

#[derive(Clone, Debug)]
pub struct Note {
    pub id: String,
    pub title: String,
    pub body: String,
    pub kind: String,
    pub category: String,
    pub updated_at: String,
}

#[derive(Clone, Debug)]
pub struct Skill {
    pub name: String,
    pub scope: String,
    pub description: String,
    pub file: PathBuf,
}

pub fn load_notes() -> Result<Vec<Note>, String> {
    let root = memory_entries_path().parent().unwrap_or(Path::new(".")).to_path_buf();
    let value = read_memory_store(&root)?;
    notes_from_store(&value)
}

fn notes_from_store(value: &Value) -> Result<Vec<Note>, String> {
    let Some(items) = value.get("items").and_then(Value::as_array) else {
        return Err("记忆文件缺少条目列表".into());
    };
    let mut notes = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        let body = item.get("body").and_then(Value::as_str).unwrap_or("").to_string();
        let title = item.get("title").and_then(Value::as_str).unwrap_or("").trim();
        let title = if title.is_empty() {
            body.chars().take(48).collect()
        } else {
            title.to_string()
        };
        let kind = if item.get("type").and_then(Value::as_str) == Some("experience") { "experience" } else { "note" }.to_string();
        if title.is_empty() && body.is_empty() {
            continue;
        }
        let category = normalize_category(item.get("category").and_then(Value::as_str).unwrap_or("other"));
        let updated_at = item.get("updatedAt").or_else(|| item.get("createdAt")).and_then(Value::as_str).unwrap_or("").to_string();
        notes.push(Note { id: id.to_string(), title, body, kind, category, updated_at });
    }
    notes.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
    Ok(notes)
}

pub const MEMORY_CATEGORIES: [&str; 7] = ["frontend", "backend", "api", "desktop", "build", "ops", "other"];

fn normalize_category(category: &str) -> String {
    let category = category.to_lowercase();
    if MEMORY_CATEGORIES.contains(&category.as_str()) { category } else { "other".into() }
}

pub fn memory_matches(note: &Note, kind: &str, category: &str, experience_enabled: bool) -> bool {
    (kind == "all" || kind == note.kind)
        && (experience_enabled || kind != "all" || note.kind != "experience")
        && (category.is_empty() || note.kind != "experience" || category == note.category)
}

pub fn memory_enabled() -> Result<bool, String> {
    let config = crate::cli_config::read(&grok_home().join("config.toml"))?;
    Ok(config.get("memory").and_then(|memory| memory.get("enabled")).and_then(toml_edit::Item::as_bool).unwrap_or(false))
}

pub fn set_memory_enabled(enabled: bool) -> Result<(), String> {
    set_memory_enabled_in(&grok_home().join("config.toml"), enabled)
}

fn set_memory_enabled_in(path: &Path, enabled: bool) -> Result<(), String> {
    let _guard = crate::cli_config::WRITE_LOCK.lock().map_err(|_| "配置文件锁失败".to_string())?;
    let mut config = crate::cli_config::read(path)?;
    crate::cli_config::set(&mut config, "memory", "enabled", enabled.into())?;
    crate::file_store::write_atomic(path, config.to_string().as_bytes()).map_err(|err| err.to_string())
}

pub fn save_note(id: Option<&str>, title: &str, body: &str, kind: &str, category: &str) -> Result<String, String> {
    save_note_in(&grok_home().join("memory"), id, title, body, kind, category)
}

pub fn delete_note(id: &str) -> Result<(), String> {
    update_memory(&grok_home().join("memory"), |items| {
        let index = items.iter().position(|item| item.get("id").and_then(Value::as_str) == Some(id))
            .ok_or_else(|| "记忆条目不存在".to_string())?;
        items.remove(index);
        Ok(())
    })
}

fn save_note_in(root: &Path, id: Option<&str>, title: &str, body: &str, kind: &str, category: &str) -> Result<String, String> {
    let body = body.trim();
    if body.is_empty() && id.is_none() { return Err("内容为空".into()); }
    let kind = if kind == "experience" { "experience" } else { "note" };
    let category = normalize_category(category);
    let is_new = id.is_none();
    let id = id.map(str::to_string).unwrap_or_else(new_note_id);
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    update_memory(root, |items| {
        let mut entry = if let Some(index) = items.iter().position(|item| item.get("id").and_then(Value::as_str) == Some(id.as_str())) {
            items.remove(index)
        } else if is_new {
            json!({ "id": id, "createdAt": now })
        } else { return Err("记忆条目不存在".into()); };
        let title = if !title.trim().is_empty() { title.trim().to_string() }
            else if !body.is_empty() { body.chars().take(48).collect() }
            else { entry.get("title").and_then(Value::as_str).unwrap_or("").to_string() };
        let body = if body.is_empty() { entry.get("body").and_then(Value::as_str).unwrap_or("").to_string() }
            else { body.to_string() };
        if body.trim().is_empty() { return Err("内容为空".into()); }
        let map = entry.as_object_mut().ok_or_else(|| "记忆条目格式无效".to_string())?;
        map.insert("title".into(), Value::String(title));
        map.insert("body".into(), Value::String(body.to_string()));
        map.insert("type".into(), Value::String(kind.to_string()));
        map.insert("category".into(), if kind == "experience" { Value::String(category.to_string()) } else { Value::Null });
        map.insert("updatedAt".into(), Value::String(now));
        items.insert(0, entry);
        Ok(())
    })?;
    Ok(id)
}

fn new_note_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    format!("new-{now:x}-{:x}-{:x}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

fn read_memory_store(root: &Path) -> Result<Value, String> {
    let path = root.join("entries.json");
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let value: Value = serde_json::from_str(&text).map_err(|err| format!("记忆文件无效：{err}"))?;
            if !value.get("items").is_some_and(Value::is_array) { return Err("记忆文件缺少条目列表".into()); }
            Ok(value)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let legacy = match std::fs::read_to_string(root.join("MEMORY.md")) {
                Ok(text) => text,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(err) => return Err(err.to_string()),
            };
            let mut items = Vec::new();
            let mut title = String::new();
            let mut body = String::new();
            let mut unknown_prefix = false;
            for line in legacy.lines().chain(std::iter::once("## ")) {
                if let Some(heading) = line.strip_prefix("## ") {
                    if !title.is_empty() && !body.trim().is_empty() {
                        let index = items.len();
                        let content = body.trim().to_string();
                        items.push(json!({ "id": format!("legacy-{index}"), "type": "note", "title": title, "body": content, "category": null }));
                    }
                    title = heading.trim().to_string();
                    body.clear();
                } else if !title.is_empty() {
                    body.push_str(line); body.push('\n');
                } else if !line.trim().is_empty() && !line.starts_with("# Memory") && !line.starts_with('>') {
                    unknown_prefix = true;
                }
            }
            if unknown_prefix { return Err("旧版 MEMORY.md 包含无法安全迁移的内容；请先在现有版本中迁移".into()); }
            let old_experience = match std::fs::read_to_string(root.join("EXPERIENCE.md")) {
                Ok(text) => text,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(err) => return Err(err.to_string()),
            };
            if !old_experience.trim().is_empty() {
                let mut title = String::new();
                let mut body = String::new();
                let mut category = String::from("other");
                for line in old_experience.lines().chain(std::iter::once("## ")) {
                    if let Some(heading) = line.strip_prefix("## ") {
                        if !title.is_empty() && !body.trim().is_empty() {
                            items.push(json!({ "id": format!("legacy-experience-{}", items.len()), "type": "experience", "title": title, "body": body.trim(), "category": category }));
                        }
                        let heading = heading.trim();
                        if let Some(end) = heading.strip_prefix('[').and_then(|rest| rest.find(']')) {
                            category = heading[1..end + 1].to_string();
                            title = heading[end + 2..].trim().to_string();
                        } else { category = "other".into(); title = heading.to_string(); }
                        body.clear();
                    } else if !title.is_empty() {
                        body.push_str(line); body.push('\n');
                    } else if !line.trim().is_empty() && !line.starts_with("# Experience") && !line.starts_with('>') {
                        return Err("旧版 EXPERIENCE.md 包含无法安全迁移的内容；请先在现有版本中迁移".into());
                    }
                }
            }
            Ok(json!({ "version": 1, "items": items }))
        }
        Err(err) => Err(err.to_string()),
    }
}

fn update_memory(root: &Path, edit: impl FnOnce(&mut Vec<Value>) -> Result<(), String>) -> Result<(), String> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().map_err(|_| "记忆文件锁失败".to_string())?;
    let mut store = read_memory_store(root)?;
    let items = store.get_mut("items").and_then(Value::as_array_mut).ok_or("记忆文件缺少条目列表")?;
    edit(items)?;
    let (mut notes, mut experiences) = (String::from("# Memory\n\n> Managed by Grok Desktop\n\n"),
        String::from("# Experience\n\n> Managed by Grok Desktop · read only when relevant or when the user asks\n\n"));
    for item in items.iter() {
        let title = item.get("title").and_then(Value::as_str).unwrap_or("Note");
        let body = item.get("body").and_then(Value::as_str).unwrap_or("").trim();
        if item.get("type").and_then(Value::as_str) == Some("experience") {
            let cat = item.get("category").and_then(Value::as_str).unwrap_or("other");
            experiences.push_str(&format!("## [{cat}] {title}\n\n{body}\n\n"));
        } else {
            let day = item.get("updatedAt").or_else(|| item.get("createdAt")).and_then(Value::as_str)
                .and_then(|date| date.get(..10)).map(str::to_string).unwrap_or_else(|| chrono::Utc::now().format("%Y-%m-%d").to_string());
            notes.push_str(&format!("## {title} ({day})\n\n{body}\n\n"));
        }
    }
    let data = serde_json::to_vec_pretty(&store).map_err(|err| err.to_string())?;
    crate::file_store::write_atomic(&root.join("entries.json"), &data).map_err(|err| err.to_string())?;
    crate::file_store::write_atomic(&root.join("MEMORY.md"), notes.as_bytes()).map_err(|err| err.to_string())?;
    crate::file_store::write_atomic(&root.join("EXPERIENCE.md"), experiences.as_bytes()).map_err(|err| err.to_string())
}

pub fn load_skills(cwd: Option<&Path>) -> Vec<Skill> {
    let home = grok_home();
    let mut roots = vec![
        ("bundled", home.join("bundled").join("skills"), 2i32),
        ("user", home.join("skills"), 3),
        ("user-commands", home.join("commands"), 3),
    ];
    for extra in [
        home_dir().join(".agents").join("skills"),
        home_dir().join(".claude").join("skills"),
        home_dir().join(".cursor").join("skills"),
    ] {
        roots.push(("compat", extra, 1));
    }
    if let Some(cwd) = cwd {
        roots.push(("project", cwd.join(".grok").join("skills"), 4));
    }
    let mut best: std::collections::HashMap<String, (i32, Skill)> = std::collections::HashMap::new();
    for (scope, dir, priority) in roots {
        if !dir.is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                continue;
            }
            let skill_dir = entry.path();
            if !skill_dir.join("SKILL.md").is_file() {
                continue;
            }
            let file = skill_dir.join("SKILL.md");
            let Ok(markdown) = std::fs::read_to_string(&file) else { continue; };
            let (declared_name, description) = skill_metadata(&markdown);
            let name = if declared_name.is_empty() { entry.file_name().to_string_lossy().to_string() } else { declared_name };
            let skill = Skill {
                name: name.clone(),
                scope: scope.to_string(),
                description,
                file,
            };
            match best.get(&name) {
                Some((prev, _)) if *prev > priority => {}
                _ => {
                    best.insert(name, (priority, skill));
                }
            }
        }
    }
    let mut skills: Vec<Skill> = best.into_values().map(|(_, skill)| skill).collect();
    skills.sort_by(|left, right| left.name.cmp(&right.name));
    skills
}

fn skill_metadata(markdown: &str) -> (String, String) {
    let mut lines = markdown.lines();
    let fallback = |body: &str| body.chars().take(160).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    if lines.next() != Some("---") { return (String::new(), fallback(markdown)); }
    if !lines.clone().any(|line| line == "---") { return (String::new(), fallback(markdown)); }
    let (mut name, mut description) = (String::new(), String::new());
    let mut short_description = String::new();
    let mut description_block = "";
    for line in lines.by_ref() {
        if line == "---" { break; }
        if !description_block.is_empty() && line.starts_with([' ', '\t']) {
            let target = if description_block == "short-description" { &mut short_description } else { &mut description };
            if !target.is_empty() { target.push(' '); }
            target.push_str(&line.split_whitespace().collect::<Vec<_>>().join(" "));
            continue;
        }
        description_block = "";
        if line.starts_with([' ', '\t']) { continue; }
        if let Some((key, value)) = line.split_once(':') {
            let value = value.trim().trim_matches(['\'', '"']);
            match key.trim() {
                "name" => name = value.to_string(),
                "description" | "short-description" => {
                    if matches!(value, ">" | ">-" | ">+" | "|" | "|-" | "|+") {
                        description_block = if key.trim() == "short-description" { "short-description" } else { "description" };
                    } else if key.trim() == "short-description" { short_description = value.to_string(); }
                    else { description = value.to_string(); }
                }
                _ => {}
            }
        }
    }
    if !short_description.is_empty() { description = short_description; }
    if description.is_empty() { description = fallback(&lines.collect::<Vec<_>>().join("\n")); }
    (name, description)
}

fn normalized_skill_name(name: &str) -> Result<String, String> {
    let mut safe = String::new();
    let mut replacing = false;
    for ch in name.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' { safe.push(ch); replacing = false; }
        else if !replacing { safe.push('-'); replacing = true; }
    }
    let safe = safe.trim_matches('-').to_string();
    if safe.is_empty() { Err("名称无效：请用英文、数字和短横线，例如 code-review".into()) } else { Ok(safe) }
}

pub fn create_skill_from_description(name: &str, description: &str) -> Result<PathBuf, String> {
    let name = normalized_skill_name(name)?;
    let description = if description.is_empty() { format!("Skill {name}") } else { description.to_string() };
    let markdown = format!("---\nname: {name}\ndescription: >\n  {description}\n---\n\n# {name}\n\nDescribe what this skill does and when Grok should use it.\n\n## Steps\n\n1. …\n");
    create_skill(&name, &markdown)?;
    Ok(grok_home().join("skills").join(name).join("SKILL.md"))
}

pub fn read_skill(skill: &Skill) -> Result<String, String> {
    std::fs::read_to_string(&skill.file).map_err(|err| err.to_string())
}

pub fn write_skill(skill: &Skill, markdown: &str) -> Result<(), String> {
    if !skill.file.is_file() { return Err("Skill 文件不存在".into()); }
    crate::file_store::write_atomic(&skill.file, markdown.as_bytes()).map_err(|err| err.to_string())
}

pub fn create_skill(name: &str, markdown: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 128 || !name.chars().all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_') {
        return Err("名称只能包含小写英文字母、数字、短横线和下划线".into());
    }
    let dir = grok_home().join("skills").join(name);
    std::fs::create_dir_all(dir.parent().ok_or("Skill 目录无效")?).map_err(|err| err.to_string())?;
    std::fs::create_dir(&dir).map_err(|err| format!("无法创建 Skill：{err}"))?;
    let fallback = format!("---\nname: {name}\ndescription: Skill {name}\n---\n\n# {name}\n\n描述此技能的用途和步骤。\n");
    let content = if markdown.trim().is_empty() { fallback.as_str() } else { markdown };
    crate::file_store::write_atomic(&dir.join("SKILL.md"), content.as_bytes()).map_err(|err| err.to_string())
}

pub fn plugin_places() -> Vec<PathBuf> {
    let home = grok_home();
    [home.join("plugins"), home.join("mcp")]
        .into_iter()
        .filter(|path| path.is_dir())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_edits_preserve_other_entries_and_update_cli_mirrors() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("grok-native-memory-{}-{unique}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let one = save_note_in(&root, None, "偏好", "中文\n保留换行", "note", "other").unwrap();
        let two = save_note_in(&root, None, "约定", "谨慎部署", "experience", "ops").unwrap();
        save_note_in(&root, Some(&one), "偏好", "中文回复", "note", "other").unwrap();
        let value = read_memory_store(&root).unwrap();
        assert_eq!(value["items"].as_array().unwrap().len(), 2);
        assert!(std::fs::read_to_string(root.join("MEMORY.md")).unwrap().contains("中文回复"));
        assert!(std::fs::read_to_string(root.join("EXPERIENCE.md")).unwrap().contains("[ops] 约定"));
        assert!(save_note_in(&root, Some("missing"), "x", "y", "note", "other").is_err());
        assert!(value["items"].as_array().unwrap().iter().any(|entry| entry["id"] == two));
        save_note_in(&root, Some(&one), "", "", "note", "other").unwrap();
        let notes = notes_from_store(&read_memory_store(&root).unwrap()).unwrap();
        assert_eq!(notes[0].id, one);
        assert_eq!(notes[0].body, "中文回复");
        let experience = notes.iter().find(|note| note.id == two).unwrap();
        assert!(!memory_matches(experience, "all", "", false));
        assert!(memory_matches(experience, "experience", "ops", false));
        assert!(!memory_matches(experience, "experience", "api", true));
        assert!(memory_matches(&notes[0], "all", "api", false));
        let config = root.join("config.toml");
        std::fs::write(&config, "# keep me\nmodel = 'test'\n[memory]\nenabled = false\nother = 42\n").unwrap();
        set_memory_enabled_in(&config, true).unwrap();
        let changed = std::fs::read_to_string(&config).unwrap();
        assert!(changed.contains("# keep me"));
        let doc = crate::cli_config::read(&config).unwrap();
        assert_eq!(doc["memory"]["enabled"].as_bool(), Some(true));
        assert_eq!(doc["memory"]["other"].as_integer(), Some(42));
        assert_eq!(doc["model"].as_str(), Some("test"));
        std::fs::write(&config, "[broken").unwrap();
        assert!(set_memory_enabled_in(&config, false).is_err());
        assert_eq!(std::fs::read_to_string(&config).unwrap(), "[broken");
        std::fs::remove_file(config).unwrap();
        for name in ["entries.json", "MEMORY.md", "EXPERIENCE.md"] { std::fs::remove_file(root.join(name)).unwrap(); }
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn skill_metadata_and_file_edits_keep_the_selected_file() {
        assert_eq!(skill_metadata("---\nname: helper\ndescription: >\n  first line\n  second line\n---\nbody"),
            ("helper".into(), "first line second line".into()));
        assert_eq!(skill_metadata("---\nname: helper\nshort-description: short\ndescription: long\n---\nbody"), ("helper".into(), "short".into()));
        assert_eq!(skill_metadata("---\nname: helper\n---\nfirst\nsecond"), ("helper".into(), "first second".into()));
        assert_eq!(normalized_skill_name(" My Helper ").unwrap(), "my-helper");
        assert!(normalized_skill_name("中文名").is_err());
        assert!(create_skill("../unsafe", "").is_err());
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-native-skill-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("SKILL.md");
        std::fs::write(&file, "old").unwrap();
        let skill = Skill { name: "helper".into(), scope: "user".into(), description: String::new(), file: file.clone() };
        write_skill(&skill, "new\ncontent").unwrap();
        assert_eq!(read_skill(&skill).unwrap(), "new\ncontent");
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
