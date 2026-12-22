//! Memory and Skills pages, keeping the structure and copy of renderer/index.html.
use super::*;

#[derive(Clone)]
pub(super) enum DialogAction {
    NewProject,
    RenameSession(String, String),
    RenameProject(String, String),
    DeleteSession(String, String),
    Setup,
    UpdateCli(crate::updates::CliUpdate),
    EnableExperience,
    MemoryBody(bool),
    MemoryCategory(String),
    DeleteMemory(String),
    SkillName,
    SkillDescription(String),
    UninstallPlugin(String),
    RemoveMcp(String),
}

pub(super) struct AppDialog {
    action: DialogAction,
    title: String,
    message: String,
    ok: String,
    error: String,
    pub input: Option<Entity<TextInput>>,
    pub focus_pending: bool,
    pub choosing_folder: bool,
    pub focus: gpui::FocusHandle,
    create_focus: Option<gpui::FocusHandle>,
    _subscription: Option<Subscription>,
}

pub(super) struct PathTooltip(pub String);
impl Render for PathTooltip {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px(px(8.)).py(px(5.)).max_w(px(560.)).rounded(px(5.)).bg(rgb(0x202020)).text_color(rgb(0xffffff))
            .text_size(px(12.)).child(self.0.clone())
    }
}

impl Shell {
    pub(super) fn t(&self, key: &str) -> String { crate::i18n::text(&self.settings.locale, key) }

    pub(super) fn page_button(&self, id: impl Into<gpui::ElementId>, label: String, primary: bool, cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static) -> AnyElement {
        let p = self.paint();
        div().id(id).tab_index(0).flex_shrink_0().px(px(12.)).py(px(6.)).rounded(px(8.))
            .border_1().border_color(rgb(p.line)).text_size(px(13.)).cursor_pointer()
            .bg(rgb(if primary { p.ink } else { p.card })).text_color(rgb(if primary { p.on_ink } else { p.text }))
            .child(label).on_click(cx.listener(move |shell, _, _, cx| action(shell, cx))).into_any_element()
    }

