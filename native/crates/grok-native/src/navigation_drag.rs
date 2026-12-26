//! Native equivalents of the sidebar and tab drag gestures.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind { Session, Project, Tab }
#[derive(Clone)]
pub(super) struct Drag { kind: Kind, key: String, title: String, background: u32, foreground: u32 }
impl Render for Drag {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px(px(10.)).py(px(7.)).rounded(px(7.)).bg(rgb(self.background)).text_color(rgb(self.foreground))
            .text_size(px(12.)).max_w(px(260.)).overflow_hidden().text_ellipsis().child(self.title.clone())
    }
}
fn move_key(mut order: Vec<String>, from: &str, to: &str, after: bool) -> Vec<String> {
    if from == to { return order; }
    order.retain(|id| id != from);
    if let Some(at) = order.iter().position(|id| id == to) { order.insert(at + usize::from(after), from.into()); }
    order
}
impl Shell {
    pub(super) fn promote_running_sidebar(&mut self, id: &str) {
        if self.settings.pinned.iter().any(|pinned| pinned == id) || self.settings.archived.contains(id) { return; }
        let Some(row) = self.sessions.iter().find(|row| row.id == id) else { return; };
        let key_of = |row| sidebar_project_key(row, &self.settings.projects, &self.settings.session_projects);
        let key = key_of(row);
        if key.is_empty() { return; }

        let sessions = sidebar::promote_session(&self.settings.session_order, id, self.sessions.iter()
            .filter(|row| row.id != id && !self.settings.pinned.contains(&row.id) && !self.settings.archived.contains(&row.id) && key_of(row) == key)
            .map(|row| row.id.as_str()));
        let projects = sidebar::promote_project(&self.settings.project_order, &key);
        let changed = sessions != self.settings.session_order || projects != self.settings.project_order;
        if changed {
            self.settings.session_order = sessions;
            self.settings.project_order = projects;
            // Coalesce automatic writes in the application pump, away from the send event.
            self.pending_sidebar_order_save |= self.pump.is_some();
        }
        if self.page == Page::Chat && self.active_id.as_deref() == Some(id) && self.query.trim().is_empty() {
            let was_collapsed = self.collapsed.remove(&key);
            if changed || was_collapsed { self.side_scroll.set_offset(point(px(0.), px(0.))); }
        }
    }

    pub(super) fn flush_sidebar_order(&mut self) {
        if !std::mem::take(&mut self.pending_sidebar_order_save) { return; }
        if desktop::save_sidebar_order(Some(&self.settings.session_order), Some(&self.settings.project_order)).is_err() {
            crate::diagnostics::record("sidebar:saveOrder", false, 0);
        }
    }

