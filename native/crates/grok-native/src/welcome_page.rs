//! Same welcome content and ordering as showWelcome() in renderer/app.js.
use super::*;

impl Shell {
    pub(super) fn welcome_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.paint();
        let steps = (1..=3).map(|number| {
            div().flex().items_start().gap(px(12.)).px(px(16.)).py(px(14.)).rounded(px(14.)).bg(rgb(p.card)).border_1().border_color(rgb(p.line))
                .child(div().size(px(28.)).flex_shrink_0().flex().items_center().justify_center().rounded(px(8.)).bg(rgb(p.active))
                    .text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(rgb(p.ink)).child(number.to_string()))
                .child(div().flex_1().min_w_0().child(div().mb(px(2.)).text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(self.t(&format!("welcome.s{number}t"))))
                    .child(div().text_size(px(12.5)).line_height(relative(1.4)).text_color(rgb(p.muted)).child(self.t(&format!("welcome.s{number}d")))))
        }).collect::<Vec<_>>();
        let cards = [("skills", "skill"), ("goal", "goal"), ("loop", "loop"), ("hooks", "hooks")].into_iter().enumerate().map(|(index, (kind, key))| {
            div().id(SharedString::from(format!("welcome-auto-{kind}"))).px(px(16.)).py(px(14.)).cursor_pointer()
                .when(index < 3, |card| card.border_b_1().border_color(rgb(p.line))).hover(move |card| card.bg(rgb(p.hover)))
                .child(div().mb(px(4.)).text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(self.t(&format!("auto.map.{key}Title"))))
                .child(div().text_size(px(12.5)).text_color(rgb(p.muted)).line_height(relative(1.5)).child(self.t(&format!("auto.map.{key}Desc"))))
                .on_click(cx.listener(move |shell, _, _, cx| match kind {
                    "skills" => shell.show_page(Page::Skills, cx),
                    "hooks" => { shell.settings_panel = SettingsPanel::Automation; shell.show_page(Page::Settings, cx); }
                    _ => {
                        if shell.active_id.is_none() { shell.status = Notice::Key("run.goalFirst"); }
                        else { shell.put_composer(format!("/{kind} "), cx); shell.composer_focus_pending = true; }
                        cx.notify();
                    }
                }))
        }).collect::<Vec<_>>();
        div().w_full().max_w(px(520.)).mx_auto().pt(px(48.)).px(px(8.)).pb(px(24.)).flex_shrink_0()
            .child(div().mb(px(8.)).text_size(px(22.)).font_weight(FontWeight::BOLD).child(self.t("welcome.h2")))
            .child(div().mb(px(28.)).text_size(px(14.)).line_height(relative(1.55)).text_color(rgb(p.muted)).child(self.t("welcome.p")))
            .child(div().flex().flex_col().gap(px(10.)).mb(px(24.)).children(steps))
            .child(div().flex().flex_wrap().gap(px(10.))
                .child(self.page_button("welcome-new", self.t("welcome.new"), true, cx, |shell, cx| shell.start_new_session(None, cx)))
                .child(self.page_button("welcome-memory", self.t("welcome.memory"), false, cx, |shell, cx| shell.show_page(Page::Memory, cx)))
                .child(self.page_button("welcome-auto", self.t("welcome.auto"), false, cx, |shell, cx| { shell.settings_panel = SettingsPanel::Automation; shell.show_page(Page::Settings, cx); })))
            .child(div().mt(px(28.)).pt(px(22.)).border_t_1().border_color(rgb(p.line))
                .child(div().mb(px(12.)).text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(rgb(p.dim)).child(self.t("welcome.autoHead")))
                .child(div().flex().flex_col().rounded(px(10.)).border_1().border_color(rgb(p.line)).bg(rgb(p.card)).overflow_hidden().children(cards)))
            .into_any_element()
    }
}
