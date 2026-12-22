//! One composer menu for the model and its supported reasoning and context choices.
use super::*;
use crate::desktop::ModelChoice;
use crate::live_usage::CONTEXT_CAP_256K;
use gpui::{Animation, AnimationExt};
use std::time::Duration;

enum Pick {
    Model(String),
    Effort(String),
    Context(u64),
}

impl Pick {
    fn control_id(&self) -> String {
        match self {
            Self::Model(id) => format!("picker-model-{id}"),
            Self::Effort(id) => format!("picker-effort-{id}"),
            Self::Context(cap) => format!("picker-context-{cap}"),
        }
    }
}

pub(super) fn model_label(model: &ModelChoice) -> String {
    if model.name.is_empty() || model.name == model.id { pretty_model(&model.id) } else { model.name.clone() }
}

// Pair only entries actually advertised by this CLI. A standalone Fast variant
// is still usable when its standard sibling is unavailable for the current account.
pub(super) fn standard<'a>(models: &'a [ModelChoice], id: &str) -> Option<&'a ModelChoice> {
    ["-fast", "-build-fast", "_fast", "_build_fast"].into_iter().find_map(|suffix| {
        let base = id.strip_suffix(suffix)?;
        models.iter().find(|m| m.id == base)
    })
}

pub(super) fn fast<'a>(models: &'a [ModelChoice], base: &str) -> Option<&'a ModelChoice> {
    models.iter().find(|m| standard(models, &m.id).is_some_and(|normal| normal.id == base))
}

fn effort_gradient(id: &str) -> (u32, u32) {
    match effort_key(id) {
        "low" => (0x07544d, 0x087a69),
        "medium" => (0x193f93, 0x295ec5),
        "high" => (0x7e3813, 0xac5514),
        "xhigh" => (0x351765, 0x7040b5),
        _ => (0x354053, 0x555f76),
    }
}

fn effort_key(id: &str) -> &str {
    match id { "extra_high" | "extra-high" | "extrahigh" => "xhigh", _ => id }
}

fn compatible_effort(model: &ModelChoice, current: &str) -> String {
    let supported = |value: &str| model.efforts.iter().find(|(id, _)| effort_key(id) == effort_key(value));
    supported(current).or_else(|| supported(&model.default_effort)).or_else(|| model.efforts.first())
        .map(|(id, _)| id.clone()).unwrap_or_default()
}

impl Shell {
    fn model_choices(&self) -> Vec<ModelChoice> {
        let fallback = |id: &str| ModelChoice {
            id: id.to_owned(), name: pretty_model(id), context_size: None,
            efforts: ["low", "medium", "high", "xhigh"].into_iter()
                .filter(|&effort| id != "grok-4.5" || effort != "xhigh")
                .map(|id| (id.into(), pretty_effort(id))).collect(),
            default_effort: "high".into(),
        };
        let live = self.active_id.as_ref().and_then(|id| self.runs.get(id)).map(|run| &run.live_models);
        if let Some(models) = live.filter(|models| !models.is_empty()) {
            return models.iter().map(|(id, name)| {
                let mut choice = self.models.iter().find(|choice| &choice.id == id).cloned()
                    .unwrap_or_else(|| fallback(id));
                if !name.is_empty() && name != id { choice.name = name.clone(); }
                choice
            }).collect();
        }
        if !self.models.is_empty() { return self.models.clone(); }
        self.active().filter(|session| !session.model.is_empty()).map(|session| fallback(&session.model))
            .into_iter().collect()
    }

    pub(super) fn picker_effort(&self, id: &str, fallback: &str) -> String {
        match effort_key(id) {
            "low" => self.t("picker.low"),
            "medium" => self.t("picker.medium"),
            "high" => self.t("picker.high"),
            "xhigh" => self.t("picker.xhigh"),
            _ if !fallback.is_empty() => fallback.to_string(),
            _ => pretty_effort(id),
        }
    }

    pub(super) fn model_enabled(&self) -> bool {
        self.active().is_some() && !self.environment.installing && !self.active_sending()
            && !self.active_id.as_ref().and_then(|id| self.runs.get(id)).is_some_and(|run| run.opening_agent)
    }