    fn page_header(&self, title: String, lead: String, actions: Vec<AnyElement>) -> AnyElement {
        let p = self.paint();
        div().flex().flex_wrap().flex_shrink_0().items_center().justify_between().gap(px(12.))
            .px(px(28.)).pt(px(14.)).pb(px(12.))
            .child(div().min_w_0().child(div().text_size(px(16.)).line_height(px(23.)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().mt(px(4.)).text_size(px(13.)).line_height(px(20.)).text_color(rgb(p.muted)).child(lead)))
            .child(div().flex().flex_wrap().items_center().gap(px(8.)).children(actions)).into_any_element()
    }

    pub(super) fn page_toggle(&self, id: &'static str, label: String, on: bool, cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static) -> AnyElement {
        let p = self.paint();
        let labelled = !label.is_empty();
        div().id(id).tab_index(0).flex().items_center().gap(px(8.)).cursor_pointer().text_size(px(12.5))
            .when(labelled, |row| row.px(px(10.)).py(px(6.)).rounded_full().border_1().border_color(rgb(p.line)).bg(rgb(p.card)))
            .child(div().size(px(if labelled { 13. } else { 22. })).rounded(px(3.)).border_1().border_color(rgb(p.line))
                .flex().items_center().justify_center()
                .bg(rgb(if on { p.ink } else { p.card })).text_color(rgb(p.on_ink))
                .text_size(px(if labelled { 11. } else { 16. })).child(if on { "✓" } else { "" }))
            .child(label).on_click(cx.listener(move |shell, _, _, cx| action(shell, cx))).into_any_element()
    }

    fn memory_kind_label(&self, kind: &str) -> String {
        self.t(if kind == "experience" { "page.memory.badgeExp" } else { "page.memory.badgeNote" })
    }

    fn memory_category_label(&self, category: &str) -> String {
        if category.is_empty() { return self.t("page.memory.catAll"); }
        let (zh, en) = match category {
            "frontend" => ("前端", "Frontend"), "backend" => ("后端", "Backend"), "api" => ("接口", "API"),
            "desktop" => ("桌面", "Desktop"), "build" => ("打包/构建", "Build"), "ops" => ("运维", "Ops"), _ => ("其他", "Other"),
        };
        if !self.zh() { return en.into(); }
        if self.settings.locale == "zh-Hant" {
            return match category { "backend" => "後端", "build" => "打包/構建", "ops" => "運維", _ => zh }.into();
        }
        zh.into()
    }

    fn memory_category_select(&self, editor: bool, cx: &mut Context<Self>) -> AnyElement {
        let (id, selected) = if editor {
            ("mem-category", self.memory_form.as_ref().map(|form| form.category.as_str()).unwrap_or("other"))
        } else { ("mem-category-filter", self.memory_category.as_str()) };
        let options = (!editor).then_some("").into_iter().chain(library::MEMORY_CATEGORIES)
            .map(|value| (value.to_string(), self.memory_category_label(value))).collect();
        self.select_field(id, selected, options, cx)
    }

    pub(super) fn memory_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.paint();
        let actions = vec![
            self.page_toggle("memory-enabled", self.t("page.memory.enable"), self.memory_enabled, cx, |shell, cx| {
                match library::set_memory_enabled(!shell.memory_enabled) {
                    Ok(()) => { shell.memory_enabled = !shell.memory_enabled; shell.memory_error.clear(); }
                    Err(error) => shell.memory_error = error,
                } cx.notify();
            }),
            self.page_toggle("memory-experience-enabled", self.t("page.memory.experienceEnable"), self.settings.experience_memory, cx, |shell, cx| {
                shell.set_experience_memory(!shell.settings.experience_memory); cx.notify();
            }),
            self.page_button("btn-memory-add", self.t("page.memory.add"), true, cx, |shell, cx| shell.open_dialog(DialogAction::MemoryBody(false), cx)),
            self.page_button("btn-memory-add-exp", self.t("page.memory.addExp"), false, cx, |shell, cx| {
                shell.open_dialog(if shell.settings.experience_memory { DialogAction::MemoryBody(true) } else { DialogAction::EnableExperience }, cx);
            }),
            self.page_button("btn-memory-refresh", self.t("common.refresh"), false, cx, |shell, cx| { shell.refresh_memory(); cx.notify(); }),
        ];
        let mut cards = Vec::new();
        for (index, note) in self.notes.iter().enumerate().filter(|(_, note)| library::memory_matches(note, &self.memory_filter, &self.memory_category, self.settings.experience_memory)) {
            let on = self.memory_form.as_ref().and_then(|form| form.id.as_deref()) == Some(note.id.as_str());
            let mut words = note.body.split_whitespace();
            let preview: Vec<_> = words.next().into_iter().flat_map(str::encode_utf16)
                .chain(words.flat_map(|word| std::iter::once(32).chain(word.encode_utf16()))).take(96).collect();
            let fallback = || if preview.is_empty() { "—".into() } else { String::from_utf16_lossy(&preview[..preview.len().min(32)]) };
            let title = if note.title.is_empty() { fallback() } else { note.title.clone() };
            let preview = if preview.is_empty() { "—".into() } else { String::from_utf16_lossy(&preview) };
            cards.push(div().id(SharedString::from(format!("memory-entry-{}", note.id))).tab_index(0).p(px(12.)).rounded(px(12.))
                .cursor_pointer().border_1().border_color(rgba(0)).hover(|card| card.bg(rgb(p.hover)))
                .when(on, |card| card.bg(rgb(p.active)).border_color(rgb(p.line)))
                .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().mt(px(4.)).mb(px(8.)).text_size(px(12.5)).line_height(px(19.)).line_clamp(2).text_color(rgb(p.muted)).child(preview))
                .child(div().flex().flex_wrap().gap(px(8.)).text_size(px(11.)).text_color(rgb(p.muted))
                    .child(self.library_badge(self.memory_kind_label(&note.kind)))
                    .when(note.kind == "experience", |row| row.child(div().px(px(7.)).rounded_full()
                        .border_1().border_color(rgb(p.line)).child(self.memory_category_label(&note.category))))
                    .child(time_format::format_absolute_time(&note.updated_at, &self.settings.locale)))
                .on_click(cx.listener(move |shell, _, _, cx| shell.edit_memory(Some(index), "note", cx))).into_any_element());
        }
        if cards.is_empty() {
            cards.push(div().p(px(18.)).text_size(px(13.)).text_color(rgb(p.muted)).child(self.t(
                if !self.memory_enabled { "page.memory.emptyDisabled" }
                else if self.memory_filter == "experience" && !self.settings.experience_memory { "page.memory.emptyExpOff" }
                else { "page.memory.emptyList" })).into_any_element());
        }
        let mut detail = div().id("memory-detail").flex_1().min_w_0().min_h_0().overflow_y_scroll()
            .px(px(20.)).py(px(18.)).rounded(px(8.)).border_1().border_color(rgb(p.line)).bg(rgb(p.card));
        if let Some(form) = &self.memory_form {
            detail = detail
                .child(div().flex().items_center().gap(px(8.)).text_size(px(11.)).child(self.library_badge(self.memory_kind_label(&form.kind)))
                    .when(form.kind == "experience", |row| row.child(div().px(px(7.)).py(px(1.)).rounded_full().border_1()
                        .border_color(rgb(p.line)).child(self.memory_category_label(&form.category)))))
                .child(div().mt(px(6.)).mb(px(12.)).text_size(px(12.)).text_color(rgb(p.dim))
                    .child(self.t(if form.kind == "experience" { "page.memory.hintExp" } else { "page.memory.hintNote" })))
                .child(div().mb(px(6.)).text_size(px(12.)).child(self.t("page.memory.fieldTitle")))
                .child(div().mb(px(12.)).px(px(6.)).py(px(4.)).border_1().border_color(rgb(p.line)).rounded(px(8.)).child(form.title.clone()))
                .when(form.kind == "experience", |panel| panel
                    .child(div().mb(px(6.)).text_size(px(12.)).child(self.t("page.memory.fieldCategory")))
                    .child(div().mb(px(12.)).child(self.memory_category_select(true, cx))))
                .child(div().mb(px(6.)).text_size(px(12.)).child(self.t("page.memory.fieldBody")))
                .child(div().h(px(form.body_height)).relative().overflow_hidden().p(px(8.)).bg(rgb(p.pre))
                    .rounded(px(8.)).border_1().border_color(rgb(p.line)).child(form.body.clone())
                    .child(div().id("memory-editor-resizer").absolute().bottom_0().right_0().size(px(15.))
                        .cursor(gpui::CursorStyle::ResizeUpDown).text_size(px(12.)).text_color(rgb(p.dim)).child("◢")
                        .on_mouse_down(MouseButton::Left, cx.listener(|shell, event: &MouseDownEvent, _, cx| {
                            if let Some(form) = &shell.memory_form {
                                shell.memory_resize = Some((f32::from(event.position.y), form.body_height));
                            }
                            cx.stop_propagation();
                        }))))
                .child(div().mt(px(12.)).flex().gap(px(8.))
                    .child(self.page_button("mem-save", self.t("page.memory.save"), true, cx, |shell, cx| shell.save_memory(cx)))
                    .child(self.page_button("mem-delete", self.t("page.memory.delete"), false, cx, |shell, cx| shell.delete_memory(cx))))
                .child(div().mt(px(10.)).text_size(px(11.)).text_color(rgb(p.muted))
                    .child(format!("{}: {}", self.t("page.memory.updated"), time_format::format_absolute_time(&form.updated_at, &self.settings.locale))));
        } else {
            detail = detail.child(self.library_welcome("page.memory.emptyTitle", "page.memory.emptyBody", &["page.memory.tipGlobal", "page.memory.tipProject"]));
        }
        let tabs = [("all", "page.memory.filterAll"), ("note", "page.memory.filterNote"), ("experience", "page.memory.filterExp")]
            .into_iter().map(|(value, key)| div().id(SharedString::from(format!("mem-filter-{value}"))).tab_index(0).px(px(12.)).py(px(6.))
                .rounded(px(7.)).cursor_pointer().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD)
                .bg(rgb(if self.memory_filter == value { p.active } else { p.elev })).child(self.t(key))
                .on_click(cx.listener(move |shell, _, _, cx| { shell.memory_filter = value.into(); cx.notify(); })).into_any_element()).collect::<Vec<_>>();
        div().id("view-memory").debug_selector(|| "view-memory".into()).flex().flex_col().flex_1().min_w_0().min_h_0()
            .child(self.page_header(self.t("page.memory.title"), self.t("page.memory.desc"), actions))
            .child(div().mx(px(24.)).mb(px(10.)).flex().justify_between().items_center().gap(px(12.))
                .child(div().flex().p(px(3.)).rounded(px(10.)).bg(rgb(p.elev)).border_1().border_color(rgb(p.line)).children(tabs))
                .child(self.memory_category_select(false, cx)))
            .child(div().mx(px(24.)).mb(px(12.)).px(px(14.)).py(px(12.)).rounded(px(8.))
                .bg(rgb(if self.is_dark() { p.hover } else { 0xf4f4f5 })).border_1()
                .border_color(rgb(if self.is_dark() { p.line } else { 0xd8d8de }))
                .text_size(px(12.5)).line_height(relative(1.5))
                .child(StyledText::new(format!("{}　{}", self.t("page.memory.howtoTitle"), self.t("page.memory.howtoBody")))
                    .with_highlights([(0..self.t("page.memory.howtoTitle").len(), gpui::HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() })])))
            .child(div().flex().flex_1().min_h_0().gap(px(14.)).px(px(24.)).pb(px(20.))
                .child(div().id("memory-list").w(px(300.)).flex_shrink_0().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(4.))
                    .p(px(8.)).rounded(px(8.)).border_1().border_color(rgb(if self.is_dark() { p.line } else { 0xd8d8de }))
                    .bg(rgb(if self.is_dark() { p.card } else { 0xffffff })).children(cards))
                .child(detail))
            .when(!self.memory_error.is_empty(), |page| page.child(div().mx(px(24.)).mb(px(10.)).text_color(rgb(p.err)).child(self.memory_error.clone())))
            .when(!self.memory_message.is_empty(), |page| page.child(div().mx(px(24.)).mb(px(10.)).text_size(px(12.)).text_color(rgb(p.muted)).child(self.memory_message.clone())))
            .into_any_element()
    }

    fn library_badge(&self, text: String) -> impl IntoElement {
        let p = self.paint();
        div().px(px(6.)).py(px(1.)).rounded(px(4.)).bg(rgb(if self.is_dark() { p.hover } else { 0xececee }))
            .text_size(px(10.)).text_color(rgb(p.muted)).child(text)
    }

    fn library_welcome(&self, title: &str, body: &str, tips: &[&str]) -> AnyElement {
        let p = self.paint();
        div().child(div().mb(px(8.)).text_size(px(16.)).font_weight(FontWeight::BOLD).child(self.t(title)))
            .child(div().text_size(px(13.)).text_color(rgb(p.muted)).line_height(relative(1.55)).child(self.t(body)))
            .child(div().mt(px(12.)).text_size(px(13.)).text_color(rgb(p.muted))
                .children(tips.iter().map(|key| div().mb(px(4.)).child(format!("• {}", self.t(key)))))).into_any_element()
    }

    fn set_experience_memory(&mut self, enabled: bool) -> bool {
        match desktop::save_display_setting("experienceMemory", serde_json::Value::Bool(enabled)) {
            Ok(()) => { self.settings.experience_memory = enabled; self.memory_error.clear(); true }
            Err(error) => { self.memory_error = error; false }
        }
    }

    pub(super) fn open_dialog(&mut self, action: DialogAction, cx: &mut Context<Self>) {
        let project = matches!(action, DialogAction::NewProject);
        let (title, message, placeholder, default_value, ok) = match &action {
            DialogAction::NewProject => (self.t("project.dialogTitle"), self.t("project.dialogLead"), Some(String::new()), "", self.t("project.create")),
            DialogAction::RenameSession(_, title) => ("重命名会话".into(), "给这个会话起一个好认的名字。".into(), Some("例如：桌面端 UI 优化".into()), title.as_str(), "保存".into()),
            DialogAction::RenameProject(_, name) => (self.t("project.rename"), self.t("project.renameLead"), Some(String::new()), name.as_str(), self.t("project.save")),
            DialogAction::DeleteSession(_, title) => ("删除会话".into(), format!("永久删除「{title}」？"), None, "", "删除".into()),
            DialogAction::Setup => (self.t("setup.title"), self.t("setup.lead"), None, "", self.t("setup.continue")),
            DialogAction::UpdateCli(check) => ("Grok CLI".into(), if self.zh() {
                format!("发现 Grok CLI 新版本 {}（当前 {}）。是否现在更新？\n同意后会安装新版本，并自动重启应用。", check.latest, check.current)
            } else { format!("Grok CLI {} is available (you have {}). Update now?\nAfter you confirm, the new version installs and the app restarts.", check.latest, check.current) },
                None, "", if self.zh() { "更新" } else { "Update" }.into()),
            DialogAction::EnableExperience => (self.t("page.memory.experienceEnable"), self.t("page.memory.expOffPrompt"), None, "", "确定".into()),
            DialogAction::MemoryBody(experience) => {
                let prefix = if *experience { "page.memory.addExp" } else { "page.memory.addNote" };
                (self.t(&format!("{prefix}Title")), self.t(&format!("{prefix}Msg")), Some(self.t(&format!("{prefix}Ph"))), "", self.t("page.memory.write"))
            }
            DialogAction::MemoryCategory(_) => (self.t("page.memory.fieldCategory"), self.t("page.memory.catPickMsg"),
                Some("frontend / backend / api / desktop / build / ops / other".into()), "desktop", self.t("page.memory.write")),
            DialogAction::DeleteMemory(_) => (self.t("page.memory.delete"), self.t("page.memory.deleteConfirm"), None, "", "确定".into()),
            DialogAction::SkillName => ("新建 Skill".into(), "只能用英文、数字和短横线，例如 my-helper（中文名会无效）".into(), Some("my-helper".into()), "", "下一步".into()),
            DialogAction::SkillDescription(_) => ("Skill 描述".into(), "一句话说明这个 Skill 做什么（可留空）".into(), Some("简短描述".into()), "", "创建".into()),
            DialogAction::RemoveMcp(name) => ("提示".into(), format!("移除 MCP {name}？"), None, "", "确定".into()),
            DialogAction::UninstallPlugin(name) => ("提示".into(), format!("卸载 {name}？"), None, "", "确定".into()),
        };
        let input = placeholder.map(|placeholder| cx.new(|cx| {
            let mut input = TextInput::new(placeholder, true, cx);
            if project { input = input.max_length(80); }
            input.set_text(default_value.to_string(), cx);
            input
        }));
        let subscription = input.as_ref().map(|input| cx.subscribe(input, |shell, _, event, cx| {
            if let DraftEvent::Submit(value) = event { shell.accept_dialog(Some(value.to_string()), cx); }
        }));
        self.dialog = Some(AppDialog { action, title, message, ok, error: String::new(), input, focus_pending: true, choosing_folder: false,
            focus: cx.focus_handle(), create_focus: project.then(|| cx.focus_handle()), _subscription: subscription });
        cx.notify();
    }

    fn create_memory_entry(&mut self, body: &str, kind: &str, category: &str, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.memory_enabled { library::set_memory_enabled(true)?; self.memory_enabled = true; }
        let id = library::save_note(None, "", body, kind, category)?;
        self.memory_filter = kind.into();
        if self.refresh_memory() {
            self.edit_memory(self.notes.iter().position(|note| note.id == id), kind, cx);
            self.memory_message = self.t("page.memory.saved");
        }
        Ok(())
    }

    fn accept_dialog(&mut self, submitted: Option<String>, cx: &mut Context<Self>) {
        if self.pending_project.is_some() || self.dialog.as_ref().is_some_and(|dialog| dialog.choosing_folder) { return; }
        let Some(mut dialog) = self.dialog.take() else { return; };
        let value = submitted.unwrap_or_else(|| dialog.input.as_ref().map(|input| input.read(cx).text().to_string()).unwrap_or_default());
        let result = match &dialog.action {
            DialogAction::NewProject => self.create_project_session(&value, cx),
            DialogAction::RenameProject(key, _) => {
                if value.trim().is_empty() { Ok(()) } else {
                    let mut projects = self.settings.projects.clone(); let mut links = self.settings.session_projects.clone();
                    projects::rename_named(&mut projects, &mut links, key, &value, &self.sessions_for_key(key))
                        .and_then(|id| self.remember_project(&mut projects, &links, &id))
                }
            }
            DialogAction::RenameSession(id, _) => {
                if value.trim().is_empty() { Ok(()) } else {
                    let result = self.sessions.iter().find(|session| &session.id == id).ok_or_else(|| "找不到这个会话".to_string())
                        .and_then(|session| desktop::rename_session_title(&session.dir, value.trim()));
                    if result.is_ok() { if let Some(session) = self.sessions.iter_mut().find(|session| &session.id == id) {
                        session.title = value.trim().into(); session.summary = session.title.clone();
                    } }
                    result
                }
            }
            DialogAction::DeleteSession(id, _) => self.delete_session(id, cx),
            DialogAction::Setup => desktop::save_display_setting("setupDismissed", true.into()).map(|_| self.settings.setup_dismissed = true),
            DialogAction::UpdateCli(check) => self.install_cli_update(check.clone(), cx),
            DialogAction::EnableExperience => {
                if self.set_experience_memory(true) { self.open_dialog(DialogAction::MemoryBody(true), cx); Ok(()) }
                else { Err(self.memory_error.clone()) }
            }
            DialogAction::MemoryBody(experience) => {
                if value.trim().is_empty() { Ok(()) }
                else if *experience { self.open_dialog(DialogAction::MemoryCategory(value.trim().into()), cx); Ok(()) }
                else { self.create_memory_entry(value.trim(), "note", "other", cx) }
            }
            DialogAction::MemoryCategory(body) => self.create_memory_entry(body, "experience", value.trim(), cx),
            DialogAction::DeleteMemory(id) => library::delete_note(id).map(|_| {
                self.memory_form = None; self.note_at = None; self.refresh_memory(); self.memory_message = self.t("page.memory.deleted");
            }),
            DialogAction::SkillName => {
                if !value.trim().is_empty() { self.open_dialog(DialogAction::SkillDescription(value.trim().into()), cx); }
                Ok(())
            }
            DialogAction::SkillDescription(name) => library::create_skill_from_description(name, &value).map(|file| {
                self.refresh_skills();
                if let Some(index) = self.skills.iter().position(|skill| skill.file == file) { self.edit_skill(Some(index), cx); }
            }),
            DialogAction::RemoveMcp(name) => { self.remove_mcp(name.clone(), cx); Ok(()) }
            DialogAction::UninstallPlugin(name) => { self.execute_plugin_command("uninstall", name.clone(), cx); Ok(()) }
        };
        if let Err(error) = result {
            dialog.error = error;
            if matches!(dialog.action, DialogAction::NewProject) { dialog.focus_pending = true; }
            if let Some(input) = &dialog.input { input.update(cx, |input, cx| input.set_text(value, cx)); }
            self.dialog = Some(dialog);
        } else if self.pending_project.is_some() {
            dialog.error.clear();
            if let Some(input) = &dialog.input { input.update(cx, |input, cx| input.set_text(value, cx)); }
            self.dialog = Some(dialog);
        }
        cx.notify();
    }

    pub(super) fn cancel_dialog(&mut self, cx: &mut Context<Self>) {
        if self.pending_project.is_some() || self.dialog.as_ref().is_some_and(|dialog| dialog.choosing_folder) { return; }
        // The existing app treats cancelling these optional second prompts as their defaults.
        if let Some(action) = self.dialog.as_ref().map(|dialog| dialog.action.clone()) {
            match action {
                DialogAction::MemoryCategory(_) => { self.accept_dialog(Some("other".into()), cx); return; }
                DialogAction::SkillDescription(_) => { self.accept_dialog(Some(String::new()), cx); return; }
                _ => {}
            }
        }
        self.dialog = None; self.project_draft = None; cx.notify();
    }

    pub(super) fn finish_project_picker(&mut self, error: Option<String>) {
        let Some(dialog) = self.dialog.as_mut().filter(|dialog| matches!(dialog.action, DialogAction::NewProject)) else { return; };
        if let Some(error) = error {
            dialog.error = error;
            dialog.focus_pending = true;
        } else {
            self.dialog = None;
            self.project_draft = None;
        }
    }

    pub(super) fn clear_project_picker_error(&mut self) {
        if let Some(dialog) = self.dialog.as_mut().filter(|dialog| matches!(dialog.action, DialogAction::NewProject)) {
            dialog.error.clear();
        }
    }

    pub(super) fn move_project_dialog_focus(&self, reverse: bool, window: &mut gpui::Window, cx: &Context<Self>) -> bool {
        let Some((dialog, first, last)) = self.dialog.as_ref().and_then(|dialog| {
            Some((dialog, &dialog.input.as_ref()?.read(cx).focus_handle, dialog.create_focus.as_ref()?))
        }) else { return false; };
        if self.pending_project.is_some() { return true; }
        if reverse && first.is_focused(window) {
            window.focus(last);
        } else if !dialog.focus.contains_focused(window, cx) || (!reverse && last.is_focused(window)) {
            window.focus(first);
        } else if reverse {
            window.focus_prev();
        } else {
            window.focus_next();
        }
        true
    }

    fn new_chat_dialog_card(&self, dialog: &AppDialog, window: &gpui::Window, cx: &mut Context<Self>) -> AnyElement {
        let color = self.paint();
        let dark = self.is_dark();
        let controls = div().id("new-chat-fields").px(px(22.))
            .min_h_0().overflow_y_scroll()
            .child(div().mb(px(14.)).text_size(px(13.)).line_height(relative(1.5))
                .text_color(rgb(if dark { color.muted } else { 0x111113 })).child(dialog.message.clone()))
            .child(div().mb(px(6.)).text_size(px(12.)).text_color(rgb(color.muted)).child(self.t("project.name")))
            .when_some(dialog.input.clone(), |body, input| {
                let focused = input.read(cx).focus_handle.is_focused(window);
                body.child(div().px(px(6.)).py(px(3.)).mb(px(12.)).rounded(px(10.)).bg(rgb(color.card))
                    .border_1().border_color(rgb(color.line))
                    .when(focused, |field| field.shadow(vec![BoxShadow { color: hsla(0., 0., if dark { 1. } else { 0. }, 0.72),
                        offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(2.) }]))
                    .child(input))
            })
            .child(self.project_picker_controls(cx))
            .when(!dialog.error.is_empty(), |body| body.child(div().mb(px(12.)).text_size(px(12.)).text_color(rgb(color.err)).child(dialog.error.clone())));
        div().id("app-modal-card").debug_selector(|| "new-chat-card".into())
            .tab_group().w(px(520.)).max_w(relative(0.94)).max_h(relative(0.94))
            .flex().flex_col().overflow_hidden().rounded(px(16.)).bg(rgb(if dark { color.card } else { 0xffffff }))
            .border_1().border_color(rgb(if dark { color.line } else { 0xb8b8be }))
            .shadow(vec![BoxShadow { color: hsla(0., 0., 0., if dark { 0.55 } else { 0.12 }),
                offset: point(px(0.), px(if dark { 24. } else { 16. })), blur_radius: px(if dark { 64. } else { 40. }), spread_radius: px(0.) }])
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(div().flex_shrink_0().px(px(22.)).pt(px(20.)).pb(px(8.)).text_size(px(16.)).font_weight(FontWeight(650.)).child(dialog.title.clone()))
            .child(controls)
            .child(div().flex().flex_shrink_0().items_center().justify_end().gap(px(8.)).px(px(22.)).pb(px(16.))
                .child(self.page_button("app-modal-cancel", self.t("project.cancel"), false, cx, |shell, cx| shell.cancel_dialog(cx)))
                .when_some(dialog.create_focus.as_ref(), |row, focus| row.child(
                    div().id("app-modal-ok").track_focus(focus).tab_index(0).px(px(12.)).py(px(6.)).rounded(px(8.))
                        .border_1().border_color(rgb(color.line)).text_size(px(13.)).cursor_pointer().bg(rgb(color.ink)).text_color(rgb(color.on_ink))
                        .child(dialog.ok.clone()).on_click(cx.listener(|shell, _, _, cx| shell.accept_dialog(None, cx))))))
            .into_any_element()
    }

    pub(super) fn dialog_layer(&self, window: &gpui::Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.dialog.as_ref()?;
        if self.pending_project.is_some() { return None; }
        let project = matches!(dialog.action, DialogAction::NewProject);
        let p = self.paint();
        Some(div().id("app-modal").absolute().top_0().left_0().size_full().flex().items_center().justify_center()
            .bg(rgba(if project { 0x0000008c } else { 0x00000066 })).occlude()
            .track_focus(&dialog.focus).key_context(if project { "NewProjectDialog" } else { "AppDialog" })
            .on_action(cx.listener(|shell, _: &ConfirmDialog, _, cx| shell.accept_dialog(None, cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(!project, |layer| layer.on_click(cx.listener(|shell, _, _, cx| shell.cancel_dialog(cx))))
            .child(if project {
                self.new_chat_dialog_card(dialog, window, cx)
            } else { div().id("app-modal-card").w(px(440.)).max_w(relative(0.9)).p(px(24.)).rounded(px(12.)).bg(rgb(p.card)).border_1().border_color(rgb(p.line))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(dialog.title.clone()))
                .child(div().mt(px(10.)).mb(px(14.)).text_size(px(13.)).text_color(rgb(p.muted)).child(dialog.message.clone()))
                .when_some(dialog.input.clone(), |panel, input| panel.child(div().p(px(4.)).rounded(px(8.)).border_1().border_color(rgb(p.line)).child(input)))
                .when(matches!(dialog.action, DialogAction::Setup), |panel| panel.child(self.setup_checks(cx)))
                .when(!dialog.error.is_empty(), |panel| panel.child(div().mt(px(8.)).text_color(rgb(p.err)).child(dialog.error.clone())))
                .child(div().mt(px(18.)).flex().justify_end().gap(px(8.))
                    .when(!matches!(dialog.action, DialogAction::Setup), |row| row.child(self.page_button("app-modal-cancel",
                        if matches!(dialog.action, DialogAction::UpdateCli(_)) { if self.zh() { "稍后" } else { "Later" } }
                        else { if self.zh() { "取消" } else { "Cancel" } }.into(), false, cx, |shell, cx| shell.cancel_dialog(cx))))
                    .child(self.page_button("app-modal-ok", dialog.ok.clone(), true, cx, |shell, cx| shell.accept_dialog(None, cx)))).into_any_element() })
            .into_any_element())
    }

    pub(super) fn refresh_skills(&mut self) {
        let cwd = self.active().map(|session| session.cwd.clone());
        self.skills = library::load_skills(cwd.as_deref().map(Path::new));
        if let Some(skill) = self.skill_form.as_ref().and_then(|form| form.skill.as_ref()) {
            if !self.skills.iter().any(|entry| entry.file == skill.file) { self.skill_form = None; }
        }
    }

    pub(super) fn skills_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.paint();
        let actions = vec![
            self.page_button("btn-skill-refresh", self.t("common.refresh"), false, cx, |shell, cx| { shell.refresh_skills(); cx.notify(); }),
            self.page_button("btn-skill-create", self.t("common.create"), true, cx, |shell, cx| shell.open_dialog(DialogAction::SkillName, cx)),
        ];
        let cards = self.skills.iter().enumerate().map(|(index, skill)| {
            let on = self.skill_form.as_ref().and_then(|form| form.skill.as_ref()).is_some_and(|selected| selected.file == skill.file);
            div().id(SharedString::from(format!("skill-entry-{index}"))).tab_index(0).p(px(12.)).rounded(px(12.)).cursor_pointer()
                .border_1().border_color(rgba(0)).hover(|card| card.bg(rgb(p.hover)))
                .when(on, |card| card.bg(rgb(p.active)).border_color(rgb(p.line)))
                .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(skill.name.clone()))
                .child(div().mt(px(4.)).text_size(px(12.5)).line_height(px(19.)).line_clamp(2).text_color(rgb(p.muted)).child(skill.description.clone()))
                .child(div().mt(px(6.)).flex().child(self.library_badge(skill.scope.clone())))
                .on_click(cx.listener(move |shell, _, _, cx| shell.edit_skill(Some(index), cx))).into_any_element()
        }).collect::<Vec<_>>();
        let mut detail = div().id("skill-detail").flex().flex_col().flex_1().min_w_0().min_h_0().overflow_hidden().px(px(20.)).py(px(18.))
            .rounded(px(8.)).border_1().border_color(rgb(p.line)).bg(rgb(p.card));
        if let Some(form) = &self.skill_form {
            if let Some(skill) = &form.skill {
                let name = skill.name.clone(); let dir = skill.file.parent().unwrap_or(Path::new(".")).to_path_buf(); let file = skill.file.clone();
                detail = detail.child(div().flex_shrink_0().text_size(px(17.)).font_weight(FontWeight::BOLD).child(skill.name.clone()))
                    .child(div().flex_shrink_0().mt(px(4.)).text_size(px(12.5)).text_color(rgb(p.dim)).child(format!("{} · {}", skill.scope, if skill.description.is_empty() { dir.display().to_string() } else { skill.description.clone() })))
                    .child(div().flex_shrink_0().flex().flex_wrap().gap(px(8.)).my(px(12.))
                        .child(self.page_button("skill-run", "在当前对话调用".into(), true, cx, move |shell, cx| shell.run_skill(&name, cx)))
                        .child(self.page_button("skill-save", "保存".into(), false, cx, |shell, cx| shell.save_skill(cx)))
                        .child(self.page_button("skill-open-dir", "打开目录".into(), false, cx, move |shell, cx| { if !open_dir(&dir) { shell.skill_message = "无法打开目录".into(); } cx.notify(); }))
                        .child(self.page_button("skill-open-file", "打开 SKILL.md".into(), false, cx, move |shell, cx| {
                            if let Err(error) = desktop::open_file(&file) { shell.skill_message = error; } cx.notify();
                        })))
                    .child(div().flex_1().min_h_0().overflow_hidden().rounded(px(8.)).border_1().border_color(rgb(p.line)).bg(rgb(p.pre)).p(px(8.)).child(form.body.clone()));
            }
        } else {
            detail = detail.child(self.library_welcome("page.skills.howtoTitle", "page.skills.howtoBody", &["auto.skill.tip1", "auto.skill.tip2", "auto.skill.tip3"]));
        }
        div().id("view-skills").debug_selector(|| "view-skills".into()).flex().flex_col().flex_1().min_w_0().min_h_0()
            .child(self.page_header(self.t("page.skills.title"), self.t("page.skills.desc"), actions))
            .child(div().flex().flex_wrap().gap(px(10.)).mx(px(24.)).mb(px(12.))
                .children((1..=3).map(|index| div().flex_1().min_w(px(160.)).px(px(12.)).py(px(10.)).rounded(px(8.)).border_1()
                    .border_color(rgb(if self.is_dark() { p.line } else { 0xd8d8de })).bg(rgb(if self.is_dark() { p.card } else { 0xf4f4f5 }))
                    .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).child(self.t(&format!("auto.skill.step{index}t"))))
                    .child(div().mt(px(4.)).text_size(px(11.5)).line_height(relative(1.4)).text_color(rgb(p.muted)).child(self.t(&format!("auto.skill.step{index}d")))))))
            .child(div().flex().flex_1().min_h_0().gap(px(14.)).px(px(24.)).pb(px(20.))
                .child(div().id("skills-list").w(px(300.)).flex_shrink_0().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(4.))
                    .p(px(8.)).rounded(px(8.)).border_1().border_color(rgb(if self.is_dark() { p.line } else { 0xd8d8de }))
                    .bg(rgb(if self.is_dark() { p.card } else { 0xffffff })).children(cards)
                    .when(self.skills.is_empty(), |list| list.child(div().p(px(18.)).text_color(rgb(p.muted)).child("未发现 Skill"))))
                .child(detail))
            .when(!self.skill_message.is_empty(), |page| page.child(div().mx(px(24.)).mb(px(10.)).text_size(px(12.)).text_color(rgb(p.muted)).child(self.skill_message.clone())))
            .into_any_element()
    }

    fn plugin_install_bar(&self, settings: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = self.paint();
        let input = if settings { &self.settings_plugin_spec } else { &self.plugin_spec }.clone();
        div().flex().items_center().gap(px(8.))
            .child(div().id(if settings { "settings-plugin-spec" } else { "plugin-install-spec" })
                .flex_1().min_w_0().px(px(8.)).py(px(5.)).rounded(px(8.)).bg(rgb(p.elev))
                .border_1().border_color(rgb(p.line)).child(input.clone()))
            .child(self.page_button(if settings { "settings-plugin-install" } else { "btn-plugin-install" },
                if self.plugin_install_pending.as_ref().and_then(|(_, input)| input.as_ref()) == Some(&input) {
                    "安装中…".into()
                } else { self.t("common.install") }, false, cx, move |shell, cx| {
                    if shell.plugin_busy { return; }
                    let spec = input.read(cx).text().trim().to_string();
                    if spec.is_empty() { return; }
                    shell.plugin_command("install", spec, cx);
                    if let Some((_, source)) = &mut shell.plugin_install_pending { *source = Some(input.clone()); }
                })).into_any_element()
    }

    pub(super) fn plugins_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.paint();
        let actions = vec![self.page_button("btn-plugin-refresh", self.t("common.refresh"), false, cx, |shell, cx| {
            shell.refresh_plugins(shell.plugin_market);
            cx.notify();
        })];
        let items = if self.plugin_market { &self.marketplace } else { &self.plugins };
        let mut cards = Vec::new();
        for (index, plugin) in items.iter().enumerate() {
            let mut actions = Vec::new();
            if self.plugin_market || plugin.status == "available" {
                let name = plugin.name.clone();
                actions.push(self.dynamic_button(format!("market-install-{index}"), "安装".into(), cx,
                    move |shell, cx| shell.plugin_command("install", name.clone(), cx)));
            } else {
                let disabled = plugin.status == "disabled";
                let name = plugin.name.clone();
                actions.push(self.dynamic_button(format!("plugin-toggle-{index}"), if disabled { "启用" } else { "禁用" }.into(), cx,
                    move |shell, cx| shell.plugin_command(if disabled { "enable" } else { "disable" }, name.clone(), cx)));
                let name = plugin.name.clone();
                actions.push(self.dynamic_button(format!("plugin-remove-{index}"), "卸载".into(), cx,
                    move |shell, cx| shell.plugin_command("uninstall", name.clone(), cx)));
            }
            let scope = if !plugin.scope.is_empty() { plugin.scope.clone() } else if self.plugin_market { "market".into() } else { "installed".into() };
            cards.push(div().px(px(2.)).pt(px(12.)).pb(px(14.)).border_b_1().border_color(rgb(p.line))
                .child(div().flex().items_center().gap(px(10.)).min_h(px(28.))
                    .child(div().flex_1().min_w_0().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(plugin.name.clone()))
                    .child(div().flex().gap(px(6.)).text_size(px(11.)).text_color(rgb(p.muted))
                        .child(div().px(px(6.)).py(px(2.)).rounded(px(5.)).bg(rgb(p.hover)).child(plugin.status.clone()))
                        .child(div().px(px(6.)).py(px(2.)).rounded(px(5.)).bg(rgb(p.hover)).child(scope)))
                    .child(div().flex().gap(px(6.)).when(self.plugin_busy, |buttons| buttons.opacity(0.5)).children(actions)))
                .child(div().mt(px(4.)).text_size(px(12.5)).line_height(px(19.)).text_color(rgb(p.muted)).child(plugin.description.clone())).into_any_element());
        }
        if cards.is_empty() && !self.plugin_busy && self.plugin_message.is_empty() {
            cards.push(div().p(px(18.)).text_color(rgb(p.muted)).child(if self.plugin_market { "市场暂无数据" }
                else { "尚未安装插件。可从市场安装，或在上方输入 git URL。" }).into_any_element());
        }
        div().id("view-plugins").debug_selector(|| "view-plugins".into()).flex().flex_col().flex_1().min_w_0().min_h_0()
            .child(self.page_header(self.t("page.plugins.title"), self.t("page.plugins.desc"), actions))
            .child(div().px(px(24.)).pb(px(12.)).child(self.plugin_install_bar(false, cx)))
            .child(div().flex().mx(px(24.)).mb(px(12.)).child(div().flex().gap(px(2.)).p(px(3.)).rounded(px(10.)).bg(rgb(p.hover))
                .children([(false, "page.plugins.installed"), (true, "page.plugins.market")].into_iter().map(|(market, label)| {
                    div().id(if market { "plugin-tab-market" } else { "plugin-tab-installed" }).px(px(12.)).py(px(5.)).rounded(px(7.))
                        .tab_index(0)
                        .cursor_pointer().text_size(px(12.5)).bg(rgb(if self.plugin_market == market { p.active } else { p.hover })).child(self.t(label))
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.plugin_market = market;
                            if market || !shell.plugin_loaded { shell.load_plugins(market); }
                            cx.notify();
                        })).into_any_element()
                }))))
            .child(div().id("plugin-page-scroll").flex_1().min_h_0().overflow_y_scroll().px(px(24.)).pb(px(20.))
                .when(!self.plugin_message.is_empty(), |body| body.child(div().py(px(12.)).text_size(px(13.)).child(self.plugin_message.clone())))
                .children(cards)).into_any_element()
    }

    pub(super) fn plugins_settings_rows(&self, rows: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        rows.push(self.setting_title(&self.t("settings.plugins")));
        rows.push(self.setting_lead(&self.t("settings.pluginsLead")));
        rows.push(self.settings_card(None, vec![self.settings_row(self.t("settings.pluginsManage"),
            self.t("settings.pluginsManageDesc"), self.page_button("settings-goto-plugins", self.t("settings.openPlugins"),
                false, cx, |shell, cx| shell.show_page(Page::Plugins, cx)))]));
        rows.push(self.settings_section("settings.pluginQuickInstall", vec![self.plugin_install_bar(true, cx)]));

        let mut entries = Vec::new();
        if self.plugin_busy && self.plugins.is_empty() {
            entries.push(self.settings_empty(if self.zh() { "加载中…" } else { "Loading…" }.into()));
        } else if !self.plugin_message.is_empty() {
            entries.push(div().child(self.plugin_message.clone()).into_any_element());
        } else if self.plugins.is_empty() {
            entries.push(self.settings_empty(if self.zh() { "尚未安装插件" } else { "No plugins installed" }.into()));
        }
        for (index, plugin) in self.plugins.iter().enumerate() {
            let name = plugin.name.clone();
            let remove = self.settings_remove_button(format!("settings-uninstall-plugin-{index}"),
                if self.zh() { "卸载" } else { "Uninstall" }.into(), cx,
                move |shell, cx| shell.plugin_command("uninstall", name.clone(), cx));
            let detail = if plugin.description.is_empty() { &plugin.status } else { &plugin.description };
            entries.push(self.settings_list_item(plugin.name.clone(), detail.clone(), remove, index + 1 == self.plugins.len()));
        }
        rows.push(self.settings_section("page.plugins.installed", entries));
    }

    pub(super) fn automation_rows(&self, rows: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let p = self.paint();
        rows.push(self.setting_title(&self.t("settings.automation")));
        rows.push(self.setting_lead(&self.t("settings.automationLead")));
        let mut cards = Vec::new();
        for (kind, title, description, button, label) in [
            ("skills", "auto.map.skillTitle", "auto.map.skillDesc", "auto-goto-skills", "auto.map.openSkills"),
            ("goal", "auto.map.goalTitle", "auto.map.goalDesc", "auto-insert-goal", "auto.map.insertGoal"),
            ("loop", "auto.map.loopTitle", "auto.map.loopDesc", "auto-insert-loop", "auto.map.insertLoop"),
            ("hooks", "auto.map.hooksTitle", "auto.map.hooksDesc", "auto-hooks-refresh", "common.refresh"),
        ] {
            cards.push(div().flex().items_center().gap(px(16.)).px(px(16.)).py(px(14.)).border_b_1().border_color(rgb(p.line))
                .child(div().flex_1().min_w_0().child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(self.t(title)))
                    .child(div().mt(px(4.)).text_size(px(12.5)).text_color(rgb(p.muted)).child(self.t(description))))
                .child(self.page_button(button, self.t(label), false, cx, move |shell, cx| match kind {
                    "skills" => shell.show_page(Page::Skills, cx),
                    "goal" => shell.insert_composer_prefix("/goal ", cx),
                    "loop" => shell.insert_composer_prefix("/loop ", cx),
                    _ => { shell.load_hooks(); cx.notify(); },
                })).into_any_element());
        }
        rows.push(div().rounded(px(10.)).border_1().border_color(rgb(p.line)).bg(rgb(p.card)).children(cards).into_any_element());
        let mut hooks = Vec::new();
        if self.hooks_loading {
            hooks.push(div().p(px(12.)).child(if self.zh() { "扫描中…" } else { "Scanning…" }).into_any_element());
        } else if self.hooks.is_empty() {
            hooks.push(div().p(px(12.)).text_color(rgb(p.muted)).child(if self.zh() {
                "未发现 Hooks\n可在 ~/.grok/hooks/ 下放置 *.json"
            } else { "No hooks found\nAdd JSON under ~/.grok/hooks/" }).into_any_element());
        } else {
            for (index, hook) in self.hooks.iter().enumerate() {
                let events = if hook.events.is_empty() { "—".into() } else { hook.events.iter().take(6).cloned().collect::<Vec<_>>().join(", ") };
                let path = hook.path.display().to_string();
                hooks.push(div().id(SharedString::from(format!("hook-{index}"))).py(px(10.)).border_b_1().border_color(rgb(p.line))
                    .child(div().font_weight(FontWeight::BOLD).child(hook.name.clone()))
                    .child(div().id(SharedString::from(format!("hook-meta-{index}"))).mt(px(3.)).text_size(px(12.)).text_color(rgb(p.muted))
                        .tooltip(move |_, cx| cx.new(|_| PathTooltip(path.clone())).into())
                        .child(format!("{}{} · {events}", hook.scope, if hook.compat { " · compat" } else { "" }))).into_any_element());
            }
        }
        hooks.insert(0, div().mb(px(12.)).text_size(px(12.5)).text_color(rgb(p.muted))
            .child(self.t("auto.hooks.listLead")).into_any_element());
        rows.push(div().mt(px(14.)).child(self.settings_section("auto.hooks.listTitle", hooks)).into_any_element());
    }

    pub(super) fn memory_settings_rows(&self, rows: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let p = self.paint();
        rows.push(self.setting_title(&self.t("settings.memory")));
        rows.push(self.setting_lead(&self.t("settings.memoryLead")));
        let enabled = self.settings_form.memory.unwrap_or(self.memory_enabled);
        rows.push(self.settings_card(None, vec![
            self.settings_row(self.t("settings.memoryEnable"), self.t("settings.memoryEnableDesc"),
                self.page_toggle("set-memory", String::new(), enabled, cx, move |shell, cx| {
                    shell.settings_form.memory = Some(!enabled);
                    cx.notify();
                })),
            self.settings_row(self.t("settings.experienceEnable"), self.t("settings.experienceEnableDesc"),
                self.page_toggle("set-experience-memory", String::new(), self.settings.experience_memory, cx,
                    |shell, cx| { shell.set_experience_memory(!shell.settings.experience_memory); cx.notify(); })),
        ]));
        rows.push(div().flex().child(self.page_button("settings-goto-memory", self.t("settings.openMemory"), false,
            cx, |shell, cx| shell.show_page(Page::Memory, cx))).into_any_element());
        if !self.memory_error.is_empty() { rows.push(div().text_color(rgb(p.err)).child(self.memory_error.clone()).into_any_element()); }
    }

    pub(super) fn skills_settings_rows(&self, rows: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let p = self.paint();
        rows.push(self.setting_title(&self.t("settings.skills")));
        rows.push(self.setting_lead(&self.t("settings.skillsLead")));
        rows.push(self.settings_card(None, vec![self.settings_row(self.t("settings.skillsManage"),
            self.t("settings.skillsManageDesc"), self.page_button("settings-goto-skills", self.t("settings.openSkills"), false,
                cx, |shell, cx| shell.show_page(Page::Skills, cx)))]));
        let mut entries = Vec::new();
        for (index, skill) in self.skills.iter().take(12).enumerate() {
            let name = skill.name.clone();
            let run = self.dynamic_button(format!("settings-run-skill-{index}"), if self.zh() { "调用" } else { "Run" }.into(),
                cx, move |shell, cx| shell.run_skill(&name, cx));
            let detail = if skill.description.is_empty() { &skill.scope } else { &skill.description };
            entries.push(self.settings_list_item(skill.name.clone(), detail.clone(), run, index + 1 == self.skills.len()));
        }
        if entries.is_empty() {
            entries.push(self.settings_empty(if self.zh() {
                "未发现 Skills\n可在侧栏 Skills 页新建，或放入 ~/.grok/skills"
            } else { "No skills found\nCreate one on the Skills page, or add files under ~/.grok/skills" }.into()));
        }
        if self.skills.len() > 12 {
            entries.push(div().text_size(px(12.)).text_color(rgb(p.muted)).child(if self.zh() {
                format!("另有 {} 个 · 在侧栏 Skills 查看全部", self.skills.len() - 12)
            } else { format!("{} more · see all on the Skills page", self.skills.len() - 12) }).into_any_element());
        }
        rows.push(self.settings_section("settings.skillsSummary", entries));
    }
}
