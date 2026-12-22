//! Resume only a live persisted goal, once per opened runtime. Terminal/paused goals stay idle.
use super::*;

impl Shell {
    pub(super) fn maybe_resume_goal(&mut self, cx: &mut Context<Self>) {
        if self.cli_loading || self.sessions_loading || self.history_opening() || self.creating_session || !self.cli.exists || self.environment.installing
            || self.dialog.is_some() || self.file_sheet.is_some() || self.lightbox.is_some() { return; }
        let Some(session) = self.active().cloned() else { return; };
        let run = self.runs.entry(session.id.clone()).or_insert_with(SessionRun::new);
        if run.goal_resume_checked || run.sending() || run.opening_agent || !run.queue.is_empty() || run.steer_pending.is_some() { return; }
        run.goal_resume_checked = true;
        let work = run.work.get_or_insert_with(|| work::WorkState::load(&session.dir));
        if !work.goal.as_ref().is_some_and(|goal| goal.kind == "goal" && goal.restorable() && !goal.paused) || desktop::session_stopped(&session.dir) { return; }
        let item = QueuedTurn { id: self.next_queue_id, text: "/goal resume".into(), images: Vec::new(), files: Vec::new() };
        self.next_queue_id = self.next_queue_id.wrapping_add(1);
        if let Err(error) = self.start_turn(&session.id, item, false, cx) { self.status = Notice::Fields("run.goalError", vec![("error", error.to_string())]); }
    }

    pub(super) fn note_automation(&mut self, id: &str, text: &str) -> Result<(), String> {
        let Some(session) = self.sessions.iter().find(|session| session.id == id) else { return Ok(()); };
        let run = self.runs.entry(id.into()).or_insert_with(SessionRun::new);
        run.goal_resume_checked = true;
        run.goal_control_reply = None;
        let Some(command) = text.trim().strip_prefix('/') else { return Ok(()); };
        let mut parts = command.splitn(2, char::is_whitespace);
        let command = parts.next().unwrap_or("").to_ascii_lowercase(); let args = parts.next().unwrap_or("").trim();
        if command == "plan" {
            run.plan_mode = true;
        } else if command == "loop" {
            run.loop_label = if matches!(args.to_ascii_lowercase().as_str(), "clear" | "stop" | "cancel") { None } else { Some(if args.is_empty() { "loop" } else { args }.into()) };
        } else if command == "goal" {
            run.plan_mode = false;
            if matches!(args.to_ascii_lowercase().as_str(), "" | "status" | "resume" | "clear") { run.goal_control_reply = Some(String::new()); }
            let work = run.work.get_or_insert_with(|| work::WorkState::load(&session.dir));
            match args.to_ascii_lowercase().as_str() {
                "" | "status" => {}
                "clear" => work.apply_goal(&session.dir, &serde_json::json!({"status":"cleared", "lastEvent":"goal_cleared", "completed":true}))?,
                "pause" => { if work.goal.is_some() { work.apply_goal(&session.dir, &serde_json::json!({"paused":true, "status":"user_paused", "lastEvent":"goal_paused"}))?; } }
                "resume" => {} // Only the CLI's goal_updated event persists a successful resume.
                _ => {
                    run.loop_label = None;
                    work.apply_goal(&session.dir, &serde_json::json!({"kind":"goal", "objective":args, "goalId":null, "status":"active", "paused":false}))?;
                    work.plan.clear();
                    crate::file_store::write_atomic(&session.dir.join("desktop-plan.json"), b"{\"entries\":[]}").map_err(|error| error.to_string())?;
                    if self.active_id.as_deref() == Some(id) { self.docks.insert(Dock::Plan); }
                }
            }
            if self.active_id.as_deref() == Some(id) { self.refresh_work(); }
        }
        Ok(())
    }

    pub(super) fn observe_goal_reply(&mut self, id: &str, event: &LiveEvent, cx: &mut Context<Self>) {
        let Some(run) = self.runs.get_mut(id) else { return; };
        match event {
            LiveEvent::Assistant(text) => if let Some(reply) = run.goal_control_reply.as_mut() {
                if reply.len() < 8192 { reply.extend(text.chars().take(8192 - reply.len())); }
            },
            LiveEvent::TurnFinished => {
                if run.goal_control_reply.take().is_some_and(|reply| work::goal_absent_reply(&reply)) {
                    self.apply_session_work(id, LiveEvent::Goal(serde_json::json!({"status":"cleared", "lastEvent":"goal_cleared", "completed":true})), cx);
                }
            }
            LiveEvent::TurnStopped | LiveEvent::Failed(_) => { run.goal_control_reply = None; }
            _ => {}
        }
    }

    pub(super) fn stop_loop(&mut self, cx: &mut Context<Self>) {
        if self.active_sending() { self.stop_active_run(cx); }
        let draft = self.composer.read(cx).text().to_string();
        let images = std::mem::take(&mut self.pending_images); let files = std::mem::take(&mut self.pending_files);
        self.dispatch_prompt("/loop clear".into(), cx);
        self.pending_images = images; self.pending_files = files; self.put_composer(draft, cx);
    }
}