    pub(super) fn write_model(&mut self, model: &str, effort: &str, cx: &mut Context<Self>) {
        let Some(session) = self.active() else {
            self.status = Notice::Key("run.modelFirst");
            cx.notify();
            return;
        };
        let id = session.id.clone();
        let change_model = !model.is_empty() && session.model != model;
        // The picker and /model must both drop an unsupported effort on a model change.
        let effort = if !effort.is_empty() {
            effort_key(effort).to_string()
        } else if change_model {
            self.model_choices().iter().find(|m| m.id == model)
                .map(|m| compatible_effort(m, &session.effort)).unwrap_or_default()
        } else {
            session.effort.clone()
        };
        let name = pretty_model(if change_model { model } else { &session.model });
        match desktop::save_session_model(&session.dir, &self.cli_config_path, if change_model { model } else { "" }, &effort) {
            Ok(()) => {
                if change_model {
                    self.cli_config.default_model = model.into();
                    self.settings_form.model = model.into();
                }
                if let Some(session) = self.sessions.iter_mut().find(|session| session.id == id) {
                    if change_model { session.model = model.to_owned(); }
                    session.effort.clone_from(&effort);
                }
                self.status = if effort.is_empty() {
                    Notice::Fields("picker.modelOnly", vec![("model", name)])
                } else {
                    Notice::Fields("run.selected", vec![("model", name), ("effort", self.picker_effort(&effort, ""))])
                };
                self.apply_selected_configuration(cx);
            }
            Err(err) => self.status = Notice::Fields("run.modelError", vec![("error", err)]),
        }
        cx.notify();
    }

    pub(super) fn effort_color(&self, id: &str) -> u32 {
        let p = self.paint();
        let dark = self.is_dark();
        let color = match (effort_key(id), dark) {
            ("low", false) => 0x087364, ("low", true) => 0x5ee4bd,
            ("medium", false) => 0x205cc1, ("medium", true) => 0x87baff,
            ("high", false) => 0x98420b, ("high", true) => 0xffb268,
            ("xhigh", false) => 0x6a36b2, ("xhigh", true) => 0xc69bff,
            _ => p.muted,
        };
        readable_text_color(color, [p.bg, p.card, p.hover, p.side], dark)
    }

    pub(super) fn effort_id<'a>(&'a self, session: &'a SessionRow) -> &'a str {
        if !session.effort.is_empty() { return &session.effort; }
        self.models.iter().find(|m| m.id == session.model).map_or("", |m| &m.default_effort)
    }

