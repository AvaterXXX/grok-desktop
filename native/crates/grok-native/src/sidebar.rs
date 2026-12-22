//! Port of `renderer/sidebar-model.js`.
//! Saved order is retained until a drag or a new run moves an item.
//! Each project shows five sessions until it is expanded, unless the open session is past that fold.

use std::collections::{HashMap, HashSet};

use crate::sessions::SessionRow;

pub const PROJECT_SESSION_PREVIEW_LIMIT: usize = 5;

#[derive(Clone, Debug)]
pub struct Group {
    pub key: String,
    pub name: String,
    pub cwd: String,
    pub sessions: Vec<usize>,
}

#[derive(Clone, Debug)]
pub struct Fold {
    pub shown: Vec<usize>,
    pub hidden: usize,
    pub overflow: bool,
    pub expanded: bool,
    pub force_all: bool,
}

pub fn promote_project(order: &[String], key: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    std::iter::once(key).chain(order.iter().map(String::as_str))
        .filter(|item| !item.is_empty() && seen.insert(*item))
        .map(str::to_owned).collect()
}

pub fn promote_session<'a>(order: &'a [String], id: &'a str, siblings: impl Iterator<Item = &'a str>) -> Vec<String> {
    // Unlisted rows sort before saved rows. Save any unlisted siblings behind the new first row.
    let mut seen = HashSet::from([id]);
    let saved = order.iter().map(String::as_str)
        .filter(|item| !item.is_empty() && seen.insert(*item)).collect::<Vec<_>>();
    std::iter::once(id).chain(siblings.filter(|item| !item.is_empty() && seen.insert(*item)))
        .chain(saved).map(str::to_owned).collect()
}

pub fn group_sessions(
    sessions: &[SessionRow],
    which: &[usize],
    project_name: impl Fn(&SessionRow) -> String,
    project_key: impl Fn(&SessionRow) -> String,
    session_order: &[String],
    project_order: &[String],
) -> Vec<Group> {
    let mut order = Vec::new();
    let mut by_key: HashMap<String, Group> = HashMap::new();
    for index in which {
        let Some(session) = sessions.get(*index) else {
            continue;
        };
        let key = project_key(session);
        if key.is_empty() {
            continue;
        }
        if !by_key.contains_key(&key) {
            order.push(key.clone());
            by_key.insert(
                key.clone(),
                Group {
                    key: key.clone(),
                    name: project_name(session),
                    cwd: session.cwd.clone(),
                    sessions: Vec::new(),
                },
            );
        }
        if let Some(group) = by_key.get_mut(&key) {
            group.sessions.push(*index);
        }
    }
    let mut groups: Vec<Group> = order
        .into_iter()
        .filter_map(|key| by_key.remove(&key))
        .collect();
    for group in &mut groups {
        sort_indices(&mut group.sessions, sessions, session_order, |session| {
            session.id.clone()
        });
    }
    sort_groups(&mut groups, project_order);
    let group_key = |group: &Group| {
        if !group.key.is_empty() {
            group.key.clone()
        } else if !group.cwd.is_empty() {
            group.cwd.clone()
        } else {
            group.name.clone()
        }
    };
    let known: Vec<Group> = groups
        .iter()
        .filter(|group| project_order.iter().any(|key| key == &group_key(group)))
        .cloned()
        .collect();
    let mut unknown: Vec<Group> = groups
        .into_iter()
        .filter(|group| !project_order.iter().any(|key| key == &group_key(group)))
        .collect();
    unknown.sort_by(|left, right| {
        let left_at = left
            .sessions
            .first()
            .and_then(|index| sessions.get(*index))
            .map(|session| session.updated_at.as_str())
            .unwrap_or("");
        let right_at = right
            .sessions
            .first()
            .and_then(|index| sessions.get(*index))
            .map(|session| session.updated_at.as_str())
            .unwrap_or("");
        right_at.cmp(left_at)
    });
    known.into_iter().chain(unknown).collect()
}

