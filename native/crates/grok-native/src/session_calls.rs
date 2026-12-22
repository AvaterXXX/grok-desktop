//! Desktop /call workflow: wait, run in the target chat, then return its changes for audit.
use super::*;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
enum Phase { Waiting, Running, Audit, Done }
pub(super) struct SessionCall {
    id: u64, caller: String, callee: String, task: String, depth: usize,
    phase: Phase, started: Instant, finished: Option<Instant>, baseline: usize,
    logs: VecDeque<String>, files: Vec<FileEdit>, reply: String, error: String, shown_second: u64,
}
fn uuid(value: &str) -> bool {
    value.len() == 36 && value.bytes().enumerate().all(|(index, byte)|
        if [8, 13, 18, 23].contains(&index) { byte == b'-' } else { byte.is_ascii_hexdigit() })
}
fn parse_call(text: &str) -> Option<(&str, &str)> {
    let mut parts = text.trim().splitn(2, char::is_whitespace);
    let first = parts.next()?;
    if uuid(first) && parts.clone().next().is_none() { return Some((first, "")); }
    if !["/call", "/send-to", "/invoke"].contains(&first.to_ascii_lowercase().as_str()) { return None; }
    let mut args = parts.next()?.trim().splitn(2, char::is_whitespace);
    let id = args.next()?; if !uuid(id) { return None; }
    Some((id, args.next().unwrap_or("").trim()))
}
fn next_call(text: &str) -> Option<(String, String)> {
    let mut found = None;
    for (index, _) in text.match_indices('/') {
        if index > 0 && !text[..index].ends_with('\n') { continue; }
        if let Some((id, task)) = parse_call(&text[index..]) {
            let task = task.lines().take_while(|line| !line.starts_with('/')).collect::<Vec<_>>().join("\n");
            let task: String = task.trim().chars().take(1500).collect();
            if task.chars().count() >= 2 && task != "具体修正" { found = Some((id.into(), task)); }
        }
    }
    found
}
fn wait_clock(time: Duration) -> String {
    let seconds = time.as_secs(); let minutes = seconds / 60;
    if minutes >= 60 { format!("{}小时 {}分钟", minutes / 60, minutes % 60) }
    else if minutes > 0 { format!("{minutes}分钟 {}秒", seconds % 60) } else { format!("{seconds}秒") }
}

impl Shell {
    pub(super) fn session_call_pending(&self, id: &str) -> bool {
        self.session_calls.iter().any(|call| call.phase != Phase::Done && (call.caller == id || call.callee == id))
    }

    pub(super) fn handle_call_command(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some((id, task)) = parse_call(text) else {
            if ["/call", "/send-to", "/invoke"].contains(&text.split_whitespace().next().unwrap_or("").to_ascii_lowercase().as_str()) {
                self.status = Notice::Key("run.callUsage"); self.put_composer(text.into(), cx); cx.notify(); return true;
            }
            return false;
        };
        let Some(target) = self.sessions.iter().find(|session| session.id.eq_ignore_ascii_case(id)).map(|session| session.id.clone()) else {
            self.status = Notice::Key("run.missing"); self.put_composer(text.into(), cx); cx.notify(); return true;
        };
        if task.is_empty() { self.open_session(&target, cx); return true; }
        let result = self.active_id.clone().ok_or_else(|| "先打开一个对话再调用".into()).and_then(|caller| self.begin_session_call(&caller, &target, task, 0, cx));
        if let Err(error) = result { self.status = error.into(); self.put_composer(text.into(), cx); }
        cx.notify(); true
    }

