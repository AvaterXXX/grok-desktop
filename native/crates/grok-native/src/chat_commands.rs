//! Desktop slash commands render local data; they never become model prompts.
use super::*;

impl Shell {
    pub(super) fn apply_selected_configuration(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.active().cloned() else { return; };
        let Some(run) = self.runs.get_mut(&session.id) else { return; };
        run.context_usage.apply(&Default::default(), &session.model, None);
        let Some(agent) = run.agent.clone() else { return; };
        run.config_generation = run.config_generation.wrapping_add(1);
        let generation = run.config_generation;
        let cap = run.context_ui.pending.unwrap_or(session.context_cap);
        let staged = agent.stage_configuration(session.model, session.effort, cap);
        if run.context_ui.pending.is_none() { self.status = Notice::Key("run.applyModel"); }
        let tx = self.startup_tx.clone();
        std::thread::spawn(move || {
            let result = agent.apply_configuration(staged);
            let _ = tx.send(StartupEvent::ModelConfigured { session_id: session.id, generation, result });
        }); cx.notify();
    }
    pub(super) fn load_context_usage(&mut self) {
        let Some(session) = self.active().cloned() else { return; };
        if self.runs.get(&session.id).is_some_and(|run| run.sending()) { return; }
        let chars = self.lines.iter().map(|line| line.body.encode_utf16().count()).sum();
        let id = session.id.clone();
        let mut context = crate::live_usage::ContextUsage::from_session(&session.dir, &session.model, chars, None);
        let run = self.runs.entry(id.clone()).or_insert_with(SessionRun::new);
        if run.context_ui.pending.is_some() { return; }
        if let Some(size) = run.agent.as_ref().and_then(|a| a.selected_window(&session.model)) {
            // signals.json describes the last turn, which can predate a window switch.
            context.size = Some(size as f64);
            context.runtime_size = true;
            if !run.context_usage.estimated && run.context_usage.model == session.model {
                context.used = run.context_usage.used;
                context.estimated = false;
            }
        }
        run.context_usage = context;
        self.sync_auto_compact_latch(&id);
    }
    pub(super) fn apply_usage(&mut self, id: &str, mut usage: crate::live_usage::Measurement, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.iter().find(|session| session.id == id) else { return; };
        if usage.model.is_empty() { usage.model = session.model.clone(); }
        let run = self.runs.entry(id.into()).or_insert_with(SessionRun::new);
        // Reports in flight during a switch may still describe the previous turn.
        if run.context_ui.pending.is_some() {
            usage.size = None;
        } else if let Some(size) = run.agent.as_ref().and_then(|a| a.selected_window(&session.model)) {
            usage.size = Some(size as f64);
        }
        run.context_usage.apply(&usage, &session.model, None);
        let delta = run.turn_usage.delta(&usage);
        if delta.tokens > 0. || delta.cache > 0. {
            self.live_totals.add(&usage.model, &delta);
            if self.usage_loading { self.usage_refresh_pending = true; }
            else { self.usage_next_refresh = std::time::Instant::now() + std::time::Duration::from_millis(250); }
        }
        self.attach_turn_usage(id);
        self.sync_auto_compact_latch(id);
        self.maybe_auto_compact(id, cx);
        cx.notify();
    }
    pub(super) fn attach_turn_usage(&mut self, id: &str) {
        let Some(usage) = self.runs.get(id).and_then(|run| run.turn_usage.latest()).cloned() else { return; };
        let lines = if self.active_id.as_deref() == Some(id) { &mut self.lines }
            else if let Some(lines) = self.runs.get_mut(id).and_then(|run| run.lines.as_mut()) { lines } else { return; };
        let mut attached = false;
        for line in lines.iter_mut().rev().take_while(|line| line.role != Role::User) {
            if line.role == Role::Assistant {
                line.usage = if attached { None } else { Some(usage.clone()) }; attached = true;
            }
        }
    }
    pub(super) fn current_context(&self) -> crate::live_usage::ContextUsage {
        let Some(session) = self.active() else { return Default::default(); };
        let mut context = self.runs.get(&session.id).map(|run| run.context_usage.clone()).unwrap_or_default();
        context.apply(&Default::default(), &session.model, None);
        if context.model.is_empty() || context.estimated {
            context.used = (self.lines.iter().filter(|line| line.role != Role::System && line.role != Role::Tool)
                .map(|line| line.body.encode_utf16().count()).sum::<usize>() as f64 / 4.).ceil();
            context.estimated = true;
        }
        if !context.runtime_size {
            context.size = self.models.iter().find(|model| model.id == session.model)
                .and_then(|model| model.max_context.map(|size| size as f64).or(model.context_size)).or(context.size);
        }
        if self.session_context_cap(session) == crate::live_usage::CONTEXT_CAP_256K {
            let cap = crate::live_usage::CONTEXT_CAP_256K as f64;
            context.size = Some(context.size.map_or(cap, |size| size.min(cap)));
        }
        context
    }
    fn context_description(&self, context: &crate::live_usage::ContextUsage) -> String {
        let estimate = if context.estimated && context.used > 0. { if self.zh() { "约 " } else { "~" } } else { "" };
        let size = context.size.map(usage::format_tokens).unwrap_or_else(|| if self.zh() { "容量待获取" } else { "Capacity unknown" }.into());
        let pct = context.size.filter(|size| *size > 0.).map(|size| format!(" · {:.1}%", context.used / size * 100.)).unwrap_or_default();
        format!("{} {estimate}{} / {size}{pct}", if self.zh() { "上下文" } else { "Context" }, usage::format_tokens(context.used))
    }
    pub(super) fn context_chip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.active()?;
        let p = self.paint(); let context = self.current_context();
        let pct = context.size.filter(|size| *size > 0.).map(|size| (context.used / size).clamp(0., 1.)).unwrap_or(0.);
        let color = if pct >= 0.9 { p.err } else if pct >= 0.75 { p.warn } else { p.muted };
        let pending = self.runs.get(&session.id).and_then(|run| run.context_ui.pending);
        let source = if let Some(window) = pending { self.t("context.switching").replace("{size}", &format!("{}K", window / 1000)) }
            else if self.session_context_cap(session) == crate::live_usage::CONTEXT_CAP_256K { self.t("picker.autoCompact") }
            else if context.runtime_size { if self.zh() { "当前会话容量" } else { "Current session capacity" }.into() }
            else { if self.zh() { "模型容量参考" } else { "Model capacity reference" }.into() };
        let tip = format!("{} · {source} · {}", self.context_description(&context), if self.zh() { "点击查看 /context" } else { "Click to view /context" });
        Some(div().id("ctx-chip").debug_selector(|| "ctx-chip".into()).size(px(24.)).flex_shrink_0()
            .flex().items_center().justify_center().cursor_pointer().rounded_full().hover(|s| s.bg(rgb(p.hover)))
            .child(self.context_ring(session, pct as f32, color)).tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
            .on_click(cx.listener(|shell, _, _, cx| { shell.handle_local_command("/context", cx); })).into_any_element())
    }

    fn local_card(&mut self, id: &str, title: &str, body: String) {
        let line = ChatLine { source_offset: None, role: Role::System, interjection: false, usage: None, created_at: chrono::Utc::now().to_rfc3339(), body, images: Vec::new(), inline_images: Vec::new(), files: Vec::new(), edit: None,
            tool_kind: String::new(), tool_input: title.into(), tool_output: String::new(), tool_content: serde_json::Value::Null, tool_id: String::new(), tool_status: String::new() };
        if self.active_id.as_deref() == Some(id) { self.lines.push(line); self.thread_scroll.scroll_to_bottom(); }
        else { self.runs.entry(id.into()).or_insert_with(SessionRun::new).lines.get_or_insert_with(Vec::new).push(line); }
    }
    pub(super) fn finish_usage_cards(&mut self) {
        let body = self.account_usage_description();
        for id in std::mem::take(&mut self.usage_cards_pending) { self.local_card(&id, if self.zh() { "额度" } else { "Usage" }, body.clone()); }
    }
    fn account_usage_description(&self) -> String {
        let Some(u) = &self.settings.usage else { return if self.zh() { "暂时读不到额度，登录后再试" } else { "Usage unavailable. Sign in and try again." }.into(); };
        let mut lines = Vec::new();
        if let Some(percent) = u.percent { lines.push(format!("{} {}%", if self.zh() { "周限额" } else { "Weekly limit" }, usage::percent_label(percent))); }
        if !u.reset.is_empty() { lines.push(format!("{} {}", if self.zh() { "刷新" } else { "Resets" }, u.reset)); }
        lines.push(format!("{} {} tokens", if self.zh() { "本周" } else { "This week" }, usage::format_tokens(u.week_tokens)));
        for (values, daily) in [([u.week_input, u.week_output, u.week_cache, 0.], false), ([u.daily_input, u.daily_output, u.daily_cache, u.daily_reasoning], true)] {
            if daily { if let Some(tokens) = u.daily_tokens { lines.push(format!("{} {} tokens", if self.zh() { "当日" } else { "Today" }, usage::format_tokens(tokens))); } }
            let labels = if self.zh() { ["输入", "输出", "缓存输入", "推理"] } else { ["Input", "Output", "Cached input", "Reasoning"] };
            let parts: Vec<_> = values.into_iter().zip(labels).filter(|(value, _)| *value > 0.).map(|(value, label)| format!("{label} {}", usage::format_tokens(value))).collect();
            if !parts.is_empty() { lines.push(parts.join(" · ")); }
        }
        if !u.subscription_tier.is_empty() { lines.push(u.subscription_tier.clone()); } lines.join("\n")
    }

    pub(super) fn handle_local_command(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(command) = text.trim().strip_prefix('/') else { return false; };
        let mut parts = command.splitn(2, char::is_whitespace);
        let command = parts.next().unwrap_or("").to_ascii_lowercase(); let args = parts.next().unwrap_or("").trim();
        match command.as_str() {
            "context-window" => {
                match args.to_ascii_lowercase().as_str() {
                    "256k" | "256000" if self.model_enabled() => self.write_context_cap(crate::live_usage::CONTEXT_CAP_256K, cx),
                    "500k" | "500000" if self.model_enabled() => self.write_context_cap(crate::live_usage::CONTEXT_WINDOW_500K, cx),
                    _ => self.pop = Some(ComposerPop::Model),
                }
                cx.notify();
                return true;
            }
            "settings" | "desktop" | "privacy" | "mcps" => {
                if command == "privacy" { self.settings_panel = SettingsPanel::Privacy; }
                if command == "mcps" { self.settings_panel = SettingsPanel::Mcp; }
                self.show_page(Page::Settings, cx); return true;
            }
            "memory" => { self.show_page(Page::Memory, cx); return true; }
            "skills" => { self.show_page(Page::Skills, cx); return true; }
            "plugins" | "marketplace" => { self.show_page(Page::Plugins, cx); return true; }
            "new" | "clear" => { self.start_new_session(None, cx); return true; }
            "home" | "welcome" => {
                self.stash_draft(cx); self.stash_active_run(); self.active_id = None;
                self.lines.clear(); self.thread_layout.get_mut().reset();
                self.pending_images.clear(); self.pending_files.clear(); self.put_composer(String::new(), cx);
                self.docks.clear(); self.page = Page::Chat; self.persist_navigation(); cx.notify(); return true;
            }
            "copy" => {
                if let Some(index) = self.lines.iter().rposition(|line| line.role == Role::Assistant && !line.body.is_empty()) {
                    self.perform_message_action(index, "copy", cx); return true;
                }
                return false; // Original falls back to the CLI when no reply is rendered.
            }
            "export" => {
                if let Some(session) = self.active().cloned() { self.copy_session_markdown(&session, cx); }
                return true;
            }
            "rename" | "title" | "delete" => {
                if let Some(session) = self.active().cloned() {
                    self.open_dialog(if command == "delete" { DialogAction::DeleteSession(session.id, session.title) }
                        else { DialogAction::RenameSession(session.id, session.title) }, cx);
                }
                return true;
            }
            _ => {}
        }
        if !matches!(command.as_str(), "usage" | "usages" | "cost" | "context" | "session-info" | "info" | "status" | "help" | "docs"
            | "effort" | "model" | "always-approve" | "auto" | "login" | "logout" | "doctor" | "release-notes" | "rewind" | "undo" | "view-plan") { return false; }
        if command == "rewind" || command == "undo" {
            if let Some(index) = self.lines.iter().rposition(|line| line.role == Role::User) { self.rewind_message(index, false, cx); }
            else { self.status = Notice::Key("run.noRewind"); }
            cx.notify(); return true;
        }
        if command == "view-plan" { self.docks.insert(Dock::Plan); cx.notify(); return true; }
        if matches!(command.as_str(), "login" | "release-notes") {
            cx.open_url(if command == "login" { "https://accounts.x.ai" } else { "https://docs.x.ai" }); return true;
        }
        if command == "logout" || command == "doctor" {
            self.status = Notice::Key(if command == "logout" { "run.logout" } else { "run.doctor" }); cx.notify(); return true;
        }
        if command == "model" || command == "effort" {
            if args.is_empty() { self.pop = Some(ComposerPop::Model); }
            else if command == "model" { self.write_model(args, "", cx); }
            else { self.write_model("", args, cx); }
            cx.notify(); return true;
        }
        if command == "always-approve" || command == "auto" {
            self.write_access(if ["off", "false", "0", "no", "close"].contains(&args.to_ascii_lowercase().as_str()) { "balanced" } else { "full" }, cx); return true;
        }
        let Some(session) = self.active() else { self.status = Notice::Key("run.openFirst"); cx.notify(); return true; };
        let id = session.id.clone();
        // Use the ring's live reading before the local command itself changes the transcript.
        let info = matches!(command.as_str(), "context" | "session-info" | "info" | "status").then(|| {
            format!("{} {}\n{}\n{} {}\n{}", if self.zh() { "模型" } else { "Model" }, pretty_model(&session.model),
                self.context_description(&self.current_context()), if self.zh() { "会话" } else { "Chat" },
                session.id.chars().take(8).collect::<String>(), session.cwd)
        });
        self.append_user_line(&id, &QueuedTurn { id: 0, text: text.into(), images: Vec::new(), files: Vec::new() }, false);
        if let Some(body) = info {
            let title = if command == "context" { self.t("chat.context") }
                else if self.zh() { "会话信息".into() } else { "Chat information".into() };
            self.local_card(&id, &title, body);
        } else if matches!(command.as_str(), "usage" | "usages" | "cost") {
            if args.starts_with("manage") { cx.open_url("https://grok.com"); }
            self.usage_cards_pending.push(id); self.refresh_usage();
        } else {
            self.local_card(&id, if self.zh() { "斜杠命令" } else { "Slash commands" },
                "/usage 额度（输入/输出/缓存）\n/context 上下文\n/call <会话ID> 任务  — 派给另一个对话，改完交回本会话审计\n/compact 压缩\n/model 换模型\n/effort 思考\n/fork /rewind /resume\n/settings 设置".into());
        }
        cx.notify(); true
    }
}
