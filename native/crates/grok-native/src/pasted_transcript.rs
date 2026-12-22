//! Presentation of Markdown copied from Grok Desktop and pasted into a message.
use super::*;
use std::ops::Range;

const ENTRIES_PER_PAGE: usize = 24;

// Only unwrap the paired history markers used by pasted chat exports. Keep HTML
// examples in code fences and the original message used by copy/edit untouched.
pub(super) fn display_prompt(body: &str) -> std::borrow::Cow<'_, str> {
    if !body.contains("<details><summary>") { return body.into(); }
    let mut fence = markdown::FenceState::default();
    let mut lines = Vec::new();
    let mut pending = None;
    let mut changed = false;
    for line in body.lines() {
        if !fence.is_open() {
            let summary = line.trim().strip_prefix("<details><summary>")
                .and_then(|s| s.strip_suffix("</summary>"))
                .filter(|s| s.split_once(' ').is_some_and(|(count, label)| count.parse::<usize>().is_ok()
                    && matches!(label, "previous message" | "previous messages")));
            if let Some(summary) = summary {
                pending = Some((lines.len(), summary));
            } else if line.trim() == "</details>" {
                if let Some((start, title)) = pending.take() {
                    lines[start] = format!("\n**{title}**\n").into();
                    lines.push(std::borrow::Cow::Borrowed(""));
                    changed = true;
                    continue;
                }
            }
        }
        fence.advance(line);
        lines.push(std::borrow::Cow::Borrowed(line));
    }
    if changed { lines.join("\n").into() } else { body.into() }
}

struct Entry { role: Role, body: Range<usize> }

struct Transcript { title: String, entries: Vec<Entry> }

pub(super) struct TranscriptView {
    hash: u64,
    transcript: Option<Rc<Transcript>>,
    page: usize,
    thoughts: HashMap<usize, bool>,
}

fn role_heading(line: &str) -> Option<Role> {
    match line.trim_end() {
        "## 你" | "## You" => Some(Role::User),
        "## Grok" => Some(Role::Assistant),
        "## 思考" | "## Thought" => Some(Role::Thought),
        "## 工具" | "## Tool" => Some(Role::Tool),
        "## 系统" | "## 系統" | "## System" => Some(Role::System),
        _ => None,
    }
}

fn parse(body: &str) -> Option<Transcript> {
    let (heading, rest) = body.split_once('\n')?;
    let title = heading.strip_prefix("# ")?.trim();
    if title.is_empty() || role_heading(rest.lines().find(|line| !line.trim().is_empty())?).is_none() {
        return None;
    }
    let mut entries: Vec<Entry> = Vec::new();
    let mut at = heading.len() + 1;
    let mut fence = markdown::FenceState::default();
    for line in rest.split_inclusive('\n') {
        if !fence.is_open() {
            if let Some(role) = role_heading(line) {
                if let Some(previous) = entries.last_mut() { previous.body.end = at; }
                entries.push(Entry { role, body: at + line.len()..body.len() });
            }
        }
        fence.advance(line.trim_end_matches(['\n', '\r']));
        at += line.len();
    }
    if !entries.iter().any(|entry| entry.role == Role::User)
        || !entries.iter().any(|entry| entry.role == Role::Assistant) {
        return None;
    }
    Some(Transcript { title: title.into(), entries })
}

impl Shell {
    pub(super) fn is_pasted_transcript(&self, mark: usize) -> bool {
        self.pasted_transcripts.borrow().get(&mark).is_some_and(|view| view.transcript.is_some())
    }

