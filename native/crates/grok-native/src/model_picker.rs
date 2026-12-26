//! One composer menu for the model and its supported reasoning and context choices.
use super::*;
use crate::desktop::ModelChoice;
use crate::live_usage::{CONTEXT_CAP_256K, CONTEXT_WINDOW_500K};
use gpui::{Animation, AnimationExt};
use std::time::{Duration, Instant};

#[derive(Clone)]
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

fn effort_key(id: &str) -> &str {
    match id { "extra_high" | "extra-high" | "extrahigh" => "xhigh", _ => id }
}

// Keep the four effort cues identifiable, but let the current workspace supply
// the dominant tone. This also covers preset, wallpaper and custom accent changes.
impl Paint {
    fn effort_tint(self, id: &str, dark: bool) -> u32 {
        let hue = match effort_key(id) {
            "low" => self.ok,
            "medium" => mix_color(self.link, if dark { 0x78b6ef } else { 0x215c9b }, 72),
            "high" => self.warn,
            "xhigh" => mix_color(self.link, if dark { 0xbe9fe2 } else { 0x73478f }, 70),
            _ => return self.muted,
        };
        mix_color(hue, self.ink, 28)
    }

    fn fast_colors(self, dark: bool) -> (u32, u32, u32) {
        let base = mix_color(self.card, self.ink, if dark { 10 } else { 7 });
        let hover = mix_color(base, self.ink, 7);
        let icon = readable_text_color(self.ink, [self.card, self.hover, base, hover], dark);
        (base, hover, icon)
    }

    pub(super) fn context_colors(self, capped: bool, dark: bool) -> (u32, u32) {
        let (text, glow) = if capped {
            (if dark { 0x65e7ff } else { 0x0086ac }, 0x00cdff)
        } else {
            (mix_color(if dark { 0xffbf68 } else { 0xbd6700 }, self.warn, 12), 0xffad36)
        };
        (readable_text_color(text, [self.card], dark), glow)
    }
}

// Reuse the font atlas for a soft, two-pixel halo behind the actual glyphs.
// The normal text stays sharp and the glow requires no animation frames.
fn context_glow(label: SharedString, glow: u32, dark: bool) -> impl IntoElement {
    canvas(|_, _, _| (), move |bounds, _, window, _| {
        let style = window.text_style();
        let size = style.font_size.to_pixels(window.rem_size());
        let line = window.text_system().shape_line(label.clone(), size, &[style.to_run(label.len())], None);
        let origin = point(bounds.center().x - line.width / 2., bounds.center().y + (line.ascent - line.descent) / 2.);
        for run in &line.runs {
            for glyph in &run.glyphs {
                for (dx, dy, weight) in [
                    (-1., 0., 18), (1., 0., 18), (0., -1., 18), (0., 1., 18),
                    (-1., -1., 11), (-1., 1., 11), (1., -1., 11), (1., 1., 11),
                    (-2., 0., 6), (2., 0., 6), (0., -2., 6), (0., 2., 6),
                ] {
                    let alpha = if dark { weight * 2 } else { weight };
                    let at = origin + glyph.position + point(px(dx), px(dy));
                    let _ = window.paint_glyph(at, run.font_id, glyph.id, size, rgba((glow << 8) | alpha).into());
                }
            }
        }
    }).absolute().inset_0()
}

// Positions are in option units, so zoom and the number of available levels
// don't affect hit testing. A drag only previews a change until mouse-up.
#[derive(Default)]
pub(super) struct EffortSlider {
    press: Option<gpui::Pixels>,
    preview: Option<f32>,
    slide: Option<(f32, usize, Instant)>,
}

impl EffortSlider {
    fn position(&self, selected: Option<usize>) -> (Option<f32>, bool) {
        if let Some(pos) = self.preview { return (Some(pos), false); }
        if let Some((from, to, start)) = self.slide.filter(|(_, to, _)| Some(*to) == selected) {
            let t = start.elapsed().as_secs_f32() / 0.16;
            if t < 1. {
                return (Some(to as f32 + (from - to as f32) * (1. - t).powi(3)), true);
            }
        }
        (selected.map(|i| i as f32), false)
    }

