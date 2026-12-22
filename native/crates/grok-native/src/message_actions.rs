//! Message controls and speaker labels from renderer/app.js.
use super::*;

pub(super) struct PendingBranch { prompt: String, display: String, title: String }

fn visible_text(line: &ChatLine) -> String {
    if line.role != Role::Assistant { return line.body.clone(); }
    fn spans(items: &[Span]) -> String { items.iter().map(|span| span.text.as_str()).collect() }
    fn block_text(block: Block) -> String { match block {
        Block::Paragraph(s) | Block::Heading { spans: s, .. } => spans(&s),
        Block::List(items) => items.iter().map(|row| spans(&row.spans)).collect::<Vec<_>>().join("\n"),
        Block::Quote(blocks) => blocks.into_iter().map(block_text).collect::<Vec<_>>().join("\n"),
        Block::Fence(fence) => fence.code,
        Block::Table { header, rows } => std::iter::once(header).chain(rows).map(|row| row.iter().map(|s| spans(s)).collect::<Vec<_>>().join("\t")).collect::<Vec<_>>().join("\n"),
        Block::Rule => String::new(),
    } }
    markdown::parse(&line.body).into_iter().map(block_text).collect::<Vec<_>>().join("\n\n")
}

fn recent_context(lines: &[ChatLine], index: usize) -> String {
    let mut used = 0;
    let mut parts = Vec::new();
    for line in lines.iter().take(index.saturating_add(1)).rev().filter(|line| matches!(line.role, Role::User | Role::Assistant)) {
        if parts.len() >= 10 || used >= 12000 { break; }
        let body = visible_text(line); let text = body.trim();
        if text.is_empty() { continue; }
        let tail: String = text.chars().rev().take(12000 - used).collect::<Vec<_>>().into_iter().rev().collect();
        used += tail.chars().count();
        parts.push(format!("{}：{tail}", if line.role == Role::User { "用户" } else { "助手" }));
    }
    parts.reverse(); parts.join("\n\n")
}

impl Shell {
    pub(super) fn can_fold_message(&self, index: usize) -> bool {
        self.lines.get(index).is_some_and(|line| line.role == Role::User && !self.is_pasted_transcript(index)
            && (line.body.encode_utf16().nth(2400).is_some() || line.body.lines().nth(40).is_some()))
    }