fn sort_groups(groups: &mut [Group], project_order: &[String]) {
    let index = order_index(project_order);
    groups.sort_by(|left, right| {
        let left_key = if !left.key.is_empty() {
            left.key.as_str()
        } else if !left.cwd.is_empty() {
            left.cwd.as_str()
        } else {
            left.name.as_str()
        };
        let right_key = if !right.key.is_empty() {
            right.key.as_str()
        } else if !right.cwd.is_empty() {
            right.cwd.as_str()
        } else {
            right.name.as_str()
        };
        index
            .get(left_key)
            .copied()
            .unwrap_or(-1)
            .cmp(&index.get(right_key).copied().unwrap_or(-1))
    });
}

fn sort_indices(
    indices: &mut [usize],
    sessions: &[SessionRow],
    order: &[String],
    key_fn: impl Fn(&SessionRow) -> String,
) {
    let index = order_index(order);
    indices.sort_by(|left, right| {
        let left_key = sessions.get(*left).map(&key_fn).unwrap_or_default();
        let right_key = sessions.get(*right).map(&key_fn).unwrap_or_default();
        index
            .get(left_key.as_str())
            .copied()
            .unwrap_or(-1)
            .cmp(&index.get(right_key.as_str()).copied().unwrap_or(-1))
    });
}

fn order_index(order: &[String]) -> HashMap<&str, i64> {
    let mut index = HashMap::new();
    for (position, key) in order.iter().enumerate() {
        index.insert(key.as_str(), position as i64);
    }
    index
}

pub fn preview(
    list: &[usize],
    sessions: &[SessionRow],
    limit: usize,
    expanded: bool,
    active_id: Option<&str>,
) -> Fold {
    let unlimited = limit == 0;
    let overflow = !unlimited && list.len() > limit;
    let active_index = active_id
        .and_then(|id| {
            list.iter()
                .position(|index| sessions.get(*index).map(|session| session.id == id).unwrap_or(false))
        })
        .map(|index| index as isize)
        .unwrap_or(-1);
    let force_all = overflow && active_index >= limit as isize;
    let show_all = unlimited || !overflow || expanded || force_all;
    let shown = if show_all {
        list.to_vec()
    } else {
        list.iter().take(limit).copied().collect()
    };
    Fold {
        hidden: if show_all { 0 } else { list.len() - limit },
        shown,
        overflow,
        expanded,
        force_all,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn row(id: &str, cwd: &str, updated: &str) -> SessionRow {
        SessionRow {
            id: id.into(),
            cwd: cwd.into(),
            title: id.into(),
            summary: String::new(),
            created_at: updated.into(),
            updated_at: updated.into(),
            model: String::new(),
            effort: String::new(),
            context_cap: 0,
            messages: 1,
            dir: PathBuf::new(),
        }
    }

    #[test]
    fn known_projects_keep_saved_order_and_preview_stops_at_five() {
        let sessions = vec![
            row("new", r"D:\new", "2026-11-09T00:00:00Z"),
            row("a", r"D:\alpha", "2026-11-01T00:00:00Z"),
            row("b", r"D:\beta", "2026-11-08T00:00:00Z"),
        ];
        let which = vec![0, 1, 2];
        let groups = group_sessions(
            &sessions,
            &which,
            |session| session.cwd.clone(),
            |session| session.cwd.clone(),
            &[],
            &[r"D:\beta".into(), r"D:\alpha".into()],
        );
        let keys: Vec<&str> = groups.iter().map(|group| group.key.as_str()).collect();
        assert_eq!(keys, [r"D:\beta", r"D:\alpha", r"D:\new"]);
        let many: Vec<SessionRow> = (0..8)
            .map(|index| row(&format!("s{index}"), r"D:\work", &format!("2026-11-0{index}T00:00:00Z")))
            .collect();
        let indices: Vec<usize> = (0..8).collect();
        let fold = preview(&indices, &many, 5, false, None);
        assert_eq!(fold.shown.len(), 5);
        assert_eq!(fold.hidden, 3);
        let fold = preview(&indices, &many, 5, false, Some("s6"));
        assert!(fold.force_all);
        assert_eq!(fold.shown.len(), 8);
    }
}
