use super::*;

pub(super) const CHAT_JUMP_HOVER_GROUP: &str = "chat-jump-area";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ChatJumpView { History, Overview }

#[derive(Clone, Copy)]
pub(super) enum HistoryDestination {
    PreservePosition,
    Question(history::HistoryPosition),
    Start,
}

struct QuestionTooltip { text: String, paint: Paint }

impl Render for QuestionTooltip {
    fn render(&mut self, window: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div().max_w(px(300_f32.min(f32::from(window.viewport_size().width) * 0.42)))
            .px(px(12.)).py(px(10.)).rounded(px(12.)).border_1().border_color(rgb(self.paint.line))
            .bg(rgb(self.paint.card)).text_color(rgb(self.paint.text)).text_size(px(13.)).line_height(relative(1.45))
            .child(self.text.clone())
    }
}

impl Shell {
    pub(super) fn workspace_question_rail(&self, latest: Option<usize>, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let mut ticks = Vec::new();
        if let Some(first) = self.lines.iter().find_map(|line| line.source_offset) {
            if let Some(marks) = self.active_id.as_ref().and_then(|id| self.question_index.get(id)) {
                ticks.extend(marks.iter().take_while(|m| m.position.before(first)).map(|m| self.unloaded_question_mark(m, cx)));
            }
        }
        for (index, line) in self.lines.iter().enumerate().filter(|(_, line)| line.role == Role::User) {
            let preview = if !line.body.trim().is_empty() { history::question_preview(&line.body) }
                else if !line.images.is_empty() || !line.inline_images.is_empty() { self.t("preview.imageOnly") }
                else { self.t("preview.fileOnly") };
            ticks.push(self.question_mark(index, index, &preview, Some(index) == latest, cx));
        }
        if ticks.is_empty() { return None; }
        Some(div().absolute().left(px(6.)).top(px(10.)).bottom(px(10.)).w(px(26.)).flex().flex_col()
            .child(div().id("overview-questions").my_auto().flex().flex_col().min_h_0().gap(px(2.))
                .overflow_y_scroll().children(ticks)))
    }

    fn enter_question_history(&mut self) -> bool {
        if self.chat_workspace_theme() == WorkspaceTheme::Classic || self.workspace_view.show_history { return false; }
        self.workspace_view.show_history = true;
        self.thread_scroll = ScrollHandle::new();
        self.thread_layout.get_mut().reset();
        true
    }

    pub(super) fn question_tick(&self, id: SharedString, text: String, active: bool) -> gpui::Stateful<gpui::Div> {
        let paint = self.paint();
        div().id(id).group("question-mark").focusable().tab_index(0)
            .w(px(26.)).h(px(8.)).flex_shrink_0().flex().items_center().cursor_pointer()
            .tooltip(move |_, cx| cx.new(|_| QuestionTooltip { text: text.clone(), paint: Paint { ..paint } }).into())
            .child(div().w(px(if active { 16. } else { 10. })).h(px(2.)).rounded_full()
                .bg(if active { rgb(paint.text) } else { rgba((paint.muted << 8) | 179) })
                .group_hover("question-mark", move |style| style.w(px(22.)).h(px(3.)).bg(rgb(paint.text))))
    }

    pub(super) fn jump_question(&mut self, mark: usize, index: usize, cx: &mut Context<Self>) {
        self.thread_follow_bottom = false;
        if let Some(id) = &self.active_id { self.expanded_messages.insert((id.clone(), index)); }
        if self.enter_question_history() {
            // The overview has no thread row numbers. Resolve after grouping tools and thoughts.
            self.workspace_view.pending_question.set(Some(index));
        } else { self.reveal_thread_item(mark); }
        cx.notify();
    }

    pub(super) fn reveal_thread_item(&self, mark: usize) {
        self.thread_layout.borrow_mut().reveal(mark);
        self.thread_scroll.scroll_to_top_of_item(mark);
    }