    pub(super) fn message_time(&self, created_at: &str, id: String) -> Option<AnyElement> {
        let time = time_format::format_message_time(created_at, &self.settings.locale);
        if time.is_empty() { return None; }
        let full_time = time_format::format_full_date_time(created_at, &self.settings.locale);
        Some(div().id(SharedString::from(id.clone())).debug_selector(|| id).text_size(px(11.)).whitespace_nowrap()
            .font_weight(FontWeight::NORMAL).child(time)
            .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(full_time.clone())).into()).into_any_element())
    }

    pub(super) fn message_who(&self, index: usize, kind: Option<AssistantKind>) -> AnyElement {
        let p = self.paint();
        let line = self.lines.get(index);
        let user = line.is_some_and(|line| line.role == Role::User);
        let mut row = div().flex().items_center().gap(px(if user { 6. } else { 7. })).mb(px(4.))
            .when(!user, |row| row.flex_wrap())
            .text_size(px(11.5)).line_height(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(p.muted));
        if !self.settings.profile_avatar.is_empty() {
            let source: gpui::ImageSource = if user { PathBuf::from(&self.settings.profile_avatar).into() } else { crate::app_icon::image(false).into() };
            row = row.child(img(source).size(px(20.)).rounded_full().object_fit(ObjectFit::Cover));
        } else if kind != Some(AssistantKind::Progress) {
            let name = if user { if self.settings.nickname.trim().is_empty() { if self.zh() { "你" } else { "You" }.into() } else { self.settings.nickname.clone() } }
                else { self.active().map(|session| pretty_model(&session.model)).filter(|name| !name.is_empty()).unwrap_or_else(|| "Grok".into()) };
            row = row.child(name);
        }
        if !user {
            let effort_id = self.active().map(|session| self.effort_id(session)).unwrap_or("");
            let effort = self.picker_effort(effort_id, "");
            if !effort.is_empty() {
                row = row.child(div().min_h(px(18.)).px(px(7.)).rounded_full().border_1().border_color(rgb(p.line))
                    .flex().items_center().text_size(px(10.5)).font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(self.effort_color(effort_id))).child(effort));
            }
        }
        if let Some(kind) = kind {
            row = row.child(div().px(px(7.)).py(px(1.)).text_size(px(11.)).rounded_full().border_1().border_color(rgb(p.line)).child(self.t(match kind {
                AssistantKind::Progress => "response.progress", AssistantKind::Live => "response.live", AssistantKind::Final => "response.final",
            })));
        }
        if let Some(line) = line.filter(|line| line.role == Role::User || kind == Some(AssistantKind::Final)) {
            row = row.children(self.message_time(&line.created_at, format!("message-time-{index}")));
        }
        row.into_any_element()
    }

    pub(super) fn message_actions(&self, index: usize, kind: Option<AssistantKind>, foreground: Option<u32>,
        cx: &mut Context<Self>) -> Option<AnyElement> {
        let line = self.lines.get(index)?;
        if line.body.trim().is_empty() || kind.is_some_and(|kind| kind != AssistantKind::Final) {
            return None;
        }
        let p = self.paint();
        let assistant = kind.is_some();
        let color = foreground.unwrap_or(p.muted);
        let hover = foreground.map_or_else(|| rgb(p.hover), |color| rgba((color << 8) | 0x24));
        let mut footer = div().flex().flex_wrap().items_center().min_h(px(22.)).gap(px(8.))
            .debug_selector(|| format!("message-footer-{index}"))
            .mt(px(4.)).text_color(rgb(color));
        let foldable = self.can_fold_message(index);
        let mut row = div().id(SharedString::from(format!("actions-{index}"))).flex().flex_wrap().items_center().min_h(px(24.)).gap(px(2.))
            .when(!assistant && !foldable, |row| row.opacity(0.).group_hover("message", |style| style.opacity(1.)));
        if foldable {
            let key = (self.active_id.clone().unwrap_or_default(), index);
            let label = self.t(if self.expanded_messages.contains(&key) { "nav.showLess" } else { "run.expandMessage" });
            footer = footer.child(div().id(SharedString::from(format!("expand-{index}"))).debug_selector(|| format!("expand-{index}"))
                .px(px(7.)).py(px(3.)).rounded(px(6.)).text_size(px(12.)).font_weight(FontWeight::MEDIUM)
                .text_color(rgb(p.ink)).hover(move |style| style.bg(hover)).cursor_pointer().child(label)
                .on_click(cx.listener(move |shell, _, _, cx| { if !shell.expanded_messages.insert(key.clone()) { shell.expanded_messages.remove(&key); } cx.notify(); })));
        }
        let mut actions = vec![("copy", self.t("chat.copyMessageHint")), ("share", self.t("chat.branchTaskHint")),
            ("memory", self.t("chat.saveMemoryHint"))];
        if line.role == Role::User { actions.extend([("edit", "编辑".into()), ("undo", "撤回".into())]); }
        for (action, title) in actions {
            let shape = match action {
                "copy" => r#"<rect x="5.5" y="2.5" width="8" height="8" rx="2"/><rect x="2.5" y="5.5" width="8" height="8" rx="2"/>"#,
                "share" => r#"<circle cx="4" cy="8" r="1.6"/><circle cx="11.8" cy="3.8" r="1.6"/><circle cx="11.8" cy="12.2" r="1.6"/><path d="m5.4 7.2 4.9-2.7M5.4 8.8l4.9 2.7"/>"#,
                "memory" => r#"<path d="M8 3.2a2.4 2.4 0 0 0-4.2 1.6 2.4 2.4 0 0 0 .1 4.7 2.4 2.4 0 0 0 4.1 1.5 2.4 2.4 0 0 0 4.1-1.5 2.4 2.4 0 0 0 .1-4.7A2.4 2.4 0 0 0 8 3.2Z"/><path d="M8 3.2v9.1M5.1 6.1h1.5M9.4 6.1h1.5M5.2 9.1h1.4M9.4 9.1h1.4"/>"#,
                "edit" => r#"<path d="M10.8 2.8 13.2 5.2 6 12.4H3.6V10z"/><path d="M9.6 4 12 6.4"/>"#,
                _ => r#"<path d="M3.6 7.2h6.4a3.2 3.2 0 1 1 0 6.4H8"/><path d="M3.6 7.2 6 4.8M3.6 7.2 6 9.6"/>"#,
            };
            let icon = self.message_icons.borrow_mut().entry((action, color)).or_insert_with(|| {
                let svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><g fill="none" stroke="#{color:06x}" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round">{shape}</g></svg>"##);
                std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, svg.into_bytes()))
            }).clone();
            row = row.child(div().id(SharedString::from(format!("message-{index}-{action}"))).size(px(24.)).flex().items_center().justify_center().rounded(px(5.)).cursor_pointer()
                .debug_selector(|| format!("message-{index}-{action}"))
                .hover(move |style| style.bg(hover)).tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(title.clone())).into())
                .child(img(icon).size(px(16.))).on_click(cx.listener(move |shell, _, window, cx| {
                    shell.perform_message_action(index, action, cx);
                    if action == "edit" { window.focus(&shell.composer.read(cx).focus_handle); }
                })));
        }
        if let Some(usage) = line.usage.as_ref().filter(|_| kind == Some(AssistantKind::Final)) {
            let (text, tip) = usage.footer();
            row = row.child(div().id(SharedString::from(format!("turn-cost-{index}"))).ml(px(8.)).text_size(px(11.)).text_color(rgb(color)).child(text)
                .debug_selector(|| format!("turn-cost-{index}"))
                .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into()));
        }
        Some(footer.child(row).into_any_element())
    }

    pub(super) fn perform_message_action(&mut self, index: usize, action: &str, cx: &mut Context<Self>) {
        if matches!(action, "edit" | "undo") {
            self.rewind_message(index, action == "edit", cx);
            return;
        }
        let Some(line) = self.lines.get(index).cloned() else { return; };
        match action {
            "copy" => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(markdown::compact_blank_lines(&line.body)));
                self.status = Notice::Key("chat.messageCopied");
            }
            "memory" => {
                let prefix = self.t(if line.role == Role::User { "chat.memoryUserPrefix" } else { "chat.memoryAssistantPrefix" });
                let text: String = format!("{prefix}{}", visible_text(&line).trim()).chars().take(12000).collect();
                self.status = match library::save_note(None, "", &text, "note", "other") { Ok(_) => Notice::Key("chat.memorySaved"), Err(error) => error.into() };
            }
            "share" => self.branch_message(index, cx),
            _ => {}
        } cx.notify();
    }

    fn branch_message(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.creating_session { return; }
        let context = recent_context(&self.lines, index);
        if context.is_empty() { self.status = Notice::Key("chat.branchNoContext"); return; }
        let title = self.active().map(|session| session.title.clone()).unwrap_or_else(|| self.t("chat.branchSourceFallback"));
        let cwd = self.active().map(|session| session.cwd.clone());
        let intro = if self.zh() { "你正在一个从已有会话分支出来的新任务中。请把下面的最近上下文作为背景，承接尚未完成的目标继续执行，不要复述上下文。如果没有明确的下一步，请简短确认已承接并等待指令。" }
            else { "You are continuing work in a new task branched from an existing conversation. Use the recent context below as background, continue the unfinished goal, and do not repeat the context. If no next step is clear, briefly confirm the handoff and wait for instructions." };
        let branch = PendingBranch { prompt: format!("{intro}\n\n<recent_context>\n{context}\n</recent_context>"),
            display: if self.zh() { format!("承接「{title}」的最近上下文") } else { format!("Continue from “{title}”") },
            title: format!("{} · {title}", if self.zh() { "分支" } else { "Branch" }).chars().take(64).collect() };
        self.start_new_session(cwd, cx);
        if self.creating_session { self.pending_branch = Some(branch); }
    }

    pub(super) fn finish_branch(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(branch) = self.pending_branch.take() else { return; };
        if let Some(session) = self.sessions.iter_mut().find(|session| session.id == id) {
            if let Err(error) = desktop::rename_session_title(&session.dir, &branch.title) { self.status = error.into(); self.put_composer(branch.prompt, cx); return; }
            session.title = branch.title.clone(); session.summary = branch.title;
        }
        let item = QueuedTurn { id: self.next_queue_id, text: branch.prompt, images: Vec::new(), files: Vec::new() }; self.next_queue_id = self.next_queue_id.wrapping_add(1);
        self.append_user_line(id, &QueuedTurn { text: branch.display, ..item.clone() }, false);
        if let Err(error) = self.start_turn(id, item.clone(), false, cx) { self.status = error.into(); self.put_composer(item.text, cx); }
    }

    pub(super) fn rewind_message(&mut self, index: usize, edit: bool, cx: &mut Context<Self>) {
        if self.lines.iter().rposition(|line| line.role == Role::User) != Some(index) {
            self.status = Notice::Key(if edit { "run.lastEdit" } else { "run.lastRewind" });
            cx.notify();
            return;
        }
        let Some(session) = self.active().cloned() else { return; };
        if !self.rewinding_sessions.insert(session.id.clone()) { return; }
        let line = self.lines[index].clone();
        let draft = edit.then(|| {
            let previous = self.composer.read(cx).shared_text();
            self.put_composer(line.body.clone(), cx);
            (previous, self.composer.read(cx).shared_text())
        });
        self.stop_active_run(cx);
        let shutdown = self.runs.get_mut(&session.id).and_then(|run| run.worker.take());
        self.history_generation = self.history_generation.wrapping_add(1);
        if self.active_id.as_deref() == Some(&session.id) {
            self.history_loading = None;
            self.pending_history_scroll = None;
        }
        self.status = Notice::Key("run.rewinding"); let tx = self.startup_tx.clone();
        std::thread::spawn(move || {
            if let Some(shutdown) = shutdown { let _ = shutdown.join(); }
            let result = history::rewind_last_user_turn(&session.dir, &line);
            let _ = tx.send(StartupEvent::Rewound { session_id: session.id, draft, result });
        }); cx.notify();
    }

    pub(super) fn finish_rewind(&mut self, id: &str, draft: Option<(SharedString, SharedString)>, result: Result<history::HistoryView, String>, cx: &mut Context<Self>) {
        self.rewinding_sessions.remove(id);
        let active = self.active_id.as_deref() == Some(id);
        let status = match result {
            Ok(view) => {
                self.question_index.remove(id);
                self.expanded_messages.retain(|(session, _)| session != id);
                let run = self.runs.entry(id.into()).or_insert_with(SessionRun::new);
                run.parked_history = None;
                run.opening_history = None;
                run.history_events = None;
                run.history_truncated = view.truncated; run.history_page = 1;
                run.history_touched = false;
                run.cached_history_bytes = 0;
                if active {
                    self.history_generation = self.history_generation.wrapping_add(1);
                    self.history_loading = None;
                    self.pending_history_scroll = None;
                    self.lines = view.lines; self.history_truncated = view.truncated; self.history_page = 1;
                    self.thread_layout.get_mut().reset();
                    self.refresh_question_index();
                    self.thought_expansion.clear(); self.open_tools.clear(); self.open_groups.clear();
                    self.load_context_usage();
                } else {
                    run.cached_history_bytes = history::disk_cache_bytes(&view.lines);
                    run.lines = Some(view.lines);
                }
                Notice::Key(if draft.is_some() { "run.rewoundDraft" } else { "run.rewound" })
            }
            Err(error) => {
                if let Some((previous, prefilled)) = draft {
                    if active && self.composer.read(cx).text() == prefilled.as_ref() {
                        self.put_composer(previous.to_string(), cx);
                    } else if !active && self.drafts.get(id) == Some(&prefilled) {
                        self.drafts.insert(id.into(), previous);
                        self.dirty_drafts.insert(id.into(), std::time::Instant::now());
                    }
                }
                error.into()
            }
        };
        if let Some(run) = self.runs.get_mut(id) { run.status = status.clone(); }
        if active { self.status = status; }
        cx.notify();
    }
}
