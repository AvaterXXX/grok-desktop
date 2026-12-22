use super::*;
use crate::updates;

pub(super) struct Environment {
    pub checked_setup: bool,
    pub setup_pending: bool,
    pub checking: bool,
    pub installing: bool,
    pub description: Notice,
    pub release: Option<updates::Release>,
    pub cli_offer: Option<updates::CliUpdate>,
    pub check_at: Option<std::time::Instant>,
}
impl Default for Environment {
    fn default() -> Self { Self { checked_setup: false, setup_pending: false, checking: false, installing: false,
        description: Notice::default(), release: None, cli_offer: None,
        check_at: Some(std::time::Instant::now() + std::time::Duration::from_secs(6)) } }
}

impl Shell {
    pub(super) fn environment_tick(&mut self, cx: &mut Context<Self>) {
        if self.environment.check_at.is_some_and(|at| std::time::Instant::now() >= at) && !self.cli_loading {
            self.environment.check_at = None;
            if self.settings.general.check_updates { self.check_updates(false, cx); }
        }
        if self.dialog.is_none() && self.file_sheet.is_none() && self.lightbox.is_none() && !self.cli_loading {
            if self.environment.setup_pending {
                self.environment.setup_pending = false; self.open_dialog(DialogAction::Setup, cx);
            } else if !self.creating_session && !self.runs.values().any(|run| run.sending()) {
                if let Some(check) = self.environment.cli_offer.take() { self.open_dialog(DialogAction::UpdateCli(check), cx); }
            }
        }
    }

