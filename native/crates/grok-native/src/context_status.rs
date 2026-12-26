//! Per-session context selection, meter transitions and compaction feedback.
use super::*;
use crate::acp::Compaction;
use crate::live_usage::{CONTEXT_CAP_256K, CONTEXT_WINDOW_500K, normalize_context_cap};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct ContextUi {
    pub(super) pending: Option<u64>,
    pub(super) command: bool,
    transition: Option<(Instant, f32)>,
    compact: Option<(Instant, Option<u64>)>,
    notice: Option<(Instant, Notice, bool)>,
}

impl ContextUi {
    pub(super) fn compacting(&self) -> bool { self.compact.is_some() }
    pub(super) fn busy(&self) -> bool { self.pending.is_some() || self.compacting() }

    fn animate(&mut self, from: f32) {
        // A second click during the ease-out starts at the currently painted arc.
        self.transition = Some((Instant::now(), animated_fraction(self.transition, from).0));
    }

    pub(super) fn show(&mut self, message: Notice, error: bool) {
        let ttl = Duration::from_secs(if error { 10 } else { 5 });
        self.notice = Some((Instant::now() + ttl, message, error));
    }

    pub(super) fn expire(&mut self) -> bool {
        if self.notice.as_ref().is_some_and(|(until, _, _)| Instant::now() >= *until) {
            self.notice = None;
            return true;
        }
        false
    }
}

fn animated_fraction(transition: Option<(Instant, f32)>, target: f32) -> (f32, f32) {
    let Some((start, from)) = transition else { return (target, 1.) };
    let t = (start.elapsed().as_secs_f32() / 0.38).min(1.);
    (target + (from - target) * (1. - t).powi(3), t)
}

fn fraction(usage: &crate::live_usage::ContextUsage) -> f32 {
    usage.size.filter(|&n| n > 0.).map_or(0., |n| (usage.used / n).clamp(0., 1.) as f32)
}

impl SessionRun {
    pub(super) fn begin_compaction(&mut self, used: Option<u64>, window: Option<u64>) {
        let current = &mut self.context_usage;
        if let Some(used) = used { current.used = used as f64; current.estimated = false; }
        if let Some(n) = window.filter(|n| *n > 0) { current.size = Some(n as f64); current.runtime_size = true; }
        let before = (!current.estimated && current.used > 0.).then_some(current.used as u64);
        self.context_ui.compact = Some((Instant::now(), before));
        self.context_ui.notice = None;
    }

    pub(super) fn cancel_context_activity(&mut self) {
        self.context_ui.pending = None;
        self.context_ui.command = false;
        if self.context_ui.compact.take().is_some() {
            self.context_ui.show(Notice::Key("context.cancelled"), false);
        }
    }

    fn set_window(&mut self, model: &str, size: u64) {
        let usage = &mut self.context_usage;
        let from = fraction(usage);
        let changed = usage.size != Some(size as f64);
        if usage.model != model {
            usage.model = model.to_owned();
            usage.estimated = true;
        }
        usage.size = Some(size as f64);
        usage.runtime_size = true;
        if changed { self.context_ui.animate(from); }
    }
}

impl Shell {
    pub(super) fn session_context_cap(&self, session: &SessionRow) -> u64 {
        if session.context_cap != 0 { return session.context_cap; }
        // A fixed-window model keeps its own capacity. Before ACP connects,
        // use the same cached capabilities as the configuration request.
        let paired = self.runs.get(&session.id).filter(|run| !run.opening_agent).and_then(|run| run.agent.as_ref())
            .map(|agent| agent.supports_window_switch(&session.model))
            .unwrap_or_else(|| self.models.iter().any(|m| m.id == session.model && m.supports_context_switch()));
        if paired { CONTEXT_CAP_256K } else { 0 }
    }

    pub(super) fn picker_context_cap(&self, session: &SessionRow) -> u64 {
        if let Some(run) = self.runs.get(&session.id) {
            if let Some(size) = run.context_ui.pending { return size; }
            let usage = &run.context_usage;
            if usage.runtime_size && usage.model == session.model && usage.size == Some(CONTEXT_CAP_256K as f64) {
                return CONTEXT_CAP_256K;
            }
        }
        self.session_context_cap(session)
    }

