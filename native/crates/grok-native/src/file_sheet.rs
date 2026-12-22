use super::*;
use crate::file_preview::{Content, Preview};

pub(super) struct FileSheet {
    pub path: String,
    pub edits: Vec<FileEdit>,
    pub result: Option<Result<Preview, Notice>>,
    pub editor: Option<Entity<TextInput>>,
    pub changes: bool,
    pub source: bool,
    pub markdown: bool,
    pub focus: gpui::FocusHandle,
    scroll: ScrollHandle,
    action: FileAction,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FileAction { View, Open, Reveal, CopyPath }

impl FileAction {
    pub(super) fn from_menu(action: &str) -> Self {
        match action {
            "open" => Self::Open,
            "reveal" => Self::Reveal,
            "copy-path" => Self::CopyPath,
            _ => Self::View,
        }
    }
}

fn is_markdown(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

fn markdown_previewable(text: &str) -> bool {
    text.encode_utf16().count() <= 128 * 1024 && text.lines().count() <= 4000
        && text.lines().all(|line| line.encode_utf16().count() <= 8192)
}

#[derive(Default)]
pub(super) struct FileLinkChecks {
    generation: u64,
    session: Option<String>,
    roots: Vec<PathBuf>,
    found: HashMap<String, (std::time::Instant, Option<String>)>,
    requested: HashSet<String>,
    busy: bool,
}

impl Shell {
    fn file_reference_roots(&self, recorded: bool) -> Vec<PathBuf> {
        let Some(session) = self.active() else { return Vec::new(); };
        let cwd = Path::new(&session.cwd);
        let mut roots = cwd.is_absolute().then(|| cwd.to_path_buf()).into_iter().collect::<Vec<_>>();
        if !recorded || roots.is_empty() {
            if let Some(project) = projects::project_for_session(session, &self.settings.projects, &self.settings.session_projects) {
                roots.extend(project.dirs.iter().map(PathBuf::from).filter(|dir| dir.is_absolute()));
            }
        }
        roots
    }

    fn file_reference_hints(&self) -> Vec<PathBuf> {
        let cwd = self.active().map(|session| Path::new(&session.cwd));
        self.lines.iter().flat_map(|line| line.images.iter().chain(&line.files).map(String::as_str)
            .chain(line.edit.iter().map(|edit| edit.path.as_str())))
            .filter_map(|path| crate::file_preview::transcript_hint(Path::new(path), cwd)).collect()
    }

    pub(super) fn prepare_file_links(&self) {
        let roots = self.file_reference_roots(false);
        let mut checks = self.file_link_checks.borrow_mut();
        if checks.session != self.active_id || checks.roots != roots {
            *checks = FileLinkChecks { generation: checks.generation.wrapping_add(1),
                session: self.active_id.clone(), roots, ..Default::default() };
        }
    }

    pub(super) fn linked_file_path(&self, reference: &str) -> Option<String> {
        let mut checks = self.file_link_checks.borrow_mut();
        let cached = checks.found.get(reference);
        let path = cached.and_then(|(_, path)| path.clone());
        if cached.is_none_or(|(when, _)| when.elapsed() >= std::time::Duration::from_secs(30)) && !checks.busy {
            checks.requested.insert(reference.to_owned());
        }
        path
    }

    pub(super) fn check_rendered_file_links(&self, cx: &mut Context<Self>) {
        let (generation, roots, references) = {
            let mut checks = self.file_link_checks.borrow_mut();
            if checks.busy || checks.requested.is_empty() { return; }
            checks.busy = true;
            (checks.generation, checks.roots.clone(), checks.requested.drain().take(24).collect::<Vec<_>>())
        };
        let hints = self.file_reference_hints();
        let load = cx.background_spawn(async move {
            references.into_iter().map(|reference| {
                let path = crate::file_preview::resolve_link(&reference, &roots, &hints)
                    .map(|path| path.to_string_lossy().into_owned());
                (reference, path)
            }).collect::<Vec<_>>()
        });
        cx.spawn(async move |shell, cx| {
            let results = load.await;
            let _ = shell.update(cx, |shell, cx| {
                let mut checks = shell.file_link_checks.borrow_mut();
                if checks.generation != generation { return; }
                checks.busy = false;
                let now = std::time::Instant::now();
                checks.found.extend(results.into_iter().map(|(reference, path)| (reference, (now, path))));
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn verify_linked_file(&self, path: &str, cx: &mut Context<Self>) -> bool {
        if Path::new(path).exists() { return true; }
        self.file_link_checks.borrow_mut().found.retain(|_, (_, resolved)| resolved.as_deref() != Some(path));
        cx.notify();
        false
    }

    pub(super) fn open_file_sheet(&mut self, path: String, edits: Vec<FileEdit>, cx: &mut Context<Self>) {
        self.open_file_with_action(path, edits, FileAction::View, cx);
    }

    pub(super) fn open_file_with_action(&mut self, path: String, edits: Vec<FileEdit>, action: FileAction, cx: &mut Context<Self>) {
        self.preview_selection.borrow_mut().clear();
        self.file_sheet_generation = self.file_sheet_generation.wrapping_add(1);
        let generation = self.file_sheet_generation;
        let relative = !Path::new(&path).is_absolute();
        let recorded = !edits.is_empty();
        let roots = if relative { self.file_reference_roots(recorded) } else { Vec::new() };
        let hints = if relative && !recorded { self.file_reference_hints() } else { Vec::new() };
        let path = if recorded && relative && roots.len() == 1 && roots[0].is_absolute() {
            roots[0].join(&path).display().to_string()
        } else { path };
        if action == FileAction::CopyPath && Path::new(&path).is_absolute() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(path));
            self.file_sheet = None;
            cx.notify();
            return;
        }
        self.file_sheet = Some(FileSheet { path: path.clone(), edits, result: None, editor: None,
            changes: false, source: false, markdown: false, focus: cx.focus_handle(), scroll: ScrollHandle::new(), action });
        let load = cx.background_spawn(async move {
            let result = crate::file_preview::read(&path, &roots, &hints, action == FileAction::View, recorded);
            if relative && !recorded && matches!(result, Err(Notice::Key("preview.missing"))) {
                Err(Notice::Key(if roots.is_empty() { "preview.missingWithoutWorkspace" } else { "preview.referenceMissing" }))
            } else { result }
        });
        cx.spawn(async move |shell, cx| {
            let result = load.await;
            let _ = shell.update(cx, |shell, cx| shell.finish_file_preview(generation, result, cx));
        }).detach();
        cx.notify();
    }
    fn finish_file_preview(&mut self, generation: u64, result: Result<Preview, Notice>, cx: &mut Context<Self>) {
        if generation != self.file_sheet_generation { return; }
        let Some(sheet) = self.file_sheet.as_mut() else { return; };
        if let Ok(preview) = &result {
            if !matches!(preview.content, Content::Ambiguous(_)) {
                sheet.path = preview.path.display().to_string();
                match sheet.action {
                    FileAction::View => {}
                    FileAction::Open => cx.open_with_system(&preview.path),
                    FileAction::Reveal => cx.reveal_path(&preview.path),
                    FileAction::CopyPath => cx.write_to_clipboard(gpui::ClipboardItem::new_string(sheet.path.clone())),
                }
                if sheet.action != FileAction::View {
                    self.file_sheet = None;
                    cx.notify();
                    return;
                }
            }
            if let Content::Text { text, .. } = &preview.content {
                sheet.markdown = is_markdown(&preview.path) && markdown_previewable(text);
                sheet.source = !sheet.markdown;
                let text = text.clone();
                sheet.editor = Some(cx.new(|cx| { let mut input = TextInput::new("", false, cx).editor().read_only(); input.set_text(text, cx); input }));
            }
        }
        if matches!(result, Err(Notice::Key("preview.missing"))) && !sheet.edits.is_empty() { sheet.changes = true; }
        sheet.result = Some(result); cx.notify();
    }

    fn reset_file_preview_selection(&mut self) {
        self.preview_selection.borrow_mut().clear();
        if let Some(sheet) = &self.file_sheet { sheet.scroll.set_offset(point(px(0.), px(0.))); }
    }

    pub(super) fn file_sheet_layer(&self, viewport: gpui::Size<gpui::Pixels>, text_system: &gpui::WindowTextSystem, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.preview_selection.borrow_mut().begin_render();
        let Some(sheet) = self.file_sheet.as_ref() else { self.preview_selection.borrow_mut().finish_render(); return None; };
        let p = self.paint();
        let card_width = (f32::from(viewport.width) - 40.).clamp(0., 860.);
        let card_height_limit = (f32::from(viewport.height) * 0.82).min(900.);
        let width = (card_width - 46.).max(0.); // Borders, body padding and scrollbar.
        let description = if sheet.edits.is_empty() { self.t("preview.readOnly") }
            else { format!("{} {}  +{} −{}", sheet.edits.len(), self.t("preview.edits"),
                sheet.edits.iter().map(|edit| edit.add).sum::<u32>(), sheet.edits.iter().map(|edit| edit.del).sum::<u32>()) };
        let mut body = Vec::new();
        if sheet.changes {
            if matches!(sheet.result, Some(Err(Notice::Key("preview.missing")))) {
                body.push(div().mb(px(12.)).text_size(px(12.)).text_color(rgb(p.muted)).child(self.t("preview.missingHistory")).into_any_element());
            }
            for (index, edit) in sheet.edits.iter().enumerate() {
                body.push(div().mb(px(18.)).child(div().mb(px(8.)).text_size(px(12.)).text_color(rgb(p.muted))
                    .child(format!("{} · {}  +{} −{}", self.t("preview.editN").replace("{n}", &(index + 1).to_string()), edit.badge, edit.add, edit.del)))
                    .child(div().w_full().min_w_0().font_family("Consolas").text_size(px(12.)).line_height(px(19.)).children(edit.hunks.iter().enumerate().map(|(row, hunk)| {
                        let (prefix, color) = match hunk.kind { crate::diff::HunkKind::Add => ("+", p.ok), crate::diff::HunkKind::Del => ("−", p.err),
                            crate::diff::HunkKind::Meta => ("", p.muted), _ => (" ", p.text) };
                        div().w_full().min_w_0().whitespace_normal().text_color(rgb(color)).child(
                            self.scoped_text(&[Span::plain(format!("{prefix} {}", hunk.text))], format!("preview-diff-{index}-{row}"), SelectionScope::Preview, Some(cx)))
                    }))).into_any_element());
            }
        } else {
            match sheet.result.as_ref() {
                None => body.push(div().child(self.t("preview.loading")).into_any_element()),
                Some(Err(error)) => body.push(div().text_color(rgb(p.err)).child(error.render(&self.settings.locale)).into_any_element()),
                Some(Ok(preview)) => match &preview.content {
                    Content::Located => {}
                    Content::Directory => body.push(div().child(self.t("preview.folder")).into_any_element()),
                    Content::Binary => body.push(div().child(self.t("preview.binary")).into_any_element()),
                    Content::Ambiguous(paths) => {
                        body.push(div().mb(px(12.)).child(self.t("preview.ambiguous")).into_any_element());
                        for (index, path) in paths.iter().enumerate() {
                            let path = path.display().to_string(); let edits = sheet.edits.clone(); let action = sheet.action;
                            body.push(self.dynamic_button(format!("file-choice-{index}"), path.clone(), cx, move |shell, cx| shell.open_file_with_action(path.clone(), edits.clone(), action, cx)));
                        }
                    }
                    Content::Image => {
                        let path = preview.path.clone();
                        body.push(self.preview_image(path.clone().into(), &self.file_preview_images, None).id("tf-file-image").w_full().max_h(px(540.)).object_fit(ObjectFit::Contain).rounded(px(8.)).cursor_pointer()
                            .on_click(cx.listener(move |shell, _, _, cx| { shell.lightbox = Some(path.clone().into()); cx.notify(); })).into_any_element());
                    }
                    Content::Text { text, truncated } => {
                        let markdown = is_markdown(&preview.path);
                        let note = format!("{} B · {}{}{}", preview.size, self.t("preview.current"),
                            if *truncated { self.t("preview.truncated") } else { String::new() },
                            if markdown { self.t("preview.passive") } else { String::new() });
                        body.push(div().mb(px(12.)).text_size(px(12.)).text_color(rgb(p.muted)).child(note).into_any_element());
                        if sheet.markdown {
                            body.push(div().flex().flex_wrap().gap(px(8.)).mb(px(12.))
                                .child(self.page_button("tf-rendered", self.t("preview.rendered"), !sheet.source, cx, |shell, cx| {
                                    if let Some(sheet) = shell.file_sheet.as_mut() { sheet.source = false; }
                                    shell.reset_file_preview_selection(); cx.notify();
                                }))
                                .child(div().debug_selector(|| "tf-source".into()).child(self.page_button("tf-source", self.t("preview.source"), sheet.source, cx, |shell, cx| {
                                    if let Some(sheet) = shell.file_sheet.as_mut() { sheet.source = true; }
                                    shell.reset_file_preview_selection(); cx.notify();
                                }))).into_any_element());
                        }
                        if text.is_empty() { body.push(div().child(self.t("preview.empty")).into_any_element()); }
                        else if markdown && !sheet.source {
                            let layout = MarkdownLayout { text_system, width, font_size: 14., line_height: 25., color: p.text,
                                surface: None, scope: SelectionScope::Preview, compact: false };
                            body.extend(self.markdown_blocks(text, 0, layout, Some(cx)));
                        }
                        else if let Some(editor) = &sheet.editor { body.push(div().font_family("Consolas").child(editor.clone()).into_any_element()); }
                    }
                },
            }
        }
        self.preview_selection.borrow_mut().finish_render();
        let path = PathBuf::from(&sheet.path); let reveal = path.clone(); let copy = sheet.path.clone();
        let resolved = sheet.result.as_ref().and_then(|result| result.as_ref().ok()).filter(|preview| !matches!(preview.content, Content::Ambiguous(_)));
        let can_open = resolved.is_some_and(|preview| !matches!(preview.content, Content::Directory));
        let can_reveal = resolved.is_some();
        let unavailable = |key| div().flex_shrink_0().px(px(12.)).py(px(6.)).rounded(px(8.)).border_1().border_color(rgb(p.line))
            .text_size(px(13.)).opacity(0.45).child(self.t(key)).into_any_element();
        let title = sheet.edits.first().map(|edit| edit.name.clone()).or_else(|| path.file_name().map(|name| name.to_string_lossy().into_owned())).unwrap_or_else(|| copy.clone());
        Some(div().id("tf-sheet").absolute().top_0().left_0().size_full().flex().items_center().justify_center().px(px(20.)).py(px(28.))
            .bg(rgba(0x0000008c)).occlude().track_focus(&sheet.focus).key_context("ChatSelection")
            .on_action(cx.listener(|shell, _: &crate::input::Copy, _, cx| {
                let text = shell.preview_selection.borrow().text();
                if !text.is_empty() { cx.write_to_clipboard(gpui::ClipboardItem::new_string(text)); }
            }))
            .on_action(cx.listener(|shell, _: &crate::input::SelectAll, window, cx| {
                if let Some(editor) = shell.file_sheet.as_ref().filter(|sheet| sheet.source && !sheet.changes).and_then(|sheet| sheet.editor.clone()) {
                    editor.update(cx, |input, cx| { window.focus(&input.focus_handle); input.select_all_text(cx); });
                } else { shell.preview_selection.borrow_mut().select_all(); }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, cx.listener(|shell, _, _, _| { shell.preview_selection.borrow_mut().dragging = false; }))
            .on_click(cx.listener(|shell, _, _, cx| { shell.file_sheet = None; cx.notify(); }))
            .child(div().id("tf-sheet-card").debug_selector(|| "tf-sheet-card".into()).w(px(card_width)).max_h(px(card_height_limit)).flex().flex_col().rounded(px(16.))
                .bg(rgb(p.card)).border_1().border_color(rgb(p.line)).overflow_hidden().on_click(|_, _, cx| cx.stop_propagation())
                .child(div().flex_shrink_0().p(px(18.)).flex().gap(px(16.)).items_center().child(div().flex_1().min_w_0()
                    .child(div().truncate().text_size(px(15.)).line_height(px(22.)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().mt(px(4.)).text_size(px(12.5)).line_height(px(19.)).text_color(rgb(p.muted)).child(description)))
                    .child(self.page_button("tf-close", self.t("preview.close"), false, cx, |shell, cx| { shell.file_sheet = None; cx.notify(); })))
                .child(div().flex_shrink_0().w_full().min_w_0().whitespace_normal().px(px(18.)).mb(px(12.))
                    .text_size(px(12.5)).line_height(px(19.)).text_color(rgb(p.muted)).child(sheet.path.clone()))
                .child(div().flex_shrink_0().px(px(18.)).pb(px(12.)).flex().flex_wrap().gap(px(8.))
                    .child(self.page_button("tf-content", self.t("preview.content"), !sheet.changes, cx, |shell, cx| {
                        if let Some(sheet) = shell.file_sheet.as_mut() { sheet.changes = false; }
                        shell.reset_file_preview_selection(); cx.notify();
                    }))
                    .child(self.page_button("tf-changes", self.t("preview.changes"), sheet.changes, cx, |shell, cx| {
                        if let Some(sheet) = shell.file_sheet.as_mut() { if !sheet.edits.is_empty() { sheet.changes = true; } }
                        shell.reset_file_preview_selection(); cx.notify();
                    }))
                    .child(if can_open { self.page_button("tf-open", self.t("preview.open"), false, cx, move |_, cx| cx.open_with_system(&path)) } else { unavailable("preview.open") })
                    .child(if can_reveal { self.page_button("tf-reveal", self.t("preview.reveal"), false, cx, move |_, cx| cx.reveal_path(&reveal)) } else { unavailable("preview.reveal") })
                    .child(self.page_button("tf-copy", self.t("preview.copyPath"), false, cx, move |_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()))))
                    .when(resolved.is_some_and(|preview| matches!(preview.content, Content::Text { .. })), |toolbar| toolbar.child(
                        div().debug_selector(|| "tf-copy-source".into()).child(
                        self.page_button("tf-copy-source", self.t("preview.copySource"), false, cx, |shell, cx| {
                            if let Some(Ok(Preview { content: Content::Text { text, .. }, .. })) = shell.file_sheet.as_ref().and_then(|sheet| sheet.result.as_ref()) {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                            }
                        })))))
                .child(div().relative().flex().flex_col().flex_auto().min_h_0().w_full()
                    .child(div().id("tf-sheet-body").debug_selector(|| "tf-sheet-body".into()).flex_auto().min_h_0().w_full()
                        .overflow_y_scroll().map(restrict_scroll_to_axis).scrollbar_width(px(8.)).track_scroll(&sheet.scroll).p(px(18.))
                        .on_mouse_down(MouseButton::Right, cx.listener(|shell, event: &MouseDownEvent, _, cx| {
                            let text = shell.preview_selection.borrow().text();
                            if !text.is_empty() {
                                shell.menu = Some(OpenMenu { kind: MenuKind::PreviewText(text), at: event.position });
                                cx.stop_propagation(); cx.notify();
                            }
                        }))
                        .child(div().debug_selector(|| "tf-sheet-text".into()).w(px(width)).max_w_full().min_w_0().flex().flex_col().children(body)))
                    .child(self.vertical_scrollbar(ScrollArea::FilePreview, &sheet.scroll, cx)))).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn markdown_file_preview_wraps_and_copies_its_own_selection(cx: &mut gpui::TestAppContext) {
        cx.update(bind_keys);
        cx.update(crate::input::bind_keys);
        let raw = format!("# 示例标题\n\n第一段：蓝色天空。\n\n- 长行：`{}`\n- 第二项：[说明](https://example.test)\n\n结束", "0123456789".repeat(26));
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let settings = DesktopSettings { locale: "zh".into(), ..Default::default() };
            let mut shell = Shell::new_view(settings, Default::default(), Vec::new(), cx);
            let path = PathBuf::from("example.md");
            shell.file_sheet = Some(FileSheet { path: path.display().to_string(), edits: Vec::new(), result: None, editor: None,
                changes: false, source: false, markdown: false, focus: cx.focus_handle(), scroll: ScrollHandle::new(), action: FileAction::View });
            shell.finish_file_preview(0, Ok(Preview { path, size: raw.len() as u64, content: Content::Text { text: raw.clone(), truncated: false } }), cx);
            shell
        });
        cx.simulate_resize(gpui::size(px(660.), px(720.)));
        cx.update(|window, app| window.draw(app).clear());
        let card = cx.debug_bounds("tf-sheet-card").unwrap();
        let body = cx.debug_bounds("tf-sheet-body").unwrap();
        let title = cx.debug_bounds("select-rich-0-0").unwrap();
        let paragraph = cx.debug_bounds("select-rich-0-1").unwrap();
        let long_row = cx.debug_bounds("select-rich-0-2-0").unwrap();
        assert!(card.right() <= px(640.) && body.bottom() <= card.bottom());
        assert!(long_row.right() < card.right() && long_row.size.height > px(49.), "{long_row:?} in {card:?}");

        let start = point(title.left() + px(1.), title.center().y);
        let end = point(paragraph.right() - px(1.), paragraph.center().y);
        cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
        cx.simulate_mouse_move(end, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
        cx.simulate_keystrokes("ctrl-c");
        let clipboard = |cx: &mut gpui::VisualTestContext| cx.update(|_, app| app.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default());
        assert_eq!(clipboard(cx), "示例标题\n第一段：蓝色天空。");
        assert!(cx.update(|_, app| shell.read(app).text_selection.borrow().text().is_empty()));

        cx.simulate_keystrokes("ctrl-a ctrl-c");
        let rendered = clipboard(cx);
        assert!(rendered.ends_with("• 第二项：说明\n结束"), "{rendered}");
        assert!(!rendered.contains("https://example.test"));
        let copy_source = cx.debug_bounds("tf-copy-source").unwrap().center();
        cx.simulate_click(copy_source, Default::default());
        assert_eq!(clipboard(cx), raw);

        let switch_to_source = cx.debug_bounds("tf-source").unwrap().center();
        cx.simulate_click(switch_to_source, Default::default());
        cx.update(|window, app| window.draw(app).clear());
        assert!(cx.debug_bounds("select-rich-0-0").is_none());
        cx.update(|_, app| app.write_to_clipboard(gpui::ClipboardItem::new_string(String::new())));
        cx.simulate_keystrokes("ctrl-a ctrl-c");
        assert_eq!(clipboard(cx), raw);
    }
}