    pub(super) fn check_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.environment.checking || self.environment.installing { return; }
        self.environment.checking = true;
        if manual { self.environment.description = Notice::Key("update.checking"); }
        let tx = self.startup_tx.clone();
        let proxy = self.settings.active_proxy();
        let cli = PathBuf::from(&self.cli.path);
        let cwd = self.integration_cwd();
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let desktop = updates::check_desktop(proxy.as_deref());
            let cli = updates::check_cli(&cli, &cwd, proxy.as_deref());
            crate::diagnostics::record("update:check", desktop.is_ok(), started.elapsed().as_millis() as u64);
            let _ = tx.send(StartupEvent::Updates { manual, desktop, cli });
        }); cx.notify();
    }

    pub(super) fn finish_updates(&mut self, manual: bool, desktop: Result<updates::Release, String>, cli: Result<updates::CliUpdate, String>) {
        self.environment.checking = false;
        match desktop {
            Ok(release) if release.has_update => {
                self.environment.description = Notice::Fields("update.found", vec![("latest", release.latest.clone()), ("current", release.current.clone())]);
                self.environment.release = Some(release);
            }
            Ok(release) if manual => self.environment.description = Notice::Fields("update.latest", vec![("current", release.current)]),
            Err(error) if manual => self.environment.description = Notice::Fields("update.fail", vec![("error", error)]),
            _ => {}
        }
        if let Ok(check) = cli { if check.has_update { self.environment.cli_offer = Some(check); } }
    }

    pub(super) fn install_cli_update(&mut self, check: updates::CliUpdate, cx: &mut Context<Self>) -> Result<(), String> {
        if self.environment.installing { return Ok(()); }
        if self.creating_session || self.runs.values().any(|run| run.sending()) {
            self.environment.cli_offer = Some(check); return Ok(());
        }
        self.persist_runtime()?;
        self.flush_drafts(true);
        if !self.dirty_drafts.is_empty() { return Err(self.status.render(&self.settings.locale)); }
        for run in self.runs.values_mut() { run.cancel_runtime(); }
        let shutdowns: Vec<_> = self.runs.values_mut().filter_map(|run| run.worker.take()).collect();
        self.environment.installing = true;
        self.environment.description = Notice::Key("env.updating");
        let (tx, cli, cwd, proxy) = (self.startup_tx.clone(), PathBuf::from(&self.cli.path), self.integration_cwd(), self.settings.active_proxy());
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            for shutdown in shutdowns { let _ = shutdown.join(); }
            let result = updates::install_cli(&check, &cli, &cwd, proxy.as_deref());
            crate::diagnostics::record("update:install", result.is_ok(), started.elapsed().as_millis() as u64);
            let _ = tx.send(StartupEvent::CliInstalled(result));
        }); cx.notify(); Ok(())
    }

    pub(super) fn export_diagnostics(&mut self, cx: &mut Context<Self>) {
        let data = crate::diagnostics::report(&self.settings, self.sessions.len(), self.runs.values().filter(|run| run.agent.is_some()).count(),
            self.runs.values().filter(|run| run.sending()).count());
        let name = format!("grok-desktop-diagnostics-{}.json", chrono::Utc::now().format("%Y-%m-%dT%H-%M-%S"));
        let selection = cx.prompt_for_new_path(&crate::paths::grok_home(), Some(&name));
        let tx = self.startup_tx.clone();
        cx.spawn(async move |_, _| {
            match selection.await {
                Ok(Ok(Some(path))) => { std::thread::spawn(move || {
                    let result = crate::file_store::write_atomic(&path, format!("{data:#}\n").as_bytes()).map(|_| ()).map_err(|error| error.to_string());
                    crate::diagnostics::record("diagnostics:exported", result.is_ok(), 0);
                    let _ = tx.send(StartupEvent::DiagnosticsExported(result));
                }); }
                Ok(Err(error)) => { let _ = tx.send(StartupEvent::DiagnosticsExported(Err(error.to_string()))); }
                _ => {}
            }
        }).detach();
    }

    fn cli_detail(&self) -> String {
        if !self.cli.exists { return self.t("env.cliMissing"); }
        format!("{}{}", self.cli.path, if self.cli.version.is_empty() { String::new() } else { format!(" · {}", self.cli.version) })
    }
    fn login_detail(&self) -> String {
        self.t(if self.cli.logged_in { "env.loginYes" } else { "env.loginNo" })
    }
    fn environment_hint(&self, setup: bool) -> String {
        if self.cli.exists && self.cli.logged_in { return self.t(if setup { "env.readySetup" } else { "env.readyChat" }); }
        let mut lines = Vec::new();
        if !self.cli.exists { lines.push(self.t("env.installHint")); }
        if !self.cli.logged_in { lines.push(self.t("env.loginHint")); }
        lines.join("\n")
    }
    fn health_item(&self, label: String, detail: String, ok: bool) -> AnyElement {
        let p = self.paint();
        div().flex().w_full().min_w_0().gap(px(10.)).py(px(10.))
            .child(div().mt(px(6.)).size(px(7.)).flex_shrink_0().rounded_full().bg(rgb(if ok { p.ok } else { p.warn })))
            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.))
                .child(div().text_size(px(13.5)).line_height(px(20.)).font_weight(FontWeight::SEMIBOLD).child(label))
                .child(div().text_size(px(12.5)).line_height(px(20.)).whitespace_normal()
                    .text_color(rgb(p.muted)).child(detail))).into_any_element()
    }
    pub(super) fn setup_checks(&self, cx: &mut Context<Self>) -> AnyElement {
        div().child(self.health_item("Grok CLI".into(), self.cli_detail(), self.cli.exists))
            .child(self.health_item(self.t("settings.cliHealthLogin"), self.login_detail(), self.cli.logged_in))
            .child(div().mt(px(12.)).text_size(px(12.5)).child(self.environment_hint(true)))
            .child(div().mt(px(18.)).flex().gap(px(8.))
                .child(self.page_button("setup-recheck", self.t("setup.recheck"), false, cx, |shell, cx| { shell.refresh_cli(); cx.notify(); }))
                .child(self.page_button("setup-open-cli-doc", self.t("setup.cliDoc"), false, cx, |_, cx| cx.open_url("https://x.ai/cli"))))
            .into_any_element()
    }
    fn external_button(&self, id: &'static str, label: String, url: &'static str, cx: &mut Context<Self>) -> AnyElement {
        self.page_button(id, label, false, cx, move |_, cx| cx.open_url(url))
    }

    pub(super) fn about_rows(&self, rows: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        rows.push(self.setting_title(&self.t("settings.about")));
        rows.push(self.setting_lead(&self.t("settings.aboutLead")));
        rows.push(self.developer_card(cx));
        rows.push(self.cli_health_card(cx));

        let paint = self.paint();
        let paths = [
            ("Desktop", updates::desktop_version().to_string()),
            ("GROK_HOME", self.cli.home.clone()),
            ("CLI", self.cli.path.clone()),
            ("config.toml", crate::paths::grok_home().join("config.toml").display().to_string()),
        ];
        rows.push(self.settings_card(None, paths.into_iter().map(|(label, value)| {
            div().flex().flex_col().min_w_0().px(px(18.)).py(px(12.)).gap(px(6.))
                .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).child(label))
                .child(div().debug_selector(|| format!("environment-path-{label}"))
                    .min_w_0().p(px(8.)).rounded(px(7.)).bg(rgb(paint.pre))
                    .font_family("Consolas").text_size(px(12.)).line_height(px(19.))
                    .text_color(rgb(paint.muted)).whitespace_normal()
                    .child(if value.is_empty() { "—".into() } else { value }))
                .into_any_element()
        }).collect()));

        let check = self.page_button("btn-check-update", self.t("settings.checkUpdateBtn"), false, cx, |shell, cx| shell.check_updates(true, cx));
        let diagnose = self.page_button("btn-run-diagnose", self.t("settings.diagnoseBtn"), false, cx, |shell, cx| {
            shell.refresh_cli(); shell.open_dialog(DialogAction::Setup, cx);
        });
        let export = self.page_button("btn-export-diagnostics", self.t("settings.exportDiagnosticsBtn"), false, cx, |shell, cx| shell.export_diagnostics(cx));
        rows.push(self.settings_card(None, vec![
            self.settings_row(self.t("settings.checkUpdate"), if self.environment.description.is_empty() { self.t("settings.checkUpdateDesc") } else { self.environment.description.render(&self.settings.locale) }, check),
            self.settings_row(self.t("settings.diagnose"), self.t("settings.diagnoseDesc"), diagnose),
            self.settings_row(self.t("settings.exportDiagnostics"), self.t("settings.exportDiagnosticsDesc"), export)]));
        let mut shortcuts = Vec::new();
        for (id, key, command) in [("btn-run-usage", "usage", "/usage"), ("btn-run-context", "context", "/context"),
            ("btn-run-compact", "compact", "/compact"), ("btn-run-session-info", "sessionInfo", "/session-info")] {
            let button = self.page_button(id, command.into(), false, cx, move |shell, cx| {
                shell.page = Page::Chat;
                let draft = shell.composer.read(cx).text().to_string();
                let images = std::mem::take(&mut shell.pending_images); let files = std::mem::take(&mut shell.pending_files);
                shell.dispatch_prompt(command.into(), cx);
                shell.put_composer(draft, cx);
                shell.pending_images = images; shell.pending_files = files; cx.notify();
            });
            shortcuts.push(self.settings_row(self.t(&format!("settings.{key}")), self.t(&format!("settings.{key}Desc")), button));
        }
        rows.push(self.settings_card(None, shortcuts));
    }

    fn developer_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let paint = self.paint();
        let link_color = if self.is_dark() { 0xa5b4fc } else { 0x3152bc };
        self.settings_surface().debug_selector(|| "environment-developer".into())
            .child(div().flex().items_start().gap(px(14.)).p(px(18.))
                .child(div().size(px(48.)).flex_shrink_0().rounded_full().bg(rgb(0x202025))
                    .flex().items_center().justify_center().child(img(crate::app_icon::github_mark()).size(px(26.))))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.))
                    .child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).child("Grok Desktop"))
                    .child(div().id("dev-github-profile").tab_index(0).font_family("Consolas")
                        .text_size(px(13.)).text_color(rgb(link_color)).cursor_pointer().child("@AvaterXXX")
                        .on_click(|_, _, cx| cx.open_url("https://github.com/AvaterXXX")))
                    .child(div().text_size(px(12.5)).line_height(relative(1.5)).whitespace_normal()
                        .text_color(rgb(paint.muted)).child(self.t("developer.thanks")))))
            .child(div().flex().flex_wrap().gap(px(8.)).px(px(18.)).pb(px(14.))
                .child(self.external_button("btn-dev-feedback", format!("💬 {}", self.t("developer.feedback")),
                    "https://github.com/AvaterXXX/grok-desktop/issues", cx)))
            .children([
                ("btn-dev-repo", "developer.repo", "AvaterXXX/grok-desktop", "https://github.com/AvaterXXX/grok-desktop"),
                ("btn-dev-releases", "developer.releases", "Releases", updates::RELEASES),
            ].into_iter().map(|(id, label, detail, url)| {
                div().id(id).tab_index(0).flex().flex_wrap().items_center().justify_between()
                    .gap(px(8.)).px(px(18.)).py(px(11.)).border_t_1().border_color(rgb(paint.line))
                    .cursor_pointer().hover(|row| row.bg(rgb(paint.hover)))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(self.t(label)))
                    .child(div().min_w_0().font_family("Consolas").text_size(px(12.))
                        .text_color(rgb(paint.muted)).whitespace_normal().child(detail))
                    .on_click(move |_, _, cx| cx.open_url(url))
            }))
            .into_any_element()
    }

    fn cli_health_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let paint = self.paint();
        let (status_key, description_key, color) = if self.cli_loading {
            ("update.checking", "settings.cliHealthDesc", paint.dim)
        } else if !self.cli.exists {
            ("settings.cliHealthBad", "env.installHint", paint.err)
        } else if !self.cli.logged_in {
            ("settings.cliHealthWarn", "env.loginHint", paint.warn)
        } else {
            ("settings.cliHealthOk", "settings.cliHealthDesc", paint.ok)
        };
        let checks = [
            self.health_item(self.t("settings.cliHealthCli"), self.cli_detail(), self.cli.exists),
            self.health_item(self.t("settings.cliHealthLogin"), self.login_detail(), self.cli.logged_in),
            self.health_item(self.t("settings.cliHealthDesktop"), format!("v{}", updates::desktop_version()), true),
        ];
        self.settings_surface().debug_selector(|| "environment-health".into()).p(px(18.)).gap(px(14.))
            .child(div().flex().flex_wrap().items_start().gap(px(10.))
                .child(div().flex_1().flex_basis(px(180.)).min_w_0()
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(self.t("settings.cliHealth")))
                    .child(div().mt(px(4.)).text_size(px(12.5)).text_color(rgb(paint.muted))
                        .whitespace_normal().child(self.t(description_key))))
                .child(div().px(px(9.)).py(px(4.)).text_size(px(11.5)).rounded_full()
                    .border_1().border_color(rgb(paint.line)).bg(rgb(paint.pre))
                    .text_color(rgb(color)).child(self.t(status_key))))
            .child(div().flex().flex_col().rounded(px(8.)).border_1().border_color(rgb(paint.line))
                .bg(rgb(paint.pre)).children(checks.into_iter().enumerate().map(|(index, item)| {
                    div().px(px(12.)).when(index > 0, |row| row.border_t_1().border_color(rgb(paint.line))).child(item)
                })))
            .child(div().text_size(px(12.5)).line_height(relative(1.5)).text_color(rgb(paint.muted))
                .whitespace_normal().child(self.environment_hint(false)))
            .child(div().flex().flex_wrap().gap(px(8.))
                .child(self.page_button("btn-health-recheck", self.t("settings.cliHealthRecheck"), true, cx, |shell, cx| {
                    shell.refresh_cli();
                    cx.notify();
                }))
                .child(self.external_button("btn-health-cli-doc", self.t("setup.cliDoc"), "https://x.ai/cli", cx))
                .child(self.page_button("btn-health-copy-path", self.t("settings.cliHealthCopy"), false, cx, |shell, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(shell.cli.path.clone()));
                })))
            .into_any_element()
    }

    pub(super) fn update_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let release = self.environment.release.as_ref()?;
        let url = release.url.clone();
        Some(div().id("update-banner").flex().items_center().gap(px(12.)).px(px(20.)).py(px(10.)).bg(rgb(self.paint().card))
            .child(div().flex_1().child(self.t("update.found").replace("{latest}", &release.latest).replace("{current}", &release.current)))
            .child(self.page_button("update-banner-open", self.t("update.view"), true, cx, move |_, cx| cx.open_url(&url)))
            .child(self.page_button("update-banner-dismiss", self.t("update.dismiss"), false, cx, |shell, cx| { shell.environment.release = None; cx.notify(); }))
            .into_any_element())
    }
}
