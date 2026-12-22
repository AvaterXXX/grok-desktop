use super::*;

pub(super) struct SettingsForm {
    pub general: desktop::GeneralSettings,
    pub memory: Option<bool>,
    pub model: String,
    pub mode: String,
    pub yolo: bool,
}

impl SettingsForm {
    pub fn new(settings: &DesktopSettings, config: &crate::cli_config::Summary) -> Self {
        Self { general: settings.general, memory: None, model: config.default_model.clone(),
            mode: settings.access_mode.clone(), yolo: config.yolo }
    }
}

impl Shell {
    pub(super) fn profile_rows(&self, rows: &mut Vec<AnyElement>, width: f32, cx: &mut Context<Self>) {
        rows.push(self.setting_title(&self.t("settings.profile")));
        rows.push(self.setting_lead(&self.t("settings.profileLead")));
        let logged = self.account.logged_in || self.cli.logged_in;
        let login = if self.cli_loading { if self.zh() { "检测中…" } else { "Checking…" } }
            else if logged { if self.zh() { "已登录" } else { "Signed in" } } else if self.zh() { "未登录" } else { "Not signed in" };
        let email = if self.account.email.is_empty() { "—" } else { &self.account.email };
        let name = if !self.account.name.is_empty() { self.account.name.as_str() }
            else if !self.account.user_id.is_empty() { self.account.user_id.as_str() } else { "—" };
        let tier = self.settings.usage.as_ref().map(|usage| usage.subscription_tier.as_str()).filter(|tier| !tier.is_empty()).unwrap_or("—");
        rows.push(self.settings_card(Some(self.t("settings.profileAccount")), vec![
            self.profile_stack(&self.t("settings.profileLogin"), login),
            self.profile_stack(&self.t("settings.profileEmail"), email),
            self.profile_stack(&self.t("settings.profileName"), name),
            self.profile_stack(&self.t("settings.profilePlan"), tier),
        ]));
        rows.push(self.settings_surface().debug_selector(|| "profile-usage".into()).p(px(18.)).gap(px(14.))
            .child(div()
                .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(self.t("usage.dailyTitle")))
                .child(div().text_size(px(12.5)).text_color(rgb(self.paint().muted)).child(self.t("usage.dailyLead"))))
            .child(self.usage_kpis()).child(self.usage_activity((width - 38.).max(0.), cx)).into_any_element());
        rows.push(self.settings_card(Some(self.t("settings.profileChat")), vec![self.nickname_row(), self.avatar_row(cx)]));
    }

    pub(super) fn appearance_rows(&self, rows: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let p = self.paint();
        rows.push(self.setting_title(&self.t("settings.appearance")));
        rows.push(self.setting_lead(&self.t("settings.appearanceLead")));
        let workspace = self.select_field("nativeWorkspaceTheme", self.settings.workspace_theme.id(), WorkspaceTheme::ALL.into_iter()
            .map(|theme| (theme.id().into(), self.t(&format!("workspace.theme.{}", theme.id())))).collect(), cx);
        let mut appearance = vec![self.settings_row(self.t("workspace.title"), self.t("workspace.description"), workspace)];
        if self.settings.workspace_theme == WorkspaceTheme::Classic {
            appearance.extend(self.classic_color_rows(cx));
        } else {
            appearance.push(self.palette_choices(true, cx));
            appearance.extend(self.workspace_color_rows(cx));
        }
        let density = self.select_field("density", &self.settings.density, ["comfortable", "compact"].into_iter()
            .map(|value| (value.into(), self.t(&format!("settings.density.{value}")))).collect(), cx);
        appearance.push(self.settings_row(self.t("settings.density"), self.t("settings.densityDesc"), density));
        rows.push(self.settings_card(None, appearance));
        rows.push(self.wallpaper_settings(cx));
        rows.push(self.settings_card(None, vec![div().p(px(16.)).child(self.t("settings.appIcon"))
            .child(div().mt(px(3.)).text_size(px(12.5)).text_color(rgb(p.muted)).child(self.t("settings.appIconDesc")))
            .child(div().grid().grid_cols(if self.settings_content_width < 380. { 1 } else { 2 }).gap(px(12.)).mt(px(12.)).children([false, true].into_iter().map(|old| {
                let id = if old { "old" } else { "new" };
                div().id(SharedString::from(format!("app-icon-{id}"))).tab_index(0).flex().items_center().gap(px(12.)).p(px(12.)).rounded(px(8.))
                    .border_1().border_color(rgb(if self.settings.app_icon == id { p.ink } else { p.line })).bg(rgb(p.hover)).cursor_pointer()
                    .child(img(crate::app_icon::image(old)).size(px(40.)).object_fit(ObjectFit::Contain))
                    .child(self.t(&format!("settings.appIcon.{id}")))
                    .on_click(cx.listener(move |shell, _, _, cx| shell.change_app_icon(old, cx))).into_any_element()
            }))).into_any_element()]));
    }

    fn classic_color_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = self.select_field("theme", &self.settings.theme, ["dark", "light", "system"].into_iter()
            .map(|value| (value.into(), self.t(&format!("settings.theme.{value}")))).collect(), cx);
        vec![
            self.settings_row(self.t("settings.theme"), self.t("settings.themeDesc"), theme),
            self.palette_choices(false, cx),
            self.settings_row(self.t("settings.textColor"), self.t("settings.textColorDesc"), self.text_color_control(cx)),
        ]
    }

    fn palette_choices(&self, workspace: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = self.paint();
        let selected = if workspace { self.selected_workspace_palette().unwrap_or("") } else { &self.settings.palette };
        let theme = self.settings.workspace_theme;
        let swatches = workspace.then_some("").into_iter().chain(desktop::PALETTE_OPTIONS).map(|palette| {
            let preview = if workspace {
                workspace_style::palette(theme, (!palette.is_empty()).then_some(palette), self.selected_workspace_colors()).unwrap_or(p)
            } else {
                paint_palette(if self.is_dark() { "dark" } else { "light" }, palette)
            };
            div().id(SharedString::from(format!("palette-{palette}"))).tab_index(0).flex().items_center().gap(px(8.)).h(px(44.)).px(px(12.)).rounded(px(8.))
                .debug_selector(|| format!("palette-choice-{palette}"))
                .border_1().border_color(rgb(if palette == selected { p.ink } else { p.line })).bg(rgb(p.hover)).cursor_pointer()
                .when(palette == selected, |swatch| swatch.font_weight(FontWeight(650.)))
                .child(div().size(px(20.)).flex_shrink_0().rounded(px(5.)).border_1().border_color(rgb(preview.line))
                    .flex().items_center().justify_center().bg(rgb(preview.active))
                    .child(div().size(px(9.)).rounded_full().bg(rgb(preview.ink))))
                .child(div().text_size(px(14.)).child(if palette.is_empty() { self.t("settings.textColorReset") } else { self.t(&format!("settings.palette.{palette}")) }))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    if workspace {
                        shell.update_workspace_appearance(|appearance| appearance.palette = palette.into(), cx);
                    } else {
                        shell.change_display_setting("palette", palette, cx);
                    }
                })).into_any_element()
        }).collect::<Vec<_>>();
        div().p(px(16.)).child(self.t("settings.palette"))
            .child(div().mt(px(3.)).text_size(px(12.5)).text_color(rgb(p.muted))
                .child(self.t(if workspace { "workspace.paletteDesc" } else { "settings.paletteDesc" })))
            .child(div().grid().grid_cols(if self.settings_content_width < 320. { 1 } else if self.settings_content_width < 540. { 2 } else { 3 })
                .gap(px(12.)).mt(px(12.)).children(swatches)).into_any_element()
    }

    fn update_workspace_appearance(&mut self, edit: impl FnOnce(&mut desktop::WorkspaceAppearance), cx: &mut Context<Self>) {
        let theme = self.settings.workspace_theme;
        if theme == WorkspaceTheme::Classic { return; }
        let mut appearance = self.settings.workspace_appearance.get(&theme).cloned().unwrap_or_default();
        edit(&mut appearance);
        match desktop::save_workspace_appearance(&self.display_settings_path, theme, &appearance) {
            Ok(()) => {
                self.settings.workspace_appearance.insert(theme, appearance);
                self.settings_message = Ok(Notice::Key("settings.saved"));
            }
            Err(error) => self.settings_message = Err(error),
        }
        cx.notify();
    }

    fn change_app_icon(&mut self, old: bool, cx: &mut Context<Self>) {
        let previous = self.settings.app_icon == "old";
        let result = (|| {
            let icons = self.window_icons.as_mut().ok_or("窗口图标暂不可用")?;
            icons.set(old)?;
            if let Some(tray) = self.tray.as_mut() { tray.set_icon(old)?; }
            desktop::save_display_setting("appIcon", if old { "old" } else { "new" }.into())
        })();
        if let Err(error) = result {
            if let Some(icons) = self.window_icons.as_mut() { let _ = icons.set(previous); }
            if let Some(tray) = self.tray.as_mut() { let _ = tray.set_icon(previous); }
            self.settings_message = Err(error);
        } else {
            self.settings.app_icon = if old { "old" } else { "new" }.into();
            self.update_icon_shortcuts(old);
        }
        cx.notify();
    }

    pub(super) fn update_icon_shortcuts(&mut self, old: bool) {
        if self.icon_shortcut_busy { self.icon_shortcut_pending = Some(old); return; }
        self.icon_shortcut_busy = true;
        let tx = self.startup_tx.clone();
        std::thread::spawn(move || { let _ = tx.send(StartupEvent::IconUpdated { old, result: crate::app_icon::update_shortcuts(old) }); });
    }

    fn text_color_control(&self, cx: &mut Context<Self>) -> AnyElement {
        let paint = self.paint();
        let input = self.text_color_input.read(cx).text();
        let invalid = !input.trim().is_empty() && desktop::parse_text_color(input).is_none();
        div().flex().flex_col().gap(px(6.))
            .child(div().flex().flex_wrap().items_center().gap(px(6.))
                .child(div().debug_selector(|| "settings-text-color".into()).flex().items_center().gap(px(4.))
                    .w(px(self.settings_control_width(115.))).px(px(6.)).border_1().border_color(rgb(paint.line)).rounded(px(6.))
                    .child(div().size(px(13.)).flex_shrink_0().rounded(px(3.)).bg(rgb(paint.text)))
                    .child(div().min_w_0().flex_1().child(self.text_color_input.clone())))
                .child(self.page_button("apply-text-color", self.t("settings.textColorApply"), false, cx, |shell, cx| {
                    let value = shell.text_color_input.read(cx).shared_text();
                    shell.apply_text_color(&value, cx);
                }))
                .child(self.page_button("default-text-color", self.t("settings.textColorReset"), false, cx, |shell, cx| {
                    shell.save_text_color(None, cx);
                })))
            .when(invalid, |control| control.child(div().text_size(px(12.)).text_color(rgb(paint.err))
                .child(self.t("settings.textColorInvalid"))))
            .into_any_element()
    }

    pub(super) fn apply_text_color(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(color) = desktop::parse_text_color(text) {
            self.save_text_color(Some(color), cx);
        } else if text.trim().is_empty() {
            self.save_text_color(None, cx);
        } else {
            self.text_color_input.update(cx, |input, cx| input.set_text(text.to_string(), cx));
            cx.notify();
        }
    }

    fn save_text_color(&mut self, color: Option<u32>, cx: &mut Context<Self>) {
        let hex = color.map(|color| format!("#{color:06X}"));
        match desktop::save_display_setting_to(&self.display_settings_path, "nativeTextColor", serde_json::json!(hex)) {
            Ok(()) => {
                self.settings.text_color = color;
                self.text_color_input.update(cx, |input, cx| input.set_text(hex.unwrap_or_default(), cx));
                self.settings_message = Ok(Notice::Key("settings.saved"));
            }
            Err(error) => self.settings_message = Err(error),
        }
        cx.notify();
    }

    fn workspace_color_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(palette) = workspace_style::palette(self.settings.workspace_theme, self.selected_workspace_palette(),
            self.selected_workspace_colors()) else { return Vec::new(); };
        let paint = self.paint();
        WorkspaceColor::ALL.into_iter().map(|role| {
            let key = role.id();
            let field = &self.workspace_color_inputs[role as usize];
            let text = field.read(cx).text();
            let invalid = !text.trim().is_empty() && desktop::parse_text_color(text).is_none();
            let color = match role {
                WorkspaceColor::Background => palette.bg,
                WorkspaceColor::Accent => palette.ink,
                WorkspaceColor::Text => palette.text,
            };
            let active = self.selected_workspace_colors().get(role);
            let colors = [0x17171c, 0x5c6170, 0xe8e7eb, 0xffffff, 0xff8f77, 0xe34b99, 0x9665d9,
                0x4c8edb, 0x52c9cc, 0x5da880, 0xc9e85f, 0xefb960];
            let swatches = colors.into_iter().map(|value| {
                let name = format!("#{value:06X}");
                div().id(SharedString::from(format!("workspace-swatch-{key}-{value:06x}")))
                    .debug_selector(|| format!("workspace-swatch-{key}-{value:06x}"))
                    .tab_index(0).flex().items_center().justify_center().size(px(28.)).rounded(px(5.))
                    .cursor_pointer().bg(rgb(value)).border_2().border_color(rgb(if active == Some(value) { paint.ink } else { paint.line }))
                    .when(active == Some(value), |swatch| swatch.text_color(rgb(if luminance(value) < 0.179 { 0xffffff } else { 0 })).child("✓"))
                    .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(name.clone())).into())
                    .on_click(cx.listener(move |shell, _, _, cx| shell.save_workspace_color(role, Some(value), cx)))
                    .into_any_element()
            }).collect::<Vec<_>>();
            let control = div().flex().flex_col().gap(px(6.))
                .child(div().flex().flex_wrap().items_center().gap(px(6.))
                    .child(div().debug_selector(|| format!("workspace-color-{key}")).flex().items_center().gap(px(5.))
                        .w(px(self.settings_control_width(118.))).px(px(6.)).border_1().border_color(rgb(paint.line)).rounded(px(6.))
                        .child(div().size(px(15.)).flex_shrink_0().rounded(px(3.)).border_1().border_color(rgb(paint.line)).bg(rgb(color)))
                        .child(div().min_w_0().flex_1().child(field.clone())))
                    .child(div().debug_selector(|| format!("workspace-color-apply-{key}"))
                        .child(self.page_button(SharedString::from(format!("apply-workspace-{key}")), self.t("settings.textColorApply"), false, cx,
                            move |shell, cx| {
                                let text = shell.workspace_color_inputs[role as usize].read(cx).shared_text();
                                shell.apply_workspace_color(role, &text, cx);
                            })))
                    .child(div().debug_selector(|| format!("workspace-color-reset-{key}"))
                        .child(self.page_button(SharedString::from(format!("reset-workspace-{key}")), self.t("settings.textColorReset"), false, cx,
                            move |shell, cx| shell.save_workspace_color(role, None, cx)))))
                .child(div().flex().flex_wrap().items_center().gap(px(5.)).max_w(px(391.)).children(swatches))
                .when(invalid, |control| control.child(div().text_size(px(12.)).text_color(rgb(paint.err))
                    .child(self.t("settings.textColorInvalid"))));
            self.settings_row(self.t(&format!("workspace.color.{key}")), self.t(&format!("workspace.color.{key}Desc")),
                control.into_any_element())
        }).collect()
    }

    pub(super) fn refresh_workspace_color_inputs(&self, cx: &mut Context<Self>) {
        let colors = self.selected_workspace_colors();
        for role in WorkspaceColor::ALL {
            self.workspace_color_inputs[role as usize].update(cx, |input, cx| {
                input.set_text(colors.get(role).map(|color| format!("#{color:06X}")).unwrap_or_default(), cx);
            });
        }
    }

    pub(super) fn apply_workspace_color(&mut self, role: WorkspaceColor, text: &str, cx: &mut Context<Self>) {
        self.workspace_color_inputs[role as usize].update(cx, |input, cx| input.set_text(text.to_owned(), cx));
        if let Some(color) = desktop::parse_text_color(text) {
            self.save_workspace_color(role, Some(color), cx);
        } else if text.trim().is_empty() {
            self.save_workspace_color(role, None, cx);
        } else {
            cx.notify();
        }
    }

    fn save_workspace_color(&mut self, role: WorkspaceColor, color: Option<u32>, cx: &mut Context<Self>) {
        let theme = self.settings.workspace_theme;
        if theme == WorkspaceTheme::Classic { return; }
        match desktop::save_workspace_color_to(&self.display_settings_path, theme, role, color) {
            Ok(()) => {
                self.settings.workspace_colors.entry(theme).or_default().set(role, color);
                self.workspace_color_inputs[role as usize].update(cx, |input, cx| {
                    input.set_text(color.map(|color| format!("#{color:06X}")).unwrap_or_default(), cx);
                });
                self.settings_message = Ok(Notice::Key("settings.saved"));
            }
            Err(error) => self.settings_message = Err(error),
        }
        cx.notify();
    }

    pub(super) fn has_wallpaper(&self) -> bool {
        let theme = self.chat_workspace_theme();
        if theme != WorkspaceTheme::Classic {
            return self.settings.workspace_appearance.get(&theme).is_some_and(|appearance| {
                let wallpaper = &appearance.wallpaper;
                if wallpaper.kind == "custom" {
                    self.workspace_wallpaper_sources.get(&theme)
                        .map_or(!wallpaper.data_url.is_empty() || !wallpaper.path.is_empty(), Option::is_some)
                } else {
                    crate::wallpaper::contains(&wallpaper.kind)
                }
            });
        }
        if self.settings.wallpaper == "custom" { self.wallpaper_custom.is_some() }
        else { crate::wallpaper::contains(&self.settings.wallpaper) }
    }

    pub(super) fn wallpaper_surface(&self, color: u32, opacity: u32) -> gpui::Hsla {
        rgba((color << 8) | if self.has_wallpaper() { opacity } else { 0xff }).into()
    }

    pub(super) fn wallpaper_layer(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = self.chat_workspace_theme();
        let workspace = self.settings.workspace_appearance.get(&theme).map(|appearance| &appearance.wallpaper);
        let (kind, shade) = if theme == WorkspaceTheme::Classic {
            (self.settings.wallpaper.as_str(), self.settings.wallpaper_dim)
        } else {
            workspace.map_or(("none", 18), |wallpaper| (wallpaper.kind.as_str(), wallpaper.dim))
        };
        let source = if kind == "custom" {
            if theme == WorkspaceTheme::Classic {
                self.wallpaper_custom.clone()
            } else {
                self.workspace_wallpaper_sources.entry(theme).or_insert_with(|| workspace
                    .and_then(|wallpaper| crate::wallpaper::custom(&wallpaper.data_url, &wallpaper.path))).clone()
            }
        } else {
            crate::wallpaper::preset(kind, false).map(PreviewSource::Inline)
        };
        if source != self.wallpaper_image_source {
            self.wallpaper_images.update(cx, |cache, cx| cache.clear(window, cx));
            self.wallpaper_image_source.clone_from(&source);
            self.wallpaper_dark = None;
        }
        let background = if let Some(source) = source {
            match PreviewImages::original(&self.wallpaper_images, &source, window, cx) {
                Some(image) => {
                    self.wallpaper_dark.get_or_insert_with(|| crate::wallpaper::prefers_dark(&image));
                    img(image).size_full().object_fit(ObjectFit::Cover).into_any_element()
                }
                None => div().size_full().into_any_element(),
            }
        } else { crate::wallpaper::gradient_layer(kind, self.is_dark())? };
        let dim = self.paint().bg;
        let alpha = (shade as f32 / 100. * 255.).round() as u32;
        Some(div().debug_selector(|| "workspace-wallpaper".into()).absolute().inset_0().overflow_hidden().child(background)
            .child(div().absolute().inset_0().bg(rgba((dim << 8) | alpha))).into_any_element())
    }

    fn wallpaper_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.paint();
        let theme = self.settings.workspace_theme;
        let classic = theme == WorkspaceTheme::Classic;
        let defaults = desktop::WorkspaceWallpaper::default();
        let workspace = self.settings.workspace_appearance.get(&theme).map(|appearance| &appearance.wallpaper).unwrap_or(&defaults);
        let (current, path, has_custom) = if classic {
            (self.settings.wallpaper.as_str(), self.settings.wallpaper_path.as_str(), !self.settings.wallpaper_data_url.is_empty())
        } else {
            (workspace.kind.as_str(), workspace.path.as_str(), !workspace.data_url.is_empty())
        };
        let shade = self.wallpaper_dim_for(theme);
        let dark_swatch = if classic { self.is_dark() } else { matches!(theme, WorkspaceTheme::Dispatch | WorkspaceTheme::Cyberpunk) };
        let mut choices = vec![("none", "wallpaper.default"), ("aurora", "wallpaper.aurora"), ("ember", "wallpaper.ember"),
            ("ocean", "wallpaper.ocean"), ("mist", "wallpaper.mist")];
        choices.extend(crate::wallpaper::PRESETS);
        choices.push(("custom", "settings.wallpaperCustom"));
        let swatches = choices.into_iter().map(|(kind, key)| {
            let title = self.t(key);
            let picture = crate::wallpaper::preset(kind, true);
            let width = if picture.is_some() { 128. } else if kind == "custom" { 106. } else { 72. };
            let background = picture.map(|image| img(image).size_full().object_fit(ObjectFit::Cover).into_any_element())
                .or_else(|| crate::wallpaper::swatch(kind, dark_swatch).map(|background| div().size_full().bg(background).into_any_element()));
            div().id(SharedString::from(format!("wallpaper-{kind}"))).tab_index(0).relative().w(px(width)).h(px(72.)).rounded(px(10.)).overflow_hidden().cursor_pointer()
                .debug_selector(|| format!("wallpaper-choice-{kind}"))
                .border_1().border_color(rgb(if current == kind { p.ink } else { p.line })).bg(rgb(p.hover))
                .tooltip({
                    let title = title.clone();
                    move |_, cx| cx.new(|_| WallpaperTooltip(title.clone())).into()
                })
                .children(background).when(kind == "none" || kind == "custom", |swatch| swatch.child(div().absolute().inset_0()
                    .flex().items_center().justify_center().child(title.clone())))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    if kind == "custom" { shell.pick_wallpaper(cx); }
                    else if classic { shell.change_display_setting("wallpaper", kind, cx); }
                    else { shell.update_workspace_appearance(|appearance| appearance.wallpaper.kind = kind.into(), cx); }
                })).into_any_element()
        }).collect::<Vec<_>>();
        let bounds = self.wallpaper_slider_bounds.clone();
        let fraction = shade as f32 / 80.;
        let slider_width = (self.settings_control_width(194.) - 34.).max(0.);
        let slider = div().id("set-wallpaper-dim").track_focus(&self.wallpaper_slider_focus).relative().w(px(slider_width)).h(px(24.)).cursor_pointer()
            .child(canvas(move |area, _, _| bounds.set(Some(area)), |_, _, _, _| {}).absolute().inset_0())
            .child(div().absolute().left_0().right_0().top(px(10.)).h(px(4.)).rounded_full().bg(rgb(p.line)))
            .child(div().absolute().left_0().top(px(10.)).w(px(slider_width * fraction)).h(px(4.)).rounded_full().bg(rgb(p.ink)))
            .child(div().absolute().left(px((slider_width - 14.).max(0.) * fraction)).top(px(5.)).size(px(14.)).rounded_full().bg(rgb(p.ink)))
            .on_mouse_down(MouseButton::Left, cx.listener(|shell, event: &MouseDownEvent, window, cx| {
                window.focus(&shell.wallpaper_slider_focus); shell.wallpaper_dim_drag = true; shell.drag_wallpaper_dim(event.position.x, cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|shell, event: &gpui::KeyDownEvent, _, cx| {
                let value = shell.wallpaper_dim_for(shell.settings.workspace_theme);
                let next = match event.keystroke.key.as_str() { "left" | "down" => value.saturating_sub(1),
                    "right" | "up" => value.saturating_add(1).min(80), "home" => 0, "end" => 80, _ => return };
                shell.change_wallpaper_dim(next); cx.stop_propagation(); cx.notify();
            })).into_any_element();
        let label = if current == "custom" && !path.is_empty() {
            Path::new(path).file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default()
        } else if current == "custom" && has_custom { self.t("settings.wallpaperChosen") }
        else { crate::wallpaper::PRESETS.iter().find(|(id, _)| *id == current).map(|(_, key)| self.t(key)).unwrap_or_else(|| self.t("settings.wallpaperNone")) };
        let mut rows = vec![
            div().p(px(16.)).child(div().mb(px(12.)).text_size(px(12.5)).text_color(rgb(p.muted))
                .child(self.t(if classic { "settings.windowWallpaperDesc" } else { "workspace.wallpaperDesc" })))
                .child(div().flex().flex_wrap().gap(px(12.)).children(swatches)).into_any_element()];
        if classic {
            rows.push(self.settings_row(self.t("settings.wallpaperTone"), self.t("settings.wallpaperToneDesc"),
                self.select_field("wallpaper-tone", if self.settings.wallpaper_auto_theme { "photo" } else { "theme" },
                    vec![("photo".into(), self.t("settings.wallpaperTonePhoto")),
                        ("theme".into(), self.t("settings.wallpaperToneTheme"))], cx)));
        }
        rows.extend([
            self.settings_row(self.t("settings.wallpaperShade"), self.t("settings.wallpaperShadeDesc"), div().flex().items_center().gap(px(10.))
                .child(slider).child(div().w(px(29.)).text_size(px(12.)).child(format!("{shade}%"))).into_any_element()),
            self.settings_row(self.t("settings.wallpaperCustom"), label,
                self.page_button("btn-wallpaper-pick", self.t("settings.wallpaperPick"), false, cx, |shell, cx| shell.pick_wallpaper(cx))),
        ]);
        self.settings_card(Some(self.t("settings.windowWallpaper")), rows)
    }

    fn pick_wallpaper(&mut self, cx: &mut Context<Self>) {
        let Some(path) = desktop::pick_wallpaper_file() else { return; };
        self.apply_wallpaper_image(&path, cx);
    }

    pub(super) fn apply_wallpaper_image(&mut self, path: &Path, cx: &mut Context<Self>) {
        let theme = self.settings.workspace_theme;
        if theme != WorkspaceTheme::Classic {
            match desktop::read_wallpaper_image(path) {
                Ok((path, data)) => {
                    self.workspace_wallpaper_sources.remove(&theme);
                    self.update_workspace_appearance(|appearance| {
                        appearance.wallpaper.kind = "custom".into();
                        appearance.wallpaper.path = path;
                        appearance.wallpaper.data_url = data;
                    }, cx);
                }
                Err(error) => { self.settings_message = Err(format!("选择图片失败：{error}")); cx.notify(); }
            }
            return;
        }
        match desktop::save_wallpaper_image(&self.display_settings_path, path) {
            Ok((path, data)) => {
                self.wallpaper_custom = crate::wallpaper::custom(&data, &path);
                self.settings.wallpaper = "custom".into(); self.settings.wallpaper_path = path; self.settings.wallpaper_data_url = data;
            }
            Err(error) => self.settings_message = Err(format!("选择图片失败：{error}")),
        }
        cx.notify();
    }

    pub(super) fn drag_wallpaper_dim(&mut self, x: gpui::Pixels, cx: &mut Context<Self>) {
        if let Some(bounds) = self.wallpaper_slider_bounds.get() {
            let shade = ((f32::from(x - bounds.origin.x) / f32::from(bounds.size.width).max(1.)) * 80.).round().clamp(0., 80.) as u8;
            self.change_wallpaper_dim(shade); cx.notify();
        }
    }

    fn wallpaper_dim_for(&self, theme: WorkspaceTheme) -> u8 {
        if theme == WorkspaceTheme::Classic { self.settings.wallpaper_dim }
        else { self.settings.workspace_appearance.get(&theme).map_or(18, |appearance| appearance.wallpaper.dim) }
    }

    pub(super) fn change_wallpaper_dim(&mut self, shade: u8) {
        let theme = self.settings.workspace_theme;
        if self.wallpaper_dim_save_at.is_some_and(|(pending, _)| pending != theme) {
            self.persist_pending_wallpaper_dim();
        }
        if theme == WorkspaceTheme::Classic { self.settings.wallpaper_dim = shade; }
        else { self.settings.workspace_appearance.entry(theme).or_default().wallpaper.dim = shade; }
        self.wallpaper_dim_save_at = Some((theme, std::time::Instant::now()));
    }

    pub(super) fn flush_wallpaper_dim(&mut self) {
        if self.wallpaper_dim_save_at.is_some_and(|(_, at)| at.elapsed() >= std::time::Duration::from_millis(400)) {
            self.persist_pending_wallpaper_dim();
        }
    }

    pub(super) fn persist_pending_wallpaper_dim(&mut self) {
        let Some((theme, _)) = self.wallpaper_dim_save_at.take() else { return; };
        let result = if theme == WorkspaceTheme::Classic {
            desktop::save_display_setting_to(&self.display_settings_path, "nativeWallpaperShade", self.settings.wallpaper_dim.into())
        } else {
            desktop::save_workspace_appearance(&self.display_settings_path, theme, &self.settings.workspace_appearance[&theme])
        };
        if let Err(error) = result { self.settings_message = Err(error); }
    }

    pub(super) fn settings_surface(&self) -> gpui::Div {
        let p = self.paint();
        div().flex().flex_col().flex_shrink_0().w_full().min_w_0()
            .rounded(px(12.)).border_1().border_color(rgb(p.line)).bg(rgb(p.card))
    }

    pub(super) fn settings_card(&self, title: Option<String>, contents: Vec<AnyElement>) -> AnyElement {
        let p = self.paint();
        let last = contents.len().saturating_sub(1);
        self.settings_surface()
            .when_some(title, |card, title| card.child(div().px(px(18.)).pt(px(14.)).pb(px(4.))
                .text_size(px(14.)).line_height(px(22.)).font_weight(FontWeight::SEMIBOLD).child(title)))
            .children(contents.into_iter().enumerate().map(|(index, row)| {
                div().flex().flex_col().w_full().min_w_0()
                    .when(index < last, |row| row.border_b_1().border_color(rgb(p.line))).child(row)
            })).into_any_element()
    }

    fn settings_row_padding(&self) -> f32 {
        if self.settings_content_width < 360. { 12. } else { 18. }
    }

    fn stack_settings_rows(&self) -> bool {
        self.settings_content_width < 560.
    }

    pub(super) fn settings_control_width(&self, preferred: f32) -> f32 {
        let inner = (self.settings_content_width - 2. * self.settings_row_padding() - 2.).max(0.);
        preferred.min(if self.stack_settings_rows() { inner } else { inner * 0.54 })
    }

    pub(super) fn settings_row(&self, title: String, description: String, control: AnyElement) -> AnyElement {
        let p = self.paint();
        let stacked = self.stack_settings_rows();
        div().debug_selector(|| format!("settings-row-{title}")).w_full().min_w_0().flex().flex_shrink_0()
            .when(stacked, |row| row.flex_col().items_start().gap(px(8.)))
            .when(!stacked, |row| row.flex_row().items_center().gap(px(20.)))
            .px(px(self.settings_row_padding())).py(px(13.))
            .child(div().min_w_0().flex().flex_col()
                .when(stacked, |label| label.w_full())
                .when(!stacked, |label| label.flex_1())
                .child(div().text_size(px(13.5)).line_height(px(20.)).font_weight(FontWeight::SEMIBOLD).child(title))
                .when(!description.is_empty(), |label| label.child(div().mt(px(4.)).text_size(px(13.))
                    .line_height(px(20.)).whitespace_normal().text_color(rgb(p.muted)).child(description))))
            .child(div().flex().flex_col().flex_shrink_0().min_w_0()
                .max_w(px(self.settings_control_width(f32::MAX))).child(control)).into_any_element()
    }

    pub(super) fn settings_section(&self, title: &str, rows: Vec<AnyElement>) -> AnyElement {
        self.settings_card(Some(self.t(title)), vec![
            div().flex().flex_col().w_full().min_w_0().px(px(18.)).pt(px(8.)).pb(px(14.)).children(rows).into_any_element(),
        ])
    }

    pub(super) fn settings_list_item(&self, title: String, detail: String, control: AnyElement, last: bool) -> AnyElement {
        let p = self.paint();
        let stacked = self.settings_content_width < 360.;
        div().flex().items_start().gap(px(12.)).py(px(12.))
            .when(stacked, |row| row.flex_col())
            .when(!last, |row| row.border_b_1().border_color(rgb(p.line)))
            .hover(|row| row.bg(rgb(p.hover)))
            .child(div().min_w_0().when(stacked, |label| label.w_full()).when(!stacked, |label| label.flex_1())
                .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(13.5)).line_height(px(20.)).child(title))
                .when(!detail.is_empty(), |label| label.child(div().mt(px(4.)).text_size(px(12.5)).line_height(px(19.))
                    .whitespace_normal().text_color(rgb(p.muted)).child(detail))))
            .child(control).into_any_element()
    }

    pub(super) fn settings_empty(&self, text: String) -> AnyElement {
        div().min_h(px(120.)).flex().items_center().justify_center().text_center().text_size(px(13.))
            .text_color(rgb(self.paint().dim)).child(text).into_any_element()
    }

    pub(super) fn settings_remove_button(&self, id: String, label: String, cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static) -> AnyElement {
        div().id(SharedString::from(id)).tab_index(0).px(px(4.)).flex_shrink_0().cursor_pointer()
            .text_size(px(13.)).text_color(rgb(self.paint().err)).child(label)
            .on_click(cx.listener(move |shell, _, _, cx| action(shell, cx))).into_any_element()
    }

    pub(super) fn select_field(&self, key: &'static str, current: &str, choices: Vec<(String, String)>, cx: &mut Context<Self>) -> AnyElement {
        let p = self.paint();
        let selected = choices.iter().position(|(value, _)| value == current).unwrap_or(0);
        let label = choices.get(selected).map(|(_, label)| label.clone()).unwrap_or_else(|| "—".into());
        let highlighted = self.choice_open.filter(|(open, _)| *open == key).map(|(_, i)| i);
        let options = std::rc::Rc::new(choices);
        let keyboard = options.clone();
        let memory = key.starts_with("mem-category");
        let trigger_id = if memory { key.to_string() } else { format!("set-{key}") };
        let width = if memory { 160. } else { self.settings_control_width(if key == "model" { 312. } else { 180. }) };
        let tip = label.clone();
        let trigger = div().id(SharedString::from(trigger_id)).debug_selector(|| format!("settings-control-{key}"))
            .tab_index(0).flex().items_center().w_full().min_w_0().h(px(34.)).gap(px(8.)).px(px(10.))
            .rounded(px(8.)).border_1().border_color(rgb(p.line)).bg(rgb(p.elev))
            .hover(|button| button.bg(rgb(p.hover)))
            .text_size(px(12.5)).cursor_pointer()
            .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(div().flex_shrink_0().text_color(rgb(p.muted)).child("▾"))
            .on_key_down(cx.listener(move |shell, event: &gpui::KeyDownEvent, _, cx| {
                if keyboard.is_empty() || event.keystroke.modifiers.modified() { return; }
                let cursor = highlighted.unwrap_or(selected);
                let end = keyboard.len() - 1;
                let next = match event.keystroke.key.as_str() {
                    "up" => cursor.saturating_sub(1),
                    "down" => (cursor + 1).min(end),
                    "home" => 0,
                    "end" => end,
                    _ => return,
                };
                if highlighted.is_some() {
                    shell.choice_open = Some((key, next));
                    shell.choice_scroll.scroll_to_item(next);
                    cx.notify();
                } else {
                    shell.apply_settings_choice(key, &keyboard[next].0, cx);
                }
                cx.stop_propagation();
            }))
            .on_click(cx.listener({
                let options = options.clone();
                move |shell, event: &gpui::ClickEvent, _, cx| {
                    if let Some(index) = highlighted {
                        shell.choice_open = None;
                        if matches!(event, gpui::ClickEvent::Keyboard(_)) {
                            if let Some((value, _)) = options.get(index) { shell.apply_settings_choice(key, value, cx); }
                        }
                    } else if !options.is_empty() {
                        shell.choice_open = Some((key, selected));
                        shell.choice_scroll.scroll_to_item(selected);
                    }
                    cx.notify();
                }
            }));
        div().id(SharedString::from(format!("select-{key}"))).relative().w(px(width)).min_w_0().flex_shrink_0()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(trigger)
            .when_some(highlighted, |selector, index| selector.child(gpui::deferred(div().absolute().top(px(38.)).right_0()
                .w(px(width)).p(px(4.)).rounded(px(8.))
                .border_1().border_color(rgb(p.line)).bg(rgb(p.card)).occlude()
                .child(div().id("settings-choice-options").max_h(px(300.)).overflow_y_scroll().track_scroll(&self.choice_scroll)
                    .children(options.iter().enumerate().map(|(i, (value, label))| {
                        let value = value.clone();
                        div().id(SharedString::from(format!("{key}-{value}")))
                            .debug_selector(|| format!("settings-choice-{key}-{value}"))
                            .px(px(10.)).py(px(7.)).rounded(px(5.)).cursor_pointer()
                            .bg(rgb(if i == index { p.active } else { p.card })).hover(|row| row.bg(rgb(p.hover))).child(label.clone())
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                shell.choice_open = None;
                                shell.apply_settings_choice(key, &value, cx);
                            })).into_any_element()
                    })))).with_priority(1))).into_any_element()
    }

    fn apply_settings_choice(&mut self, key: &str, value: &str, cx: &mut Context<Self>) {
        match key {
            "model" => {
                let keep_fast = model_picker::standard(&self.models, &self.settings_form.model).is_some();
                self.settings_form.model = model_picker::fast(&self.models, value)
                    .filter(|_| keep_fast).map_or_else(|| value.to_string(), |m| m.id.clone());
            }
            "mem-category-filter" => self.memory_category = value.into(),
            "mem-category" => { if let Some(form) = &mut self.memory_form { form.category = value.into(); } }
            "wallpaper-tone" => {
                let automatic = value == "photo";
                match desktop::save_display_setting_to(&self.display_settings_path, "nativeWallpaperAutoTheme", automatic.into()) {
                    Ok(()) => self.settings.wallpaper_auto_theme = automatic,
                    Err(error) => self.settings_message = Err(error),
                }
            }
            _ => { self.change_display_setting(key, value, cx); return; }
        }
        cx.notify();
    }

    pub(super) fn general_rows(&self, rows: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let p = self.paint();
        rows.push(self.setting_title(&self.t("settings.general")));
        rows.push(self.setting_lead(&self.t("settings.generalLead")));
        let mut controls = Vec::new();
        controls.push(self.settings_row(self.t("settings.language"), self.t("settings.languageDesc"),
            self.select_field("locale", &self.settings.locale, [("zh", "简体中文"), ("zh-Hant", "繁體中文"), ("en", "English")]
                .into_iter().map(|(value, label)| (value.into(), label.into())).collect(), cx)));
        let proxy_width = self.settings_control_width(360.);
        let proxy_stacked = proxy_width < 300.;
        let proxy_status = div().flex().items_center().flex_shrink_0().gap(px(6.))
            .child(self.page_toggle("set-proxy-on", String::new(), self.settings.proxy_enabled, cx,
                |shell, cx| shell.change_proxy(!shell.settings.proxy_enabled, cx)))
            .child(div().text_size(px(11.5)).text_color(rgb(p.muted)).child(self.t(if self.settings.proxy_enabled && !self.settings.proxy_url.is_empty() {
                "settings.proxyOn" } else { "settings.proxyOff" })));
        controls.push(self.settings_row(self.t("settings.proxy"), self.t("settings.proxyDesc"),
            div().debug_selector(|| "settings-proxy-control".into()).flex().w(px(proxy_width)).min_w_0().gap(px(8.))
                .when(proxy_stacked, |row| row.flex_col())
                .when(!proxy_stacked, |row| row.items_center())
                .child(proxy_status)
                .child(div().debug_selector(|| "settings-proxy-address".into()).min_w_0()
                    .when(proxy_stacked, |input| input.w_full())
                    .when(!proxy_stacked, |input| input.flex_1())
                    .rounded(px(8.)).border_1().border_color(rgb(p.line)).px(px(8.)).py(px(3.)).child(self.proxy_input.clone()))
                .into_any_element()));
        type Switch = fn(&mut desktop::GeneralSettings) -> &mut bool;
        let switches: [(&str, &str, Switch); 8] = [
            ("set-enter-send", "enterSend", |form| &mut form.enter_to_send),
            ("set-show-thinking", "showThinking", |form| &mut form.show_thinking),
            ("set-collapse-thinking", "collapseThinking", |form| &mut form.collapse_thinking),
            ("set-notify-done", "notifyDone", |form| &mut form.notify_on_done),
            ("set-close-to-tray", "closeToTray", |form| &mut form.close_to_tray),
            ("set-minimize-to-tray", "minimizeToTray", |form| &mut form.minimize_to_tray),
            ("set-open-at-login", "openAtLogin", |form| &mut form.open_at_login),
            ("set-check-updates", "checkUpdates", |form| &mut form.check_updates),
        ];
        let mut displayed = self.settings_form.general;
        for (id, key, field) in switches {
            controls.push(self.settings_row(self.t(&format!("settings.{key}")), self.t(&format!("settings.{key}Desc")),
                self.page_toggle(id, String::new(), *field(&mut displayed), cx, move |shell, cx| {
                    let checked = field(&mut shell.settings_form.general);
                    *checked = !*checked;
                    cx.notify();
                })));
        }
        rows.push(self.settings_card(None, controls));
        let shortcuts = [("Enter", "enter"), ("Shift+Enter", "shiftEnter"), ("引导", "guide"), ("Ctrl+N", "ctrlN"),
            ("Ctrl+K", "ctrlK"), ("Ctrl+,", "ctrlComma"), ("Ctrl+P", "plan"), ("Ctrl+W", "ctrlW"),
            ("Ctrl+Tab", "tab"), ("Ctrl+Q", "ctrlQ"), ("/", "slash")];
        let mut list = div().pt(px(4.)).pb(px(8.));
        for (index, (shortcut, label)) in shortcuts.iter().enumerate() {
            let mut row = div().flex().items_center().gap(px(8.)).py(px(11.)).px(px(4.))
                .when(index + 1 < shortcuts.len(), |row| row.border_b_1().border_color(rgb(p.line)));
            for (part, key) in shortcut.split('+').enumerate() {
                if part > 0 { row = row.child("+"); }
                row = row.child(div().flex().justify_center().items_center().min_w(px(26.)).min_h(px(22.))
                    .px(px(8.)).py(px(2.)).rounded(px(6.)).border_1().border_color(rgb(p.line)).bg(rgb(p.hover))
                    .text_size(px(11.5)).font_weight(FontWeight::SEMIBOLD)
                    .when(*label != "guide", |cap| cap.font_family("Consolas")).child(key));
            }
            list = list.child(row.child(div().ml_auto().text_right().text_size(px(13.)).text_color(rgb(p.muted))
                .child(self.t(&format!("sc.{label}")))));
        }
        rows.push(self.settings_section("settings.shortcuts", vec![list.into_any_element()]));
    }

    pub(super) fn mcp_rows(&self, rows: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let p = self.paint();
        rows.push(self.setting_title(&self.t("settings.mcp")));
        rows.push(self.setting_lead(&self.t("settings.mcpLead")));
        let mut servers = Vec::new();
        if !self.mcp_message.is_empty() {
            servers.push(div().py(px(10.)).text_size(px(12.5)).child(self.mcp_message.clone()).into_any_element());
        } else if self.mcp_servers.is_empty() {
            servers.push(self.settings_empty(if self.zh() { "未配置 MCP 服务器" } else { "No MCP servers configured" }.into()));
        }
        for (index, server) in self.mcp_servers.iter().enumerate() {
            let name = server.name.clone();
            let remove = self.settings_remove_button(format!("mcp-remove-{index}"), if self.zh() { "移除" } else { "Remove" }.into(), cx,
                move |shell, cx| { if !shell.mcp_busy { shell.open_dialog(DialogAction::RemoveMcp(name.clone()), cx); } });
            servers.push(self.settings_list_item(server.name.clone(), server.line.clone(), remove, index + 1 == self.mcp_servers.len()));
        }
        rows.push(self.settings_section("settings.mcp", servers));
        rows.push(self.settings_section("common.add", vec![div().flex().flex_wrap().items_center().gap(px(8.))
                .child(div().w(px(130.)).rounded(px(8.)).border_1().border_color(rgb(p.line)).px(px(8.)).py(px(4.)).child(self.mcp_name.clone()))
                .child(div().flex_1().flex_basis(px(180.)).min_w_0().rounded(px(8.)).border_1().border_color(rgb(p.line)).px(px(8.)).py(px(4.)).child(self.mcp_command.clone()))
                .child(self.page_button("mcp-add", self.t("common.add"), false, cx, |shell, cx| shell.add_mcp(cx)))
                .child(self.page_button("mcp-doctor", self.t("settings.mcpDoctor"), false, cx, |shell, cx| {
                    if shell.mcp_busy { return; }
                    shell.mcp_doctor_output = Some("诊断中…".into());
                    shell.start_integration(IntegrationOperation::McpDoctor, vec!["mcp".into(), "doctor".into()], 120);
                    if !shell.mcp_busy { shell.mcp_doctor_output = Some(shell.mcp_message.clone()); }
                    cx.notify();
                })).into_any_element()]));
        if let Some(output) = &self.mcp_doctor_output {
            rows.push(div().id("mcp-doctor-out").mt(px(12.)).max_h(px(240.)).overflow_y_scroll().p(px(12.)).rounded(px(12.))
                .border_1().border_color(rgb(p.line)).bg(rgb(p.pre)).text_size(px(11.5)).font_family("Consolas").child(output.clone()).into_any_element());
        }
    }

    pub(super) fn refresh_models(&mut self) {
        if self.models_loading || self.cli.path.is_empty() { return; }
        self.models_loading = true;
        self.models_generation = self.models_generation.wrapping_add(1);
        let generation = self.models_generation;
        let tx = self.startup_tx.clone();
        let cli = PathBuf::from(&self.cli.path);
        let cwd = crate::paths::grok_home();
        let proxy = self.settings.active_proxy();
        let previous = self.models.clone();
        std::thread::spawn(move || {
            let result = integrations::run(&cli, &cwd, &["models".into()], proxy.as_deref(), std::time::Duration::from_secs(5))
                .map(|output| {
                    // The CLI can populate or refresh models_cache.json during this request.
                    let mut cache = desktop::load_models();
                    cache.extend(previous);
                    desktop::models_from_cli(&output, &cache)
                });
            let _ = tx.send(StartupEvent::Models { generation, result });
        });
    }

    pub(super) fn model_settings_rows(&self, rows: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        rows.push(self.setting_title(&self.t("settings.model")));
        rows.push(self.setting_lead(&self.t("settings.modelLead")));
        let normal = model_picker::standard(&self.models, &self.settings_form.model);
        let current = normal.map_or(&self.settings_form.model, |m| &m.id);
        let default = model_picker::standard(&self.models, &self.cli_config.default_model)
            .map_or(&self.cli_config.default_model, |m| &m.id);
        let mut ids: Vec<String> = self.models.iter()
            .filter(|model| model_picker::standard(&self.models, &model.id).is_none())
            .map(|model| model.id.clone()).collect();
        for id in [default, current] {
            if !id.is_empty() && !ids.contains(id) { ids.insert(0, id.clone()); }
        }
        let choices = ids.into_iter().map(|id| {
            let mut label = self.models.iter().find(|m| m.id == id).map(model_picker::model_label)
                .unwrap_or_else(|| pretty_model(&id));
            if &id == default { label.push_str(" ★"); }
            (id, label)
        }).collect();
        let mut options = vec![self.settings_row(self.t("settings.defaultModel"),
            self.t("settings.defaultModelDesc"), self.select_field("model", current, choices, cx))];
        if let Some(target) = normal.or_else(|| model_picker::fast(&self.models, current)) {
            let on = normal.is_some();
            let target = target.id.clone();
            options.push(self.settings_row(self.t("picker.fast"), self.t(if on { "picker.fastOff" } else { "picker.fastOn" }),
                self.page_toggle("settings-fast", String::new(), on, cx, move |shell, cx| {
                    shell.settings_form.model = target.clone();
                    cx.notify();
                })));
        }
        rows.push(self.settings_card(None, options));
    }

    pub(super) fn permission_settings_rows(&self, rows: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let p = self.paint();
        rows.push(self.setting_title(&self.t("settings.permissions")));
        rows.push(self.setting_lead(&self.t("settings.permissionsLead")));
        let mut cards = Vec::new();
        for (mode, icon) in [("safe", "🛡"), ("balanced", "✦"), ("full", "⚡")] {
            let selected = self.settings_form.mode == mode;
            cards.push(div().id(SharedString::from(format!("settings-mode-{mode}"))).tab_index(0).w_full().px(px(18.)).py(px(16.))
                .cursor_pointer().child(div().flex().items_center().gap(px(6.)).text_size(px(13.)).font_weight(FontWeight::SEMIBOLD)
                    .child(icon).child(self.t(&format!("access.{mode}")))
                    .when(mode == "balanced", |top| top.child(div().ml_auto().px(px(5.)).py(px(2.)).rounded(px(5.))
                        .text_size(px(10.)).bg(rgb(p.hover)).child(self.t("access.recommended")))))
                .child(div().mt(px(6.)).text_size(px(12.)).text_color(rgb(p.muted))
                    .when(selected, |desc| desc.font_weight(FontWeight::SEMIBOLD)).child(self.t(&format!("access.{mode}Desc"))))
                .on_click(cx.listener(move |shell, _, _, cx| { shell.settings_form.mode = mode.into(); cx.notify(); })).into_any_element());
        }
        rows.push(div()
            .child(div().px(px(22.)).pt(px(18.)).font_weight(FontWeight::SEMIBOLD).child(self.t("settings.accessMode")))
            .child(div().px(px(22.)).pt(px(12.)).pb(px(20.)).child(div().mb(px(12.)).text_size(px(12.5)).text_color(rgb(p.muted)).child(self.t("settings.accessModeDesc")))
                .child(div().flex().flex_col().gap(px(12.)).children(cards)))
            .when(self.settings_form.mode == "full", |card| card.child(div().flex().items_center().justify_between().gap(px(16.))
                .px(px(16.)).py(px(12.)).border_t_1().border_color(rgb(p.line))
                .child(div().flex_1().child(self.t("access.yolo"))
                    .child(div().mt(px(3.)).text_size(px(12.5)).text_color(rgb(p.muted)).child(self.t("access.yoloDesc"))))
                .child(self.page_toggle("set-yolo", String::new(), self.settings_form.yolo, cx, |shell, cx| {
                    shell.settings_form.yolo = !shell.settings_form.yolo; cx.notify();
                })))).into_any_element());
    }

    fn commit_settings(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.persist_nickname(cx)?;
        let form = &self.settings_form;
        let previous = self.settings.general;
        let next = form.general;
        if !self.tray.as_ref().is_some_and(crate::tray::Tray::available) && ((next.close_to_tray && !previous.close_to_tray)
            || (next.minimize_to_tray && !previous.minimize_to_tray)) {
            return Err("系统托盘不可用，无法启用此选项".into());
        }
        let change_login = next.open_at_login != previous.open_at_login;
        if change_login { crate::autostart::set(next.open_at_login)?; }
        let preferences = desktop::Preferences { model: &form.model, locale: &self.settings.locale, general: next, memory: form.memory };
        if let Err(error) = desktop::save_preferences(&form.mode, form.yolo, Some(preferences)) {
            if change_login {
                if let Err(restore) = crate::autostart::set(previous.open_at_login) {
                    return Err(format!("{error}；恢复开机自启失败：{restore}"));
                }
            }
            return Err(error);
        }
        self.settings.general = next;
        self.settings.access_mode = form.mode.clone();
        self.cli_config.default_model = form.model.clone();
        self.cli_config.yolo = form.mode == "full" && form.yolo;
        if let Some(enabled) = self.settings_form.memory.take() { self.memory_enabled = enabled; }
        self.composer.update(cx, |input, _| input.set_enter_to_send(next.enter_to_send));
        if let Some(tray) = &self.tray { tray.set_options(next.close_to_tray, next.minimize_to_tray, self.zh()); }
        Ok(())
    }

    pub(super) fn settings_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.paint();
        let (message, color) = match &self.settings_message {
            Ok(message) => (message.render(&self.settings.locale), p.muted), Err(error) => (error.clone(), p.err),
        };
        div().flex().flex_shrink_0().flex_wrap().items_center().justify_between().gap(px(12.)).mt(px(8.)).pt(px(16.))
            .border_t_1().border_color(rgb(p.line))
            .child(div().flex_1().min_w_0().text_size(px(12.)).whitespace_normal().text_color(rgb(color)).child(message))
            .child(self.page_button("btn-settings-save", self.t("settings.save"), true, cx, |shell, cx| {
                shell.settings_message = shell.commit_settings(cx).map(|()| Notice::Key("settings.saved"));
                cx.notify();
            })).into_any_element()
    }
}

struct WallpaperTooltip(String);
impl Render for WallpaperTooltip {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px(px(8.)).py(px(5.)).rounded(px(5.)).bg(rgb(0x202020)).text_color(rgb(0xffffff)).text_size(px(12.)).child(self.0.clone())
    }
}