    fn settle(&mut self, selected: Option<usize>, target: Option<usize>) {
        let (from, _) = self.position(selected);
        self.press = None;
        self.preview = None;
        self.slide = from.zip(target).filter(|(a, b)| (*a - *b as f32).abs() > 0.001)
            .map(|(from, to)| (from, to, Instant::now()));
    }
}

struct EffortBar {
    track: u32,
    hover: u32,
    inactive: u32,
    selected: u32,
    border: u32,
    label: u32,
}

impl EffortBar {
    fn new(p: Paint, id: &str, dark: bool) -> Self {
        let tint = p.effort_tint(id, dark);
        let track = mix_color(p.card, p.pre, 76);
        let hover = mix_color(track, p.hover, 70);
        let selected = mix_color(p.active, tint, if dark { 10 } else { 6 });
        Self {
            track, hover, selected,
            inactive: readable_text_color(p.muted, [track, hover], dark),
            border: mix_color(selected, tint, if dark { 26 } else { 20 }),
            label: readable_text_color(tint, [selected], dark),
        }
    }
}

fn compatible_effort(model: &ModelChoice, current: &str) -> String {
    let supported = |value: &str| model.efforts.iter().find(|(id, _)| effort_key(id) == effort_key(value));
    supported(current).or_else(|| supported(&model.default_effort)).or_else(|| model.efforts.first())
        .map(|(id, _)| id.clone()).unwrap_or_default()
}

fn window_label(tokens: u64) -> String {
    if tokens >= 1_000_000 && tokens % 1_000_000 == 0 { return format!("{}M", tokens / 1_000_000); }
    if tokens >= 1000 { return format!("{}K", tokens / 1000); }
    tokens.to_string()
}

fn model_limit(id: &str, model: Option<&ModelChoice>) -> Option<u64> {
    model.and_then(|m| m.max_context)
        .or_else(|| model.and_then(|m| m.context_size).or_else(|| crate::model_info::model_context_size(id, None))
            .map(|size| size as u64))
}

