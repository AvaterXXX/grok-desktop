//! Port of `src/project-dirs.js`.
//! A project is a named list of local directories. A session belongs to a project
//! when settings map its id, or when its cwd equals one of the project's directories.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::Value;

use crate::sessions::SessionRow;

#[derive(Clone, Debug)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub dirs: Vec<String>,
}

pub fn trim_dir(value: &str) -> String {
    let mut text = value.trim().to_string();
    let mut units = text.encode_utf16().count();
    while units > 3 && (text.ends_with('/') || text.ends_with('\\')) {
        text.pop();
        units -= 1;
    }
    text
}

pub fn dir_key(value: &str) -> String {
    trim_dir(value).to_lowercase()
}

pub fn is_local_dir(value: &str) -> bool {
    let full = trim_dir(value);
    if full.is_empty() || full.encode_utf16().count() > 1024 {
        return false;
    }
    if full.starts_with('/') {
        return true;
    }
    let mut chars = full.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    if chars.next() != Some(':') {
        return false;
    }
    matches!(chars.next(), Some('/' | '\\'))
}

fn valid_project_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("p-") else {
        return false;
    };
    (4..=40).contains(&rest.len())
        && rest
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn valid_session_id(id: &str) -> bool {
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    let mut count = 1usize;
    for ch in chars {
        if count >= 256 {
            return false;
        }
        if !(ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | ':' | '-')) {
            return false;
        }
        count += 1;
    }
    true
}

pub fn clean_projects(value: Option<&Value>) -> Vec<Project> {
    let Some(Value::Array(list)) = value else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    for item in list {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let id = obj.get("id").and_then(Value::as_str).unwrap_or("").trim();
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let name: String = name.chars().take(80).collect();
        if !valid_project_id(id) || name.is_empty() || !seen_ids.insert(id.to_string()) {
            continue;
        }
        let mut dirs = Vec::new();
        let mut seen_dirs = std::collections::HashSet::new();
        if let Some(Value::Array(raw)) = obj.get("dirs") {
            for dir in raw {
                let Some(text) = dir.as_str() else {
                    continue;
                };
                let full = trim_dir(text);
                let key = dir_key(&full);
                if !is_local_dir(&full) || key.is_empty() || !seen_dirs.insert(key) {
                    continue;
                }
                dirs.push(full);
                if dirs.len() >= 24 {
                    break;
                }
            }
        }
        if dirs.is_empty() {
            seen_ids.remove(id);
            continue;
        }
        out.push(Project {
            id: id.to_string(),
            name,
            dirs,
        });
        if out.len() >= 200 {
            break;
        }
    }
    out
}

pub fn clean_session_projects(value: Option<&Value>) -> std::collections::HashMap<String, String> {
    let Some(Value::Object(map)) = value else {
        return std::collections::HashMap::new();
    };
    let mut out = std::collections::HashMap::new();
    for (session_id, project_id) in map {
        if out.len() >= 500 {
            break;
        }
        let Some(project_id) = project_id.as_str() else {
            continue;
        };
        if !valid_session_id(session_id) || !valid_project_id(project_id) {
            continue;
        }
        out.insert(session_id.clone(), project_id.to_string());
    }
    out
}

pub fn project_for_session<'a>(
    session: &SessionRow,
    projects: &'a [Project],
    session_projects: &std::collections::HashMap<String, String>,
) -> Option<&'a Project> {
    if let Some(linked) = session_projects.get(&session.id) {
        if let Some(hit) = projects.iter().find(|item| &item.id == linked) {
            return Some(hit);
        }
    }
    project_for_cwd(&session.cwd, projects)
}

pub fn project_for_cwd<'a>(cwd: &str, projects: &'a [Project]) -> Option<&'a Project> {
    let key = dir_key(cwd);
    if key.is_empty() {
        return None;
    }
    projects
        .iter()
        .find(|item| item.dirs.iter().any(|dir| dir_key(dir) == key))
}