    fn picker_icon(&self, key: &'static str, color: u32) -> impl IntoElement {
        let icon = self.message_icons.borrow_mut().entry((key, color)).or_insert_with(|| {
            let path = match key {
                "picker-check" => "M3 8.3 6.4 11.6 13.2 4.6",
                "picker-up" => "M3.5 10 8 5.5 12.5 10",
                "picker-bolt" | "picker-fast" => "M9.8 1.2 2.7 9H7l-1 5.8L13.4 6H9z",
                _ => "M3.5 6 8 10.5 12.5 6",
            };
            let fill = if key == "picker-fast" { format!("#{color:06x}") } else { "none".into() };
            let svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="{path}" fill="{fill}" stroke="#{color:06x}" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/></svg>"##);
            std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, svg.into_bytes()))
        }).clone();
        img(icon).flex_shrink_0().size(px(match key { "picker-check" | "picker-fast" | "picker-bolt" => 16., _ => 12. }))
    }

    // Animate the switch once in the toolbar. The short moving streaks only loop in the open popover.
    pub(super) fn speed_icon(&self, active: bool, in_menu: bool) -> gpui::Div {
        let p = self.paint();
        let color = if active { readable_text_color(if self.is_dark() { 0xffc453 } else { 0xb65405 },
            [p.card, p.hover], self.is_dark()) } else { p.muted };
        let icon = div().relative().flex_shrink_0().w(px(if in_menu { 24. } else { 18. })).h(px(20.))
            .flex().items_center().justify_center().overflow_hidden();
        if !active { return icon.child(self.picker_icon("picker-bolt", color)); }
        let duration = Duration::from_millis(if in_menu { 1400 } else { 620 });
        let animation = if in_menu { Animation::new(duration).repeat() } else { Animation::new(duration) };
        icon.child(div().absolute().top(px(5.)).w(px(10.)).flex().flex_col().gap(px(2.))
                .children([7., 10., 5.].map(|w| div().h(px(1.5)).w(px(w)).rounded_full().bg(rgb(color))))
                .with_animation("fast-streak", animation, |streaks, t| {
                    let phase = (t * 2.2).min(1.);
                    streaks.left(px(-10. + phase * 29.)).opacity(0.78 * (1. - phase))
                }))
            .child(div().relative().flex().child(self.picker_icon("picker-fast", color))
                .with_animation("fast-bolt", Animation::new(Duration::from_millis(520)), |bolt, t| {
                    let travel = (1. - t).powi(2);
                    bolt.left(px(-8. * travel + 4. * travel * (t * 12.).sin()))
                        .opacity(1. - 0.45 * travel)
                }))
    }

    pub(super) fn model_picker(&self, width: f32, window: &gpui::Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.active()?;
        let p = self.paint();
        let enabled = self.model_enabled();
        let open = enabled && matches!(self.pop, Some(ComposerPop::Model | ComposerPop::Models));
        let models = self.model_choices();
        let normal = standard(&models, &session.model);
        let selected = models.iter().find(|m| m.id == session.model);
        let model = if session.model.is_empty() { self.t("chat.model") }
            else { normal.or(selected).map(model_label).unwrap_or_else(|| pretty_model(&session.model)) };
        let effort_id = if session.effort.is_empty() { selected.map_or("", |m| m.default_effort.as_str()) } else { &session.effort };
        let effort = self.picker_effort(effort_id, "");
        let color = self.effort_color(effort_id);
        let capped = session.context_cap == CONTEXT_CAP_256K;
        let context = self.t(if capped { "chat.context256k" } else { "chat.contextDefault" });
        let speed = if normal.is_some() { self.t("picker.fast") } else { String::new() };
        let tip = [&model, &speed, &effort, &context].into_iter().filter(|s| !s.is_empty())
            .map(String::as_str).collect::<Vec<_>>().join(" · ");
        let button = div().id("composer-model").debug_selector(|| "composer-model".into())
            .h(px(26.)).min_w_0().max_w(px((width - 103.).clamp(56., 269.)))
            .flex().items_center().gap(px(5.)).px(px(7.)).rounded_full().text_size(px(12.5))
            .when(!enabled, |button| button.opacity(0.6))
            .when(open, |button| button.bg(rgb(p.hover)))
            .when(!open, |button| button.tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into()))
            .when(enabled, |button| button.tab_index(0).cursor_pointer().hover(|s| s.bg(rgb(p.hover)))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.pop = if open { None } else { Some(ComposerPop::Model) };
                    shell.composer_focus_pending = open;
                    cx.notify();
                })))
            .when(normal.is_some(), |button| button.child(self.speed_icon(true, false)
                .debug_selector(|| "composer-fast".into())))
            .child(div().debug_selector(|| "composer-model-name".into()).min_w_0().truncate()
                .font_weight(FontWeight::MEDIUM).text_color(rgb(p.text)).child(model.clone()))
            .when(!effort.is_empty() && width >= 290., |button| button.child(
                div().flex_shrink_0().whitespace_nowrap().font_weight(FontWeight::MEDIUM).text_color(rgb(color)).child(effort.clone())))
            .when(capped && width >= 235., |button| button.child(
                div().debug_selector(|| "composer-context-cap".into()).flex_shrink_0().whitespace_nowrap()
                    .px(px(5.)).rounded(px(5.)).text_size(px(11.)).line_height(px(18.))
                    .bg(rgb(p.active)).text_color(rgb(p.ink)).child(context.clone())))
            .child(self.picker_icon(if open { "picker-up" } else { "picker-down" }, p.muted));
        Some(div().relative().min_w_0().flex()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(button)
            .when(open, |anchor| anchor.child(div().absolute().right_0().top_0().size(px(0.))
                .child(gpui::deferred(anchored().anchor(gpui::Corner::BottomRight)
                    .offset(point(px(0.), px(-6.))).snap_to_window_with_margin(px(8.))
                    .child(self.model_menu(session, &models, window, cx))).with_priority(1))))
            .into_any_element())
    }

    fn apply_pick(&mut self, pick: &Pick, selected: bool, cx: &mut Context<Self>) {
        if !self.model_enabled() { return; }
        if matches!(pick, Pick::Model(_)) { self.pop = Some(ComposerPop::Model); }
        if !selected {
            match pick {
                Pick::Model(id) => self.write_model(id, "", cx),
                Pick::Effort(effort) => self.write_model("", effort, cx),
                Pick::Context(cap) => self.write_context_cap(*cap, cx),
            }
        }
        cx.notify();
    }

    fn effort_bar(&self, model: &ModelChoice, current: &str, cx: &mut Context<Self>) -> gpui::Div {
        let (start, end) = effort_gradient(current);
        let mut efforts = model.efforts.iter().collect::<Vec<_>>();
        efforts.sort_by_key(|(id, _)| effort_rank(effort_key(id)));
        let options = efforts.into_iter().map(|(id, name)| {
            let label = self.picker_effort(id, name);
            let tip = format!("{} · {label}", self.t("picker.effort"));
            let pick = Pick::Effort(id.clone());
            let id = pick.control_id();
            let selected = matches!(&pick, Pick::Effort(v) if effort_key(v) == effort_key(current));
            div().id(SharedString::from(id.clone())).debug_selector(|| id).tab_index(0)
                .flex().flex_1().min_w_0().items_center().justify_center().h(px(25.)).rounded_full()
                .text_size(px(11.5)).line_height(px(15.)).text_color(rgb(0xffffff))
                .border_1().border_color(rgba(0)).cursor_pointer()
                .when(selected, |s| s.bg(rgb(0xffffff)).text_color(rgb(start)).font_weight(FontWeight::SEMIBOLD)
                    .shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.16), offset: point(px(0.), px(1.)),
                        blur_radius: px(4.), spread_radius: px(0.) }]))
                .when(!selected, |s| s.hover(|s| s.bg(rgba(0xffffff1c))))
                .focus(|s| s.border_color(rgb(if selected { end } else { 0xffffff })))
                .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
                .child(div().min_w_0().truncate().child(label))
                .on_click(cx.listener(move |shell, _, _, cx| shell.apply_pick(&pick, selected, cx)))
        });
        div().debug_selector(|| "picker-efforts".into()).relative().h(px(29.)).flex().items_center()
            .rounded_full().p(px(2.)).flex_shrink_0().overflow_hidden()
            .bg(gpui::linear_gradient(90., gpui::linear_color_stop(rgb(start), 0.), gpui::linear_color_stop(rgb(end), 1.)))
            .children([(0.073, 6.), (0.192, 21.), (0.281, 9.), (0.44, 4.), (0.50, 19.), (0.68, 6.), (0.79, 22.), (0.92, 4.)]
                .map(|(x, y)| div().absolute().left(relative(x)).top(px(y)).size(px(1.5)).rounded_full().bg(rgba(0xffffff59))))
            .children(options)
    }

    fn model_menu(&self, session: &SessionRow, models: &[ModelChoice], window: &gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.paint();
        let viewport = window.root_viewport_size();
        let width = (f32::from(viewport.width) - 16.).clamp(150., 252.);
        let expanded = self.pop == Some(ComposerPop::Models);
        let current = models.iter().find(|m| m.id == session.model);
        let normal = standard(models, &session.model);
        let base = normal.or(current);
        let target = normal.or_else(|| fast(models, &session.model));
        let label = base.map(model_label).unwrap_or_else(|| if session.model.is_empty() {
            self.t("chat.model")
        } else { pretty_model(&session.model) });
        let effort = if session.effort.is_empty() { current.map_or("", |m| m.default_effort.as_str()) } else { &session.effort };
        let effort_label = self.picker_effort(effort, "");
        let fast_on = normal.is_some();
        let speed_tip = self.t(if target.is_none() { "picker.fastUnavailable" }
            else if fast_on { "picker.fastOff" } else { "picker.fastOn" });
        let bolt = div().id("picker-fast").debug_selector(|| "picker-fast".into()).flex()
            .items_center().justify_center().size(px(32.)).rounded_full()
            .when(fast_on, |s| s.bg(rgb(mix_color(p.card, 0xf5a623, if self.is_dark() { 19 } else { 14 }))))
            .when(target.is_none(), |s| s.opacity(0.36))
            .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(speed_tip.clone())).into())
            .when_some(target, |s, target| {
                let pick = Pick::Model(target.id.clone());
                s.tab_index(0).cursor_pointer().hover(|s| s.bg(rgb(mix_color(p.card, 0xf5a623, 24))))
                    .on_click(cx.listener(move |shell, _, _, cx| shell.apply_pick(&pick, false, cx)))
            })
            .child(self.speed_icon(fast_on, true));
        let tip = self.t("chat.model");
        let center = div().id("picker-models").debug_selector(|| "picker-models".into()).tab_index(0)
            .flex().flex_col().flex_1().min_w_0().h(px(39.)).rounded(px(9.)).items_center().justify_center()
            .cursor_pointer().hover(|s| s.bg(rgb(p.hover))).when(expanded, |s| s.bg(rgb(p.hover)))
            .when(!effort_label.is_empty(), |s| s.child(div().text_color(rgb(self.effort_color(effort)))
                .text_size(px(13.)).line_height(px(17.)).font_weight(FontWeight::SEMIBOLD).child(effort_label)))
            .child(div().flex().items_center().justify_center().max_w_full().gap(px(3.)).text_size(px(11.5)).line_height(px(15.))
                .text_color(rgb(p.muted)).child(div().min_w_0().truncate().child(label))
                .child(self.picker_icon(if expanded { "picker-up" } else { "picker-down" }, p.muted)))
            .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell.pop = Some(if expanded { ComposerPop::Model } else { ComposerPop::Models });
                cx.notify();
            }));
        let capped = session.context_cap == CONTEXT_CAP_256K;
        let cap = Pick::Context(if capped { 0 } else { CONTEXT_CAP_256K });
        let cap_id = cap.control_id();
        let cap_tip = self.t(if capped { "picker.toDefault" } else { "picker.to256k" });
        let context = div().id(SharedString::from(cap_id.clone())).debug_selector(|| cap_id).tab_index(0)
            .flex().flex_col().h(px(38.)).items_center().justify_center().w(px(53.)).rounded(px(8.))
            .hover(|s| s.bg(rgb(p.hover))).cursor_pointer().text_color(rgb(p.muted)).line_height(px(15.))
            .child(div().text_size(px(10.5)).child(self.t("chat.context")))
            .child(div().text_size(px(11.5)).font_weight(FontWeight::MEDIUM).text_color(rgb(if capped { p.ink } else { p.text }))
                .child(self.t(if capped { "chat.context256k" } else { "chat.contextDefault" })))
            .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(cap_tip.clone())).into())
            .on_click(cx.listener(move |shell, _, _, cx| shell.apply_pick(&cap, false, cx)));
        let choices = div().flex().items_center().gap(px(3.)).flex_shrink_0()
            .child(div().w(px(53.)).flex_shrink_0().flex().items_center().justify_center().child(bolt))
            .child(center).child(context);
        let mut menu = self.pop_card(px(width)).id("model-menu").debug_selector(|| "model-menu".into())
            .occlude().rounded(px(15.)).px(px(10.)).pt(px(6.)).pb(px(10.)).gap(px(7.)).text_color(rgb(p.text))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if expanded {
            let mut list = div().id("picker-model-list").max_h(px((f32::from(viewport.height) - 196.).clamp(34., 174.)))
                .overflow_y_scroll().map(restrict_scroll_to_axis).flex().flex_col().pb(px(3.))
                .border_b_1().border_color(rgb(p.line));
            if models.is_empty() {
                list = list.child(div().p(px(6.)).text_size(px(12.)).text_color(rgb(p.muted)).child(self.t("picker.noModels")));
            }
            for model in models.iter().filter(|m| standard(models, &m.id).is_none()) {
                let selected = base.is_some_and(|m| m.id == model.id);
                let tip = model.id.clone();
                let id = Pick::Model(model.id.clone()).control_id();
                let pick = Pick::Model(if fast_on { fast(models, &model.id).unwrap_or(model) } else { model }.id.clone());
                list = list.child(div().id(SharedString::from(id.clone())).debug_selector(|| id)
                    .tab_index(0).cursor_pointer().flex().flex_shrink_0().items_center().rounded(px(7.))
                    .gap(px(6.)).h(px(28.)).px(px(8.)).text_size(px(12.5))
                    .border_1().border_color(rgba(0)).focus(|s| s.border_color(rgb(p.ink)))
                    .when(selected, |row| row.bg(rgb(mix_color(p.card, p.active, 50))).font_weight(FontWeight::MEDIUM))
                    .hover(|row| row.bg(rgb(p.hover)))
                    .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
                    .child(div().flex_1().min_w_0().truncate().child(model_label(model)))
                    .when(selected, |row| row.child(self.picker_icon("picker-check", p.ink)))
                    .on_click(cx.listener(move |shell, _, _, cx| shell.apply_pick(&pick, selected, cx))));
            }
            menu = menu.child(list);
        }
        menu.child(choices).when_some(current.filter(|m| !m.efforts.is_empty()), |menu, model| {
            menu.child(self.effort_bar(model, effort, cx))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn composer_picker_keeps_choices_in_view_and_changes_defaults_only_for_models(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("grok-picker-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&dir).unwrap();
        let summary = dir.join("summary.json");
        let config = dir.join("config.toml");
        let original = "[models]\ndefault = 'grok-4.6'\n";
        std::fs::write(&config, original).unwrap();
        std::fs::write(&summary, r#"{"current_model_id":"grok-4.7-build-fast","reasoning_effort":"xhigh","keep":true}"#).unwrap();
        let model = ModelChoice { id: "grok-4.7-build-fast".into(), name: "Grok 4.7 Fast".into(),
            efforts: ["xhigh", "high", "medium", "low"].into_iter().map(|id| (id.into(), pretty_effort(id))).collect(),
            default_effort: "high".into(), context_size: Some(256000.) };
        let other = ModelChoice { id: "grok-4.5".into(), name: "Grok 4.5".into(), context_size: None,
            efforts: model.efforts[1..].to_vec(), default_effort: "high".into() };
        assert_eq!(compatible_effort(&model, "extra-high"), "xhigh");
        assert_eq!(compatible_effort(&other, "xhigh"), "high");
        assert_eq!(compatible_effort(&other, "medium"), "medium");
        let base = ModelChoice { id: "test-v2".into(), ..model.clone() };
        let speedy = ModelChoice { id: "test-v2-fast".into(), ..model.clone() };
        assert!(fast(std::slice::from_ref(&base), &base.id).is_none());
        assert!(standard(std::slice::from_ref(&speedy), &speedy.id).is_none());
        assert_eq!(fast(&[base, speedy], "test-v2").unwrap().id, "test-v2-fast");
        cx.update(bind_keys);
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let choices = vec![ModelChoice { id: "grok-4.7".into(), name: "Grok 4.7".into(), ..model.clone() },
                model.clone(), ModelChoice { id: "grok-4.6".into(), name: "Grok 4.6".into(), ..model }, other];
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), choices, cx);
            shell.active_id = Some("picker".into());
            shell.cli_config_path = config.clone();
            shell.cli_config.default_model = "grok-4.6".into();
            shell.status = Notice::Fields("run.applyFailed", vec![("error", "test".into())]);
            shell.sessions.push(SessionRow {
                id: "picker".into(), cwd: String::new(), title: "Test".into(), dir: dir.clone(),
                model: "grok-4.7-build-fast".into(), effort: "xhigh".into(), context_cap: CONTEXT_CAP_256K,
                summary: String::new(), created_at: String::new(), updated_at: String::new(), messages: 1,
            });
            shell.append_stream(Role::User, "Question".into());
            shell.append_stream(Role::Assistant, "Answer".into());
            shell
        });
        let click = |cx: &mut gpui::VisualTestContext, id: &'static str| {
            let target = cx.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}")).center();
            let zoom = cx.update(|window, _| window.content_zoom());
            cx.simulate_click(point(target.x * zoom, target.y * zoom), Default::default());
            cx.update(|window, app| window.draw(app).clear());
        };
        for theme in WorkspaceTheme::ALL {
            let narrow = theme == WorkspaceTheme::Cyberpunk;
            cx.simulate_resize(if narrow { gpui::size(px(960.), px(640.)) } else { gpui::size(px(1280.), px(820.)) });
            let viewport = cx.update(|window, app| {
                window.set_content_zoom(if narrow { 1.2 } else { 1. });
                shell.update(app, |shell, cx| {
                    shell.settings.workspace_theme = theme;
                    shell.settings.locale = if narrow { "en" } else { "zh" }.into();
                    shell.side_w = if narrow { 480. } else { 320. };
                    cx.notify();
                });
                window.draw(app).clear();
                window.root_viewport_size()
            });
            let trigger = cx.debug_bounds("composer-model").unwrap();
            assert_eq!(cx.debug_bounds("chat-feedback").is_some(), theme == WorkspaceTheme::Storyboard);
            let cap = cx.debug_bounds("composer-context-cap").unwrap();
            let send = cx.debug_bounds("composer-send").unwrap();
            assert!(cap.size.width >= px(30.) && cap.right() < trigger.right(), "{theme:?}: {trigger:?} {cap:?}");
            assert!(trigger.right() < send.left() && send.right() <= cx.debug_bounds("composer-card").unwrap().right());
            click(cx, "composer-model");
            let menu = cx.debug_bounds("model-menu").unwrap_or_else(|| panic!("{theme:?}: menu did not open at {trigger:?}"));
            assert!(menu.left() >= px(0.) && menu.right() <= viewport.width && menu.top() >= px(0.)
                && menu.bottom() <= trigger.top(), "{theme:?}: {menu:?} with trigger {trigger:?}");
            assert!(menu.size.width <= px(254.) && menu.size.height <= px(96.), "{menu:?}");
            assert!(cx.debug_bounds("picker-model-grok-4.5").is_none());
            for id in ["picker-fast", "picker-models", "picker-effort-xhigh", "picker-context-0"] {
                let item = cx.debug_bounds(id).unwrap();
                assert!(item.size.height >= px(24.5) && item.left() >= menu.left() && item.right() <= menu.right()
                    && item.bottom() <= menu.bottom(), "{theme:?} {id}: {item:?} in {menu:?}");
            }
            cx.update(|_, app| {
                let shell = shell.read(app);
                let colors = ["low", "medium", "high", "xhigh"].map(|v| shell.effort_color(v));
                assert_eq!(colors.into_iter().collect::<HashSet<_>>().len(), 4);
                for color in colors {
                    assert!(contrast_ratio(luminance(color), luminance(shell.paint().card)) >= 4.5);
                }
            });
            click(cx, "picker-models");
            assert!(cx.debug_bounds("picker-model-grok-4.7-build-fast").is_none());
            assert!(cx.debug_bounds("picker-model-grok-4.5").is_some());
            click(cx, "picker-model-grok-4.7");
            assert!(cx.debug_bounds("model-menu").is_some() && cx.debug_bounds("composer-fast").is_some());
            click(cx, "composer-model");
            assert!(cx.debug_bounds("model-menu").is_none());
        }
        click(cx, "composer-model");
        click(cx, "picker-context-0");
        assert!(cx.debug_bounds("composer-context-cap").is_none());
        cx.update(|_, app| assert_eq!(shell.read(app).current_context().size, Some(256000.)));
        click(cx, "picker-effort-medium");
        click(cx, "picker-context-256000");
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&summary).unwrap()).unwrap();
        assert_eq!(saved["reasoning_effort"], "medium");
        assert_eq!(saved["context_cap"], 256000);
        assert_eq!(saved["keep"], true);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), original);
        cx.update(|_, app| shell.update(app, |shell, _| {
            assert_eq!(shell.cli_config.default_model, "grok-4.6");
            let turn = QueuedTurn { id: 1, text: "Continue".into(), images: vec![], files: vec![] };
            let run = shell.runs.entry("picker".into()).or_insert_with(SessionRun::new);
            run.context_usage.used = crate::live_usage::CONTEXT_CAP_256K_COMPACT_AT;
            run.context_usage.estimated = true;
            assert!(!shell.defer_for_auto_compact("picker", &turn));
            shell.runs.get_mut("picker").unwrap().context_usage.estimated = false;
            assert!(shell.defer_for_auto_compact("picker", &turn));
        }));
        click(cx, "picker-fast");
        assert!(cx.debug_bounds("composer-fast").is_none());
        cx.update(|_, app| assert_eq!(shell.read(app).active().unwrap().model, "grok-4.7"));
        click(cx, "picker-fast");
        assert!(cx.debug_bounds("composer-fast").is_some());
        click(cx, "picker-effort-xhigh");
        click(cx, "picker-models");
        click(cx, "picker-model-grok-4.5");
        click(cx, "picker-fast");
        assert!(cx.debug_bounds("model-menu").is_some());
        assert!(cx.debug_bounds("composer-fast").is_none());
        assert!(cx.debug_bounds("picker-effort-xhigh").is_none());
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&summary).unwrap()).unwrap();
        assert_eq!(saved["current_model_id"], "grok-4.5");
        assert_eq!(saved["reasoning_effort"], "high");
        assert_eq!(saved["context_cap"], 256000);
        assert_eq!(crate::cli_config::read(&config).unwrap()["models"]["default"].as_str(), Some("grok-4.5"));
        std::fs::remove_file(config).unwrap();
        std::fs::remove_file(summary).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
