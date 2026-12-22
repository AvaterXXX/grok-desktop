//! Existing new-chat project picker: name, ordered directories, and known projects.
use super::*;

#[derive(Clone, Default)]
pub(super) struct ProjectDraft { pub id: String, pub name: String, pub dirs: Vec<String> }

#[derive(Clone, Copy)]
enum FolderChoice { Add, WorkDir }

impl ProjectDraft {
    fn from_project(project: &projects::Project, cwd: &str) -> Self {
        let mut dirs = project.dirs.clone();
        if let Some(index) = dirs.iter().position(|dir| projects::dir_key(dir) == projects::dir_key(cwd)) {
            dirs[..=index].rotate_right(1);
        }
        Self { id: project.id.clone(), name: project.name.clone(), dirs }
    }

    fn add_directory(&mut self, dir: &str) -> bool {
        let key = projects::dir_key(dir);
        if !projects::is_local_dir(dir) || self.dirs.len() >= 24 || self.dirs.iter().any(|path| projects::dir_key(path) == key) {
            return false;
        }
        self.dirs.push(projects::trim_dir(dir));
        true
    }

    fn replace_work_directory(&mut self, dir: &str) -> bool {
        if !projects::is_local_dir(dir) { return false; }
        if self.dirs.is_empty() { return self.add_directory(dir); }
        let key = projects::dir_key(dir);
        if let Some(index) = self.dirs.iter().enumerate().skip(1)
            .find_map(|(index, path)| (projects::dir_key(path) == key).then_some(index)) {
            self.dirs.remove(index);
        }
        self.dirs[0] = projects::trim_dir(dir);
        true
    }
}

impl Shell {
    pub(super) fn open_project_picker(&mut self, cx: &mut Context<Self>) {
        self.project_picker_generation = self.project_picker_generation.wrapping_add(1);
        let cwd = if self.last_new_session_cwd.is_empty() {
            self.active().map(|session| session.cwd.as_str()).unwrap_or("")
        } else {
            &self.last_new_session_cwd
        };
        let mut draft = ProjectDraft::default();
        draft.add_directory(cwd);
        self.project_draft = Some(draft);
        self.open_dialog(DialogAction::NewProject, cx);
    }
    fn apply_project_folder(&mut self, choice: FolderChoice, path: &str, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.project_draft else { return; };
        let changed = match choice {
            FolderChoice::Add => draft.add_directory(path),
            FolderChoice::WorkDir => draft.replace_work_directory(path),
        };
        if !changed {
            if !projects::is_local_dir(path) {
                self.finish_project_picker(Some(self.t("project.invalidDir")));
                cx.notify();
            }
            return;
        }
        self.clear_project_picker_error();
        cx.notify();
    }