pub fn save_new_session_project(
    projects: &mut Vec<Project>,
    links: &mut HashMap<String, String>,
    order: &mut Vec<String>,
    mut selection: Project,
    session: &SessionRow,
    sessions: &[SessionRow],
) {
    let old_key = if selection.id.is_empty() { session.cwd.clone() } else { selection.id.clone() };
    let existing = projects.iter().position(|project| project.id == selection.id)
        .or_else(|| projects.iter().position(|project| project.name == selection.name));
    let taken: HashSet<_> = selection.dirs.iter().map(|dir| dir_key(dir)).collect();
    let index = if let Some(index) = existing {
        selection.id = projects[index].id.clone();
        projects[index] = selection;
        index
    } else {
        selection.id = fresh_project_id();
        projects.push(selection);
        projects.len() - 1
    };
    let id = projects[index].id.clone();
    for (other, project) in projects.iter_mut().enumerate() {
        if other != index { project.dirs.retain(|dir| !taken.contains(&dir_key(dir))); }
    }
    projects.retain(|project| !project.dirs.is_empty());
    links.insert(session.id.clone(), id.clone());
    for known in sessions {
        if links.get(&known.id) == Some(&id) && !known.cwd.is_empty() && !taken.contains(&dir_key(&known.cwd)) {
            links.remove(&known.id);
        }
    }
    if !old_key.is_empty() && old_key != id {
        if let Some(index) = order.iter().position(|key| key == &old_key) {
            order[index] = id;
        } else if !order.contains(&id) {
            order.insert(0, id);
        }
        let mut seen = HashSet::new();
        order.retain(|key| seen.insert(key.clone()));
    }
}

pub fn prompt_text(
    session: &SessionRow,
    projects: &[Project],
    links: &HashMap<String, String>,
    text: &str,
) -> String {
    // The CLI parses slash commands before forwarding normal text to the model.
    let slash_command = text.split_whitespace().next().and_then(|word| word.strip_prefix('/'))
        .is_some_and(|word| !word.is_empty() && word.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':')));
    if slash_command || !is_local_dir(&session.cwd) {
        return text.to_string();
    }

    let mut prompt = format!("<user_info>\nWorking directory selected by the user for this conversation: {}\n", session.cwd);
    prompt.push_str("Run commands there by default. The user wants helper scripts, scratch files and generated task files placed in this working directory, using relative paths where practical. Use a different location, including the system temp folder, only when the user's request or project instructions call for it.\n");
    if let Some(project) = project_for_session(session, projects, links) {
        let cwd = dir_key(&session.cwd);
        let mut extra = project.dirs.iter().filter(|dir| dir_key(dir) != cwd).peekable();
        if extra.peek().is_some() {
            prompt.push_str("\nAdditional project directories you can read and write:\n");
            for dir in extra {
                prompt.push_str("- ");
                prompt.push_str(dir);
                prompt.push('\n');
            }
        }
    }
    prompt.push_str("</user_info>\n");
    prompt.push_str(text);
    prompt
}

/// Last path segment. Electron's `projectName` uses this when no project record matches.
pub fn folder_name(cwd: &str) -> String {
    if cwd.is_empty() {
        return "其他".into();
    }
    let normalized = cwd.replace('\\', "/");
    normalized
        .split('/')
        .filter(|part| !part.is_empty())
        .next_back()
        .unwrap_or(cwd)
        .to_string()
}

pub fn sidebar_project_key(
    session: &SessionRow,
    projects: &[Project],
    session_projects: &std::collections::HashMap<String, String>,
) -> String {
    if let Some(project) = project_for_session(session, projects, session_projects) {
        if !project.id.is_empty() {
            return project.id.clone();
        }
    }
    if !session.cwd.is_empty() {
        return session.cwd.clone();
    }
    folder_name(&session.cwd)
}

pub fn sidebar_project_name(
    session: &SessionRow,
    projects: &[Project],
    session_projects: &std::collections::HashMap<String, String>,
) -> String {
    if let Some(project) = project_for_session(session, projects, session_projects) {
        if !project.name.is_empty() {
            return project.name.clone();
        }
    }
    folder_name(&session.cwd)
}

pub fn fresh_project_id() -> String {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    format!("p-{millis:x}")
}

pub fn attach_directory(
    projects: &mut Vec<Project>,
    links: &mut HashMap<String, String>,
    key: &str,
    dir: &str,
    name_hint: &str,
    session_ids: &[String],
) -> Result<String, String> {
    let dir = trim_dir(dir);
    if !is_local_dir(&dir) || !Path::new(&dir).is_dir() {
        return Err("这不是本机目录".into());
    }
    let id = ensure_project(projects, key, name_hint, Some(&dir))?;
    let dir_k = dir_key(&dir);
    for project in projects.iter_mut() {
        if project.id == id {
            if !project.dirs.iter().any(|item| dir_key(item) == dir_k) {
                if project.dirs.len() >= 24 {
                    return Err("这个项目的目录已经满了".into());
                }
                project.dirs.push(dir.clone());
            }
        } else {
            project.dirs.retain(|item| dir_key(item) != dir_k);
        }
    }
    projects.retain(|project| !project.dirs.is_empty());
    for session_id in session_ids {
        if valid_session_id(session_id) {
            links.insert(session_id.clone(), id.clone());
        }
    }
    Ok(id)
}

