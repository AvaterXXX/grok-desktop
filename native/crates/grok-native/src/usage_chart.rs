use super::*;
use crate::usage::{ActivityMode, ActivityPoint, activity_series, earliest_activity, month_start};
use chrono::{Datelike, Months, NaiveDate};

impl Shell {
    pub(super) fn usage_activity(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let paint = self.paint();
        let empty = Default::default();
        let history = self.settings.usage.as_ref().map_or(&empty, |usage| &usage.history);
        let today = NaiveDate::parse_from_str(&usage::shanghai_today(), "%Y-%m-%d").expect("Shanghai calendar date");
        let current_month = month_start(today);
        let january = current_month.with_month(1).expect("January 1");
        let earliest = earliest_activity(history, today).map_or(january, |first| month_start(first).min(january));
        let month = self.activity_month.unwrap_or(current_month).clamp(earliest, current_month);
        let mode = self.activity_mode;
        let points = activity_series(history, today, month, mode);
        let description = self.t(match mode {
            ActivityMode::Day => "usage.chartDayLead",
            ActivityMode::Week => "usage.chartWeekLead",
            ActivityMode::Total => "usage.chartTotalLead",
        });
        let tabs = [(ActivityMode::Day, "usage.tabDay"), (ActivityMode::Week, "usage.tabWeek"), (ActivityMode::Total, "usage.tabAll")];
        let chart = if points.iter().any(|point| point.tokens > 0.) {
            self.activity_plot(width, &points, mode)
        } else {
            div().debug_selector(|| "usage-empty".into()).flex().items_center().justify_center().min_h(px(112.))
                .p(px(12.)).rounded(px(8.)).bg(rgb(paint.pre)).text_size(px(12.)).text_color(rgb(paint.muted))
                .child(self.t("usage.chartEmpty")).into_any_element()
        };
        div().debug_selector(|| "usage-activity".into()).flex().flex_col().flex_shrink_0().min_w_0().w_full().gap(px(10.))
            .child(div().flex().flex_wrap().items_center().justify_between().gap(px(8.))
                .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(self.t("usage.activity")))
                .child(div().flex().flex_wrap().items_center().gap(px(3.)).p(px(3.)).rounded(px(8.))
                    .bg(rgb(paint.pre)).border_1().border_color(rgb(paint.line)).children(tabs.map(|(tab, label)| {
                        let active = tab == mode;
                        div().id(SharedString::from(format!("usage-tab-{}", tab.id()))).tab_index(0)
                            .debug_selector(|| format!("usage-tab-{}", tab.id()))
                            .px(px(9.)).py(px(4.)).rounded(px(5.)).cursor_pointer().whitespace_nowrap().text_size(px(12.))
                            .text_color(rgb(if active { paint.on_ink } else { paint.muted }))
                            .when(active, |button| button.bg(rgb(paint.ink)).font_weight(FontWeight::SEMIBOLD))
                            .when(!active, |button| button.hover(|button| button.bg(rgb(paint.hover))))
                            .child(self.t(label))
                            .on_click(cx.listener(move |shell, _, _, cx| { shell.activity_mode = tab; cx.notify(); }))
                    }))))
            .child(div().flex().flex_wrap().items_center().justify_between().gap(px(8.))
                .child(div().text_size(px(12.)).text_color(rgb(paint.muted)).child(description))
                .when(mode != ActivityMode::Total, |row| row.child(self.activity_period(month, earliest, current_month, mode, cx))))
            .child(chart)
            .into_any_element()
    }

    fn activity_period(&self, month: NaiveDate, earliest: NaiveDate, current: NaiveDate, mode: ActivityMode, cx: &mut Context<Self>) -> AnyElement {
        let paint = self.paint();
        let yearly = mode == ActivityMode::Week;
        let interval = Months::new(if yearly { 12 } else { 1 });
        let previous = month.checked_sub_months(interval).map(|date| date.max(earliest))
            .filter(|&date| if yearly { date.year() < month.year() } else { date < month });
        let next = month.checked_add_months(interval).map(|date| date.min(current))
            .filter(|&date| if yearly { date.year() > month.year() } else { date > month });
        let label = match (yearly, self.zh()) {
            (true, true) => format!("{} 年", month.year()),
            (true, false) => month.year().to_string(),
            (false, true) => format!("{} 年 {} 月", month.year(), month.month()),
            (false, false) => month.format("%b %Y").to_string(),
        };
        let mut picker = div().flex().items_center().gap(px(5.)).text_size(px(12.)).whitespace_nowrap();
        for (id, arrow, target, name) in [
            ("usage-period-previous", "‹", previous, self.t(if yearly { "usage.previousYear" } else { "usage.previousMonth" })),
            ("usage-period-next", "›", next, self.t(if yearly { "usage.nextYear" } else { "usage.nextMonth" })),
        ] {
            if id == "usage-period-next" { picker = picker.child(div().px(px(4.)).child(label.clone())); }
            picker = picker.child(div().id(id).flex().size(px(25.)).items_center().justify_center().rounded(px(5.))
                .border_1().border_color(rgb(paint.line)).text_size(px(16.)).line_height(px(22.))
                .when(target.is_none(), |button| button.opacity(0.4))
                .when_some(target, |button, target| button.tab_index(0).cursor_pointer().hover(|button| button.bg(rgb(paint.hover)))
                    .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(name.clone())).into())
                    .on_click(cx.listener(move |shell, _, _, cx| { shell.activity_month = Some(target); cx.notify(); })))
                .child(arrow));
        }
        picker.into_any_element()
    }

    fn activity_plot(&self, width: f32, points: &[ActivityPoint], mode: ActivityMode) -> AnyElement {
        const TOP: f32 = 8.;
        const BOTTOM: f32 = 8.;
        let paint = self.paint();
        let height = if width < 440. { 144. } else { 174. };
        let plot_height = height - TOP - BOTTOM;
        let max = points.iter().map(|point| point.tokens).fold(0., f64::max);
        let step = plot_step(max);
        let axis_width = if width < 360. { 44. } else { 56. };
        let plot_width = (width - axis_width - 8.).max(0.);
        let mut y_labels = div().relative().w(px(axis_width)).h(px(height)).flex_shrink_0().text_size(px(11.))
            .text_color(rgb(paint.muted)).whitespace_nowrap();
        for tick in 0..=3 {
            y_labels = y_labels.child(div().absolute().top(px(TOP + plot_height * (3 - tick) as f32 / 3. - 8.))
                .right_0().line_height(px(16.)).child(usage::format_tokens(step * f64::from(tick))));
        }
        let fractions: Vec<f32> = points.iter().map(|point| (point.tokens / (step * 3.)).clamp(0., 1.) as f32).collect();
        let grid = rgba((paint.line << 8) | 0xad);
        let accent = rgb(paint.link);
        let area = rgba((paint.link << 8) | 0x20);
        let band = rgba((paint.link << 8) | 0x10);
        let drawing = canvas(|_, _, _| (), move |bounds, _, window, _| {
            let top = bounds.top() + px(TOP);
            let bottom = bounds.bottom() - px(BOTTOM);
            let height = (bottom - top).max(px(0.));
            let stride = bounds.size.width / fractions.len() as f32;
            for tick in 0..=3 {
                let y = top + height * (tick as f32 / 3.);
                window.paint_quad(gpui::fill(gpui::Bounds::new(point(bounds.left(), y), gpui::size(bounds.size.width, px(1.))), grid));
            }
            if mode == ActivityMode::Total {
                let mut line = gpui::PathBuilder::stroke(px(2.));
                let mut fill = gpui::PathBuilder::fill();
                let x_start = if fractions.len() == 1 { bounds.left() } else { bounds.left() + stride / 2. };
                let x_end = if fractions.len() == 1 { bounds.right() } else { bounds.right() - stride / 2. };
                fill.move_to(point(x_start, bottom));
                for (index, fraction) in fractions.iter().enumerate() {
                    let position = point(x_start + stride * index as f32, bottom - height * *fraction);
                    if index == 0 { line.move_to(position); } else { line.line_to(position); }
                    fill.line_to(position);
                    if fractions.len() == 1 {
                        let end = point(x_end, position.y);
                        line.line_to(end); fill.line_to(end);
                    }
                }
                fill.line_to(point(x_end, bottom)); fill.close();
                if let Ok(path) = fill.build() { window.paint_path(path, area); }
                if let Ok(path) = line.build() { window.paint_path(path, accent); }
            } else {
                let bar_width = (stride * 0.7).min(px(24.));
                for (index, fraction) in fractions.iter().enumerate().filter(|(_, fraction)| **fraction > 0.) {
                    let bar_height = (height * *fraction).max(px(1.));
                    let x = bounds.left() + stride * (index as f32 + 0.5) - bar_width / 2.;
                    window.paint_quad(gpui::fill(gpui::Bounds::new(point(x, bottom - bar_height), gpui::size(bar_width, bar_height)), accent)
                        .corner_radii(px(2.).min(bar_width / 2.).min(bar_height / 2.)));
                }
            }
        }).absolute().inset_0();
        let mut x_labels = div().relative().min_w_0().w_full().h(px(18.)).text_size(px(11.))
            .text_color(rgb(paint.muted)).whitespace_nowrap();
        let n = points.len();
        let label_width = if mode == ActivityMode::Total { 54. } else { 36. };
        if plot_width >= label_width {
            let labels = ((plot_width / 84.) as usize).clamp(1, 8).min(n);
            for tick in 0..labels {
                let index = if labels == 1 { 0 } else { tick * (n - 1) / (labels - 1) };
                let date = points[index].first.format(if mode == ActivityMode::Total { "%Y/%m" } else { "%m/%d" }).to_string();
                let x = plot_width * (index as f32 + 0.5) / n as f32;
                x_labels = x_labels.child(div().absolute().left(px((x - label_width / 2.).clamp(0., plot_width - label_width)))
                    .w(px(label_width)).text_center().child(date));
            }
        }
        let tooltip = self.t(if mode == ActivityMode::Total { "usage.chartCumulativePoint" } else { "usage.chartPoint" });
        let hover_cells = points.iter().enumerate().map(|(index, sample)| {
            let range = if mode == ActivityMode::Total || sample.first == sample.last { sample.last.to_string() }
                else { format!("{} – {}", sample.first, sample.last) };
            let detail = tooltip.replace("{range}", &range).replace("{tokens}", &usage::format_tokens_detail(sample.tokens));
            div().id(("usage-point", index)).flex_1().min_w_0().h_full().hover(|cell| cell.bg(band))
                .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(detail.clone())).into())
        });
        div().debug_selector(|| format!("usage-plot-{}", mode.id())).flex().w_full().min_w_0().gap(px(8.))
            .child(y_labels).child(div().flex().flex_col().flex_1().min_w_0().gap(px(3.))
                .child(div().relative().w_full().h(px(height)).child(drawing)
                    .child(div().absolute().inset_0().flex().children(hover_cells)))
                .child(x_labels)).into_any_element()
    }
}

fn plot_step(peak: f64) -> f64 {
    let interval = (peak / 3.).max(1.);
    let magnitude = 10_f64.powf(interval.log10().floor());
    [1., 2., 2.5, 5., 10.].into_iter().map(|m| m * magnitude)
        .find(|step| *step >= interval).unwrap_or(interval)
}