    pub(super) fn write_context_cap(&mut self, cap: u64, cx: &mut Context<Self>) {
        let Some(session) = self.active().cloned() else { return };
        let target = normalize_context_cap(cap);
        let from = fraction(&self.current_context());
        let id = session.id;
        let run = self.runs.entry(id.clone()).or_insert_with(SessionRun::new);
        if target != 0 && run.agent.as_ref().is_some_and(|agent| agent.supports_window_switch(&session.model)) {
            // Keep the previous window authoritative until the CLI confirms this request.
            run.context_ui.pending = Some(target);
            run.context_ui.notice = None;
            self.apply_selected_configuration(cx);
        } else if run.agent.is_some() && target == CONTEXT_WINDOW_500K
            && run.context_usage.runtime_size && run.context_usage.size.is_some_and(|size| size < target as f64) {
            run.context_ui.show(Notice::Key("context.unconfirmed"), true);
        } else {
            // An unopened session has no ACP channel yet. Save the choice for its next load.
            let supported = self.models.iter().any(|m| m.id == session.model && m.supports_context_switch());
            let offline = run.agent.is_none() && target != 0 && (supported || session.context_cap == CONTEXT_WINDOW_500K);
            match desktop::save_session_context_cap(&session.dir, target, offline.then_some(target)) {
                Ok(()) => {
                    if let Some(row) = self.sessions.iter_mut().find(|row| row.id == id) { row.context_cap = target; }
                    if offline { run.context_usage.runtime_size = false; }
                    run.context_ui.animate(from);
                    let key = if offline { "context.onConnect" } else if target == CONTEXT_CAP_256K { "chat.context256kOn" } else { "chat.contextDefaultOn" };
                    run.context_ui.show(Notice::Key(key), false);
                    self.maybe_auto_compact(&id, cx);
                }
                Err(error) => run.context_ui.show(Notice::Fields("run.applyFailed", vec![("error", error)]), true),
            }
        }
        cx.notify();
    }

    pub(super) fn confirm_context_window(&mut self, id: &str, model: &str, size: u64, cx: &mut Context<Self>) {
        let Some(run) = self.runs.get_mut(id) else { return };
        if run.context_ui.pending.is_some() { return; }
        if run.agent.as_ref().is_some_and(|agent| agent.selected_window(model) != Some(size)) { return; }
        if self.sessions.iter().any(|row| row.id == id && row.model == model) {
            // The initial model list can report a provisional 500K size.
            // Only a successful user switch changes the session preference.
            run.set_window(model, size);
            self.sync_auto_compact_latch(id);
            cx.notify();
        }
    }

    pub(super) fn finish_context_switch(&mut self, id: &str, result: &Result<bool, String>, cx: &mut Context<Self>) -> bool {
        let Some(run) = self.runs.get_mut(id) else { return false };
        let Some(target) = run.context_ui.pending.take() else { return false };
        let Some(row) = self.sessions.iter_mut().find(|row| row.id == id) else { return true };
        let confirmed = run.agent.as_ref().and_then(|agent| agent.selected_window(&row.model));
        if confirmed == Some(target) {
            row.context_cap = normalize_context_cap(target);
            run.set_window(&row.model, target);
            // session/set_model already saves context_window in the CLI's summary.
            // Avoid overwriting a newer CLI summary with a second desktop write.
            if !run.context_ui.compacting() && run.context_ui.notice.is_none() {
                run.context_ui.show(Notice::Fields("context.applied", vec![("size", format!("{}K", target / 1000))]), false);
            }
        } else if let Some(size) = confirmed { run.set_window(&row.model, size); }
        if result.is_err() || confirmed != Some(target) {
            let reason = result.as_ref().err().cloned().unwrap_or_else(|| self.t("context.unconfirmed"));
            if let Some(run) = self.runs.get_mut(id) {
                if !run.queue.is_empty() { run.queue_paused = true; }
                run.context_ui.show(Notice::Fields("run.applyFailed", vec![("error", reason)]), true);
            }
        }
        if self.active_id.as_deref() == Some(id) && self.status == Notice::Key("run.applyModel") {
            self.status = Notice::default();
        }
        self.sync_auto_compact_latch(id);
        self.flush_session_queue(id, cx);
        self.maybe_auto_compact(id, cx);
        cx.notify();
        true
    }

