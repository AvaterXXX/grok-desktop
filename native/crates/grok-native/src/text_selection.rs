//! Selection follows the rendered text blocks, including rich text and code.
use super::*;
use crate::markdown::LinkTarget;
use std::ops::Range;
use std::rc::Rc;

#[derive(Clone)]
struct Position { key: String, offset: usize }
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum SelectionScope { Chat, Preview }

pub(super) type SelectionBlock = (Rc<str>, SharedString);

#[derive(Default)]
pub(super) struct Selection {
    blocks: Vec<SelectionBlock>, next_blocks: Vec<SelectionBlock>,
    indices: HashMap<Rc<str>, usize>,
    anchor: Option<Position>, end: Option<Position>, pub dragging: bool,
    link_press: Option<(String, usize, gpui::Point<gpui::Pixels>)>,
}
impl Selection {
    pub fn begin_render(&mut self) { self.next_blocks.clear(); }
    pub fn finish_render(&mut self) {
        let same_order = self.blocks.len() == self.next_blocks.len()
            && self.blocks.iter().zip(&self.next_blocks).all(|((first, _), (next, _))| Rc::ptr_eq(first, next) || first == next);
        std::mem::swap(&mut self.blocks, &mut self.next_blocks);
        self.next_blocks.clear();
        if !same_order {
            self.indices.clear();
            self.indices.extend(self.blocks.iter().enumerate().map(|(i, (key, _))| (key.clone(), i)));
        }
    }
    pub fn end_drag(&mut self) { self.dragging = false; self.link_press = None; }
    pub fn clear(&mut self) { self.anchor = None; self.end = None; self.end_drag(); }
    pub fn cancel_link_drag(&mut self, at: gpui::Point<gpui::Pixels>) {
        if self.link_press.as_ref().is_some_and(|(_, _, start)| {
            (at.x - start.x).abs() > px(3.) || (at.y - start.y).abs() > px(3.)
        }) { self.link_press = None; }
    }
    pub fn register(&mut self, key: String, text: SharedString) { self.next_blocks.push((key.into(), text)); }
    pub fn checkpoint(&self) -> usize { self.next_blocks.len() }
    pub fn blocks_since(&self, checkpoint: usize) -> Rc<[SelectionBlock]> { self.next_blocks[checkpoint..].into() }
    pub fn register_blocks(&mut self, blocks: &[SelectionBlock]) { self.next_blocks.extend_from_slice(blocks); }
    fn ordered(&self) -> Option<((usize, usize), (usize, usize))> {
        let a = self.anchor.as_ref()?; let b = self.end.as_ref()?;
        let a = (*self.indices.get(a.key.as_str())?, a.offset);
        let b = (*self.indices.get(b.key.as_str())?, b.offset);
        Some(if a <= b { (a, b) } else { (b, a) })
    }
    pub fn range(&self, key: &str, text: &str) -> Option<Range<usize>> {
        let ((a, start), (b, end)) = self.ordered()?;
        let at = *self.indices.get(key)?;
        if at < a || at > b { return None; }
        let start = boundary(text, if at == a { start } else { 0 });
        let end = boundary(text, if at == b { end } else { text.len() });
        (start < end).then_some(start..end)
    }
    pub fn text(&self) -> String {
        let Some(((first, start), (last, end))) = self.ordered() else { return String::new(); };
        let mut out = String::new();
        for (i, (_, text)) in self.blocks[first..=last].iter().enumerate() {
            if i > 0 { out.push('\n'); }
            let left = if i == 0 { boundary(text, start) } else { 0 };
            let right = if i == last - first { boundary(text, end) } else { text.len() };
            out.push_str(&text[left..right]);
        }
        out
    }
    pub fn select_all(&mut self) {
        self.anchor = self.blocks.first().map(|(key, _)| Position { key: key.to_string(), offset: 0 });
        self.end = self.blocks.last().map(|(key, text)| Position { key: key.to_string(), offset: text.len() });
    }
}
fn boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len()); while !text.is_char_boundary(at) { at -= 1; } at
}

#[cfg(windows)]
pub(super) fn choose_browser(url: &str, window: &mut gpui::Window) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::Shell::{
        SHOpenWithDialog, OPENASINFO, OAIF_EXEC, OAIF_FILE_IS_URI, OAIF_URL_PROTOCOL,
    };
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return false; };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return false; };
    let wide = url.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let info = OPENASINFO {
        pcszFile: wide.as_ptr(),
        pcszClass: std::ptr::null(),
        oaifInFlags: OAIF_EXEC | OAIF_FILE_IS_URI | OAIF_URL_PROTOCOL,
    };
    let result = unsafe { SHOpenWithDialog(handle.hwnd.get() as _, &info) };
    const CANCELLED: i32 = 0x8007_04c7_u32 as i32;
    result >= 0 || result == CANCELLED
}

impl Shell {
    pub(super) fn selection(&self, scope: SelectionScope) -> &RefCell<Selection> {
        match scope { SelectionScope::Chat => &self.text_selection, SelectionScope::Preview => &self.preview_selection }
    }