    pub(super) fn navigation_drag(&self, row: gpui::Stateful<gpui::Div>, kind: Kind, key: String, title: String, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let p = self.paint(); let hover_key = key.clone(); let drop_key = key.clone();
        let mark = self.navigation_drop.as_ref().filter(|(k, id, _)| *k == kind && id == &key).map(|(_, _, after)| *after);
        row.when_some(mark, |row, after| {
                let row = row.border_color(rgb(p.text));
                if kind == Kind::Tab { if after { row.border_r_2() } else { row.border_l_2() } }
                else if after { row.border_b_2() } else { row.border_t_2() }
            })
            .on_drag(Drag { kind, key, title, background: p.card, foreground: p.text }, |drag, _, _, cx| cx.new(|_| drag.clone()))
            .on_drag_move(cx.listener(move |shell, event: &gpui::DragMoveEvent<Drag>, _, cx| {
                if event.drag(cx).kind != kind { return; }
                if event.bounds.contains(&event.event.position) {
                    let after = if kind == Kind::Tab { event.event.position.x >= event.bounds.center().x } else { event.event.position.y >= event.bounds.center().y };
                    let next = Some((kind, hover_key.clone(), after));
                    if shell.navigation_drop != next { shell.navigation_drop = next; cx.notify(); }
                } else if shell.navigation_drop.as_ref().is_some_and(|(k, key, _)| *k == kind && key == &hover_key) {
                    shell.navigation_drop = None; cx.notify();
                }
            }))
            .on_drop(cx.listener(move |shell, drag: &Drag, window, cx| {
                if drag.kind != kind { return; }
                let marker = shell.navigation_drop.take();
                let after = if kind == Kind::Tab {
                    shell.open_tabs.iter().position(|id| id == &drop_key)
                        .and_then(|index| shell.tab_scroll.bounds_for_item(index))
                        .is_some_and(|bounds| window.mouse_position().x >= bounds.center().x + shell.tab_scroll.offset().x)
                } else {
                    marker.is_some_and(|(k, key, after)| k == kind && key == drop_key && after)
                };
                shell.reorder_navigation(kind, &drag.key, &drop_key, after); cx.stop_propagation(); cx.notify();
            }))
    }
    fn visible_navigation_order(&self) -> (Vec<String>, Vec<String>) {
        let (pinned, rest, archived) = self.matched(); let searching = !self.query.trim().is_empty();
        let groups = sidebar::group_sessions(&self.sessions, &rest,
            |session| sidebar_project_name(session, &self.settings.projects, &self.settings.session_projects),
            |session| sidebar_project_key(session, &self.settings.projects, &self.settings.session_projects),
            &self.settings.session_order, &self.settings.project_order);
        let projects = groups.iter().map(|group| group.key.clone()).collect();
        let mut sessions = Vec::new();
        if searching || !self.collapsed.contains("pin") { sessions.extend(pinned); }
        for group in groups {
            if !searching && self.collapsed.contains(&group.key) { continue; }
            let expand = if group.cwd.is_empty() { &group.name } else { &group.cwd };
            sessions.extend(sidebar::preview(&group.sessions, &self.sessions, if searching { 0 } else { PROJECT_SESSION_PREVIEW_LIMIT },
                self.expanded.contains(expand), self.active_id.as_deref()).shown);
        }
        if searching || !self.collapsed.contains("归档") { sessions.extend(archived); }
        (sessions.into_iter().filter_map(|index| self.sessions.get(index).map(|row| row.id.clone())).collect(), projects)
    }
    fn reorder_navigation(&mut self, kind: Kind, from: &str, to: &str, after: bool) {
        if from == to { return; }
        if kind == Kind::Tab {
            if !self.open_tabs.iter().any(|id| id == from) { return; }
            self.open_tabs = move_key(self.open_tabs.clone(), from, to, after); self.persist_navigation(); return;
        }
        let (visible_sessions, visible_projects) = self.visible_navigation_order();
        let seed = if kind == Kind::Project {
            if self.settings.project_order.is_empty() { visible_projects } else {
                let mut order = self.settings.project_order.clone(); if !order.iter().any(|id| id == to) { order.push(to.into()); } order
            }
        } else {
            let mut order = visible_sessions;
            for key in &self.settings.session_order { if !order.contains(key) { order.push(key.clone()); } } order
        };
        let next = move_key(seed, from, to, after);
        let result = if kind == Kind::Project { desktop::save_sidebar_order(None, Some(&next)) } else { desktop::save_sidebar_order(Some(&next), None) };
        match result {
            Ok(()) => if kind == Kind::Project { self.settings.project_order = next; } else { self.settings.session_order = next; },
            Err(error) => self.status = error.into(),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dropping_keeps_hidden_keys_and_handles_forward_and_backward_moves() {
        let seed = ["new", "a", "b", "hidden"].map(String::from).to_vec();
        assert_eq!(move_key(seed.clone(), "a", "b", true), ["new", "b", "a", "hidden"]);
        assert_eq!(move_key(seed.clone(), "b", "new", false), ["b", "new", "a", "hidden"]);
        assert_eq!(move_key(seed.clone(), "a", "a", true), seed);
    }
}