    pub(super) fn pasted_document(&self, body: &str, mark: usize, layout: MarkdownLayout<'_>, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !body.starts_with("# ") {
            self.pasted_transcripts.borrow_mut().remove(&mark);
            return None;
        }
        let hash = fnv64(body);
        let (transcript, page) = {
            let mut views = self.pasted_transcripts.borrow_mut();
            if views.len() >= 16 && !views.contains_key(&mark) { views.retain(|index, _| index.abs_diff(mark) < 8); }
            let view = views.entry(mark).or_insert_with(|| TranscriptView { hash, transcript: parse(body).map(Rc::new),
                page: 0, thoughts: HashMap::new() });
            if view.hash != hash {
                *view = TranscriptView { hash, transcript: parse(body).map(Rc::new), page: 0, thoughts: HashMap::new() };
            }
            (view.transcript.clone()?, view.page)
        };
        let entries: Vec<_> = transcript.entries.iter().enumerate()
            .filter(|(_, entry)| self.settings.general.show_thinking || entry.role != Role::Thought).collect();
        let pages = entries.len().div_ceil(ENTRIES_PER_PAGE);
        let page = page.min(pages.saturating_sub(1));
        let paint = self.paint();
        let muted = layout.surface.map_or(paint.muted, |surface| {
            readable_text_color(paint.muted, [surface], luminance(surface) < 0.179)
        });
        let mut document = div().debug_selector(|| format!("transcript-{mark}")).w_full().min_w_0()
            .flex().flex_col().gap(px(7.))
            .child(div().flex().flex_col().gap(px(3.)).pb(px(4.))
                .child(div().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(muted))
                    .child(self.t("chat.pastedTranscript")))
                .child(div().text_size(px(17.)).line_height(px(24.)).font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(layout.color)).child(transcript.title.clone())));
        if pages > 1 {
            let mut controls = div().flex().items_center().gap(px(8.)).text_size(px(12.))
                .text_color(rgb(muted)).child(format!("{} / {pages}", page + 1));
            for (target, label) in [(page.checked_sub(1), "chat.transcriptPrevious"),
                ((page + 1 < pages).then_some(page + 1), "chat.transcriptNext")] {
                if let Some(target) = target {
                    let id = SharedString::from(format!("transcript-page-{mark}-{target}"));
                    controls = controls.child(self.page_button(id, self.t(label), false, cx,
                        move |shell, cx| {
                            if let Some(view) = shell.pasted_transcripts.borrow_mut().get_mut(&mark) { view.page = target; }
                            shell.text_selection.borrow_mut().clear();
                            cx.notify();
                        }));
                }
            }
            document = document.child(controls);
        }
        let start = page * ENTRIES_PER_PAGE;
        for &(entry_index, entry) in entries.iter().skip(start).take(ENTRIES_PER_PAGE) {
            let text = body[entry.body.clone()].trim_matches(['\r', '\n']);
            let element = match entry.role {
                Role::Tool => {
                    let title = text.lines().find(|line| !line.trim().is_empty()).unwrap_or("").trim();
                    let slot = ToolCardKey::Transcript(mark, entry_index);
                    let mut tool = history::bare(Role::Tool, title.chars().take(500).collect());
                    if self.open_tools.contains(&slot) {
                        tool.tool_output = text.chars().take(6000).collect();
                    }
                    self.tool_card(&tool, slot, false, cx)
                }
                Role::Thought => {
                    let open = self.pasted_transcripts.borrow().get(&mark)
                        .and_then(|view| view.thoughts.get(&entry_index)).copied()
                        .unwrap_or(!self.settings.general.collapse_thinking);
                    let layout = MarkdownLayout { font_size: 13., line_height: 25., color: paint.muted, ..layout };
                    let title = self.t("chat.thought");
                    let header = div().id(SharedString::from(format!("transcript-thought-{mark}-{entry_index}"))).cursor_pointer()
                        .debug_selector(|| format!("transcript-thought-{mark}-{entry_index}"))
                        .flex().items_center().gap(px(8.)).px(px(8.)).py(px(5.))
                        .text_size(px(12.)).text_color(rgb(paint.muted)).child(title)
                        .child(if open { "▾" } else { "›" })
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            if let Some(view) = shell.pasted_transcripts.borrow_mut().get_mut(&mark) {
                                view.thoughts.insert(entry_index, !open);
                            }
                            cx.notify();
                        }));
                    self.transcript_frame(Role::Thought, header, open.then(|| (text, layout)), (mark, entry_index), cx)
                }
                role => {
                    let title = self.t(match role {
                        Role::User => "chat.transcriptUser",
                        Role::Assistant => "chat.transcriptAssistant",
                        _ => "chat.transcriptSystem",
                    });
                    let header = div().px(px(8.)).py(px(5.)).text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD).text_color(rgb(paint.ink)).child(title);
                    self.transcript_frame(role, header, Some((text, layout)), (mark, entry_index), cx)
                }
            };
            document = document.child(element);
        }
        Some(document.into_any_element())
    }

    fn transcript_frame(&self, role: Role, header: impl IntoElement, content: Option<(&str, MarkdownLayout<'_>)>,
        (mark, entry): (usize, usize), cx: &mut Context<Self>) -> AnyElement {
        let p = self.paint();
        let header = div().child(header);
        let user = role == Role::User;
        let theme = self.chat_workspace_theme();
        let (frame, header, surface, accent) = match theme {
            WorkspaceTheme::Classic => (
                div().ml(px(if user { 20. } else { 0. })).mr(px(if user { 0. } else { 20. }))
                    .rounded(px(10.)).border_1().border_color(rgb(p.line)),
                header, if user { p.bubble } else { p.card }, p.ink),
            WorkspaceTheme::Dispatch => (
                div().border_l_2().border_color(rgb(if user { p.link } else { p.line })),
                header.bg(rgb(p.side)), if user { p.active } else { p.card }, p.link),
            WorkspaceTheme::Storyboard => (
                div().rounded(px(10.)).border_t_2().border_color(rgb(p.ink)),
                header.bg(rgb(if user { p.active } else { p.side })),
                if user { p.card } else { p.bg }, p.ink),
            WorkspaceTheme::Review => (
                div().border_1().border_color(rgb(p.line)),
                header.border_b_1().border_color(rgb(p.line)).bg(rgb(p.side)).font_family("Consolas"),
                if user { p.elev } else { p.card }, p.ink),
            WorkspaceTheme::Cyberpunk => (
                div().border_l_1().border_b_1().border_color(rgb(if user { p.ink } else { p.link })),
                header.font_family("Consolas").child(if user { " ❯" } else { " ›" }),
                if user { p.side } else { p.pre }, if user { p.ink } else { p.link }),
        };
        frame.debug_selector(|| format!("transcript-role-{mark}-{entry}")).flex().flex_col().min_w_0()
            .bg(rgb(surface)).child(header.text_color(rgb(accent)))
            .children(content.map(|(text, layout)| {
                let color = if role == Role::Thought { p.muted } else { p.text };
                let nested = format!("transcript-{mark}-{entry}");
                let layout = MarkdownLayout { width: (layout.width - 34.).max(0.), color,
                    surface: Some(surface), compact: user, ..layout };
                div().flex().flex_col().min_w_0().px(px(8.)).py(px(5.))
                    .children(self.render_blocks(&markdown::parse(text), nested.as_str(), layout, &mut 0, Some(cx), None))
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn pasted_transcripts_and_live_activity_use_each_themes_cards(cx: &mut gpui::TestAppContext) {
        let raw = r"C:\Docs\.grok\sessions\D%3A%5C%E5%B7%A5%E4%BD%9C\id\notes.md";
        let transcript = format!("# Sample export\n\n## 你\nReview notes\n\n## 思考\nConsider scope\n\n## 工具\nRead `{raw}`\n\n## Grok\n```md\n## 工具\n```\n\nSee `{raw}`.");
        let parsed = parse(&transcript).unwrap();
        assert_eq!(parsed.entries.iter().map(|entry| entry.role).collect::<Vec<_>>(),
            [Role::User, Role::Thought, Role::Tool, Role::Assistant]);
        assert!(parse("# Notes\n## 工具\nA heading\n## 思考\nAnother heading").is_none());
        assert_eq!(markdown::parse(&format!("`{raw}`")),
            [Block::Paragraph(vec![Span { text: raw.into(), code: true,
                target: Some(markdown::LinkTarget::File(raw.into())), ..Span::default() }])]);
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            let id = "transcript-fixture".to_string();
            shell.active_id = Some(id.clone());
            shell.open_tabs.push(id.clone());
            shell.sessions.push(SessionRow { id, title: "Current conversation".into(), cwd: String::new(), summary: String::new(),
                created_at: String::new(), updated_at: String::new(), model: "grok-test".into(), effort: String::new(),
                context_cap: 0, messages: 4, dir: PathBuf::new() });
            shell.append_stream(Role::User, transcript.clone());
            shell.append_stream(Role::Tool, "Inspect notes".into());
            shell.append_stream(Role::Thought, "Current thought".into());
            shell.append_stream(Role::Assistant, "Current answer".into());
            shell
        });
        cx.simulate_resize(gpui::size(px(1350.), px(1050.)));
        for (theme, pasted_tool, actual_tool) in [
            (WorkspaceTheme::Classic, "tool-card-classic-transcript-0-2", "tool-card-classic-1"),
            (WorkspaceTheme::Dispatch, "tool-card-dispatch-transcript-0-2", "tool-card-dispatch-1"),
            (WorkspaceTheme::Storyboard, "tool-card-storyboard-transcript-0-2", "tool-card-storyboard-1"),
            (WorkspaceTheme::Review, "tool-card-review-transcript-0-2", "tool-card-review-1"),
            (WorkspaceTheme::Cyberpunk, "tool-card-cyberpunk-transcript-0-2", "tool-card-cyberpunk-1"),
        ] {
            cx.update(|window, app| {
                shell.update(app, |shell, cx| { shell.settings.workspace_theme = theme; cx.notify(); });
                window.draw(app).clear();
                let shell = shell.read(app);
                let mut selection = shell.text_selection.borrow_mut();
                selection.select_all();
                let rendered = selection.text();
                assert!(rendered.contains("〈D:\\工作〉") && !rendered.contains("%3A"), "{}", theme.id());
                assert_eq!(shell.lines[0].body, transcript);
                selection.clear();
            });
            assert!(cx.debug_bounds("transcript-role-0-0").is_some());
            assert!(cx.debug_bounds("transcript-thought-0-1").is_some());
            assert!(cx.debug_bounds("transcript-role-0-3").is_some());
            assert!(cx.debug_bounds(pasted_tool).is_some());
            assert!(cx.debug_bounds(actual_tool).is_some());
            assert!(cx.debug_bounds("thought-header-2").is_some());
            if theme != WorkspaceTheme::Classic {
                assert!(cx.debug_bounds("workspace-speaker-0").is_some());
                assert!(cx.debug_bounds("workspace-speaker-3").is_some());
            }
        }
    }
}