pub fn rename_named(
    projects: &mut Vec<Project>,
    links: &mut HashMap<String, String>,
    key: &str,
    name: &str,
    session_ids: &[String],
) -> Result<String, String> {
    let name: String = name.trim().chars().take(80).collect();
    if name.is_empty() {
        return Err("名称不能为空".into());
    }
    let id = ensure_project(projects, key, &name, None)?;
    if let Some(project) = projects.iter_mut().find(|project| project.id == id) {
        project.name = name;
    }
    for session_id in session_ids {
        if valid_session_id(session_id) {
            links.insert(session_id.clone(), id.clone());
        }
    }
    Ok(id)
}

fn ensure_project(projects: &mut Vec<Project>, key: &str, name_hint: &str, extra: Option<&str>) -> Result<String, String> {
    if let Some(project) = projects.iter().find(|project| project.id == key) {
        return Ok(project.id.clone());
    }
    let key_k = dir_key(key);
    if let Some(project) = projects.iter().find(|project| project.dirs.iter().any(|dir| dir_key(dir) == key_k)) {
        return Ok(project.id.clone());
    }
    let mut dirs = Vec::new();
    if is_local_dir(key) && Path::new(key).is_dir() {
        dirs.push(trim_dir(key));
    }
    if let Some(extra) = extra {
        let extra = trim_dir(extra);
        if is_local_dir(&extra) && dirs.iter().all(|dir| dir_key(dir) != dir_key(&extra)) {
            dirs.push(extra);
        }
    }
    if dirs.is_empty() {
        return Err("这个分组还没有本机目录".into());
    }
    let hint = name_hint.trim();
    let name = if hint.is_empty() {
        folder_name(key)
    } else {
        hint.chars().take(80).collect()
    };
    let id = fresh_project_id();
    projects.push(Project { id: id.clone(), name, dirs });
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_directory_length_uses_the_same_utf16_limit_as_the_renderer() {
        assert!(is_local_dir(&format!("D:/{}", "中".repeat(400))));
        assert!(!is_local_dir(&format!("D:/{}", "😀".repeat(512))));
    }

    #[test]
    fn new_session_replaces_removed_directories_and_keeps_other_session_links() {
        let row = |id: &str, cwd: &str| SessionRow { id: id.into(), cwd: cwd.into(), title: String::new(),
            summary: String::new(), created_at: String::new(), updated_at: String::new(), model: String::new(),
            effort: String::new(), context_cap: 0, messages: 0, dir: Default::default() };
        let mut projects = vec![
            Project { id: "p-team".into(), name: "Team".into(), dirs: vec!["D:/old".into(), "D:/main".into()] },
            Project { id: "p-other".into(), name: "Other".into(), dirs: vec!["D:/other".into(), "D:/next".into()] },
        ];
        let first = row("new", "D:/next");
        let mut links = HashMap::from([("old".into(), "p-team".into()), ("archived".into(), "p-other".into())]);
        let mut order = vec!["D:/next".into(), "p-team".into(), "p-other".into()];
        save_new_session_project(&mut projects, &mut links, &mut order,
            Project { id: String::new(), name: "Team".into(), dirs: vec!["D:/next".into(), "D:/main".into()] },
            &first, &[row("old", "D:/old"), first.clone()]);
        assert_eq!(projects[0].dirs, ["D:/next", "D:/main"]);
        assert_eq!(projects[1].dirs, ["D:/other"]);
        assert_eq!(order, ["p-team", "p-other"]);
        assert!(!links.contains_key("old"));
        assert_eq!(links["new"], "p-team");
        assert_eq!(links["archived"], "p-other");
        let text = prompt_text(&first, &projects, &links, "查看目录");
        assert!(text.contains("Working directory selected by the user for this conversation: D:/next\n"));
        assert!(text.contains("Additional project directories you can read and write:\n- D:/main\n</user_info>"));
        assert_eq!(crate::history::clean_user_text(&text), "查看目录");
    }
}
