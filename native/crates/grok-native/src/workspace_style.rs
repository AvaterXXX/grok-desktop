//! Native chat workspaces. All five use the same sessions, composer, and history.
use super::*;
use crate::desktop::WorkspaceColors;
use crate::diff::HunkKind;

const STORYBOARD_PROCESS: u32 = 0xf5dacb;
const REVIEW_REMOVED: u32 = 0xf3e1dc;
const REVIEW_ADDED: u32 = 0xe3ede5;
const WORKSPACE_BODY_FONT_SIZE: f32 = 14.;
const WORKSPACE_BODY_LINE_HEIGHT: f32 = 1.65;
const PAGE_PAD: f32 = 18.;
const PANEL_GAP: f32 = 12.;
const PANEL_PAD: f32 = 16.;
const PANEL_INSET: f32 = 2. * (PANEL_PAD + 1.);
const STORYBOARD_MIN: f32 = 960.;
const REVIEW_MIN: f32 = 1160.;
const DISPATCH_MIN: f32 = 720.;
const TERMINAL_MIN: f32 = 900.;

#[derive(Default)]
pub(super) struct WorkspaceView {
    pub show_history: bool,
    pub pending_question: std::cell::Cell<Option<usize>>,
    pub show_projects: bool,
    review_file: Option<(String, String)>,
    review_limit: Option<(String, usize)>,
    focused_review: Option<(String, usize)>,
    paint: std::cell::Cell<Option<(WorkspaceTheme, Option<&'static str>, WorkspaceColors, Paint)>>,
}

pub(super) fn mix_color(base: u32, color: u32, percent: u32) -> u32 {
    let channel = |shift: u32| (((base >> shift) & 255) * (100 - percent) + ((color >> shift) & 255) * percent) / 100;
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

pub(super) fn palette(theme: WorkspaceTheme, preset: Option<&str>, colors: WorkspaceColors) -> Option<Paint> {
    let [bg, side, card, active, hover, line, text, muted, ink, on_ink, pre, link] = match theme {
        WorkspaceTheme::Classic => return None,
        WorkspaceTheme::Dispatch => [
            0x1a1713, 0x221c16, 0x292117, 0x3e2b1c, 0x33281d, 0x514232,
            0xf6eddf, 0xc5b29a, 0xf4ba77, 0x27190e, 0x1b1510, 0xf4ba77,
        ],
        WorkspaceTheme::Storyboard => [
            0xf5e8da, 0xf8eee4, 0xfff8ef, 0xead0c2, 0xefdbcd, 0xc7a99d,
            0x482630, 0x704954, 0x612f42, 0xfff2e9, 0xf0dfd2, 0x82384b,
        ],
        WorkspaceTheme::Review => [
            0xfbfaf7, 0xefede8, 0xfffefb, 0xdedbd2, 0xe5e1d9, 0xd7d3ca,
            0x292722, 0x5c564d, 0x34312c, 0xfffaf0, 0xf1eee7, 0x5c4432,
        ],
        WorkspaceTheme::Cyberpunk => [
            0x0d101a, 0x121725, 0x171e2e, 0x22384a, 0x202b40, 0x303d54,
            0xe7edf9, 0xa6b4cc, 0x62e5da, 0x081b21, 0x101622, 0xc5adff,
        ],
    };
    let dark = matches!(theme, WorkspaceTheme::Dispatch | WorkspaceTheme::Cyberpunk);
    let mut paint = Paint {
        bg, side, card, active, hover, line, text, muted, ink, on_ink, pre, link,
        dim: muted, bubble: mix_color(bg, active, 65), bubble_line: line, elev: card,
        ok: if dark { 0xa7ce8f } else { 0x3d6248 },
        warn: if dark { 0xffd297 } else { 0x854623 },
        err: if dark { 0xff9bad } else { 0x9c383e },
    };
    if let Some(preset) = preset {
        paint = paint_palette(if dark { "dark" } else { "light" }, preset);
    }
    if preset.is_none() && colors == WorkspaceColors::default() { return Some(paint); }

    if let Some(background) = colors.background {
        // Retain the theme's light or dark tone and the separation between surfaces.
        let tint = mix_color(if dark { 0x0c0c0c } else { 0xffffff }, background, 25);
        for surface in [&mut paint.bg, &mut paint.side, &mut paint.card, &mut paint.active, &mut paint.hover,
            &mut paint.pre, &mut paint.elev, &mut paint.bubble] {
            *surface = mix_color(*surface, tint, 55);
        }
    }
    let process = if theme == WorkspaceTheme::Storyboard && colors.background.is_none() && preset.is_none() {
        STORYBOARD_PROCESS
    } else {
        paint.active
    };
    let surfaces = [paint.bg, paint.side, paint.card, paint.active, paint.hover, paint.pre, process,
        if theme == WorkspaceTheme::Review { REVIEW_REMOVED } else { paint.card },
        if theme == WorkspaceTheme::Review { REVIEW_ADDED } else { paint.card }];
    let readable = |color| readable_text_color(color, surfaces, dark);
    paint.text = readable(colors.text.unwrap_or(paint.text));
    paint.ink = readable(colors.accent.unwrap_or(paint.ink));
    paint.link = readable(colors.accent.unwrap_or(paint.link));
    paint.on_ink = readable_text_color(paint.on_ink, [paint.ink], luminance(paint.ink) < 0.179);
    if colors.background.is_some() || preset.is_some() {
        paint.muted = readable(paint.muted);
        paint.dim = paint.muted;
        paint.ok = readable(paint.ok);
        paint.warn = readable(paint.warn);
        paint.err = readable(paint.err);
    }
    Some(paint)
}

fn excerpt(text: &str, limit: usize) -> String {
    let mut chars = text.trim().chars();
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() { result.push('…'); }
    result
}

impl Shell {
    pub(super) fn chat_workspace_theme(&self) -> WorkspaceTheme {
        if self.page == Page::Chat { self.settings.workspace_theme } else { WorkspaceTheme::Classic }
    }

    pub(super) fn selected_workspace_colors(&self) -> WorkspaceColors {
        self.settings.workspace_colors.get(&self.settings.workspace_theme).copied().unwrap_or_default()
    }

    pub(super) fn selected_workspace_palette(&self) -> Option<&'static str> {
        self.settings.workspace_appearance.get(&self.settings.workspace_theme).and_then(desktop::WorkspaceAppearance::palette_id)
    }

    pub(super) fn workspace_paint(&self) -> Option<Paint> {
        let theme = self.chat_workspace_theme();
        if theme == WorkspaceTheme::Classic { return None; }
        let colors = self.selected_workspace_colors();
        let preset = self.selected_workspace_palette();
        if let Some((cached_theme, cached_preset, cached_colors, paint)) = self.workspace_view.paint.get() {
            if theme == cached_theme && preset == cached_preset && colors == cached_colors { return Some(paint); }
        }
        let paint = palette(theme, preset, colors)?;
        self.workspace_view.paint.set(Some((theme, preset, colors, paint)));
        Some(paint)
    }

    pub(super) fn workspace_navigation(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let theme = self.chat_workspace_theme();
        if theme == WorkspaceTheme::Classic || self.active_id.is_none() { return None; }
        let p = self.paint();
        let mut bar = div().flex().flex_shrink_0().items_center().flex_wrap().gap(px(8.))
            .px(px(16.)).py(px(6.)).bg(rgb(p.side)).border_b_1().border_color(rgb(p.line))
            .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(p.ink))
                .child(self.t(&format!("workspace.theme.{}", theme.id()))));
        if theme == WorkspaceTheme::Storyboard {
            bar = bar.child(self.page_button("workspace-project-list", self.t("workspace.projects"), self.workspace_view.show_projects, cx,
                |shell, cx| { shell.workspace_view.show_projects = !shell.workspace_view.show_projects; cx.notify(); }))
                .child(self.page_button("workspace-new-chat", self.t("nav.newChat"), false, cx,
                    |shell, cx| shell.start_new_session(None, cx)));
        }
        if matches!(theme, WorkspaceTheme::Storyboard | WorkspaceTheme::Cyberpunk) {
            bar = bar.children(self.workspace_project_shortcuts(cx));
        }
        let label = self.t(if self.workspace_view.show_history { "workspace.overview" } else { "workspace.history" });
        Some(bar.child(div().flex().flex_grow()).child(self.page_button("workspace-history", label, false, cx,
            |shell, cx| {
                shell.workspace_view.show_history = !shell.workspace_view.show_history;
                cx.notify();
            })))
    }

    fn workspace_project_shortcuts(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let key_for = |session: &SessionRow| sidebar_project_key(session, &self.settings.projects, &self.settings.session_projects);
        let current = self.active().map(key_for);
        let mut seen = HashSet::new();
        self.active().into_iter().chain(self.sessions.iter())
            .filter(|session| !self.settings.archived.contains(&session.id))
            .filter_map(|session| {
                let key = key_for(session);
                seen.insert(key.clone()).then_some((session, key))
            })
            .take(4)
            .map(|(session, key)| {
                let id = session.id.clone();
                let label = sidebar_project_name(session, &self.settings.projects, &self.settings.session_projects);
                self.page_button(SharedString::from(format!("workspace-project-{key}")), excerpt(&label, 25), current.as_ref() == Some(&key), cx,
                    move |shell, cx| shell.open_session(&id, cx))
            }).collect()
    }

    pub(super) fn workspace_chat(&self, panel_width: f32, window: &gpui::Window, cx: &mut Context<Self>) -> gpui::Div {
        let text_system = window.text_system();
        let p = self.paint();
        let theme = self.chat_workspace_theme();
        // A mid-turn instruction must not hide the original request and preceding work.
        let latest_user = self.lines.iter().rposition(|line| line.role == Role::User && !line.interjection)
            .or_else(|| self.lines.iter().position(|line| line.role == Role::User));
        let turn_start = latest_user.unwrap_or(0);
        let turn = &self.lines[turn_start..];
        self.thread_layout.borrow_mut().begin_workspace(latest_user);
        let has_content = |line: &ChatLine| !line.body.trim().is_empty() || !line.files.is_empty()
            || !line.images.is_empty() || !line.inline_images.is_empty();
        let request = latest_user.filter(|&index| has_content(&self.lines[index]));
        let answer = turn.iter().rposition(|line| matches!(line.role, Role::System | Role::MediaGallery)
            || line.role == Role::Assistant && has_content(line))
            .map(|index| turn_start + index);
        // Only the composer and full conversation have a reading-width cap.
        let (dock_space, docks) = self.chat_docks(panel_width, cx);
        let rail = self.workspace_question_rail(latest_user, cx);
        let rail_width = if rail.is_some() { 18. } else { 0. };
        let width = (panel_width - dock_space - PAGE_PAD * 2. - rail_width).max(0.);
        let layout = MarkdownLayout { text_system, width, font_size: WORKSPACE_BODY_FONT_SIZE,
            line_height: WORKSPACE_BODY_FONT_SIZE * WORKSPACE_BODY_LINE_HEIGHT, color: p.text,
            surface: Some(p.card), scope: SelectionScope::Chat, compact: false };
        let (summary, split) = match theme {
            WorkspaceTheme::Dispatch => (self.dispatch_workspace(request, turn_start, answer, layout, cx), width >= DISPATCH_MIN),
            WorkspaceTheme::Storyboard => (self.storyboard_workspace(request, turn_start, answer, layout, cx), width >= STORYBOARD_MIN),
            WorkspaceTheme::Review => self.review_workspace(request, turn_start, answer, layout, cx),
            WorkspaceTheme::Cyberpunk => self.cyberpunk_workspace(request, turn_start, answer, layout, cx),
            WorkspaceTheme::Classic => unreachable!("classic uses the existing chat view"),
        };
        let content = div().flex().flex_col().w_full().min_w_0().pl(px(PAGE_PAD + rail_width)).pr(px(PAGE_PAD)).py(px(12.))
            .when(split, |page| page.flex_1().min_h_0()).child(summary);
        let content = if split { content } else { self.workspace_scroll("workspace-page", p.bg, content, cx) };
        self.check_rendered_file_links(cx);
        let file_drop = cx.entity();
        let jump_buttons = self.thread_jump_buttons(history_navigation::ChatJumpView::Overview, dock_space, cx);
        let page = div().flex().flex_col().flex_1().min_w_0().min_h_0().h_full().overflow_hidden()
            .on_drop(move |paths: &ExternalPaths, _, cx| {
                let files = paths.paths().to_vec();
                file_drop.update(cx, |shell, cx| shell.attach_paths(files, cx));
            })
            .child(self.tabs(cx))
            .children(self.workspace_navigation(cx))
            .child(self.live_strip())
            .child(div().relative().flex_1().min_w_0().min_h_0().overflow_hidden()
                .group(history_navigation::CHAT_JUMP_HOVER_GROUP)
                .child(div().id("workspace-overview").debug_selector(|| "view-overview".into())
                    .absolute().inset_0().right(px(dock_space)).flex().flex_col().bg(self.wallpaper_surface(p.bg, 0x80)).child(content))
                .children(rail)
                .children(docks)
                .children(jump_buttons));
        self.chat_footer(page, chat_column_width(panel_width, self.chat_width), window, cx)
    }

    fn workspace_scroll(&self, id: &'static str, surface: u32, content: gpui::Div, cx: &Context<Self>) -> gpui::Div {
        let scroll = self.thread_layout.borrow_mut().workspace_scroll(id);
        div().relative().flex_1().min_h_0().min_w_0().overflow_hidden()
            .child(div().id(id).debug_selector(|| id.into()).absolute().inset_0()
                .overflow_y_scroll().map(restrict_scroll_to_axis).track_scroll(&scroll).child(content))
            .child(self.vertical_scrollbar(ScrollArea::Workspace(id, surface), &scroll, cx))
    }

    fn workspace_panel(&self, id: &'static str, surface: u32, heading: gpui::Div, body: gpui::Div,
        split: bool, cx: &Context<Self>) -> gpui::Div {
        let p = self.paint();
        let line = mix_color(surface, readable_text_color(p.muted, [surface], luminance(surface) < 0.179), 24);
        let body = body.w_full().min_w_0().px(px(PANEL_PAD)).py(px(14.));
        let body = if split { self.workspace_scroll(id, surface, body, cx) } else { body };
        let radius = match self.chat_workspace_theme() {
            WorkspaceTheme::Review => 3., WorkspaceTheme::Cyberpunk => 5., _ => 12.,
        };
        div().flex().flex_col().min_w_0().rounded(px(radius)).border_1().border_color(rgb(line))
            .bg(rgb(surface)).overflow_hidden()
            .when(split, |panel| panel.min_h_0())
            .when(!split, |panel| panel.flex_shrink_0())
            .child(heading.flex().items_center().flex_shrink_0().min_w_0().min_h(px(44.)).gap(px(9.))
                .px(px(PANEL_PAD)).py(px(6.)).border_b_1().border_color(rgb(line))
                .text_size(px(13.)).font_weight(FontWeight::SEMIBOLD))
            .child(body)
    }

    fn workspace_heading(&self, label: &str) -> gpui::Div {
        let p = self.paint();
        let title = self.active().map(|session| session.title.as_str()).unwrap_or("");
        div().flex().flex_col().flex_shrink_0().gap(px(3.)).min_w_0()
            .child(div().text_size(px(12.)).text_color(rgb(p.ink)).child(self.t(label)))
            .child(div().text_size(px(20.)).line_height(px(27.)).font_weight(FontWeight::SEMIBOLD).line_clamp(2).child(excerpt(title, 180)))
    }

    fn workspace_body(&self, index: Option<usize>, layout: MarkdownLayout<'_>, cx: &mut Context<Self>) -> gpui::Div {
        let body = div().flex().flex_col().w_full().min_w_0();
        let Some(index) = index else { return body.child("—"); };
        let line = &self.lines[index];
        let p = self.paint();
        match line.role {
            Role::System => {
                let card = self.session_call_card(&line.tool_id, cx).unwrap_or_else(|| self.system_card(index).into_any_element());
                return body.text_color(rgb(p.text)).child(card);
            }
            Role::MediaGallery => return body.bg(rgb(p.card)).rounded(px(10.)).child(self.gallery_card(index, layout.width, cx)),
            _ => {}
        }
        let user = line.role == Role::User;
        let layout = MarkdownLayout { compact: user, ..layout };
        let speaker = if user {
            self.t("chat.transcriptUser")
        } else {
            self.active().map(|session| pretty_model(&session.model)).filter(|name| !name.is_empty())
                .unwrap_or_else(|| self.t("chat.transcriptAssistant"))
        };
        let theme = self.chat_workspace_theme();
        let accent = if user { p.ink } else { p.link };
        let accent = layout.surface.map_or(accent, |surface| {
            readable_text_color(accent, [surface], luminance(surface) < 0.179)
        });
        let time = (user || assistant_kind(&self.lines, index, self.lines.len(), self.active_sending()) == AssistantKind::Final)
            .then(|| self.message_time(&line.created_at, format!("message-time-{index}"))).flatten();
        let identity = div().debug_selector(|| format!("workspace-speaker-{index}"))
            .flex().items_center().gap(px(6.)).min_w_0().mb(px(6.))
            .text_size(px(12.)).line_height(px(18.)).text_color(rgb(accent)).font_weight(FontWeight::SEMIBOLD)
            .when(theme == WorkspaceTheme::Cyberpunk, |row| row.font_family("Consolas").child(if user { "❯" } else { "›" }))
            .when(theme != WorkspaceTheme::Cyberpunk, |row| row.child(div().flex_shrink_0().size(px(6.)).rounded_full().bg(rgb(accent))))
            .child(div().min_w_0().truncate().child(speaker))
            .when_some(time, |row, time| row.child(div().ml_auto().flex_shrink_0().child(time)));
        let body = body.group("message").child(identity);
        let content = if let Some(document) = self.pasted_document(&line.body, index, layout, cx) {
            vec![document]
        } else {
            self.markdown_blocks(&line.body, index, layout, Some(cx))
        };
        let clamped = user && self.can_fold_message(index)
            && !self.expanded_messages.contains(&(self.active_id.clone().unwrap_or_default(), index));
        body.child(div().flex().flex_col().min_w_0().children(content)
                .when(clamped, |text| text.max_h(px(240.)).overflow_hidden()))
            .when(!line.files.is_empty(), |body| body.child(div().flex().flex_wrap().min_w_0().gap(px(6.))
                .children(self.message_files(line, index, cx))))
            .children(self.media_row(index, &line.images, &line.inline_images, layout.width, user, cx))
            .when(user, |body| body.children(self.message_actions(index, None, None, cx)))
    }

    fn workspace_text(&self, label: &str, index: Option<usize>, layout: MarkdownLayout<'_>, cx: &mut Context<Self>) -> gpui::Div {
        div().flex().flex_col().gap(px(5.)).min_w_0()
            .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(self.paint().muted)).child(self.t(label)))
            .child(self.workspace_body(index, layout, cx))
    }

    fn workspace_answer(&self, label: &str, answer: Option<usize>, layout: MarkdownLayout<'_>, foreground: Option<u32>, cx: &mut Context<Self>) -> gpui::Div {
        let final_answer = answer.filter(|&index| {
            self.lines[index].role == Role::Assistant &&
                assistant_kind(&self.lines, index, self.lines.len(), self.active_sending()) == AssistantKind::Final
        });
        div().flex().flex_col().gap(px(6.)).min_w_0()
            .when(!label.is_empty(), |body| body.child(div().font_weight(FontWeight::SEMIBOLD)
                .text_size(px(12.)).text_color(rgb(foreground.unwrap_or(self.paint().muted))).child(self.t(label))))
            .child(self.workspace_body(answer, layout, cx))
            .children(final_answer.and_then(|index| self.message_actions(index, Some(AssistantKind::Final), foreground, cx)))
    }

    fn has_workspace_events(&self, turn_start: usize, answer: Option<usize>) -> bool {
        self.active_sending() || self.lines[turn_start..].iter().enumerate().any(|(offset, line)| match line.role {
            Role::Tool => true,
            Role::Thought => self.settings.general.show_thinking && !line.body.trim().is_empty(),
            Role::User => offset > 0,
            _ => Some(turn_start + offset) != answer,
        })
    }

    fn workspace_events(&self, turn_start: usize, answer: Option<usize>, layout: MarkdownLayout<'_>, cx: &mut Context<Self>) -> gpui::Div {
        let p = self.paint();
        let mut index = turn_start;
        let mut list = div().debug_selector(|| "workspace-execution".into()).flex().flex_col().gap(px(4.)).w_full().min_w_0();
        let mut has_events = false;
        while let Some(line) = self.lines.get(index) {
            let start = index;
            if line.role == Role::Thought && self.settings.general.show_thinking && !line.body.trim().is_empty() {
                index += 1;
                while self.lines.get(index).is_some_and(|line| matches!(line.role, Role::Thought | Role::Tool)) {
                    index += 1;
                }
                list = list.child(self.thought_block(start..index, layout.width, layout.text_system, cx));
                has_events = true;
            } else if line.role == Role::Tool {
                index += 1;
                while self.lines.get(index).is_some_and(|line| line.role == Role::Tool) { index += 1; }
                list = list.child(self.tool_group(start, &(start..index).collect::<Vec<_>>(), cx));
                has_events = true;
            } else {
                if Some(index) != answer && line.role != Role::Thought && !(index == turn_start && line.role == Role::User) {
                    list = list.child(self.workspace_body(Some(index), layout, cx));
                    has_events = true;
                }
                index += 1;
            }
        }
        if !has_events && self.active_sending() {
            list = list.child(div().text_color(rgb(p.muted)).child(self.t("run.thinking")));
        }
        list
    }

    fn dispatch_workspace(&self, request: Option<usize>, turn_start: usize, answer: Option<usize>, layout: MarkdownLayout<'_>, cx: &mut Context<Self>) -> gpui::Div {
        let p = self.paint();
        let split = layout.width >= DISPATCH_MIN;
        let rail = (layout.width * 0.26).clamp(240., 340.);
        let reserved = if split { rail + PANEL_GAP } else { 0. };
        let layout = MarkdownLayout { width: (layout.width - PANEL_INSET - reserved).max(0.), ..layout };
        let running = self.runs.values().filter(|r| r.sending()).count();
        let queued = self.runs.values().map(|r| r.queue.len()).sum::<usize>();
        let metric = |value: usize, label, color| div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
            .child(div().text_size(px(26.)).font_family("Consolas").text_color(rgb(color)).child(format!("{value:02}")))
            .child(div().text_size(px(12.)).text_color(rgb(p.muted)).child(self.t(label)));
        let mut queue = div().flex().flex_col().gap(px(10.))
            .child(div().flex().gap(px(12.)).pb(px(12.)).border_b_1().border_color(rgb(p.line))
                .child(metric(running, "run.running", p.ink)).child(metric(queued, "workspace.queue", p.text)));
        for session in self.sessions.iter().filter(|s| self.active_id.as_ref() == Some(&s.id) ||
            self.runs.get(&s.id).is_some_and(|r| r.sending() || !r.queue.is_empty())) {
            let id = session.id.clone();
            let run = self.runs.get(&id);
            let active = self.active_id.as_ref() == Some(&id);
            let busy = run.is_some_and(SessionRun::sending);
            let count = run.map_or(0, |r| r.queue.len());
            let status = if busy { self.t("run.running") } else { self.t("workspace.idle") };
            queue = queue.child(div().id(SharedString::from(format!("workspace-queued-{id}")))
                .flex().flex_col().gap(px(5.)).p(px(10.)).rounded(px(7.)).cursor_pointer()
                .when(active, |row| row.bg(rgb(p.active)).border_l_2().border_color(rgb(p.ink)))
                .hover(|s| s.bg(rgb(p.hover)))
                .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).line_clamp(2).child(session.title.clone()))
                .child(div().flex().items_center().gap(px(6.)).text_size(px(11.)).text_color(rgb(p.muted))
                    .child(div().size(px(6.)).rounded_full().bg(rgb(if busy { p.ok } else { p.dim })))
                    .child(status).when(count > 0, |row| row.child(self.t("chat.queueCount").replace("{n}", &count.to_string()))))
                .on_click(cx.listener(move |shell, _, _, cx| shell.open_session(&id, cx))));
        }
        if let Some(goal) = self.goal.as_ref().filter(|goal| goal.kind == "goal") {
            queue = queue.child(self.goal_summary(goal, false, cx));
        }
        if !self.subagents.is_empty() {
            let (summary, color) = self.subagent_summary();
            queue = queue.child(div().id("dispatch-subagents").tab_index(0).cursor_pointer()
                .text_size(px(12.)).text_color(rgb(readable_text_color(color, [p.side], self.is_dark())))
                .child(format!("{} · {summary}", self.t("chat.subagent")))
                .on_click(cx.listener(|shell, _, _, cx| { shell.docks.insert(Dock::Subagents); cx.notify(); })));
        }
        if !self.plan.is_empty() {
            let done = work::plan_done(&self.plan);
            queue = queue.child(div().pt(px(10.)).text_color(rgb(p.ink))
                .child(format!("{}   {done}/{}", self.t("chat.planTitle"), self.plan.len())))
                .child(div().h(px(4.)).rounded_full().bg(rgb(p.line))
                    .child(div().h_full().rounded_full().bg(rgb(p.ink)).w(relative(done as f32 / self.plan.len() as f32))))
                .child(self.plan_steps());
        }
        let title = self.active().map(|s| s.title.clone()).unwrap_or_default();
        let mut task = div().flex().flex_col().gap(px(16.))
            .child(div().text_size(px(21.)).font_weight(FontWeight::SEMIBOLD).line_clamp(2).child(title))
            .child(self.workspace_text("workspace.request", request, layout, cx));
        if let Some(run) = self.active_id.as_ref().and_then(|id| self.runs.get(id)) {
            let status = run.status.render(&self.settings.locale);
            if !status.is_empty() { task = task.child(div().text_size(px(12.)).text_color(rgb(p.warn)).child(status)); }
        }
        if answer.is_some() {
            task = task.child(self.workspace_answer("workspace.result", answer, layout, None, cx)
                .border_t_1().border_color(rgb(p.line)).pt(px(14.)));
        }
        if self.has_workspace_events(turn_start, answer) {
            task = task.child(div().border_t_1().border_color(rgb(p.line)).pt(px(12.)).text_color(rgb(p.ink))
                .child(self.t("workspace.process"))).child(self.workspace_events(turn_start, answer, layout, cx));
        }
        let left = self.workspace_panel("dispatch-queue", p.side, div().child(self.t("workspace.queue")), queue, split, cx);
        let main = self.workspace_panel("dispatch-task", p.card, div().text_color(rgb(p.ink)).child(self.t("workspace.current")), task, split, cx);
        let row = div().debug_selector(|| "workspace-dispatch".into()).flex().gap(px(PANEL_GAP)).min_w_0();
        if split { row.flex_1().min_h_0().child(left.w(px(rail)).flex_shrink_0()).child(main.flex_1()) }
        else { row.flex_col().child(main).child(left) }
    }

    fn storyboard_workspace(&self, request: Option<usize>, turn_start: usize, answer: Option<usize>, layout: MarkdownLayout<'_>, cx: &mut Context<Self>) -> gpui::Div {
        let p = self.paint();
        let split = layout.width >= STORYBOARD_MIN;
        let has_events = self.has_workspace_events(turn_start, answer);
        let columns = if has_events { 3. } else { 2. };
        let stage_width = if split { (layout.width - (columns - 1.) * PANEL_GAP) / columns } else { layout.width };
        let layout = MarkdownLayout { width: (stage_width - PANEL_INSET).max(0.), ..layout };
        let colors = self.selected_workspace_colors();
        let has_preset = self.selected_workspace_palette().is_some();
        let process = if has_preset || colors.background.is_some() { p.active } else { STORYBOARD_PROCESS };
        let (result_bg, result_ink) = if has_preset || colors.accent.is_some() { (p.ink, p.on_ink) } else { (0x542c3a, 0xfff2e8) };
        let result_ink = readable_text_color(colors.text.unwrap_or(result_ink), [result_bg], luminance(result_bg) < 0.179);
        let stage = |id, label: &str, surface, color, body, cx: &Context<Self>| {
            let heading = div().text_color(rgb(color)).child(div().w(px(3.)).h(px(14.)).rounded_full().bg(rgb(color)))
                .child(self.t(label));
            self.workspace_panel(id, surface, heading, body, split, cx)
                .when(split, |card| card.flex_1()).when(!split, |card| card.w_full())
        };
        let request = self.workspace_body(request, layout, cx);
        let events = has_events.then(|| self.workspace_events(turn_start, answer, MarkdownLayout { surface: Some(process), ..layout }, cx));
        let result_layout = MarkdownLayout { color: result_ink, surface: Some(result_bg), ..layout };
        let result = self.workspace_answer("", answer, result_layout, Some(result_ink), cx).text_color(rgb(result_ink));
        div().debug_selector(|| "workspace-storyboard".into()).flex().flex_col().gap(px(PANEL_GAP))
            .when(split, |page| page.flex_1().min_h_0())
            .child(self.workspace_heading("workspace.latestTurn"))
            .child(div().flex().gap(px(PANEL_GAP)).min_w_0()
                .when(split, |row| row.flex_1().min_h_0()).when(!split, |row| row.flex_col())
                .child(stage("storyboard-request", "workspace.request", p.card, p.ink, request, cx))
                .when_some(events, |row, events| row.child(stage("storyboard-process", "workspace.process", process, p.text, events, cx)))
                .child(stage("storyboard-result", "workspace.result", result_bg, result_ink, result, cx)))
    }

    fn review_workspace(&self, request: Option<usize>, turn_start: usize, answer: Option<usize>, layout: MarkdownLayout<'_>, cx: &mut Context<Self>) -> (gpui::Div, bool) {
        let p = self.paint();
        let mut seen = HashSet::new();
        let files: Vec<_> = self.lines.iter().take(self.file_summary_end()).rev().filter_map(|line| line.edit.as_ref())
            .filter(|edit| !edit.path.is_empty() && seen.insert(edit.path.as_str())).collect();
        let focus = !files.is_empty() && self.workspace_view.focused_review.as_ref()
            .is_some_and(|(id, turn)| Some(id) == self.active_id.as_ref() && *turn == turn_start);
        let split = !files.is_empty() && layout.width >= if focus { 720. } else { REVIEW_MIN };
        let chat_width = if focus { 0. } else if split { (layout.width * 0.32).clamp(340., 720.) } else { layout.width };
        let mut review = div().debug_selector(|| "workspace-review".into()).flex().min_w_0().gap(px(PANEL_GAP))
            .when(split, |row| row.flex_1().min_h_0()).when(!split, |row| row.flex_col());
        let selected = self.workspace_view.review_file.as_ref()
            .filter(|(session, _)| self.active_id.as_ref() == Some(session))
            .and_then(|(_, path)| files.iter().copied().find(|edit| &edit.path == path)).or_else(|| files.first().copied());
        if let Some(file) = selected {
            let session = self.active_id.clone().unwrap_or_default();
            const FILE_BATCH: usize = 24;
            let limit = self.workspace_view.review_limit.as_ref().filter(|(id, _)| *id == session)
                .map_or(FILE_BATCH, |(_, n)| *n);
            let rows = files.iter().take(limit).enumerate().map(|(index, edit)| {
                let session = session.clone();
                let path = edit.path.clone();
                let tip = path.clone();
                let name = edit.name.rsplit(['/', '\\']).next().unwrap_or(&edit.name).to_owned();
                let active = edit.path == file.path;
                div().id(("workspace-file", index)).debug_selector(|| format!("review-file-{index}"))
                    .flex().items_center().flex_shrink_0().h(px(34.)).gap(px(6.)).rounded(px(6.))
                    .cursor_pointer().px(px(8.)).min_w_0().text_size(px(12.5))
                    .when(active, |row| row.bg(rgb(p.active)).font_weight(FontWeight::SEMIBOLD))
                    .when(!active, |row| row.hover(|s| s.bg(rgb(p.hover))))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .when(edit.known && edit.add > 0, |row| row.child(div().flex_shrink_0().text_color(rgb(p.ok))
                        .text_size(px(11.)).child(format!("+{}", edit.add))))
                    .when(edit.known && edit.del > 0, |row| row.child(div().flex_shrink_0().text_color(rgb(p.err))
                        .text_size(px(11.)).child(format!("−{}", edit.del))))
                    .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.workspace_view.review_file = Some((session.clone(), path.clone()));
                        shell.thread_layout.borrow_mut().workspace_scroll("review-diff").set_offset(Default::default());
                        cx.notify();
                    }))
            }).collect::<Vec<_>>();
            let list_width = (layout.width * 0.16).clamp(218., 278.);
            let list_head = div().child(self.t("preview.changes"))
                .child(div().text_size(px(12.)).text_color(rgb(p.muted)).child(files.len().to_string()));
            let mut list = div().flex().flex_col().gap(px(2.)).children(rows);
            if files.len() > limit {
                let label = self.t("nav.showMore").replace("{n}", &(files.len() - limit).to_string());
                list = list.child(self.page_button("review-more", label, false, cx, move |shell, cx| {
                    shell.workspace_view.review_limit = Some((session.clone(), limit + FILE_BATCH));
                    cx.notify();
                }));
            }
            let list = self.workspace_panel("review-files", p.side, list_head, list, true, cx)
                .when(split, |panel| panel.flex_shrink_0().w(px(list_width)))
                .when(!split, |panel| panel.h(px(74. + 36. * files.len().min(3) as f32)));
            let path = file.path.clone();
            let tip = path.clone();
            let edit = file.clone();
            let mode = match (self.settings.locale.as_str(), focus) {
                ("en", true) => "Show conversation", ("en", false) => "Focus diff",
                ("zh-Hant", true) => "顯示對話", ("zh-Hant", false) => "專注審閱",
                (_, true) => "显示对话", (_, false) => "专注审阅",
            };
            let head = div().flex_wrap().child(div().id("review-filename").flex_1().min_w(px(80.)).truncate()
                    .font_family("Consolas").child(file.name.clone())
                    .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into()))
                .when(file.known, |row| row
                    .child(div().text_color(rgb(p.ok)).child(format!("+{}", file.add)))
                    .child(div().text_color(rgb(p.err)).child(format!("−{}", file.del))))
                .child(div().debug_selector(|| "review-focus".into()).child(self.page_button("review-focus-toggle", mode.into(), focus, cx,
                    move |shell, cx| {
                        shell.workspace_view.focused_review = if focus { None } else { shell.active_id.clone().map(|id| (id, turn_start)) };
                        cx.notify();
                    })))
                .child(self.page_button("workspace-file-detail", self.t("workspace.openFile"), false, cx,
                    move |shell, cx| shell.open_file_sheet(path.clone(), vec![edit.clone()], cx)));
            let diff_width = if split { layout.width - list_width - chat_width - if focus { PANEL_GAP } else { 2. * PANEL_GAP } } else { layout.width };
            let before = file.hunks.iter().any(|line| line.kind == HunkKind::Del);
            let after = file.hunks.iter().any(|line| line.kind == HunkKind::Add);
            let mut diff = div().flex().flex_col().gap(px(10.));
            if before && after && diff_width >= 540. {
                diff = diff.grid().grid_cols(2);
            }
            if before { diff = diff.child(self.review_side(file, HunkKind::Del, cx)); }
            if after { diff = diff.child(self.review_side(file, HunkKind::Add, cx)); }
            if !before && !after { diff = diff.text_color(rgb(p.muted)).child(self.t("workspace.noDiff")); }
            review = review.child(list).child(self.workspace_panel("review-diff", p.card, head, diff, split, cx)
                .when(split, |panel| panel.flex_1()));
            if focus { return (review, split); }
        } else {
            review = review.child(div().text_size(px(12.)).text_color(rgb(p.muted)).child(self.t("workspace.noFiles")));
        }
        let layout = MarkdownLayout { width: (chat_width - PANEL_INSET).max(0.), ..layout };
        let mut chat = div().flex().flex_col().gap(px(14.));
        if request.is_some() {
            chat = chat.child(self.workspace_body(request, layout, cx));
        }
        if self.has_workspace_events(turn_start, answer) { chat = chat.child(self.workspace_events(turn_start, answer, layout, cx)); }
        if answer.is_some() {
            chat = chat.child(self.workspace_answer("", answer, layout, None, cx));
        }
        let heading = div().child(self.t("workspace.latestTurn"));
        review = review.child(self.workspace_panel("review-conversation", p.card, heading, chat, split, cx)
            .when(split, |panel| panel.w(px(chat_width)).flex_shrink_0()));
        (review, split)
    }

    fn review_side(&self, file: &FileEdit, kind: HunkKind, cx: &mut Context<Self>) -> gpui::Div {
        let p = self.paint();
        let before = kind == HunkKind::Del;
        let side = if before { "before" } else { "after" };
        let surface = if before { REVIEW_REMOVED } else { REVIEW_ADDED };
        let accent = readable_text_color(if before { p.err } else { p.ok }, [surface], false);
        // Start each preview near its own first change, including in asymmetric diffs.
        let start = file.hunks.iter().position(|line| line.kind == kind).unwrap_or(0).saturating_sub(2);
        let mut lines = file.hunks.iter().enumerate().skip(start)
            .filter(|(_, line)| line.kind == kind || line.kind == HunkKind::Same);
        let rows = lines.by_ref().take(120).map(|(index, line)| {
            let prefix = if line.kind == HunkKind::Same { " " } else if before { "−" } else { "+" };
            let text = self.scoped_text(&[Span::plain(format!("{prefix} {}", line.text))],
                format!("workspace-review-{side}-{}-{index}", file.path), SelectionScope::Chat, Some(cx));
            div().w_full().min_w_0().px(px(9.)).whitespace_normal().border_l_2()
                .border_color(rgb(if line.kind == kind { accent } else { p.card }))
                .when(line.kind == kind, |row| row.bg(rgb(surface))).child(text)
        });
        let body = div().flex().flex_col().w_full().min_w_0().font_family("Consolas")
            .text_size(px(13.)).line_height(px(21.)).children(rows)
            .when(lines.next().is_some(), |body| body.child(div().px(px(9.)).text_color(rgb(p.muted)).child("…")));
        div().debug_selector(|| if before { "workspace-review-before".into() } else { "workspace-review-after".into() })
            .flex().flex_col().w_full().min_w_0().rounded(px(7.)).overflow_hidden()
            .border_1().border_color(rgb(p.line)).bg(rgb(p.card))
            .child(div().px(px(10.)).py(px(7.)).bg(rgb(surface)).border_b_1().border_color(rgb(p.line))
                .text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(accent))
                .child(self.t(if before { "workspace.before" } else { "workspace.after" })))
            .child(body)
    }

    fn terminal_signal(&self) -> impl IntoElement {
        let p = self.paint();
        let running = self.active_sending();
        let origin = self.run_clock_origin;
        // Draw within a fixed strip. The existing run timer refreshes it without
        // polling the CLI or requesting frames while the workspace is idle.
        canvas(|_, _, _| (), move |bounds, _, window, _| {
            let t = origin.elapsed().as_secs_f32();
            let width = f32::from(bounds.size.width);
            let bar = |window: &mut gpui::Window, x: f32, y: f32, w: f32, h: f32, color: u32, alpha: f32| {
                if x < 0. || x + w > width { return; }
                let rect = gpui::Bounds::new(point(bounds.left() + px(x), bounds.top() + px(y)), gpui::size(px(w), px(h)));
                window.paint_quad(gpui::fill(rect, gpui::Hsla::from(rgb(color)).opacity(alpha)).corner_radii(px(1.)));
            };
            let span = (width - 110.).max(0.);
            let head = span * (t / 2.8).fract();
            for i in 0..(span / 6.) as usize {
                let x = i as f32 * 6.;
                let glow = if running { (1. - (head - x).abs() / 80.).max(0.) } else { 0. };
                bar(window, x, 9. - glow * 2., 4., 2. + glow * 4., p.ink, 0.22 + 0.78 * glow);
            }
            for i in 0..16 {
                let phase = t * 5. + i as f32 * 0.72;
                let height = if running { 4. + 13. * (0.5 + 0.5 * phase.sin()) } else { 3. };
                bar(window, span + 8. + i as f32 * 5., 10. - height / 2., 3., height,
                    if i < 9 { p.ink } else { p.link }, if running { 0.95 } else { 0.45 });
            }
            bar(window, width - 9., 3., 8., 14., p.ink, if running && t.fract() > 0.6 { 0.18 } else { 1. });
        }).h(px(20.)).w_full().flex_shrink_0()
    }

    fn cyberpunk_workspace(&self, request: Option<usize>, turn_start: usize, answer: Option<usize>, layout: MarkdownLayout<'_>, cx: &mut Context<Self>) -> (gpui::Div, bool) {
        let p = self.paint();
        let has_events = self.has_workspace_events(turn_start, answer);
        let split = has_events && layout.width >= TERMINAL_MIN;
        let log_width = (layout.width * 0.40).floor();
        let main_width = if split { layout.width - log_width - PANEL_GAP } else { layout.width };
        let main = MarkdownLayout { width: (main_width - PANEL_INSET).max(0.), ..layout };
        let log = MarkdownLayout { width: if split { log_width - PANEL_INSET } else { main.width }, surface: Some(p.pre), ..main };
        let header = |color, label: &str| div().font_family("Consolas").text_color(rgb(color))
            .child(div().size(px(7.)).rounded_full().bg(rgb(color))).child(self.t(label));
        let label = if self.active_sending() { "run.running" } else { "workspace.terminal" };
        let title = self.active().map(|session| excerpt(&session.title, 180)).unwrap_or_default();
        let heading = header(p.ink, label).child(div().ml(px(4.)).min_w_0().truncate()
            .text_color(rgb(p.text)).font(ui_font(&self.settings.locale)).child(title));
        let cwd = self.active().map(|s| s.cwd.clone()).unwrap_or_default();
        let mut conversation = div().flex().flex_col().gap(px(18.))
            .child(div().debug_selector(|| "terminal-signal".into()).flex().flex_col().gap(px(4.))
                .font_family("Consolas").text_size(px(12.)).text_color(rgb(p.ink))
                .child(div().min_w_0().truncate().child(format!("grok ❯ {cwd}")))
                .child(self.terminal_signal()));
        if request.is_some() {
            conversation = conversation.child(self.workspace_body(request, main, cx));
        }
        let mut events = has_events.then(|| self.workspace_events(turn_start, answer, log, cx));
        if !split {
            conversation = conversation.children(events.take());
        }
        if answer.is_some() {
            conversation = conversation.child(self.workspace_answer("", answer, main, None, cx)
                .pt(px(14.)).border_t_1().border_color(rgb(p.line)));
        }
        let mut page = div().debug_selector(|| "workspace-cyberpunk".into()).flex().min_w_0().gap(px(PANEL_GAP))
            .when(split, |row| row.flex_1().min_h_0()).when(!split, |row| row.flex_col())
            .child(self.workspace_panel("terminal-conversation", p.card, heading, conversation, split, cx)
                .border_t_2().border_color(rgb(mix_color(p.card, p.ink, 46)))
                .when(split, |panel| panel.flex_1()));
        if let Some(events) = events {
            let steps = self.lines[turn_start..].iter().filter(|line| line.role == Role::Tool).count();
            let log_head = header(p.link, "workspace.process")
                .child(div().ml_auto().text_size(px(12.)).child(format!("TRACE / {steps:03}")));
            page = page.child(self.workspace_panel("terminal-log", p.pre, log_head, events, true, cx)
                .border_t_2().border_color(rgb(mix_color(p.pre, p.link, 44))).w(px(log_width)).flex_shrink_0());
        }
        (page, split)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn workspace_colors_apply_in_chat_and_survive_reloading_settings(cx: &mut gpui::TestAppContext) {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let folder = std::env::temp_dir().join(format!("grok-workspace-colors-{}-{unique}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("settings.json");
        let legacy = serde_json::json!({
            "locale": "zh", "localeChosen": true, "theme": "light", "palette": "stone",
            "nativeTextColor": "#345E80", "wallpaper": "aurora", "accessMode": "full"
        });
        std::fs::write(&path, legacy.to_string()).unwrap();
        cx.update(crate::input::bind_keys);
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::load_from(&path), Default::default(), Vec::new(), cx);
            shell.display_settings_path = path.clone();
            shell.page = Page::Settings;
            shell.settings_panel = SettingsPanel::Appearance;
            shell
        });
        cx.simulate_resize(gpui::size(px(1220.), px(1250.)));
        let draw = |cx: &mut gpui::VisualTestContext| cx.update(|window, app| window.draw(app).clear());
        let bounds = |cx: &mut gpui::VisualTestContext, id: &str| {
            // GPUI's test selector API requires a static string.
            cx.debug_bounds(Box::leak(id.to_owned().into_boxed_str()))
        };
        let click = |cx: &mut gpui::VisualTestContext, id: &str| {
            let target = bounds(cx, id).unwrap_or_else(|| panic!("missing {id}")).center();
            cx.simulate_click(target, Default::default());
            draw(cx);
        };
        draw(cx);
        assert!(cx.debug_bounds("settings-text-color").is_some());
        assert!(cx.debug_bounds("workspace-color-background").is_none());
        click(cx, "settings-control-wallpaper-tone");
        click(cx, "settings-choice-wallpaper-tone-theme");
        assert!(!DesktopSettings::load_from(&path).wallpaper_auto_theme);
        let choose = |cx: &mut gpui::VisualTestContext, theme: WorkspaceTheme| {
            click(cx, "settings-control-nativeWorkspaceTheme");
            for option in WorkspaceTheme::ALL {
                assert!(bounds(cx, &format!("settings-choice-nativeWorkspaceTheme-{}", option.id())).is_some());
            }
            click(cx, &format!("settings-choice-nativeWorkspaceTheme-{}", theme.id()));
        };
        let appearances = [
            (WorkspaceTheme::Dispatch, "sage", "ocean", [0x9665d9, 0x86e3fc, 0xffffff]),
            (WorkspaceTheme::Storyboard, "stone", "ember", [0x5da880, 0x4059a0, 0x17171c]),
            (WorkspaceTheme::Review, "clay", "sand-dunes", [0xefb960, 0x9d254f, 0x5c6170]),
            (WorkspaceTheme::Cyberpunk, "ink", "aurora", [0xc9e85f, 0xff91ec, 0xe8e7eb]),
        ];
        for (theme, preset, wallpaper, values) in appearances {
            choose(cx, theme);
            assert!(cx.debug_bounds("settings-text-color").is_none());
            click(cx, &format!("palette-choice-{preset}"));
            click(cx, &format!("wallpaper-choice-{wallpaper}"));
            cx.update(|window, app| {
                shell.update(app, |shell, cx| { shell.page = Page::Chat; cx.notify(); });
                window.draw(app).clear();
                let shell_view = shell.read(app);
                let tone = if shell_view.is_dark() { "dark" } else { "light" };
                assert_eq!(shell_view.paint().bg, paint_palette(tone, preset).bg);
                shell.update(app, |shell, cx| { shell.page = Page::Settings; cx.notify(); });
                window.draw(app).clear();
            });
            for (role, value) in WorkspaceColor::ALL.into_iter().zip(values) {
                let id = format!("workspace-color-{}", role.id());
                if matches!(role, WorkspaceColor::Accent) {
                    click(cx, "workspace-swatch-accent-e34b99");
                    cx.update(|_, app| assert_eq!(shell.read(app).selected_workspace_colors().accent, Some(0xe34b99)));
                    click(cx, &id);
                    cx.simulate_keystrokes("ctrl-a");
                    cx.simulate_input(&format!("#{value:06X}"));
                    click(cx, &format!("workspace-color-apply-{}", role.id()));
                } else {
                    click(cx, &format!("workspace-swatch-{}-{value:06x}", role.id()));
                }
                cx.update(|_, app| assert_eq!(shell.read(app).selected_workspace_colors().get(role), Some(value), "{theme:?} {id}"));
            }
            let reloaded = DesktopSettings::load_from(&path);
            assert_eq!(reloaded.workspace_theme, theme);
            assert_eq!(reloaded.workspace_appearance[&theme].palette_id(), Some(preset));
            assert_eq!(reloaded.workspace_appearance[&theme].wallpaper.kind, wallpaper);
            for (role, expected) in WorkspaceColor::ALL.into_iter().zip(values) {
                assert_eq!(reloaded.workspace_colors[&theme].get(role), Some(expected));
            }
            cx.update(|window, app| {
                shell.update(app, |shell, cx| { shell.page = Page::Chat; cx.notify(); });
                window.draw(app).clear();
                let paint = shell.read(app).paint();
                let default = palette(theme, None, WorkspaceColors::default()).unwrap();
                assert_ne!(paint.bg, default.bg, "{theme:?}");
                assert_ne!(paint.ink, default.ink, "{theme:?}");
                assert_ne!(paint.text, default.text, "{theme:?}");
                assert!(shell.read(app).has_wallpaper());
            });
            assert!(cx.debug_bounds("workspace-wallpaper").is_some());
            cx.update(|window, app| {
                shell.update(app, |shell, cx| { shell.page = Page::Settings; cx.notify(); });
                window.draw(app).clear();
            });
        }
        choose(cx, WorkspaceTheme::Dispatch);
        cx.update(|_, app| assert_eq!(shell.read(app).workspace_color_inputs[WorkspaceColor::Accent as usize].read(app).text(), "#86E3FC"));
        click(cx, "workspace-color-accent");
        cx.simulate_keystrokes("ctrl-a g g g g g g enter");
        let saved = DesktopSettings::load_from(&path);
        assert_eq!(saved.workspace_colors[&WorkspaceTheme::Dispatch].accent, Some(0x86e3fc));
        for role in WorkspaceColor::ALL { click(cx, &format!("workspace-color-reset-{}", role.id())); }
        let image = folder.join("test-wallpaper.png");
        image::RgbImage::from_pixel(1, 1, image::Rgb([25, 45, 75])).save(&image).unwrap();
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.apply_wallpaper_image(&image, cx);
                shell.change_wallpaper_dim(37);
                shell.page = Page::Chat;
                cx.notify();
            });
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("workspace-wallpaper").is_some());
        std::fs::remove_file(image).unwrap();
        cx.update(|window, app| {
            shell.update(app, |shell, cx| { shell.page = Page::Settings; cx.notify(); });
            window.draw(app).clear();
        });
        choose(cx, WorkspaceTheme::Classic);
        cx.update(|_, app| shell.update(app, |shell, _| shell.persist_pending_wallpaper_dim()));
        let saved = DesktopSettings::load_from(&path);
        assert_eq!(saved.workspace_theme, WorkspaceTheme::Classic);
        assert!(!saved.workspace_colors.contains_key(&WorkspaceTheme::Dispatch));
        let wallpaper = &saved.workspace_appearance[&WorkspaceTheme::Dispatch].wallpaper;
        assert_eq!(wallpaper.kind, "custom");
        assert_eq!(wallpaper.dim, 37);
        assert!(wallpaper.data_url.starts_with("data:image/png;base64,"));
        for (theme, preset, wallpaper, values) in appearances.into_iter().skip(1) {
            assert_eq!(saved.workspace_appearance[&theme].palette_id(), Some(preset));
            assert_eq!(saved.workspace_appearance[&theme].wallpaper.kind, wallpaper);
            assert_eq!(saved.workspace_colors[&theme].background, Some(values[0]));
            assert_eq!(saved.workspace_colors[&theme].accent, Some(values[1]));
            assert_eq!(saved.workspace_colors[&theme].text, Some(values[2]));
        }
        assert_eq!(saved.palette, "stone");
        assert_eq!(saved.theme, "light");
        assert_eq!(saved.text_color, Some(0x345e80));
        assert_eq!(saved.wallpaper, "aurora");
        assert!(!saved.wallpaper_auto_theme);
        cx.update(|_, app| {
            let shell = shell.read(app);
            assert_eq!(shell.paint().text, 0x345e80);
            assert!(shell.has_wallpaper());
        });
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn chat_colors_keep_contrast_across_presets() {
        let check = |p: Paint| {
            let readable = |ink, bg| assert!(contrast_ratio(luminance(ink), luminance(bg)) >= 4.5,
                "{ink:06x} on {bg:06x}");
            for mode in ["safe", "balanced", "full"] { readable(p.access_color(mode), p.card); }
            readable(p.text, p.bubble);
            readable(p.muted, p.bubble);
            readable(p.dim, p.bg);
            for surface in [p.card, p.active, p.hover] {
                for color in [p.text, p.muted, p.ink] { readable(color, surface); }
            }
            readable(p.on_ink, p.ink);
            assert_ne!(p.bubble, p.active);
        };
        for id in desktop::PALETTE_OPTIONS {
            for mode in ["light", "dark"] { check(paint_palette(mode, id)); }
            for theme in WorkspaceTheme::ALL.into_iter().skip(1) {
                check(palette(theme, Some(id), WorkspaceColors::default()).unwrap());
            }
        }
        for theme in WorkspaceTheme::ALL.into_iter().skip(1) {
            check(palette(theme, None, WorkspaceColors::default()).unwrap());
        }
    }

    #[test]
    fn customized_workspace_palettes_keep_text_and_accent_readable() {
        for theme in WorkspaceTheme::ALL.into_iter().skip(1) {
            for background in [0x000000, 0xffffff, 0xff0000, 0x00ff00, 0x0000ff] {
                for foreground in [0x000000, 0xffffff, 0x777777, 0x00ff00, 0xff0000] {
                    let paint = palette(theme, None, WorkspaceColors {
                        background: Some(background), accent: Some(foreground), text: Some(foreground),
                    }).unwrap();
                    for surface in [paint.bg, paint.side, paint.card, paint.active, paint.hover, paint.pre] {
                        for color in [paint.text, paint.ink, paint.link, paint.muted, paint.ok, paint.warn, paint.err] {
                            assert!(contrast_ratio(luminance(color), luminance(surface)) >= 4.5, "{theme:?}: {color:06X} on {surface:06X}");
                        }
                    }
                    assert!(contrast_ratio(luminance(paint.ink), luminance(paint.on_ink)) >= 4.5, "{theme:?}");
                }
            }
        }
    }

    #[gpui::test]
    fn workspace_panels_fill_wide_windows_and_scroll_independently(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let settings = DesktopSettings { workspace_theme: WorkspaceTheme::Storyboard, ..Default::default() };
            let mut shell = Shell::new_view(settings, Default::default(), Vec::new(), cx);
            let id = "wide-workspace".to_string();
            shell.active_id = Some(id.clone());
            shell.sessions.push(SessionRow { id, title: "Layout".into(), cwd: String::new(), summary: String::new(),
                created_at: String::new(), updated_at: String::new(), model: "test".into(), effort: String::new(),
                context_cap: 0, messages: 4, dir: PathBuf::new() });
            shell.append_stream(Role::User, "Question\n\n# Heading\n\n> Example".into());
            shell.append_stream(Role::Thought, "One step in progress.\n\n".repeat(90));
            shell.append_stream(Role::Tool, "Update".into());
            shell.lines.last_mut().unwrap().edit = Some(FileEdit {
                name: "src/new.rs".into(), path: "src/new.rs".into(), key: "new".into(),
                add: 1, del: 0, known: true, badge: String::new(),
                hunks: vec![crate::diff::Hunk { kind: HunkKind::Add, text: "new content".into() }],
            });
            shell.append_stream(Role::Assistant, "Result".into());
            shell
        });
        let draw = |cx: &mut gpui::VisualTestContext| cx.update(|window, app| window.draw(app).clear());
        cx.simulate_resize(gpui::size(px(2560.), px(1100.)));
        draw(cx);
        let pane = cx.debug_bounds("storyboard-process").unwrap();
        let flow = cx.debug_bounds("thought-flow-1").unwrap();
        assert!(flow.left() - pane.left() <= px(18.));
        assert!(pane.size.width > px(800.) && flow.size.width > pane.size.width - px(60.), "{pane:?} {flow:?}");
        let first = cx.debug_bounds("thought-header-1").unwrap();
        let result = cx.debug_bounds("workspace-speaker-3").unwrap();
        let thumb = point(pane.right() - px(5.), pane.top() + px(10.));
        cx.simulate_mouse_down(thumb, MouseButton::Left, Default::default());
        cx.simulate_mouse_move(point(thumb.x, thumb.y + px(100.)), MouseButton::Left, Default::default());
        cx.simulate_mouse_up(point(thumb.x, thumb.y + px(100.)), MouseButton::Left, Default::default());
        draw(cx);
        assert!(cx.debug_bounds("thought-header-1").unwrap().top() < first.top());
        assert_eq!(cx.debug_bounds("workspace-speaker-3").unwrap(), result);
        cx.simulate_resize(gpui::size(px(860.), px(820.)));
        draw(cx);
        assert!(cx.debug_bounds("workspace-page").is_some());
        assert!(cx.debug_bounds("thought-header-1").unwrap().top() > cx.debug_bounds("workspace-speaker-0").unwrap().bottom());
        cx.simulate_resize(gpui::size(px(2560.), px(1100.)));
        let switch = |cx: &mut gpui::VisualTestContext, theme| cx.update(|window, app| {
            shell.update(app, |shell, cx| { shell.settings.workspace_theme = theme; cx.notify(); });
            window.draw(app).clear();
        });
        switch(cx, WorkspaceTheme::Review);
        assert!(cx.debug_bounds("workspace-review-before").is_none());
        let after = cx.debug_bounds("workspace-review-after").unwrap();
        let diff = cx.debug_bounds("review-diff").unwrap();
        assert!(after.size.width > diff.size.width - px(36.) && diff.right() < cx.debug_bounds("review-conversation").unwrap().left());
        let focus = cx.debug_bounds("review-focus").unwrap().center();
        cx.simulate_click(focus, Default::default());
        draw(cx);
        assert!(cx.debug_bounds("review-diff").unwrap().size.width > diff.size.width);
        assert!(cx.debug_bounds("review-conversation").is_none());
        switch(cx, WorkspaceTheme::Cyberpunk);
        let log = cx.debug_bounds("terminal-log").unwrap();
        assert!(cx.debug_bounds("terminal-signal").is_some());
        assert!(cx.debug_bounds("terminal-conversation").unwrap().right() < log.left());
        assert!(cx.debug_bounds("thought-flow-1").unwrap().size.width > log.size.width - px(60.));
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.settings.workspace_theme = WorkspaceTheme::Storyboard;
                shell.docks.insert(Dock::Plan);
                shell.append_stream(Role::User, String::new());
                shell.lines[4].files.push("demo.txt".into());
                shell.append_stream(Role::Thought, "Another step.\n\n".repeat(90));
                shell.append_stream(Role::Assistant, String::new());
                shell.lines[6].inline_images.push(crate::app_icon::image(false));
                cx.notify();
            });
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("user-file-4-0").is_some());
        assert!(cx.debug_bounds("workspace-speaker-6").is_some());
        assert!(cx.debug_bounds("storyboard-result").unwrap().right() <= px(2560. - 372.));
        assert!(cx.debug_bounds("view-overview").unwrap().right() <= cx.debug_bounds("chat-docks").unwrap().left());
        assert!(cx.debug_bounds("thought-header-5").unwrap().top() >= cx.debug_bounds("storyboard-process").unwrap().top());
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.settings.workspace_theme = WorkspaceTheme::Review;
                shell.docks.clear();
                for i in 0..12 {
                    let mut edited = shell.lines[2].clone();
                    let file = edited.edit.as_mut().unwrap();
                    file.name = format!("file-{i}.rs");
                    file.path = file.name.clone();
                    file.hunks[0].kind = HunkKind::Del;
                    shell.lines.push(edited);
                }
                cx.notify();
            });
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("workspace-review-after").is_none());
        let file = cx.debug_bounds("review-file-12").unwrap().center();
        cx.simulate_click(file, Default::default());
        draw(cx);
        assert!(cx.debug_bounds("workspace-review-after").is_some());
        assert!(cx.debug_bounds("workspace-review-before").is_none());
        let older = cx.debug_bounds("question-tick-0").unwrap().center();
        cx.simulate_click(older, Default::default());
        draw(cx);
        draw(cx);
        let thread = cx.debug_bounds("view-chat").unwrap();
        let prompt = cx.debug_bounds("user-bubble-0").unwrap();
        assert!(prompt.top() >= thread.top() && prompt.top() < thread.top() + px(100.), "{prompt:?} {thread:?}");
        cx.simulate_resize(gpui::size(px(1150.), px(820.)));
        cx.update(|_, app| shell.update(app, |shell, _| shell.docks.extend([Dock::Plan, Dock::Subagents])));
        for theme in [WorkspaceTheme::Review, WorkspaceTheme::Classic] {
            switch(cx, theme);
            let thread = cx.debug_bounds("view-chat").unwrap();
            let docks = cx.debug_bounds("chat-docks").unwrap();
            assert!(thread.right() <= docks.left() && thread.size.width > px(300.), "{theme:?}: {thread:?} {docks:?}");
        }
    }

    #[gpui::test]
    fn workspace_theme_choices_keep_classic_and_render_distinct_chat_views(cx: &mut gpui::TestAppContext) {
        let answer = format!("## Result\n\n| Field | Value |\n| --- | --- |\n| Name | **Retained** |\n\n```text\n{}\n```\n\nThe dialog retains the project name.",
            "long_identifier ".repeat(48));
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let settings = DesktopSettings { theme: "light".into(), palette: "stone".into(), ..Default::default() };
            let mut shell = Shell::new_view(settings, Default::default(), Vec::new(), cx);
            let id = "workspace-sample".to_string();
            shell.active_id = Some(id.clone());
            shell.open_tabs.push(id.clone());
            shell.sessions.push(SessionRow { id, title: "Sample".into(), cwd: r"C:\workspace".into(),
                summary: String::new(), created_at: String::new(), updated_at: String::new(), model: "grok-test".into(),
                effort: "high".into(), context_cap: 0, messages: 2, dir: PathBuf::new() });
            shell.append_stream(Role::User, "## Check the dialog\n\n- Keep the **project name**\n- Match `draft`".into());
            shell.append_stream(Role::Tool, "Adjust the dialog".into());
            shell.lines.last_mut().unwrap().edit = Some(FileEdit {
                name: "dialog.rs".into(), path: "dialog.rs".into(), key: "dialog".into(),
                add: 1, del: 1, known: true, badge: String::new(),
                hunks: vec![
                    crate::diff::Hunk { kind: HunkKind::Del, text: "    before();".into() },
                    crate::diff::Hunk { kind: HunkKind::Add, text: format!("    {}after();", "long_identifier ".repeat(12)) },
                ],
            });
            shell.append_stream(Role::Assistant, answer.clone());
            shell
        });
        cx.simulate_resize(gpui::size(px(1300.), px(1100.)));
        cx.update(|window, app| window.draw(app).clear());
        let classic = cx.debug_bounds("view-chat").unwrap();
        assert!(cx.debug_bounds("workspace-sidebar").unwrap().right() <= classic.left());
        let reply_time = cx.debug_bounds("message-time-2").unwrap();
        let reply_footer = cx.debug_bounds("message-footer-2").unwrap();
        assert!(reply_time.bottom() < reply_footer.top());
        let reply_buttons = ["message-2-copy", "message-2-share", "message-2-memory"];
        for button in reply_buttons {
            assert!(cx.debug_bounds(button).unwrap().top() >= reply_footer.top());
        }
        assert!(cx.debug_bounds("message-time-0").is_some());
        assert_eq!(WorkspaceTheme::ALL.len(), 5);
        assert_eq!(WorkspaceTheme::from_id(""), WorkspaceTheme::Classic);

        for (theme, selector) in [
            (WorkspaceTheme::Dispatch, "workspace-dispatch"),
            (WorkspaceTheme::Storyboard, "workspace-storyboard"),
            (WorkspaceTheme::Review, "workspace-review"),
            (WorkspaceTheme::Cyberpunk, "workspace-cyberpunk"),
        ] {
            assert_eq!(WorkspaceTheme::from_id(theme.id()), theme);
            cx.update(|window, app| {
                shell.update(app, |shell, cx| { shell.settings.workspace_theme = theme; cx.notify(); });
                window.draw(app).clear();
            });
            let workspace = cx.debug_bounds(selector).unwrap();
            assert!(workspace.size.width > px(0.));
            assert!(cx.debug_bounds("question-tick-0").is_some(), "{selector}");
            if theme == WorkspaceTheme::Dispatch {
                assert!(cx.debug_bounds("dispatch-queue").unwrap().right() < cx.debug_bounds("dispatch-task").unwrap().left());
            }
            assert!(cx.debug_bounds("select-rich-0-0").is_some(), "request heading in {selector}");
            assert!(cx.debug_bounds("select-rich-0-1-0").is_some(), "request list in {selector}");
            assert!(cx.debug_bounds("select-table-head-2-1-0").is_some(), "answer table in {selector}");
            assert!(cx.debug_bounds("select-code-2-2-0").is_some(), "answer code in {selector}");
            cx.update(|_, app| {
                let mut selection = shell.read(app).text_selection.borrow_mut();
                selection.select_all();
                let rendered = selection.text();
                assert!(rendered.contains("Keep the project name"), "{selector}");
                assert!(rendered.contains("The dialog retains the project name."), "{selector}");
                selection.clear();
            });
            assert!(cx.debug_bounds("composer-card").is_some());
            for id in ["message-time-0", "message-0-copy", "message-0-edit", "message-0-undo"] {
                assert!(cx.debug_bounds(id).is_some(), "missing {id} in {selector}");
            }
            let reply_time = cx.debug_bounds("message-time-2").unwrap();
            let reply_footer = cx.debug_bounds("message-footer-2").unwrap();
            assert!(reply_time.bottom() < reply_footer.top(), "answer time in {selector}");
            for button in reply_buttons { assert!(cx.debug_bounds(button).is_some()); }
            if theme == WorkspaceTheme::Storyboard { assert!(cx.debug_bounds("workspace-sidebar").is_none()); }
            if theme == WorkspaceTheme::Review {
                let before = cx.debug_bounds("workspace-review-before").unwrap();
                let after = cx.debug_bounds("workspace-review-after").unwrap();
                let added = cx.debug_bounds("select-workspace-review-after-dialog.rs-1").unwrap();
                assert!((before.size.width - after.size.width).abs() <= px(1.), "{before:?} {after:?}");
                assert!(added.size.height > px(18.) && added.right() <= after.right(), "{added:?} {after:?}");
                cx.update(|_, app| {
                    let mut selection = shell.read(app).text_selection.borrow_mut();
                    selection.select_all();
                    assert!(selection.text().contains("−     before();"));
                    assert!(selection.text().contains("long_identifier after();"));
                    selection.clear();
                });
            }
            if theme == WorkspaceTheme::Cyberpunk {
                assert!(cx.debug_bounds("workspace-sidebar").unwrap().left() >= workspace.right());
            }
        }
        cx.update(|window, app| {
            shell.update(app, |shell, cx| { shell.workspace_view.show_history = true; cx.notify(); });
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("view-chat").is_some());
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.settings.workspace_theme = WorkspaceTheme::Classic;
                assert_eq!(shell.paint().bg, paint_palette("light", "stone").bg);
                cx.notify();
            });
            window.draw(app).clear();
        });
        assert_eq!(cx.debug_bounds("view-chat").unwrap(), classic);
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.append_stream(Role::User, "Follow-up".into());
                shell.append_stream(Role::Assistant, "Next I will check the details".into());
                let id = shell.active_id.clone().unwrap();
                shell.append_user_line(&id, &QueuedTurn {
                    id: 1, text: "Include the attachment".into(), images: Vec::new(), files: Vec::new(),
                }, true);
                shell.append_stream(Role::Tool, "Inspect details".into());
                shell.append_stream(Role::Assistant, "A reply in progress".into());
                let usage = crate::live_usage::Measurement {
                    model: "grok-4.6".into(), input: Some(4700.), output: Some(512.), ..Default::default()
                };
                shell.lines[4].usage = Some(usage.clone());
                shell.lines[7].usage = Some(usage);
                shell.runs.entry(id).or_insert_with(SessionRun::new).prompt_in_flight = true;
                cx.notify();
            });
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("message-footer-4").is_none());
        assert!(cx.debug_bounds("message-time-4").is_none());
        assert!(cx.debug_bounds("turn-cost-4").is_none());
        for button in ["message-4-copy", "message-4-share", "message-4-memory"] {
            assert!(cx.debug_bounds(button).is_none());
        }
        assert!(cx.debug_bounds("message-footer-7").is_none());
        assert!(cx.debug_bounds("message-time-7").is_none());
        assert!(cx.debug_bounds("turn-cost-7").is_none());
        assert!(cx.debug_bounds("message-7-copy").is_none());
        for button in reply_buttons { assert!(cx.debug_bounds(button).is_some()); }
        let copy = cx.debug_bounds("message-2-copy").unwrap().center();
        cx.simulate_click(copy, Default::default());
        let copied = cx.update(|_, app| app.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copied.as_deref(), Some(answer.as_str()));
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.runs.get_mut(shell.active_id.as_deref().unwrap()).unwrap().prompt_in_flight = false;
                cx.notify();
            });
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("message-footer-4").is_none());
        assert!(cx.debug_bounds("message-time-7").is_some());
        assert!(cx.debug_bounds("message-7-copy").is_some());
        assert!(cx.debug_bounds("turn-cost-7").is_some());
        for theme in WorkspaceTheme::ALL.into_iter().skip(1) {
            cx.update(|window, app| {
                shell.update(app, |shell, cx| {
                    shell.workspace_view.show_history = false;
                    shell.settings.workspace_theme = theme;
                    cx.notify();
                });
                window.draw(app).clear();
            });
            for id in ["workspace-speaker-3", "workspace-speaker-4", "workspace-speaker-5", "turn-cost-7"] {
                assert!(cx.debug_bounds(id).is_some(), "missing {id} after interjection in {theme:?}");
            }
        }
        cx.update(|_, app| shell.update(app, |shell, cx| {
            let reading = &mut shell.runs.get_mut("workspace-sample").unwrap().context_usage;
            reading.model = "grok-test".into();
            reading.runtime_size = true;
            reading.size = Some(80_000.);
            reading.used = 20_000.;
            reading.estimated = false;
            assert!(shell.handle_local_command("/context", cx));
            assert_eq!(shell.current_context().used, 20_000.);
            assert!(shell.lines.last().unwrap().body.contains("25%"));
        }));
        for theme in WorkspaceTheme::ALL {
            cx.update(|window, app| {
                shell.update(app, |shell, cx| { shell.settings.workspace_theme = theme; cx.notify(); });
                window.draw(app).clear();
            });
            assert!(cx.debug_bounds("system-card-9").is_some(), "missing /context result in {theme:?}");
            assert!(cx.debug_bounds("message-9-share").is_none());
        }
    }
}