impl Shell {
    fn model_choices(&self) -> Vec<ModelChoice> {
        let fallback = |id: &str| ModelChoice {
            id: id.to_owned(), name: pretty_model(id), context_size: None, max_context: None,
            efforts: ["low", "medium", "high", "xhigh"].into_iter()
                .filter(|&effort| id != "grok-4.5" || effort != "xhigh")
                .map(|id| (id.into(), pretty_effort(id))).collect(),
            default_effort: "high".into(),
        };
        let live = self.active_id.as_ref().and_then(|id| self.runs.get(id)).map(|run| &run.live_models);
        if let Some(models) = live.filter(|models| !models.is_empty()) {
            return models.iter().map(|(id, name, max_context)| {
                let mut choice = self.models.iter().find(|choice| &choice.id == id).cloned()
                    .unwrap_or_else(|| fallback(id));
                if !name.is_empty() && name != id { choice.name = name.clone(); }
                choice.max_context = choice.max_context.or(*max_context);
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
            && !self.active_id.as_ref().and_then(|id| self.runs.get(id)).is_some_and(|run| run.opening_agent || run.context_ui.compacting())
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
        readable_text_color(p.effort_tint(id, dark), [p.bg, p.card, p.hover, p.side], dark)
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
        let color = if active { p.fast_colors(self.is_dark()).2 } else { p.muted };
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

    fn context_label(&self, label: String, capped: bool, selected: bool) -> gpui::Div {
        let p = self.paint();
        let dark = self.is_dark();
        let (text, glow) = p.context_colors(capped, dark);
        let label = SharedString::from(label);
        div().relative().flex().items_center().justify_center().flex_shrink_0().whitespace_nowrap()
            .min_w(px(32.)).h(px(18.)).text_size(px(11.5)).line_height(px(18.))
            .text_color(rgb(if selected { text } else { mix_color(text, p.muted, 38) }))
            .when(selected, |s| s.font_weight(FontWeight::SEMIBOLD).child(context_glow(label.clone(), glow, dark)))
            .child(label)
    }

    fn append_context_rate(&self, tip: &mut String, model: &str) {
        let key = match crate::model_info::model_family_of(model).as_str() {
            "grok-4.7" => "picker.buildLongRate",
            "grok-4.7-fast" => "picker.buildLongRateFast",
            _ => return,
        };
        tip.push('\n');
        tip.push_str(&self.t(key));
    }

    fn context_choices(&self, session: &SessionRow, capacity: Option<u64>, cx: &mut Context<Self>) -> gpui::Div {
        let p = self.paint();
        let capped = self.picker_context_cap(session) == CONTEXT_CAP_256K;
        let paired = capacity.is_some_and(|size| size > CONTEXT_CAP_256K);
        let limit = capacity.map(window_label).unwrap_or_else(|| "—".into());
        let runtime = self.runs.get(&session.id).map(|run| &run.context_usage)
            .filter(|usage| usage.runtime_size && usage.model == session.model).and_then(|usage| usage.size);
        let mut controls = div().flex().items_center().flex_shrink_0();
        for short in [true, false] {
            let active = short == capped;
            if !paired && !active { continue; }
            let choose_short = if paired { short } else { !capped };
            let pick = Pick::Context(if choose_short { CONTEXT_CAP_256K }
                else if capacity == Some(CONTEXT_WINDOW_500K) { CONTEXT_WINDOW_500K } else { 0 });
            let id = pick.control_id();
            let label = if short { self.t("chat.context256k") } else { limit.clone() };
            let mut tip = format!("{} · {label}\n{}", self.t("chat.context"),
                self.t(if choose_short { "picker.to256k" } else { "picker.toDefault" }).replace("{limit}", &limit));
            if capacity == Some(500_000) { self.append_context_rate(&mut tip, &session.model); }
            if let Some(size) = runtime {
                tip.push_str(&format!("\n{}", self.t("picker.runtimeContext").replace("{size}", &window_label(size as u64))));
            }
            if paired && !short {
                controls = controls.child(div().w(px(1.)).h(px(11.)).bg(rgb(p.line)));
            }
            let (accent, _) = p.context_colors(short, self.is_dark());
            controls = controls.child(div().id(SharedString::from(id.clone())).debug_selector(|| id)
                .tab_index(0).relative().flex().items_center().justify_center()
                .w(px(40.)).h(px(27.)).rounded(px(7.)).cursor_pointer()
                .hover(|s| s.bg(rgb(p.hover))).focus(|s| s.bg(rgb(p.hover)))
                .child(self.context_label(label, short, active))
                .when(paired && active, |s| s.child(div().debug_selector(|| "picker-context-selected".into())
                    .absolute().bottom(px(1.)).left(px(11.)).w(px(18.)).h(px(2.)).rounded_full().bg(rgb(accent))))
                .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
                .on_click(cx.listener(move |shell, _, _, cx| shell.apply_pick(&pick, paired && active, cx))));
        }
        controls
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
        let capped = self.picker_context_cap(session) == CONTEXT_CAP_256K;
        let capacity = model_limit(&session.model, selected);
        let limit = capacity.map(window_label).unwrap_or_else(|| "—".into());
        let context = if capped { self.t("chat.context256k") } else { self.t("picker.contextLimit").replace("{limit}", &limit) };
        let speed = if normal.is_some() { self.t("picker.fast") } else { String::new() };
        let mut tip = [&model, &speed, &effort, &context].into_iter().filter(|s| !s.is_empty())
            .map(String::as_str).collect::<Vec<_>>().join(" · ");
        if !open && capacity == Some(500_000) { self.append_context_rate(&mut tip, &session.model); }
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
            .when((capped || capacity == Some(500_000)) && width >= 235., |button| button.child(
                self.context_label(if capped { context } else { limit }, capped, true)
                    .debug_selector(move || if capped { "composer-context-cap".into() } else { "composer-context-window".into() })))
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
        if matches!(pick, Pick::Model(_)) {
            self.effort_slider = Default::default();
            self.pop = Some(ComposerPop::Model);
        }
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
        let p = self.paint();
        let radius = match self.chat_workspace_theme() {
            WorkspaceTheme::Review | WorkspaceTheme::Cyberpunk => 6.,
            WorkspaceTheme::Dispatch => 8.,
            WorkspaceTheme::Classic => 10.,
            WorkspaceTheme::Storyboard => 13.,
        };
        let mut efforts = model.efforts.iter().collect::<Vec<_>>();
        efforts.sort_by_key(|(id, _)| effort_rank(effort_key(id)));
        let count = efforts.len() as f32;
        let selected = efforts.iter().position(|(id, _)| effort_key(id) == effort_key(current));
        let (position, animating) = self.effort_slider.position(selected);
        let highlighted = self.effort_slider.preview.map(|v| v.round() as usize).or(selected);
        let tint = highlighted.and_then(|i| efforts.get(i)).map_or(current, |(id, _)| id.as_str());
        let colors = EffortBar::new(p, tint, self.is_dark());
        let area = Rc::new(std::cell::Cell::new(None));
        let measured = area.clone();
        let track = div().relative().flex().flex_1().min_w_0().h(px(25.))
            .child(canvas(move |bounds, _, _| measured.set(Some(bounds)), move |_, _, window, _| {
                if animating { window.request_animation_frame(); }
            }).absolute().inset_0())
            .when_some(position, |s, pos| s.child(div().debug_selector(|| "picker-effort-thumb".into())
                .absolute().top_0().bottom_0().left(relative(pos.clamp(0., count - 1.) / count)).w(relative(1. / count))
                .rounded(px(radius)).bg(rgb(colors.selected)).border_1().border_color(rgb(colors.border))))
            .on_mouse_down(MouseButton::Left, cx.listener(|shell, event: &MouseDownEvent, _, _| {
                shell.effort_slider.press = Some(event.position.x);
            }))
            .on_mouse_move(cx.listener(move |shell, event: &MouseMoveEvent, _, cx| {
                let slider = &mut shell.effort_slider;
                let Some(start) = slider.press else { return };
                if event.pressed_button != Some(MouseButton::Left) {
                    slider.settle(selected, selected);
                } else {
                    if slider.preview.is_none() && (event.position.x - start).abs() < px(2.) { return; }
                    let Some(bounds) = area.get() else { return };
                    let x = f32::from(event.position.x - bounds.left()) / f32::from(bounds.size.width).max(1.);
                    slider.preview = Some((x * count - 0.5).clamp(0., count - 1.));
                }
                cx.notify();
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(move |shell, _, _, cx| {
                if shell.effort_slider.press.is_some() {
                    shell.effort_slider.settle(selected, selected);
                    cx.notify();
                }
            }));
        let options = efforts.into_iter().enumerate().map(|(index, (id, name))| {
            let label = self.picker_effort(id, name);
            let tip = format!("{} · {label}", self.t("picker.effort"));
            let pick = Pick::Effort(id.clone());
            let id = pick.control_id();
            let active = highlighted == Some(index);
            let choose = move |shell: &mut Shell, cx: &mut Context<Shell>| {
                shell.effort_slider.settle(selected, Some(index));
                shell.apply_pick(&pick, selected == Some(index), cx);
            };
            let release = choose.clone();
            div().id(SharedString::from(id.clone())).debug_selector(|| id).tab_index(0)
                .flex().flex_1().min_w_0().items_center().justify_center().h(px(25.)).rounded(px(radius))
                .text_size(px(11.5)).line_height(px(15.)).text_color(rgb(colors.inactive))
                .border_1().border_color(rgba(0)).cursor_pointer()
                .when(active, |s| s.text_color(rgb(colors.label)).font_weight(FontWeight::SEMIBOLD))
                .when(!active && !animating && self.effort_slider.preview.is_none(),
                    |s| s.hover(|s| s.bg(rgb(colors.hover)).text_color(rgb(p.text))))
                .focus(|s| s.border_color(rgb(mix_color(colors.border, colors.label, 28))))
                .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
                .child(div().min_w_0().truncate().child(label))
                // Keep the keyboard focus ring off the drag's starting position.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_mouse_up(MouseButton::Left, cx.listener(move |shell, _, _, cx| {
                    if shell.effort_slider.press.is_some() { release(shell, cx); }
                }))
                .on_click(cx.listener(move |shell, event, _, cx| {
                    if matches!(event, gpui::ClickEvent::Keyboard(_)) { choose(shell, cx); }
                }))
        });
        div().debug_selector(|| "picker-efforts".into()).h(px(29.)).flex().items_center()
            .rounded(px(radius + 2.)).p(px(2.)).flex_shrink_0().overflow_hidden().bg(rgb(colors.track))
            .child(track.children(options))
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
        let (fast_bg, fast_hover, _) = p.fast_colors(self.is_dark());
        let speed_tip = self.t(if target.is_none() { "picker.fastUnavailable" }
            else if fast_on { "picker.fastOff" } else { "picker.fastOn" });
        let bolt = div().id("picker-fast").debug_selector(|| "picker-fast".into()).flex()
            .items_center().justify_center().size(px(26.)).rounded_full()
            .when(fast_on, |s| s.bg(rgb(fast_bg)))
            .when(target.is_none(), |s| s.opacity(0.36))
            .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(speed_tip.clone())).into())
            .when_some(target, |s, target| {
                let pick = Pick::Model(target.id.clone());
                s.tab_index(0).cursor_pointer().hover(|s| s.bg(rgb(if fast_on { fast_hover } else { p.hover })))
                    .on_click(cx.listener(move |shell, _, _, cx| shell.apply_pick(&pick, false, cx)))
            })
            .child(self.speed_icon(fast_on, true));
        let tip = format!("{} · {label} {effort_label}", self.t("chat.model"));
        let center = div().id("picker-models").debug_selector(|| "picker-models".into()).tab_index(0)
            .flex().flex_1().min_w_0().h(px(27.)).rounded(px(8.)).items_center().justify_center()
            .gap(px(4.)).line_height(px(16.))
            .cursor_pointer().hover(|s| s.bg(rgb(p.hover))).when(expanded, |s| s.bg(rgb(p.hover)))
            .child(div().debug_selector(|| "picker-model-name".into()).min_w_0().truncate()
                .text_size(px(12.5)).font_weight(FontWeight::MEDIUM).child(label))
            .when(!effort_label.is_empty() && width >= 222., |s| s.child(
                div().debug_selector(|| "picker-model-effort".into()).whitespace_nowrap().flex_shrink_0()
                    .max_w(px(57.)).truncate().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(self.effort_color(effort))).child(effort_label)))
            .child(self.picker_icon(if expanded { "picker-up" } else { "picker-down" }, p.muted))
            .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell.pop = Some(if expanded { ComposerPop::Model } else { ComposerPop::Models });
                cx.notify();
            }));
        let context = self.context_choices(session, model_limit(&session.model, current), cx);
        let choices = div().flex().items_center().gap(px(3.)).flex_shrink_0()
            .child(div().w(px(28.)).flex_shrink_0().flex().items_center().justify_center().child(bolt))
            .child(center).child(context);
        let mut menu = self.pop_card(px(width)).id("model-menu").debug_selector(|| "model-menu".into())
            .occlude().rounded(px(14.)).px(px(8.)).pt(px(5.)).pb(px(7.)).gap(px(4.)).text_color(rgb(p.text))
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

    #[test]
    fn picker_follows_presets_and_custom_accents() {
        let check = |p: Paint, dark| {
            let readable = |fg, bg| assert!(contrast_ratio(luminance(fg), luminance(bg)) >= 4.5,
                "{fg:06x} on {bg:06x}");
            let (base, hover, bolt) = p.fast_colors(dark);
            for surface in [base, hover, p.card, p.hover] { readable(bolt, surface); }
            let (cap_text, cap_glow) = p.context_colors(true, dark);
            let (full_text, full_glow) = p.context_colors(false, dark);
            for color in [cap_text, cap_glow] {
                let [_, red, green, blue] = color.to_be_bytes();
                assert!(blue > green && green > red.saturating_add(20), "256K lost its sky blue tint: {color:06x}");
            }
            assert_ne!(cap_glow, full_glow);
            readable(cap_text, p.card);
            readable(full_text, p.card);
            let colors = ["low", "medium", "high", "xhigh"].map(|id| {
                let bar = EffortBar::new(p, id, dark);
                readable(bar.inactive, bar.track);
                readable(bar.inactive, bar.hover);
                readable(bar.label, bar.selected);
                assert!(contrast_ratio(luminance(bar.track), luminance(bar.selected)) < 2.5);
                bar.label
            });
            assert_eq!(colors.into_iter().collect::<HashSet<_>>().len(), 4);
            (bolt, colors, EffortBar::new(p, "xhigh", dark).selected)
        };
        for mode in ["light", "dark"] {
            let styles = desktop::PALETTE_OPTIONS.map(|id| check(paint_palette(mode, id), mode == "dark"));
            assert_eq!(styles.into_iter().collect::<HashSet<_>>().len(), styles.len());
        }
        for theme in WorkspaceTheme::ALL.into_iter().skip(1) {
            let dark = matches!(theme, WorkspaceTheme::Dispatch | WorkspaceTheme::Cyberpunk);
            let theme_style = |preset, colors| check(workspace_style::palette(theme, preset, colors).unwrap(), dark);
            for id in desktop::PALETTE_OPTIONS { theme_style(Some(id), Default::default()); }
            let custom = desktop::WorkspaceColors { accent: Some(0x387ac1), ..Default::default() };
            assert_ne!(theme_style(None, Default::default()), theme_style(None, custom));
        }
    }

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
            default_effort: "high".into(), context_size: Some(256000.), max_context: Some(500000) };
        let other = ModelChoice { id: "grok-4.5".into(), name: "Grok 4.5".into(), context_size: None, max_context: None,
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
                model: "grok-4.7-build-fast".into(), effort: "xhigh".into(), context_cap: 0,
                summary: String::new(), created_at: String::new(), updated_at: String::new(), messages: 1,
            });
            shell.append_stream(Role::User, "Question".into());
            shell.append_stream(Role::Assistant, "Answer".into());
            shell
        });
        let center = |cx: &mut gpui::VisualTestContext, id: &'static str| {
            let target = cx.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}")).center();
            let zoom = cx.update(|window, _| window.content_zoom());
            point(target.x * zoom, target.y * zoom)
        };
        let click = |cx: &mut gpui::VisualTestContext, id: &'static str| {
            let target = center(cx, id);
            cx.simulate_click(target, Default::default());
            cx.update(|window, app| window.draw(app).clear());
        };
        let check_capacity = |cx: &mut gpui::VisualTestContext, capped: bool| {
            let short = cx.debug_bounds("picker-context-256000").unwrap();
            let full = cx.debug_bounds("picker-context-500000").unwrap();
            let mark = cx.debug_bounds("picker-context-selected").unwrap();
            assert!(cx.debug_bounds("picker-models").unwrap().right() <= short.left() && short.right() <= full.left());
            assert!((short.center().y - full.center().y).abs() <= px(1.));
            let selected = if capped { short } else { full };
            assert!((mark.center().x - selected.center().x).abs() <= px(1.));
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
            assert!(menu.size.width <= px(254.) && menu.size.height <= px(76.), "{menu:?}");
            let name = cx.debug_bounds("picker-model-name").unwrap();
            let level = cx.debug_bounds("picker-model-effort").unwrap();
            assert!(name.right() <= level.left() && (name.center().y - level.center().y).abs() <= px(1.),
                "{theme:?}: {name:?} {level:?}");
            assert!(cx.debug_bounds("picker-model-grok-4.5").is_none());
            check_capacity(cx, true);
            for id in ["picker-fast", "picker-models", "picker-effort-xhigh", "picker-context-256000", "picker-context-500000"] {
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
                let bolt = shell.paint().fast_colors(shell.is_dark()).2;
                let icons = shell.message_icons.borrow();
                let image = icons[&("picker-fast", bolt)].to_image_data(app.svg_renderer()).unwrap();
                let [_, red, green, blue] = bolt.to_be_bytes();
                assert!(image.as_bytes(0).unwrap().chunks_exact(4).any(|pixel| pixel == [blue, green, red, 255]),
                    "{theme:?} lightning must match the palette after SVG conversion");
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
        cx.update(|_, app| shell.update(app, |shell, cx| {
            assert_eq!(shell.current_context().size, Some(256000.));
            assert_eq!(shell.compact_cap("picker"), CONTEXT_CAP_256K);
            shell.apply_session_live("picker", LiveEvent::ContextWindow {
                model: "grok-4.7-build-fast".into(), size: 500000,
            }, cx);
            assert_eq!(shell.active().unwrap().context_cap, 0, "a runtime report is not a user choice");
            let run = shell.runs.entry("picker".into()).or_insert_with(SessionRun::new);
            run.context_usage = crate::live_usage::ContextUsage {
                model: "grok-4.7-build-fast".into(), used: 82133., size: Some(256000.), runtime_size: true, estimated: false,
            };
        }));
        click(cx, "picker-context-500000");
        check_capacity(cx, false);
        assert!(!std::fs::read_to_string(&summary).unwrap().contains("context_cap"));
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&std::fs::read(&summary).unwrap()).unwrap()["context_window"], 500000);
        assert!(cx.debug_bounds("composer-context-cap").is_none());
        assert!(cx.debug_bounds("composer-context-window").is_some());
        cx.update(|_, app| {
            let shell = shell.read(app);
            let id = &shell.active().unwrap().model;
            assert_eq!(shell.compact_cap("picker"), CONTEXT_WINDOW_500K);
            assert_eq!(model_limit(id, shell.models.iter().find(|m| &m.id == id)).map(window_label).as_deref(), Some("500K"));
            assert_eq!(shell.current_context().size, Some(500000.));
            assert_eq!(shell.current_context().used, 82133.);
        });
        let start = center(cx, "picker-effort-xhigh");
        let end = center(cx, "picker-effort-low");
        let outside = center(cx, "picker-models");
        cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
        cx.simulate_mouse_move(end, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(outside, MouseButton::Left, Default::default());
        cx.update(|window, app| {
            window.draw(app).clear();
            let shell = shell.read(app);
            assert!(shell.effort_slider.press.is_none() && shell.effort_slider.preview.is_none());
            assert_eq!(shell.active().unwrap().effort, "xhigh");
        });
        cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
        cx.simulate_mouse_move(end, MouseButton::Left, Default::default());
        cx.update(|window, app| window.draw(app).clear());
        let thumb = cx.debug_bounds("picker-effort-thumb").unwrap();
        let low = cx.debug_bounds("picker-effort-low").unwrap();
        assert!((thumb.center().x - low.center().x).abs() <= px(1.), "{thumb:?} vs {low:?}");
        cx.update(|_, app| assert_eq!(shell.read(app).active().unwrap().effort, "xhigh"));
        cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
        cx.update(|window, app| {
            window.draw(app).clear();
            assert_eq!(shell.read(app).active().unwrap().effort, "low");
        });
        click(cx, "picker-effort-medium");
        click(cx, "picker-context-256000");
        check_capacity(cx, true);
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&summary).unwrap()).unwrap();
        assert_eq!(saved["reasoning_effort"], "medium");
        assert_eq!(saved["context_cap"], 256000);
        assert_eq!(saved["context_window"], 256000);
        cx.update(|_, app| assert_eq!(shell.read(app).current_context().size, Some(256000.)));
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
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.apply_session_live("picker", LiveEvent::Compacting(acp::Compaction::Started {
                    used: Some(230400), window: Some(256000),
                }), cx);
                assert!(shell.runs["picker"].context_ui.compacting());
                let run = shell.runs.get_mut("picker").unwrap();
                run.queue.push_back(QueuedTurn { id: 2, text: "after compact".into(), images: vec![], files: vec![] });
                assert!(run.take_next_queued().is_none());
                assert_eq!(run.queue.pop_front().unwrap().text, "after compact");
            });
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("context-feedback").is_some());
        assert!(cx.debug_bounds("model-menu").is_none(), "do not allow a second switch during compaction");
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.apply_session_live("picker", LiveEvent::Compacting(acp::Compaction::Completed {
                    before: Some(230400), after: Some(82133),
                }), cx);
                assert!(!shell.runs["picker"].context_ui.compacting());
                assert_eq!(shell.current_context().used, 82133.);
                let run = shell.runs.get_mut("picker").unwrap();
                run.context_ui.command = true;
                run.prompt_in_flight = true;
                run.apply_activity(LiveEvent::TurnFinished);
                assert!(!run.completed && !run.sending(), "compacting must not announce a completed reply");
            });
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("context-feedback").is_some());
        click(cx, "composer-model");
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