    fn choose_project_folder(&mut self, choice: FolderChoice, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.as_mut().filter(|dialog| !dialog.choosing_folder) else { return; };
        dialog.choosing_folder = true;
        let generation = self.project_picker_generation;
        let title = self.t(match choice { FolderChoice::Add => "project.addDir", FolderChoice::WorkDir => "project.chooseWorkDir" });
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(title.into()) });
        cx.spawn(async move |shell, cx| {
            let result = match receiver.await {
                Ok(Ok(paths)) => Ok(paths.and_then(|paths| paths.into_iter().next())),
                Ok(Err(error)) => Err(error.to_string()),
                Err(_) => Ok(None),
            };
            let _ = shell.update(cx, |shell, cx| shell.complete_project_folder(generation, choice, result, cx));
        }).detach();
    }

    fn complete_project_folder(&mut self, generation: u64, choice: FolderChoice, result: Result<Option<PathBuf>, String>, cx: &mut Context<Self>) {
        if self.project_picker_generation != generation || self.project_draft.is_none() { return; }
        let Some(dialog) = self.dialog.as_mut().filter(|dialog| dialog.choosing_folder) else { return; };
        dialog.choosing_folder = false;
        dialog.focus_pending = true;
        match result {
            Ok(Some(path)) => self.apply_project_folder(choice, &path.to_string_lossy(), cx),
            Ok(None) => {}
            Err(error) => self.finish_project_picker(Some(error)),
        }
        cx.notify();
    }

    pub(super) fn create_project_session(&mut self, name: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let mut draft = self.project_draft.clone().ok_or_else(|| "项目选择已关闭".to_string())?;
        draft.name = name.trim().chars().take(80).collect();
        if draft.name.is_empty() { return Err(self.t("project.needName")); }
        if draft.dirs.is_empty() { return Err(self.t("project.needDir")); }
        if !Path::new(&draft.dirs[0]).is_dir() { return Err(self.t("project.invalidDir")); }
        self.start_new_session(Some(draft.dirs[0].clone()), cx);
        if !self.creating_session { return Err(self.status.render(&self.settings.locale)); }
        self.pending_project = Some(draft);
        Ok(())
    }
    pub(super) fn finish_project_session(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let pending = self.pending_project.take();
        let Some(session) = self.sessions.iter().find(|session| session.id == session_id) else { return; };
        let selection = pending.map(|draft| projects::Project { id: draft.id, name: draft.name, dirs: draft.dirs })
            .or_else(|| projects::project_for_session(session, &self.settings.projects, &self.settings.session_projects).cloned());
        let Some(selection) = selection else { return; };
        let mut projects = self.settings.projects.clone();
        let mut links = self.settings.session_projects.clone();
        let mut order = self.settings.project_order.clone();
        projects::save_new_session_project(&mut projects, &mut links, &mut order, selection, session, &self.sessions);
        let _ = self.persist_projects(projects, links, order);
        cx.notify();
    }

    pub(super) fn project_picker_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.paint();
        let dirs = self.project_draft.as_ref().map(|draft| draft.dirs.as_slice()).unwrap_or_default();
        let rows = dirs.iter().enumerate().map(|(index, path)| {
            div().id(("project-dir", index)).flex().items_center().gap(px(8.))
                .px(px(10.)).py(px(8.)).rounded(px(10.)).border_1().border_color(rgb(p.line)).bg(rgb(p.card))
                .tooltip({
                    let path = path.clone();
                    move |_, cx| cx.new(|_| library_pages::PathTooltip(path.clone())).into()
                })
                .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).child(path.clone()))
                .when(index == 0, |row| row
                    .child(div().flex_shrink_0().whitespace_nowrap().text_size(px(11.)).text_color(rgb(p.muted)).child(self.t("project.primary")))
                    .child(div().id("project-change-work-dir").debug_selector(|| "project-change-work-dir".into()).tab_index(0)
                        .flex_shrink_0().whitespace_nowrap().px(px(8.)).py(px(3.)).rounded(px(6.))
                        .border_1().border_color(rgb(p.line)).text_size(px(12.)).cursor_pointer().hover(|button| button.bg(rgb(p.hover)))
                        .child(self.t("project.changeWorkDir"))
                        .on_click(cx.listener(|shell, _, _, cx| shell.choose_project_folder(FolderChoice::WorkDir, cx)))))
                .when(index > 0, |row| row.child(div().id(("project-primary", index)).tab_index(0).flex_shrink_0().cursor_pointer()
                    .text_size(px(12.)).text_color(rgb(p.muted)).hover(|button| button.text_color(rgb(p.text)))
                    .child(self.t("project.makePrimary")).on_click(cx.listener(move |shell, _, _, cx| {
                        if let Some(draft) = &mut shell.project_draft {
                            if index < draft.dirs.len() { draft.dirs[..=index].rotate_right(1); }
                        }
                        shell.clear_project_picker_error();
                        cx.notify();
                    }))))
                .when(dirs.len() > 1, |row| row.child(div().id(("project-remove", index)).tab_index(0).flex_shrink_0().cursor_pointer()
                    .text_size(px(12.)).text_color(rgb(p.muted)).hover(|button| button.text_color(rgb(p.text)))
                    .child(self.t("project.removeDir")).on_click(cx.listener(move |shell, _, _, cx| {
                        if let Some(draft) = &mut shell.project_draft {
                            if draft.dirs.len() > 1 && index < draft.dirs.len() { draft.dirs.remove(index); }
                        }
                        shell.clear_project_picker_error();
                        cx.notify();
                    }))))
        }).collect::<Vec<_>>();
        let recent = &self.last_new_session_cwd;
        let mut known = self.settings.projects.iter().map(|project| ProjectDraft::from_project(project, "")).collect::<Vec<_>>();
        let mut seen: HashSet<_> = known.iter().flat_map(|project| &project.dirs).map(|dir| projects::dir_key(dir)).collect();
        for cwd in self.sessions.iter().map(|session| &session.cwd).chain([recent]).filter(|cwd| projects::is_local_dir(cwd)) {
            if seen.insert(projects::dir_key(cwd)) {
                known.push(ProjectDraft { id: String::new(), name: projects::folder_name(cwd), dirs: vec![cwd.clone()] });
            }
        }
        let known = known.into_iter().enumerate().map(|(index, project)| {
            let is_recent = project.dirs.iter().any(|dir| projects::dir_key(dir) == projects::dir_key(recent));
            let mut selection = project.clone();
            if let Some(index) = selection.dirs.iter().position(|dir| projects::dir_key(dir) == projects::dir_key(recent)) {
                selection.dirs[..=index].rotate_right(1);
            }
            let paths = project.dirs.join("  ·  ");
            div().id(("known-project", index)).tab_index(0).flex().flex_col().gap(px(2.)).flex_shrink_0()
                .px(px(12.)).py(px(9.)).rounded(px(10.)).border_1().bg(rgb(p.card))
                .border_color(rgb(if is_recent { p.text } else { p.line })).cursor_pointer().hover(|row| row.border_color(rgb(p.text)))
                .tooltip({
                    let paths = paths.clone();
                    move |_, cx| cx.new(|_| library_pages::PathTooltip(paths.clone())).into()
                })
                .child(div().truncate().text_size(px(13.5)).line_height(px(20.)).font_weight(FontWeight::SEMIBOLD).child(project.name.clone()))
                .child(div().truncate().text_size(px(12.)).line_height(px(18.)).text_color(rgb(p.muted)).child(paths))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    if selection.id.is_empty() {
                        shell.apply_project_folder(FolderChoice::Add, &selection.dirs[0], cx);
                    } else {
                        shell.project_draft = Some(selection.clone());
                        shell.clear_project_picker_error();
                        if let Some(input) = shell.dialog.as_ref().and_then(|dialog| dialog.input.clone()) {
                            input.update(cx, |input, cx| input.set_text(selection.name.clone(), cx));
                        }
                        cx.notify();
                    }
                }))
        }).collect::<Vec<_>>();
        let folder_choice = if dirs.is_empty() { FolderChoice::WorkDir } else { FolderChoice::Add };
        div().flex_shrink_0()
            .child(div().flex().flex_col().gap(px(6.)).mb(px(8.)).children(rows))
            .child(div().id("cwd-picker-add").tab_index(0).px(px(12.)).py(px(9.)).mb(px(12.)).rounded(px(10.))
                .border_1().border_dashed().border_color(rgb(p.line)).hover(|row| row.border_color(rgb(p.text)))
                .text_size(px(13.)).cursor_pointer().child(self.t(if dirs.is_empty() { "project.chooseWorkDir" } else { "project.addDir" }))
                .on_click(cx.listener(move |shell, _, _, cx| shell.choose_project_folder(folder_choice, cx))))
            .child(div().id("cwd-picker-list").max_h(px(280.)).overflow_y_scroll().flex().flex_col().gap(px(6.)).mb(px(12.)).children(known))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn new_chat_keeps_the_form_open_and_name_editable_when_picking_directories(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut settings = DesktopSettings { locale: "zh".into(), ..Default::default() };
            settings.projects.push(projects::Project {
                id: "p-fixture".into(), name: "目录示例".into(),
                dirs: vec![r"D:\previous".into(), r"D:\extra".into(), r"D:\keep".into()],
            });
            let mut shell = Shell::new_view(settings, Default::default(), Vec::new(), cx);
            shell.last_new_session_cwd = r"D:\previous".into();
            shell.open_project_picker(cx);
            shell
        });
        cx.simulate_resize(gpui::size(px(900.), px(700.)));
        cx.update(|window, app| window.draw(app).clear());
        let button = cx.debug_bounds("project-change-work-dir").expect("prefilled working directory has a Change button");
        let card = cx.debug_bounds("new-chat-card").unwrap();
        assert!(button.size.width > px(24.) && button.right() <= card.right());
        cx.simulate_click(point(card.left() - px(10.), card.center().y), Default::default());

        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                let input = shell.dialog.as_ref().unwrap().input.clone().unwrap();
                let draft = shell.project_draft.as_ref().unwrap();
                assert_eq!(draft.dirs, [r"D:\previous"]);
                assert!(draft.id.is_empty());
                assert!(input.read(cx).text().is_empty());
                shell.apply_project_folder(FolderChoice::Add, r"D:\extra", cx);
                shell.apply_project_folder(FolderChoice::Add, r"D:\keep", cx);
                assert!(input.read(cx).text().is_empty());

                // GPUI's in-memory platform does not open the OS folder picker.
                let generation = shell.project_picker_generation;
                shell.dialog.as_mut().unwrap().choosing_folder = true;
                shell.cancel_dialog(cx);
                shell.complete_project_folder(generation, FolderChoice::WorkDir, Ok(Some(r"d:\extra\".into())), cx);
                assert_eq!(shell.project_draft.as_ref().unwrap().dirs, [r"d:\extra", r"D:\keep"]);
                assert!(input.read(cx).text().is_empty());

                input.update(cx, |input, cx| input.set_text("手动输入的名称", cx));
                shell.dialog.as_mut().unwrap().choosing_folder = true;
                shell.complete_project_folder(generation, FolderChoice::WorkDir, Ok(None), cx);
                assert_eq!(shell.project_draft.as_ref().unwrap().dirs, [r"d:\extra", r"D:\keep"]);
                assert_eq!(input.read(cx).text().to_string(), "手动输入的名称");
                window.focus(&shell.dialog.as_ref().unwrap().focus);
            });
            window.draw(app).clear();
            let input = shell.read(app).dialog.as_ref().unwrap().input.as_ref().unwrap();
            assert!(input.read(app).focus_handle.is_focused(window));
        });

        cx.update(|_, app| shell.update(app, |shell, cx| {
            let directory = Path::new(env!("CARGO_MANIFEST_DIR"));
            let selected = directory.to_string_lossy().into_owned();
            shell.dialog.as_mut().unwrap().choosing_folder = true;
            shell.complete_project_folder(shell.project_picker_generation, FolderChoice::WorkDir, Ok(Some(directory.to_path_buf())), cx);
            let name = shell.dialog.as_ref().unwrap().input.as_ref().unwrap().read(cx).text().to_string();
            assert_eq!(name, "手动输入的名称");

            // Deliberately use an unavailable executable. This exercises create without running the user's CLI.
            shell.cli.path = directory.join(format!("missing-directory-fixture-{}.exe", std::process::id())).display().to_string();
            shell.create_project_session(&name, cx).unwrap();
            assert_eq!(shell.last_new_session_cwd, selected);
            assert_eq!(shell.pending_project.as_ref().unwrap().dirs, [selected, r"D:\keep".into()]);
            assert!(matches!(shell.events.recv_timeout(std::time::Duration::from_secs(1)), Ok(LiveEvent::Failed(_))));
        }));
    }
}