    fn begin_session_call(&mut self, caller: &str, callee: &str, task: &str, depth: usize, cx: &mut Context<Self>) -> Result<(), String> {
        if caller == callee { return Err("不能调用当前会话".into()); }
        if depth >= 6 { return Err("互调次数太多，先停一下".into()); }
        if !self.sessions.iter().any(|session| session.id == callee) { return Err("找不到被调会话".into()); }
        if self.session_calls.iter().any(|call| call.phase != Phase::Done && (call.caller == caller || call.callee == callee || call.caller == callee)) {
            return Err("会话正在互调，请等这次完成后再发起".into());
        }
        if !self.open_tabs.iter().any(|id| id == callee) { self.open_tabs.push(callee.into()); self.persist_navigation(); }
        if self.active_id.as_deref() != Some(callee) && !self.runs.get(callee).is_some_and(|run| run.lines.is_some()) {
            let session = self.sessions.iter().find(|session| session.id == callee).unwrap();
            let run = self.runs.entry(callee.into()).or_insert_with(SessionRun::new);
            let view = run.parked_history.take().and_then(|snapshot| snapshot.unpack())
                .map(|lines| history::HistoryView { lines, truncated: run.history_truncated })
                .unwrap_or_else(|| history::load_history_page(&session.dir, run.history_page));
            run.lines = Some(view.lines); run.history_truncated = view.truncated;
        }
        let id = self.next_queue_id; self.next_queue_id = self.next_queue_id.wrapping_add(1);
        let line = ChatLine { source_offset: None, role: Role::System, interjection: false, usage: None, created_at: chrono::Utc::now().to_rfc3339(), body: task.into(), images: Vec::new(), inline_images: Vec::new(), files: Vec::new(), edit: None,
            tool_kind: String::new(), tool_input: "等待线程".into(), tool_output: String::new(), tool_content: serde_json::Value::Null, tool_id: format!("call:{id}"), tool_status: String::new() };
        if self.active_id.as_deref() == Some(caller) { self.lines.push(line); }
        else { self.runs.entry(caller.into()).or_insert_with(SessionRun::new).lines.get_or_insert_with(Vec::new).push(line); }
        let from = self.session_lines(caller).len();
        let run = self.runs.entry(caller.into()).or_insert_with(SessionRun::new);
        let was_sending = run.sending();
        run.call_waiting = true;
        if !was_sending { run.pending_file_summary_from = Some(from); }
        run.completed = false;
        run.sync_run_clock();
        if !was_sending { self.promote_running_sidebar(caller); }
        if self.active_id.as_deref() == Some(caller) { self.status = Notice::Key("run.waitThread"); }
        self.session_calls.push(SessionCall { id, caller: caller.into(), callee: callee.into(), task: task.into(), depth, phase: Phase::Waiting,
            started: Instant::now(), finished: None, baseline: 0, logs: VecDeque::from(["已派出，正在对方会话里跑".into()]), files: Vec::new(), reply: String::new(), error: String::new(), shown_second: 0 });
        cx.notify(); Ok(())
    }
    fn release_call_wait(&mut self, caller: &str) {
        if let Some(run) = self.runs.get_mut(caller) {
            run.call_waiting = false;
            if !run.sending() { run.pending_file_summary_from = None; }
            run.sync_run_clock();
        }
    }
    pub(super) fn cancel_session_calls(&mut self, id: &str, cx: &mut Context<Self>) {
        let mut callers = Vec::new();
        for call in &mut self.session_calls {
            if call.phase != Phase::Done && (call.caller == id || call.callee == id) {
                call.phase = Phase::Done; call.error = "已停止".into(); call.finished = Some(Instant::now()); callers.push(call.caller.clone());
                if let Some(run) = self.runs.get_mut(&call.callee) { run.call_reserved = false; }
                if let Some(run) = self.runs.get_mut(&call.caller) { run.call_reserved = false; }
            }
        }
        for caller in callers { self.release_call_wait(&caller); if let Some(run) = self.runs.get_mut(&caller) { run.queue_paused = true; } }
        cx.notify();
    }
    pub(super) fn observe_call_activity(&mut self, id: &str, event: &LiveEvent) {
        let translated;
        let text = match event {
            LiveEvent::Note(note) => { translated = note.render(&self.settings.locale); &translated },
            LiveEvent::Tool { title, .. } => title.as_str(),
            LiveEvent::Permission { title, .. } => title.as_str(),
            LiveEvent::TurnFinished => { translated = self.t("run.done"); &translated },
            LiveEvent::Failed(error) => error.as_str(),
            _ => return,
        };
        let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(160).collect();
        for call in &mut self.session_calls {
            if call.callee == id && call.phase == Phase::Running && !text.is_empty() && call.logs.back() != Some(&text) {
                call.logs.push_back(text.clone()); while call.logs.len() > 28 { call.logs.pop_front(); }
            }
        }
    }
    pub(super) fn advance_session_calls(&mut self, cx: &mut Context<Self>) {
        for index in 0..self.session_calls.len() {
            let call = &mut self.session_calls[index];
            if matches!(call.phase, Phase::Waiting | Phase::Running) && call.started.elapsed().as_secs() != call.shown_second {
                call.shown_second = call.started.elapsed().as_secs(); cx.notify();
            }
            let call = &self.session_calls[index]; if call.phase == Phase::Done { continue; }
            let caller = call.caller.clone(); let callee = call.callee.clone(); let phase = call.phase;
            let busy = self.runs.get(&callee).is_some_and(|run| run.sending() || run.opening_agent);
            // The elapsed label changes once per second. Stream events notify independently.
            if (phase == Phase::Running && busy) || (phase == Phase::Audit && self.runs.get(&caller).is_some_and(|run| run.sending())) { continue; }
            if phase == Phase::Waiting {
                if busy && call.started.elapsed() < Duration::from_secs(8 * 60) { continue; }
                let result = if busy { Err("对方一直在忙，没等到".into()) } else {
                    self.session_calls[index].baseline = self.session_lines(&callee).len();
                    if let Some(run) = self.runs.get_mut(&callee) { run.call_reserved = true; }
                    let item = QueuedTurn { id: self.next_queue_id, text: self.session_calls[index].task.clone(), images: Vec::new(), files: Vec::new() };
                    self.next_queue_id = self.next_queue_id.wrapping_add(1);
                    self.start_session_turn(&callee, item, cx)
                };
                match result { Ok(()) => self.session_calls[index].phase = Phase::Running,
                    Err(error) => { self.finish_call_error(index, error); self.release_call_wait(&caller); } }
            } else if phase == Phase::Running && !busy {
                let error = self.runs.get(&callee).map(|run| run.last_error.clone()).unwrap_or_else(|| "被调会话已关闭".into());
                if let Some(run) = self.runs.get_mut(&callee) { run.call_reserved = false; }
                if !error.is_empty() { self.finish_call_error(index, error); self.release_call_wait(&caller); self.flush_session_queue(&callee, cx); continue; }
                let lines = self.session_lines(&callee); let baseline = self.session_calls[index].baseline.min(lines.len());
                let reply = lines[baseline..].iter().rev().find(|line| line.role == Role::Assistant).map(|line| line.body.clone()).unwrap_or_default();
                let files: Vec<_> = lines[baseline..].iter().filter_map(|line| line.edit.clone()).collect();
                let title = self.sessions.iter().find(|session| session.id == callee).map(|session| session.title.clone()).unwrap_or_default();
                let model = self.sessions.iter().find(|session| session.id == callee).map(|session| pretty_model(&session.model)).unwrap_or_default();
                let file_text = if files.is_empty() { "- （没有文件改动）".into() } else { files.iter().map(|file| format!("- {} +{} -{}", file.name, file.add, file.del)).collect::<Vec<_>>().join("\n") };
                let task: String = self.session_calls[index].task.chars().take(400).collect(); let clipped: String = reply.chars().take(3500).collect();
                let prompt = format!("[会话互调回报]\n被调会话：{title} ({callee})\n模型：{model}\n任务：{task}\n\n改动文件：\n{file_text}\n\n对方回复：\n{}\n\n请只根据以上改动做审计，不要重读整份仓库。不对就再发一行：\n/call {callee} 具体修正\n对了就直接说结论，不要再 /call。", if clipped.is_empty() { "（无文字回复）" } else { &clipped });
                let call = &mut self.session_calls[index]; call.files = files; call.reply = reply; call.finished = Some(Instant::now());
                self.release_call_wait(&caller);
                if self.runs.get(&caller).is_some_and(|run| run.sending()) { self.session_calls[index].phase = Phase::Done; }
                else {
                    let item = QueuedTurn { id: self.next_queue_id, text: prompt, images: Vec::new(), files: Vec::new() }; self.next_queue_id = self.next_queue_id.wrapping_add(1);
                    self.append_user_line(&caller, &QueuedTurn { text: format!("{model} 回报 · {} 个文件", self.session_calls[index].files.len()), ..item.clone() }, false);
                    if let Some(run) = self.runs.get_mut(&caller) { run.call_reserved = true; }
                    match self.start_turn(&caller, item, false, cx) {
                        Ok(()) => self.session_calls[index].phase = Phase::Audit,
                        Err(error) => { self.finish_call_error(index, error); if let Some(run) = self.runs.get_mut(&caller) { run.call_reserved = false; } }
                    }
                }
                self.flush_session_queue(&callee, cx);
            } else if phase == Phase::Audit && !self.runs.get(&caller).is_some_and(|run| run.sending()) {
                self.session_calls[index].phase = Phase::Done;
                if let Some(run) = self.runs.get_mut(&caller) { run.call_reserved = false; }
                if self.runs.get(&caller).is_some_and(|run| run.last_error.is_empty()) {
                    let next = self.session_lines(&caller).iter().rev().find(|line| line.role == Role::Assistant).and_then(|line| next_call(&line.body));
                    if let Some((next, task)) = next {
                        if let Err(error) = self.begin_session_call(&caller, &next, &task, self.session_calls[index].depth + 1, cx) { self.status = error.into(); }
                    }
                }
                self.flush_session_queue(&caller, cx);
            }
            cx.notify();
        }
    }
    fn finish_call_error(&mut self, index: usize, error: String) {
        let call = &mut self.session_calls[index]; call.phase = Phase::Done; call.error = error.clone(); call.finished = Some(Instant::now());
        if let Some(run) = self.runs.get_mut(&call.callee) { run.call_reserved = false; }
        if self.active_id.as_deref() == Some(&call.caller) { self.status = error.into(); }
    }
    pub(super) fn session_call_card(&self, id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = id.strip_prefix("call:")?.parse::<u64>().ok()?;
        let call = self.session_calls.iter().find(|call| call.id == id)?; let p = self.paint();
        let target = call.callee.clone(); let session = self.sessions.iter().find(|session| session.id == target);
        let title = session.map(|session| format!("{} · {}", session.title, pretty_model(&session.model))).unwrap_or_else(|| target.clone());
        let waiting = matches!(call.phase, Phase::Waiting | Phase::Running);
        let elapsed = call.finished.unwrap_or_else(Instant::now).duration_since(call.started);
        let label = if !call.error.is_empty() { "对方失败" } else if waiting { "等待线程" } else { "对方已完成" };
        Some(div().w_full().max_w(px(880.)).mx_auto().my(px(10.)).p(px(14.)).rounded(px(12.)).border_1().border_color(rgb(p.line)).bg(rgb(p.card))
            .child(div().flex().items_center().gap(px(10.)).text_size(px(12.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                .child(div().id(SharedString::from(format!("call-jump-{id}"))).flex_1().min_w_0().text_ellipsis().overflow_hidden().cursor_pointer().child(title)
                    .on_click(cx.listener(move |shell, _, _, cx| shell.open_session(&target, cx))))
                .child(div().text_color(rgb(p.muted)).child(format!("耗时 {}", wait_clock(elapsed)))))
            .child(div().mt(px(8.)).text_size(px(12.5)).text_color(rgb(p.muted)).child(call.task.chars().take(240).collect::<String>()))
            .child(div().mt(px(6.)).text_size(px(12.)).text_color(rgb(p.muted)).children(call.logs.iter().map(|log| div().child(log.clone()))))
            .when(!waiting && call.error.is_empty(), |card| card.child(div().mt(px(8.)).text_size(px(12.)).children(if call.files.is_empty() { vec![div().child("没有文件改动").into_any_element()] }
                else { call.files.iter().take(12).map(|file| div().child(format!("{} +{} -{}", file.name, file.add, file.del)).into_any_element()).collect() })))
            .when(!call.reply.is_empty(), |card| card.child(div().mt(px(8.)).text_size(px(12.)).whitespace_normal().child(call.reply.chars().take(900).collect::<String>())))
            .when(!call.error.is_empty(), |card| card.child(div().mt(px(8.)).text_size(px(12.)).text_color(rgb(p.err)).child(call.error.clone()))).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn call_routes_and_audit_followups_keep_target_and_task() {
        let id = "01234567-89ab-cdef-0123-456789abcdef";
        assert_eq!(parse_call(id), Some((id, "")));
        assert_eq!(parse_call(&format!("/send-to {id} 修复\n继续")), Some((id, "修复\n继续")));
        assert!(parse_call("/call arbitrary task").is_none());
        assert_eq!(next_call(&format!("复核\n/call {id} 修复按钮\n保留布局")), Some((id.into(), "修复按钮\n保留布局".into())));
        assert!(next_call(&format!("/call {id} 具体修正")).is_none());
    }
}