    pub(super) fn refresh_question_index(&mut self) {
        let Some(session) = self.active().cloned() else { return; };
        self.question_generation = self.question_generation.wrapping_add(1);
        let generation = self.question_generation;
        let tx = self.startup_tx.clone();
        let source = self.lines.iter().find_map(|line| line.source_offset).map(|position| position.source);
        std::thread::spawn(move || {
            let marks = history::question_marks_for(&session.dir, source);
            let _ = tx.send(StartupEvent::Questions { session_id: session.id, generation, marks });
        });
    }

    pub(super) fn thread_jump_visibility(scroll: &ScrollHandle, truncated: bool, following: bool) -> (bool, bool) {
        let offset = scroll.offset().y;
        (truncated || offset < px(-1.), !following && scroll.max_offset().height + offset > px(1.))
    }

    pub(super) fn thread_jump_buttons(&self, view: ChatJumpView, dock_space: f32, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (can_go_up, can_go_down) = match view {
            ChatJumpView::History => Self::thread_jump_visibility(&self.thread_scroll, self.history_truncated, self.thread_follow_bottom),
            ChatJumpView::Overview => (!self.lines.is_empty(), !self.lines.is_empty()),
        };
        if !can_go_up && !can_go_down { return None; }
        let paint = self.paint();
        let right = dock_space + if self.chat_workspace_theme() == WorkspaceTheme::Classic { 18. } else { 30. };
        let hover_only = view == ChatJumpView::Overview || self.thread_follow_bottom;
        let mut buttons = div().absolute().bottom(px(18.)).right(px(right)).flex().flex_col().gap(px(6.))
            .when(hover_only, |buttons| buttons.invisible()
                .group_hover(CHAT_JUMP_HOVER_GROUP, |style| style.visible()));
        for (available, start, id, glyph, label) in [
            (can_go_up, true, "jump-start", "↑", "chat.jumpStart"),
            (can_go_down, false, "jump-latest", "↓", "chat.jumpLatest"),
        ] {
            let loading = start && self.history_loading.is_some();
            let enabled = available && !loading;
            let tooltip = self.t(if loading { "preview.historyLoading" } else { label });
            buttons = buttons.child(div().id(id)
                .size(px(34.)).rounded_full().border_1().border_color(rgb(paint.line))
                .bg(rgb(paint.card)).text_color(rgb(paint.text)).text_size(px(16.))
                .child(div().debug_selector(|| id.into()).size_full().flex().items_center().justify_center().child(glyph))
                .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tooltip.clone())).into())
                .when(!enabled, |button| button.opacity(0.45))
                .when(enabled, |button| button.tab_index(0).cursor_pointer().hover(move |style| style.bg(rgb(paint.hover)))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        if view == ChatJumpView::Overview {
                            shell.workspace_view.show_history = true;
                            shell.thread_scroll = ScrollHandle::new();
                            shell.thread_layout.get_mut().reset();
                        }
                        if start {
                            shell.jump_thread_start(cx);
                        } else {
                            shell.thread_follow_bottom = true;
                            shell.pending_history_scroll = None;
                            shell.thread_scroll.scroll_to_bottom();
                            cx.notify();
                        }
                    }))));
        }
        Some(buttons)
    }

    fn jump_thread_start(&mut self, cx: &mut Context<Self>) {
        if self.history_truncated {
            self.request_history(HistoryDestination::Start, cx);
        } else {
            self.thread_follow_bottom = false;
            self.scroll_to_thread_top();
            cx.notify();
        }
    }

    pub(super) fn scroll_to_thread_top(&self) {
        self.thread_scroll.set_offset(point(self.thread_scroll.offset().x, px(0.)));
    }

    pub(super) fn request_history(&mut self, destination: HistoryDestination, cx: &mut Context<Self>) {
        if self.history_loading.is_some() { return; }
        if matches!(destination, HistoryDestination::Question(_)) {
            self.enter_question_history();
            self.thread_follow_bottom = false;
        }
        let Some(session) = self.active().cloned() else { return; };
        self.history_generation = self.history_generation.wrapping_add(1);
        let generation = self.history_generation;
        let page = self.history_page.saturating_add(1);
        let first = self.lines.iter().find_map(|line| line.source_offset);
        let from = match destination {
            HistoryDestination::Start => first.map(history::HistoryPosition::start),
            HistoryDestination::Question(position) => Some(position),
            HistoryDestination::PreservePosition => first.and_then(|first| {
                let marks = self.question_index.get(&session.id)?;
                let earlier = marks.partition_point(|mark| mark.position.before(first));
                Some(if earlier <= 8 { first.start() } else { marks[earlier - 8].position })
            }),
        };
        self.history_loading = Some(generation); self.thread_follow_bottom = false;
        let tx = self.startup_tx.clone();
        std::thread::spawn(move || {
            let result = if let Some(offset) = from {
                history::load_history_from(&session.dir, offset)
            } else if matches!(destination, HistoryDestination::Start) {
                Ok(history::load_all_history(&session.dir))
            } else {
                Ok(history::load_history_page(&session.dir, page))
            };
            let _ = tx.send(StartupEvent::HistoryPage { session_id: session.id, generation, page, destination, result });
        });
        cx.notify();
    }

    pub(super) fn finish_history(&mut self, session_id: &str, generation: u64, page: usize, destination: HistoryDestination, result: Result<history::HistoryView, String>) {
        if self.active_id.as_deref() != Some(session_id) { return; }
        if self.history_loading != Some(generation) { return; }
        self.history_loading = None;
        // Live events may append to the loaded suffix while the worker reads
        // earlier rows. Only navigation and history replacement invalidate it.
        let history = match result { Ok(history) => history, Err(error) => { self.status = error.into(); return; } };
        let truncated = history.truncated;
        let old_len = self.lines.len();
        let distance = self.thread_scroll.max_offset().height + self.thread_scroll.offset().y;
        if history::prepend_history(&mut self.lines, history) {
            let added = self.lines.len() - old_len;
            if let Some(from) = self.runs.get_mut(session_id).and_then(|run| run.pending_file_summary_from.as_mut()) {
                *from += added;
            }
            self.open_tools = self.open_tools.drain().map(|key| match key {
                ToolCardKey::Message(index) => ToolCardKey::Message(index + added),
                ToolCardKey::Transcript(index, entry) => ToolCardKey::Transcript(index + added, entry),
            }).collect();
            self.pasted_transcripts = RefCell::new(self.pasted_transcripts.get_mut().drain()
                .map(|(index, view)| (index + added, view)).collect());
            self.thought_expansion = self.thought_expansion.drain().map(|(index, open)| (index + added, open)).collect();
            self.open_groups = self.open_groups.drain().map(|(index, open)| (index + added, open)).collect();
            self.expanded_messages = self.expanded_messages.drain().map(|(id, index)| {
                let shifted = if id == session_id { index + added } else { index }; (id, shifted)
            }).collect();
            self.parsed.borrow_mut().clear(); self.text_selection.borrow_mut().clear();
            self.thread_layout.get_mut().reset();
        }
        self.history_truncated = truncated;
        self.history_page = page;
        if !self.thread_follow_bottom {
            match destination {
                HistoryDestination::Start => {
                    self.pending_history_scroll = None;
                    self.scroll_to_thread_top();
                }
                HistoryDestination::Question(position) => {
                    self.pending_history_scroll = Some((session_id.into(), Some(position), distance));
                }
                HistoryDestination::PreservePosition => {
                    self.pending_history_scroll = Some((session_id.into(), None, distance));
                }
            }
        }
    }

    pub(super) fn unloaded_question_mark(&self, mark: &history::QuestionMark, cx: &mut Context<Self>) -> AnyElement {
        let position = mark.position;
        self.question_tick(format!("history-q-{:?}-{}", position.source, position.offset).into(), mark.text.clone(), false)
            .on_click(cx.listener(move |shell, _, _, cx| shell.request_history(HistoryDestination::Question(position), cx)))
            .on_key_down(cx.listener(move |shell, event: &gpui::KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation(); shell.request_history(HistoryDestination::Question(position), cx);
                }
            })).into_any_element()
    }
}