    pub(super) fn apply_compaction(&mut self, id: &str, event: Compaction, cx: &mut Context<Self>) {
        let Some(run) = self.runs.get_mut(id) else { return };
        let active = matches!(event, Compaction::Started { .. });
        if run.sending() {
            run.observe_progress(&LiveEvent::Compacting(event.clone()));
            if active || run.status == Notice::Key("run.compacting") {
                run.status = Notice::Key(if active { "run.compacting" } else { "run.working" });
                if self.active_id.as_deref() == Some(id) { self.status = run.status.clone(); }
            }
        }
        let resume = !run.sending() && matches!(event, Compaction::Completed { .. });
        if !run.sending() && !run.queue.is_empty() && matches!(event, Compaction::Failed(_) | Compaction::Cancelled) {
            run.queue_paused = true;
        }
        match event {
            Compaction::Started { used, window } => run.begin_compaction(used, window),
            Compaction::Completed { before, after } => {
                let before = before.or(run.context_ui.compact.take().and_then(|(_, n)| n));
                let message = if let Some(after) = after {
                    let from = fraction(&run.context_usage);
                    run.context_usage.used = after as f64;
                    run.context_usage.estimated = false;
                    run.context_ui.animate(from);
                    let after = usage::format_tokens(after as f64);
                    let change = before.map_or_else(|| after.clone(), |n| format!("{} → {after}", usage::format_tokens(n as f64)));
                    Notice::Fields("context.compactedUsage", vec![("change", change)])
                } else {
                    Notice::Key("context.compacted")
                };
                run.context_ui.show(message, false);
                self.sync_auto_compact_latch(id);
            }
            Compaction::Failed(reason) => {
                run.context_ui.compact = None;
                let message = if reason.trim().is_empty() { Notice::Key("context.failed") }
                    else { Notice::Fields("context.failureReason", vec![("error", reason)]) };
                run.context_ui.show(message, true);
            }
            Compaction::Cancelled => {
                run.context_ui.compact = None;
                run.context_ui.show(Notice::Key("context.cancelled"), false);
            }
        }
        if resume { self.flush_session_queue(id, cx); }
        cx.notify();
    }

    pub(super) fn context_feedback(&self, width: f32) -> Option<AnyElement> {
        let run = self.runs.get(self.active_id.as_ref()?)?;
        let ui = &run.context_ui;
        let p = self.paint();
        let (text, color) = if let Some((since, before)) = ui.compact {
            let used = before.map(|n| format!(" · {}", usage::format_tokens(n as f64))).unwrap_or_default();
            let time = time_format::format_elapsed_clock(since.elapsed().as_secs_f64() * 1000.);
            (format!("{}{used} · {time}", self.t("run.compacting")), p.link)
        } else if let Some(size) = ui.pending {
            (self.t("context.switching").replace("{size}", &format!("{}K", size / 1000)), p.muted)
        } else {
            let (until, message, error) = ui.notice.as_ref()?;
            if Instant::now() >= *until { return None; }
            (message.render(&self.settings.locale), if *error { p.err } else { p.muted })
        };
        Some(Self::chat_row(width).id("context-feedback").debug_selector(|| "context-feedback".into())
            .flex_row().items_center().justify_end().gap(px(6.)).min_h(px(23.)).mb(px(4.))
            .text_size(px(12.)).text_color(rgb(color))
            .when(ui.busy(), |s| s.child(self.run_spinner(12., 1.5, 0.28)))
            .child(div().min_w_0().truncate().child(text.clone()))
            .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(text.clone())).into())
            .into_any_element())
    }

    pub(super) fn context_ring(&self, session: &SessionRow, target: f32, color: u32) -> impl IntoElement {
        let ui = self.runs.get(&session.id).map(|run| &run.context_ui);
        let transition = ui.and_then(|ui| ui.transition);
        let pending = ui.and_then(|ui| ui.pending);
        let origin = self.run_clock_origin;
        let p = self.paint();
        let tint = p.context_colors(self.picker_context_cap(session) == CONTEXT_CAP_256K, self.is_dark()).0;
        canvas(|_, _, _| (), move |bounds, _, window, _| {
            // One short ease-out on a confirmed change. Even an empty window gives a small pulse.
            let (amount, t) = animated_fraction(transition, target);
            let pulse = (t * std::f32::consts::PI).sin().max(0.);
            let radius = px(5.7 + 1.15 * pulse);
            let center = bounds.center();
            let at = |angle: f32| center + point(radius * angle.sin(), -radius * angle.cos());
            let mut arc = |start: f32, length: f32, stroke: f32, ink: u32| {
                if length <= 0. { return; }
                let mut path = gpui::PathBuilder::stroke(px(stroke));
                let radii = point(radius, radius);
                let end = start + length * std::f32::consts::TAU;
                path.move_to(at(start));
                if length > 0.5 { path.arc_to(radii, px(0.), false, true, at(start + std::f32::consts::PI)); }
                path.arc_to(radii, px(0.), false, true, at(end));
                if let Ok(path) = path.build() { window.paint_path(path, rgb(ink)); }
            };
            arc(0., 1., 1.6, mix_color(p.line, tint, (pulse * 35.) as u32));
            arc(0., amount, 1.8, mix_color(color, tint, (pulse * 100.) as u32));
            if pending.is_some() {
                arc(origin.elapsed().as_secs_f32().rem_euclid(0.85) / 0.85 * std::f32::consts::TAU, 0.21, 2., tint);
            }
            if t < 1. || pending.is_some() { window.request_animation_frame(); }
        }).size(px(16.)).flex_shrink_0()
    }
}