    pub(super) fn selectable_text(&self, styled: StyledText, key: String, text: SharedString, links: Vec<(Range<usize>, LinkTarget)>, scope: SelectionScope, cx: &mut Context<Self>) -> AnyElement {
        let layout = styled.layout().clone(); let move_layout = layout.clone(); let move_key = key.clone(); let click_layout = layout.clone();
        self.selection(scope).borrow_mut().register(key.clone(), text.clone());
        let menu_layout = click_layout.clone();
        let menu_links = links.clone();
        let down_links = links.clone();
        let click_key = key.clone();
        div().id(SharedString::from(format!("select-{key}"))).debug_selector(|| format!("select-{key}")).cursor(gpui::CursorStyle::IBeam)
            .min_w_0().max_w_full()
            .when(scope == SelectionScope::Preview, |block| block.w_full())
            .when(scope == SelectionScope::Chat, |block| block.key_context("ChatSelection").track_focus(&self.selection_focus)
            .on_action(cx.listener(|shell, _: &crate::input::Copy, _, cx| {
                let text = shell.text_selection.borrow().text();
                if !text.is_empty() { cx.write_to_clipboard(gpui::ClipboardItem::new_string(text)); }
            }))
            .on_action(cx.listener(|shell, _: &crate::input::SelectAll, _, cx| { shell.text_selection.borrow_mut().select_all(); cx.notify(); })))
            .on_mouse_down(MouseButton::Left, cx.listener(move |shell, event: &MouseDownEvent, window, cx| {
                let hit = layout.index_for_position(event.position);
                let at = boundary(&text, hit.unwrap_or_else(|at| at));
                let mut selection = shell.selection(scope).borrow_mut();
                let link = down_links.iter().find(|(range, target)| {
                    hit.is_ok() && range.contains(&at) && match target {
                        LinkTarget::File(_) => !event.modifiers.shift,
                        LinkTarget::Url(_) => event.modifiers.shift,
                    }
                });
                selection.link_press = link.filter(|_| event.click_count == 1)
                    .map(|(range, _)| (key.clone(), range.start, event.position));
                if matches!(link, Some((_, LinkTarget::Url(_)))) {
                    selection.dragging = false;
                    return;
                }
                if !event.modifiers.shift || selection.anchor.is_none() { selection.anchor = Some(Position { key: key.clone(), offset: at }); }
                selection.end = Some(Position { key: key.clone(), offset: at }); selection.dragging = true;
                if event.click_count >= 2 {
                    let start = text[..at].char_indices().rev().find(|(_, ch)| ch.is_whitespace()).map(|(i, ch)| i + ch.len_utf8()).unwrap_or(0);
                    let end = text[at..].char_indices().find(|(_, ch)| ch.is_whitespace()).map(|(i, _)| at + i).unwrap_or(text.len());
                    selection.anchor = Some(Position { key: key.clone(), offset: start }); selection.end = Some(Position { key: key.clone(), offset: end });
                }
                let focus = match scope { SelectionScope::Chat => Some(&shell.selection_focus), SelectionScope::Preview => shell.file_sheet.as_ref().map(|sheet| &sheet.focus) };
                if let Some(focus) = focus { window.focus(focus); }
                if scope == SelectionScope::Preview { cx.stop_propagation(); }
                cx.notify();
            }))
            .on_mouse_move(cx.listener(move |shell, event: &MouseMoveEvent, _, cx| {
                let mut selection = shell.selection(scope).borrow_mut();
                if selection.dragging && event.pressed_button == Some(MouseButton::Left) {
                    let offset = move_layout.index_for_position(event.position).unwrap_or_else(|at| at);
                    selection.end = Some(Position { key: move_key.clone(), offset }); cx.notify();
                }
            }))
            .when(!links.is_empty(), |block| block.on_mouse_down(MouseButton::Right, cx.listener(move |shell, event: &MouseDownEvent, _, cx| {
                let Ok(at) = menu_layout.index_for_position(event.position) else { return; };
                if let Some((_, target)) = menu_links.iter().find(|(range, _)| range.contains(&at)) {
                    let kind = match target {
                        LinkTarget::File(path) if shell.verify_linked_file(path, cx) => MenuKind::File(path.clone(), Vec::new()),
                        LinkTarget::File(_) => return,
                        LinkTarget::Url(url) => MenuKind::WebLink(url.clone(), shell.selection(scope).borrow().text()),
                    };
                    shell.menu = Some(OpenMenu { kind, at: event.position });
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(move |shell, event: &MouseUpEvent, _, cx| {
                let pressed = {
                    let mut selection = shell.selection(scope).borrow_mut();
                    selection.cancel_link_drag(event.position);
                    selection.link_press.take()
                };
                let Some((pressed_key, pressed_offset, _)) = pressed else { return; };
                if pressed_key != click_key { return; }
                let Ok(at) = click_layout.index_for_position(event.position) else { return; };
                if let Some((_, target)) = links.iter().find(|(range, _)| range.start == pressed_offset && range.contains(&at)) {
                    match target {
                        LinkTarget::File(path) if shell.selection(scope).borrow().text().is_empty() => {
                            if shell.verify_linked_file(path, cx) { shell.open_file_sheet(path.clone(), Vec::new(), cx); }
                        }
                        LinkTarget::Url(url) if event.modifiers.shift && crate::markdown::is_http_url(url) =>
                            cx.open_url(url),
                        _ => {}
                    }
                }
            })))
            .child(styled).into_any_element()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_spans_blocks_in_either_direction_without_splitting_unicode() {
        let mut selection = Selection { next_blocks: vec![("a".into(), "中文abc".into()), ("b".into(), "下一行".into())], ..Default::default() };
        selection.finish_render();
        selection.anchor = Some(Position { key: "b".into(), offset: 3 });
        selection.end = Some(Position { key: "a".into(), offset: 3 });
        assert_eq!(selection.text(), "文abc\n下");
        assert_eq!(boundary("中文", 4), 3);
        selection.select_all(); assert_eq!(selection.text(), "中文abc\n下一行");
        selection.clear(); assert_eq!(selection.text(), "");
    }
}
