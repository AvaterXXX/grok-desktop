//! Text input for the composer and compact search fields, including IME.

use std::borrow::Cow;
use std::cell::RefCell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    App, AvailableSpace, Bounds, ClipboardEntry, ContentMask, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, GlobalElementId, ImageFormat, IntoElement, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    SharedString, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine, KeyBinding,
    actions, div, fill, point, prelude::*, px, relative, rgba, size,
};

actions!(
    grok_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        Up,
        Down,
        SelectUp,
        SelectDown,
        SelectAll,
        Home,
        End,
        Paste,
        Cut,
        Copy,
        Undo,
        Redo,
        Submit,
        Newline,
    ]
);

pub enum DraftEvent {
    Submit(SharedString),
    /// Current field text. The payload is owned so a listener does not re-borrow this entity.
    Changed(SharedString),
    /// Image files taken from the clipboard or a dropped path.
    Attach(Vec<PathBuf>),
}

/// The root renders context menus outside input clipping and modal editors.
pub struct ContextRequest(pub Option<Entity<TextInput>>);
impl gpui::Global for ContextRequest {}

#[path = "input_layout.rs"]
mod input_layout;
use input_layout::{InputLayout, shape_input_layout};

fn normalize_input_text(text: &str, multiline: bool) -> Cow<'_, str> {
    if multiline && text.contains('\r') {
        let mut normalized = String::with_capacity(text.len());
        let mut rest = text;
        while let Some((before, after)) = rest.split_once('\r') {
            normalized.push_str(before);
            normalized.push('\n');
            rest = after.strip_prefix('\n').unwrap_or(after);
        }
        normalized.push_str(rest);
        Cow::Owned(normalized)
    } else if !multiline && text.contains(['\n', '\r']) {
        Cow::Owned(text.replace(['\n', '\r'], " "))
    } else {
        Cow::Borrowed(text)
    }
}

fn edit_text(content: &str, range: Range<usize>, text: &str) -> (String, usize) {
    let mut edited = String::with_capacity(content.len() - range.len() + text.len());
    edited.push_str(&content[..range.start]);
    edited.push_str(text);
    edited.push_str(&content[range.end..]);
    (edited, range.start + text.len())
}

fn markdown_list_edit(content: &str, cursor: usize, key: &str) -> Option<(Range<usize>, String)> {
    const LIST_INDENT: &str = "  ";
    if !content[cursor..].is_empty() && !content[cursor..].starts_with('\n') { return None; }
    let start = content[..cursor].rfind('\n').map_or(0, |at| at + 1);
    let line = &content[start..cursor];
    let edit = if key == " " {
        let ordered = line.strip_suffix('.').is_some_and(|number| {
            (1..=9).contains(&number.len()) && number.bytes().all(|digit| digit.is_ascii_digit())
        });
        if !ordered && !matches!(line, "-" | "*" | "+") { return None; }
        (start..cursor, format!("{LIST_INDENT}{line} "))
    } else {
        let (indent, body, next) = if let Some((indent, digits, body)) = crate::markdown::ordered_marker(line) {
            let next = digits.parse::<u32>().ok().and_then(|number| number.checked_add(1))
                .map(|number| format!("{number}. "));
            (indent, body, next)
        } else {
            let (indent, marker, body) = crate::markdown::bullet_marker(line)?;
            (indent, body, Some(format!("{marker} ")))
        };
        if body.trim().is_empty() {
            (start..cursor, String::new())
        } else {
            // Continue at the source indentation without rewriting the previous item.
            let next = next?;
            (cursor..cursor, format!("\n{indent}{next}"))
        }
    };
    let mut fence = crate::markdown::FenceState::default();
    for line in content[..start].lines() { fence.advance(line); }
    (!fence.is_open()).then_some(edit)
}

fn byte_offset_from_utf16(text: &str, offset: usize) -> usize {
    let mut bytes = 0;
    let mut units = 0;
    for ch in text.chars() {
        if units >= offset { break; }
        units += ch.len_utf16();
        bytes += ch.len_utf8();
    }
    bytes
}

fn byte_offset_from_utf16_near_end(text: &str, len_utf16: usize, offset: usize) -> usize {
    if offset >= len_utf16 { return text.len(); }
    if offset < len_utf16 / 2 { return byte_offset_from_utf16(text, offset); }
    let mut units = len_utf16;
    for (byte, ch) in text.char_indices().rev() {
        units -= ch.len_utf16();
        if units <= offset { return if units == offset { byte } else { byte + ch.len_utf8() }; }
    }
    0
}

pub struct TextInput {
    max_utf16: Option<usize>,
    pub focus_handle: FocusHandle,
    content: SharedString,
    len_utf16: usize,
    placeholder: SharedString,
    submit_on_enter: bool,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<InputLayout>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    /// Composer metrics: 15px type, 44px slot. Search fields stay compact.
    roomy: bool,
    editor: bool,
    fill_height: bool,
    read_only: bool,
    accept_attachments: bool,
    markdown_lists: bool,
    reveal_cursor: bool,
    history: EditHistory,
}

#[derive(Clone)]
struct EditSnapshot { content: SharedString, selection: Range<usize>, reversed: bool }

#[derive(Default)]
struct EditHistory { undo: Vec<EditSnapshot>, redo: Vec<EditSnapshot> }

impl EditHistory {
    fn clear(&mut self) { self.undo.clear(); self.redo.clear(); }
    fn record(&mut self, state: EditSnapshot) {
        self.redo.clear();
        if self.undo.last().is_some_and(|previous| previous.content == state.content) { return; }
        self.undo.push(state);
        while self.undo.len() > 64 || (self.undo.len() > 1 && self.undo.iter().map(|item| item.content.len()).sum::<usize>() > 2 * 1024 * 1024) {
            self.undo.remove(0);
        }
    }
    fn undo(&mut self, current: EditSnapshot) -> Option<EditSnapshot> {
        let previous = self.undo.pop()?; self.redo.push(current); Some(previous)
    }
    fn redo(&mut self, current: EditSnapshot) -> Option<EditSnapshot> {
        let next = self.redo.pop()?; self.undo.push(current); Some(next)
    }
}

impl TextInput {
    pub fn context_action(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle);
        match action {
            "undo" => self.undo(&Undo, window, cx), "redo" => self.redo(&Redo, window, cx),
            "cut" => self.cut(&Cut, window, cx), "copy" => self.copy(&Copy, window, cx),
            "paste" => self.paste(&Paste, window, cx), "select-all" => self.select_all(&SelectAll, window, cx),
            _ => {},
        }
    }

    pub fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.replace_input(None, text, false, cx);
    }
    pub fn new(
        placeholder: impl Into<SharedString>,
        submit_on_enter: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus_handle: cx.focus_handle(), max_utf16: None,
            content: "".into(),
            len_utf16: 0,
            placeholder: placeholder.into(),
            submit_on_enter,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            roomy: false,
            editor: false, fill_height: false, read_only: false, accept_attachments: false, reveal_cursor: true,
            markdown_lists: false,
            history: EditHistory::default(),
        }
    }

    pub fn roomy(mut self) -> Self {
        self.roomy = true;
        self
    }

    pub fn editor(mut self) -> Self { self.roomy = true; self.editor = true; self }
    /// Use a bounded editor viewport supplied by the parent instead of growing with the text.
    pub fn fill_height(mut self) -> Self { self.fill_height = true; self }
    pub fn read_only(mut self) -> Self { self.read_only = true; self }
    pub fn set_read_only(&mut self, value: bool, cx: &mut Context<Self>) {
        if self.read_only != value { self.read_only = value; cx.notify(); }
    }
    pub fn attachments(mut self) -> Self { self.accept_attachments = true; self }
    pub fn markdown_lists(mut self) -> Self { self.markdown_lists = true; self }

    pub fn max_length(mut self, units: usize) -> Self { self.max_utf16 = Some(units); self }

    fn fitting_input<'a>(&self, range: &Range<usize>, text: &'a str) -> &'a str {
        let Some(limit) = self.max_utf16 else { return text; };
        let retained = self.len_utf16 - self.content[range.clone()].encode_utf16().count();
        let mut room = limit.saturating_sub(retained);
        for (i, ch) in text.char_indices() {
            if ch.len_utf16() > room { return &text[..i]; }
            room -= ch.len_utf16();
        }
        text
    }

    fn snapshot(&self) -> EditSnapshot {
        EditSnapshot { content: self.content.clone(), selection: self.selected_range.clone(), reversed: self.selection_reversed }
    }

    fn remember_edit(&mut self) {
        if self.marked_range.is_some() { return; }
        self.history.record(self.snapshot());
    }

    fn restore_edit(&mut self, snapshot: EditSnapshot, cx: &mut Context<Self>) {
        self.len_utf16 = snapshot.content.encode_utf16().count();
        self.content = snapshot.content; self.selected_range = snapshot.selection;
        self.selection_reversed = snapshot.reversed; self.marked_range = None; self.reveal_cursor = true;
        cx.emit(DraftEvent::Changed(self.content.clone())); cx.notify();
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only { return; }
        if self.marked_range.is_some() { return; }
        if let Some(previous) = self.history.undo(self.snapshot()) { self.restore_edit(previous, cx); }
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only { return; }
        if self.marked_range.is_some() { return; }
        if let Some(next) = self.history.redo(self.snapshot()) { self.restore_edit(next, cx); }
    }

    pub fn accepts_submit(&self) -> bool {
        !self.read_only && self.marked_range.is_none()
    }

    pub fn submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        if !self.accepts_submit() { return; }
        if !self.roomy && !self.submit_on_enter { return; }
        if self.roomy && !self.submit_on_enter {
            self.newline(&Newline, window, cx);
        } else {
            self.commit(cx);
        }
    }

    fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        if !self.roomy || self.marked_range.is_some() || self.read_only { return; }
        if let Some((range, text)) = self.list_edit("\n") {
            self.apply_edit(range, &text, cx);
        } else {
            self.insert_text("\n", cx);
        }
    }

    pub fn set_enter_to_send(&mut self, enabled: bool) { self.submit_on_enter = enabled; }

    pub fn set_placeholder(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        if self.placeholder != text { self.placeholder = text; cx.notify(); }
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        if self.read_only { return; }
        let text = if self.markdown_lists { self.content.trim_matches(['\r', '\n']) } else { self.content.trim() };
        if text.trim().is_empty() {
            if self.submit_on_enter {
                cx.emit(DraftEvent::Submit(SharedString::default()));
            }
            return;
        }
        let text: SharedString = if text.len() == self.content.len() { self.content.clone() } else { text.to_string().into() };
        self.history.clear();
        self.content = "".into();
        self.len_utf16 = 0;
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
        cx.emit(DraftEvent::Submit(text));
        cx.emit(DraftEvent::Changed(self.content.clone()));
        cx.notify();
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn shared_text(&self) -> SharedString { self.content.clone() }

    /// Replace the field without emitting `Changed`. Used when a session switch restores a draft.
    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.history.clear(); self.last_layout = None; self.reveal_cursor = true;
        self.content = text.into();
        self.len_utf16 = self.content.encode_utf16().count();
        let end = if self.editor { 0 } else { self.content.len() };
        self.selected_range = end..end;
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.start, cx);
        }
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), cx);
        } else {
            self.move_to(self.selected_range.end, cx);
        }
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), cx);
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) { self.move_vertical(-1, false, cx); }
    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) { self.move_vertical(1, false, cx); }
    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) { self.move_vertical(-1, true, cx); }
    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) { self.move_vertical(1, true, cx); }

    fn move_vertical(&mut self, direction: i32, select: bool, cx: &mut Context<Self>) {
        let Some(layout) = self.last_layout.as_ref() else { return; };
        let pos = layout.position_for_index(self.cursor_offset());
        let target = point(pos.x, pos.y + layout.line_height * (direction as f32 + 0.5));
        let offset = layout.index_for_position(target, self.content.len());
        if select { self.select_to(offset, cx); } else { self.move_to(offset, cx); }
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.select_all_text(cx);
    }

    pub(super) fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx);
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        let offset = self.cursor_offset();
        let start = self.content[..offset].rfind('\n').map_or(0, |index| index + 1);
        self.move_to(start, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        let offset = self.cursor_offset();
        let end = self.content[offset..].find('\n').map_or(self.content.len(), |index| offset + index);
        self.move_to(end, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.selected_range.end), cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only { return; }
        if !self.accept_attachments {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.insert_text(&text, cx);
            }
            return;
        }
        if let Some(path) = clipboard_image_file() {
            cx.emit(DraftEvent::Attach(vec![path]));
            cx.notify();
            return;
        }
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let mut images = Vec::new();
        for entry in item.entries() {
            if let ClipboardEntry::Image(image) = entry {
                if let Some(path) = save_clipboard_image(image.format(), image.bytes()) {
                    images.push(path);
                }
            }
        }
        if images.is_empty() {
            if let Some(text) = item.text() {
                let paths = image_paths_from_text(&text);
                if !paths.is_empty() {
                    images = paths;
                } else if !text.is_empty() {
                    self.insert_text(&text, cx);
                    return;
                }
            }
        }
        if !images.is_empty() {
            cx.emit(DraftEvent::Attach(images));
            cx.notify();
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.is_selecting = true;
        let index = self.index_for_mouse_position(event.position);
        if event.modifiers.shift {
            self.select_to(index, cx);
        } else {
            self.move_to(index, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.reveal_cursor = true;
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        cx.notify();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        let (Some(bounds), Some(layout)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if self.content.is_empty() || position.y < bounds.top() {
            return 0;
        }
        layout.index_for_position(point(position.x - bounds.left(), position.y - bounds.top() + layout.scroll_y), self.content.len())
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.reveal_cursor = true;
        if self.selection_reversed {
            self.selected_range.start = offset;
        } else {
            self.selected_range.end = offset;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        cx.notify();
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        byte_offset_from_utf16_near_end(&self.content, self.len_utf16, offset)
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut offset = offset.min(self.content.len());
        while !self.content.is_char_boundary(offset) { offset += 1; }
        if offset < self.content.len() / 2 {
            self.content[..offset].encode_utf16().count()
        } else {
            self.len_utf16 - self.content[offset..].encode_utf16().count()
        }
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let start = self.offset_to_utf16(range.start);
        start..if range.is_empty() { start } else { self.offset_to_utf16(range.end) }
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .get(..offset)
            .and_then(|head| head.chars().next_back())
            .map(|ch| offset - ch.len_utf8())
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .get(offset..)
            .and_then(|tail| tail.chars().next())
            .map(|ch| offset + ch.len_utf8())
            .unwrap_or(self.content.len())
    }

    fn insert(&mut self, range: Range<usize>, new_text: &str) {
        let new_text = self.fitting_input(&range, new_text);
        self.remember_edit(); self.reveal_cursor = true;
        let cursor = self.replace_content(range, new_text);
        self.selected_range = cursor..cursor;
        self.marked_range = None;
        self.selection_reversed = false;
    }

    fn list_edit(&self, key: &str) -> Option<(Range<usize>, String)> {
        if !self.markdown_lists || !self.selected_range.is_empty() { return None; }
        markdown_list_edit(&self.content, self.selected_range.start, key)
    }

    fn replace_input(&mut self, range_utf16: Option<Range<usize>>, text: &str, typed: bool, cx: &mut Context<Self>) {
        if self.read_only { return; }
        if typed && range_utf16.is_none() && self.marked_range.is_none() && text == " " {
            if let Some((range, replacement)) = self.list_edit(text) {
                self.apply_edit(range, &replacement, cx);
                return;
            }
        }
        let range = range_utf16.as_ref().map(|range| self.range_from_utf16(range))
            .or_else(|| self.marked_range.clone()).unwrap_or_else(|| self.selected_range.clone());
        self.apply_edit(range, &normalize_input_text(text, self.roomy), cx);
    }

    fn apply_edit(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        self.insert(range, text);
        cx.emit(DraftEvent::Changed(self.content.clone()));
        cx.notify();
    }

    fn replace_content(&mut self, range: Range<usize>, text: &str) -> usize {
        self.len_utf16 = self.len_utf16 - self.content[range.clone()].encode_utf16().count() + text.encode_utf16().count();
        let (content, cursor) = edit_text(&self.content, range, text);
        self.content = content.into();
        cursor
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        self.content.get(range).map(|text| text.to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_input(range_utf16, new_text, true, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only { return; }
        self.remember_edit(); self.reveal_cursor = true;
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let new_text = self.fitting_input(&range, new_text);
        self.replace_content(range.clone(), new_text);
        if new_text.is_empty() {
            self.marked_range = None;
        } else {
            self.marked_range = Some(range.start..range.start + new_text.len());
        }
        self.selected_range = new_selected_range_utf16
            .as_ref()
            .map(|new_range| {
                range.start + byte_offset_from_utf16(new_text, new_range.start)
                    ..range.start + byte_offset_from_utf16(new_text, new_range.end)
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let last_layout = self.last_layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        let start = last_layout.position_for_index(range.start);
        let end = last_layout.position_for_index(range.end);
        let end_x = if start.y == end.y { end.x } else { bounds.size.width };
        Some(Bounds::from_corners(
            point(bounds.left() + start.x, bounds.top() + start.y - last_layout.scroll_y),
            point(bounds.left() + end_x.max(start.x + px(1.)), bounds.top() + start.y - last_layout.scroll_y + last_layout.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        if self.content.is_empty() {
            return Some(0);
        }
        self.last_bounds?;
        let utf8_index = self.index_for_mouse_position(point);
        Some(self.offset_to_utf16(utf8_index))
    }
}

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    layout: InputLayout,
    cursor: Option<PaintQuad>,
    selection: Vec<PaintQuad>,
}

impl IntoElement for TextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextElement {
    type RequestLayoutState = Rc<RefCell<Option<InputLayout>>>;
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let input = self.input.read(cx);
        let fill_height = input.fill_height;
        if fill_height { style.size.height = relative(1.).into(); style.min_size.height = px(0.).into(); }
        let empty = input.content.is_empty();
        let text = if empty { input.placeholder.clone() } else { input.content.clone() };
        let wrap = input.roomy;
        let max_lines = if input.editor { 24 } else if input.roomy { 7 } else { 1 };
        let min_lines = if input.editor { 12 } else { 1 };
        let full_page = !wrap || text.splitn(max_lines, '\n').count() == max_lines;
        let previous = input.last_layout.clone();
        let last_width = input.last_bounds.map(|bounds| bounds.size.width).unwrap_or(px(400.));
        let marked = input.marked_range.clone();
        let text_style = window.text_style();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let mut run = text_style.to_run(0);
        if empty { run.color = run.color.opacity(0.55); }
        let measured = Rc::new(RefCell::new(None::<InputLayout>));
        let reuse = measured.clone();
        let layout = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.or(match available.width {
                AvailableSpace::Definite(width) => Some(width),
                _ => None,
            }).unwrap_or(last_width);
            if fill_height {
                if let Some(height) = known.height { return size(width, height); }
            }
            if full_page { return size(width, line_height * max_lines); }
            let mut measured = reuse.borrow_mut();
            let wrap_width = Some(width);
            let cached = measured.as_ref().filter(|layout| layout.wraps_at(wrap_width)).or(previous.as_ref());
            let shaped = shape_input_layout(text.clone(), font_size, &run, marked.clone(), wrap_width,
                line_height, cached, window);
            let height = shaped.height.max(line_height * min_lines).min(line_height * max_lines);
            *measured = Some(shaped);
            size(width, if fill_height { known.height.unwrap_or(height) } else { height })
        });
        (layout, measured)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        measured: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let empty = content.is_empty();
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let style = window.text_style();
        let display_text = if empty {
            input.placeholder.clone()
        } else {
            content
        };
        let mut run = style.to_run(0);
        if empty { run.color = run.color.opacity(0.55); }
        let font_size = style.font_size.to_pixels(window.rem_size());
        let text_height = window.line_height();
        let measured = measured.borrow();
        let wrap_width = input.roomy.then_some(bounds.size.width);
        let cached = measured.as_ref().filter(|layout| layout.wraps_at(wrap_width)).or(input.last_layout.as_ref());
        let mut layout = shape_input_layout(display_text, font_size, &run, input.marked_range.clone(),
            wrap_width, text_height, cached, window);
        let total_height = layout.height.max(text_height);
        let max_scroll = (total_height - bounds.size.height).max(px(0.));
        let mut scroll = input.last_layout.as_ref().map(|previous| previous.scroll_y).unwrap_or(px(0.)).min(max_scroll);
        let cursor_pos = layout.position_for_index(cursor);
        if input.reveal_cursor && cursor_pos.y < scroll { scroll = cursor_pos.y; }
        if input.reveal_cursor && cursor_pos.y + text_height > scroll + bounds.size.height {
            scroll = cursor_pos.y + text_height - bounds.size.height;
        }
        layout.scroll_y = scroll.max(px(0.)).min(max_scroll);
        let selection = layout.selection_quads(&selected_range, bounds);
        let cursor = selected_range.is_empty().then(|| fill(
            Bounds::new(point(bounds.left() + cursor_pos.x, bounds.top() + cursor_pos.y - layout.scroll_y), size(px(1.5), text_height)),
            style.color,
        ));
        PrepaintState { layout, cursor, selection }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for selection in prepaint.selection.drain(..) { window.paint_quad(selection); }
            prepaint.layout.paint(bounds, window, cx);
            if focus_handle.is_focused(window) {
                if let Some(cursor) = prepaint.cursor.take() { window.paint_quad(cursor); }
            }
        });
        self.input.update(cx, |input, _| {
            input.last_layout = Some(prepaint.layout.clone());
            input.last_bounds = Some(bounds);
            input.reveal_cursor = false;
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let roomy = self.roomy;
        let field = div()
            .flex()
            .when(!self.fill_height, |field| field.flex_shrink_0())
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .when(self.fill_height, |field| field.h_full().min_h_0())
            .key_context("TextInput")
            .track_focus(&self.focus_handle)
            .tab_stop(true)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::newline))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(|input, _, window, cx| {
                window.focus(&input.focus_handle);
                cx.set_global(ContextRequest(Some(cx.entity())));
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll_wheel(cx.listener(|input, event: &gpui::ScrollWheelEvent, _, cx| {
                let (Some(layout), Some(bounds)) = (&mut input.last_layout, input.last_bounds) else { return; };
                let max_scroll = (layout.height - bounds.size.height).max(px(0.));
                let next = (layout.scroll_y - event.delta.pixel_delta(layout.line_height).y).max(px(0.)).min(max_scroll);
                if next != layout.scroll_y {
                    layout.scroll_y = next; input.reveal_cursor = false; cx.stop_propagation(); cx.notify();
                }
            }))
            .child(TextElement {
                input: cx.entity(),
            });
        if self.editor {
            field.flex_col().justify_start().p(px(6.)).font_family("Consolas").text_size(px(13.)).line_height(px(21.))
        } else if roomy {
            field
                .flex_col()
                .justify_start()
                .px(px(8.))
                .pt(px(6.))
                .pb(px(10.))
                .min_h(px(44.))
                .text_size(px(15.))
                .line_height(px(25.))
        } else {
            field.px_1().py_1().text_sm().line_height(px(22.))
        }
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl gpui::EventEmitter<DraftEvent> for TextInput {}

fn clipboard_image_file() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        match read_windows_clipboard_image()? {
            WindowsGrab::Encoded(format, bytes) => save_clipboard_image(format, &bytes),
            WindowsGrab::Dib(dib) => {
                let bmp = dib_to_bmp(&dib)?;
                let png = bmp_bytes_to_png(&bmp)?;
                save_clipboard_image(ImageFormat::Png, &png)
            }
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

fn save_clipboard_image(format: ImageFormat, bytes: &[u8]) -> Option<PathBuf> {
    if bytes.is_empty() || bytes.len() > 20 * 1024 * 1024 {
        return None;
    }
    let ext = match format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Gif => "gif",
        ImageFormat::Webp => "webp",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Svg => "svg",
        ImageFormat::Tiff => "tiff",
    };
    let dir = std::env::temp_dir().join("grok-desktop-paste");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("paste-{}-{}.{}", std::process::id(), simple_hash(bytes), ext));
    if !path.is_file() {
        std::fs::write(&path, bytes).ok()?;
    }
    Some(path)
}

fn simple_hash(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    hash ^= bytes.len() as u64;
    for byte in bytes.iter().take(4096) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn image_paths_from_text(text: &str) -> Vec<PathBuf> {
    let trimmed = unquote(text.trim());
    if let Some(path) = existing_image(trimmed) {
        return vec![path];
    }
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    if let (Some(first), Some(second)) = (lines.next(), lines.next()) {
        if let Some(paths) = [first, second].into_iter().chain(lines).map(existing_image).collect::<Option<Vec<_>>>() {
            return paths;
        }
    }
    split_concatenated_images(text)
}

fn unquote(text: &str) -> &str {
    text.trim().trim_matches(|ch: char| ch == '"' || ch == '\'')
}

fn existing_image(text: &str) -> Option<PathBuf> {
    let text = unquote(text);
    if text.is_empty() {
        return None;
    }
    let path = Path::new(text);
    is_image_file(path).then(|| path.to_path_buf())
}

fn is_image_file(path: &Path) -> bool {
    let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    let image = matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "tif" | "tiff"
    );
    image && path.is_file()
}

fn split_concatenated_images(text: &str) -> Vec<PathBuf> {
    let exts = [".jpeg", ".tiff", ".png", ".jpg", ".gif", ".webp", ".bmp", ".svg", ".tif"];
    let mut paths = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while let Some(dot) = text[index..].find('.') {
        index += dot;
        let tail = &text[index..];
        let mut end = None;
        for ext in exts {
            if starts_with_ext_ignore_case(tail, ext) {
                let after = index + ext.len();
                if after == text.len() || looks_like_path_start(&text[after..]) {
                    end = Some(after);
                    break;
                }
            }
        }
        if let Some(after) = end {
            if let Some(path) = existing_image(&text[start..after]) {
                paths.push(path);
                start = after;
                index = after;
                continue;
            }
        }
        index += 1;
    }
    if paths.is_empty() || (start != text.len() && !text[start..].trim().is_empty()) {
        Vec::new()
    } else {
        paths
    }
}

fn starts_with_ext_ignore_case(text: &str, ext: &str) -> bool {
    let mut chars = text.chars();
    for expected in ext.chars() {
        match chars.next() {
            Some(ch) if ch.eq_ignore_ascii_case(&expected) => {}
            _ => return false,
        }
    }
    true
}

fn looks_like_path_start(text: &str) -> bool {
    let text = text.trim_start_matches(|ch: char| ch == '"' || ch == '\'' || ch.is_whitespace());
    let bytes = text.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    text.starts_with('/') || text.starts_with('\\')
}

fn dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes(dib.get(0..4)?.try_into().ok()?) as usize;
    if header_size < 40 || dib.len() < header_size {
        return None;
    }
    let bit_count = u16::from_le_bytes(dib.get(14..16)?.try_into().ok()?);
    let compression = u32::from_le_bytes(dib.get(16..20)?.try_into().ok()?);
    if compression != 0 && compression != 3 {
        return None;
    }
    let mut pixel_offset = header_size;
    if bit_count <= 8 {
        let clr_used = u32::from_le_bytes(dib.get(32..36)?.try_into().ok()?) as usize;
        let colors = if clr_used == 0 { 1usize << usize::from(bit_count) } else { clr_used };
        pixel_offset = pixel_offset.saturating_add(colors.saturating_mul(4));
    } else if compression == 3 && header_size == 40 {
        pixel_offset += 12;
    }
    if pixel_offset > dib.len() {
        return None;
    }
    let file_size = 14usize.saturating_add(dib.len());
    if file_size > 20 * 1024 * 1024 {
        return None;
    }
    let mut bmp = Vec::with_capacity(file_size);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&(file_size as u32).to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&((14 + pixel_offset) as u32).to_le_bytes());
    bmp.extend_from_slice(dib);
    Some(bmp)
}

fn bmp_bytes_to_png(bmp: &[u8]) -> Option<Vec<u8>> {
    let decoded = image::load_from_memory_with_format(bmp, image::ImageFormat::Bmp).ok()?;
    let mut png = Vec::new();
    decoded
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    if png.is_empty() { None } else { Some(png) }
}

#[cfg(windows)]
enum WindowsGrab {
    Encoded(ImageFormat, Vec<u8>),
    Dib(Vec<u8>),
}

#[cfg(windows)]
fn read_windows_clipboard_image() -> Option<WindowsGrab> {
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let _guard = ClipClose;
        for (name, format, magic) in [
            ("PNG", ImageFormat::Png, Magic::Png),
            ("image/png", ImageFormat::Png, Magic::Png),
            ("JFIF", ImageFormat::Jpeg, Magic::Jpeg),
            ("GIF", ImageFormat::Gif, Magic::Gif),
        ] {
            if let Some(bytes) = clipboard_format_bytes(register_format(name)) {
                if magic.matches(&bytes) {
                    return Some(WindowsGrab::Encoded(format, bytes));
                }
            }
        }
        const CF_DIBV5: u32 = 17;
        const CF_DIB: u32 = 8;
        if let Some(bytes) = clipboard_format_bytes(CF_DIBV5) {
            return Some(WindowsGrab::Dib(bytes));
        }
        clipboard_format_bytes(CF_DIB).map(WindowsGrab::Dib)
    }
}

#[cfg(windows)]
enum Magic {
    Png,
    Jpeg,
    Gif,
}

#[cfg(windows)]
impl Magic {
    fn matches(self, bytes: &[u8]) -> bool {
        match self {
            Magic::Png => bytes.starts_with(b"\x89PNG"),
            Magic::Jpeg => bytes.len() >= 2 && bytes[0] == 0xff && bytes[1] == 0xd8,
            Magic::Gif => bytes.starts_with(b"GIF8"),
        }
    }
}

#[cfg(windows)]
struct ClipClose;

#[cfg(windows)]
impl Drop for ClipClose {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

#[cfg(windows)]
fn register_format(name: &str) -> u32 {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
}

#[cfg(windows)]
unsafe fn clipboard_format_bytes(format: u32) -> Option<Vec<u8>> {
    if format == 0 || IsClipboardFormatAvailable(format) == 0 {
        return None;
    }
    let handle = GetClipboardData(format);
    if handle.is_null() {
        return None;
    }
    let size = GlobalSize(handle);
    if size == 0 || size > 20 * 1024 * 1024 {
        return None;
    }
    let ptr = GlobalLock(handle);
    if ptr.is_null() {
        return None;
    }
    let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), size).to_vec();
    GlobalUnlock(handle);
    Some(bytes)
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn OpenClipboard(hwnd: *mut std::ffi::c_void) -> i32;
    fn CloseClipboard() -> i32;
    fn IsClipboardFormatAvailable(format: u32) -> i32;
    fn GetClipboardData(format: u32) -> *mut std::ffi::c_void;
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GlobalLock(hmem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    fn GlobalUnlock(hmem: *mut std::ffi::c_void) -> i32;
    fn GlobalSize(hmem: *mut std::ffi::c_void) -> usize;
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("TextInput")),
        KeyBinding::new("delete", Delete, Some("TextInput")),
        KeyBinding::new("left", Left, Some("TextInput")),
        KeyBinding::new("right", Right, Some("TextInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("TextInput")),
        KeyBinding::new("shift-right", SelectRight, Some("TextInput")),
        KeyBinding::new("up", Up, Some("TextInput")),
        KeyBinding::new("down", Down, Some("TextInput")),
        KeyBinding::new("shift-up", SelectUp, Some("TextInput")),
        KeyBinding::new("shift-down", SelectDown, Some("TextInput")),
        KeyBinding::new("secondary-a", SelectAll, Some("TextInput")),
        KeyBinding::new("secondary-c", Copy, Some("TextInput")),
        KeyBinding::new("secondary-x", Cut, Some("TextInput")),
        KeyBinding::new("secondary-v", Paste, Some("TextInput")),
        KeyBinding::new("secondary-z", Undo, Some("TextInput")),
        KeyBinding::new("secondary-shift-z", Redo, Some("TextInput")),
        KeyBinding::new("secondary-y", Redo, Some("TextInput")),
        KeyBinding::new("home", Home, Some("TextInput")),
        KeyBinding::new("end", End, Some("TextInput")),
        KeyBinding::new("enter", Submit, Some("TextInput")),
        KeyBinding::new("shift-enter", Newline, Some("TextInput")),
    ]);
}

#[cfg(test)]
mod tests {
    use super::bmp_bytes_to_png;
    use super::dib_to_bmp;
    use super::image_paths_from_text;

    #[test]
    fn one_pixel_dib_becomes_png() {
        let mut dib = vec![0u8; 44];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1i32.to_le_bytes());
        dib[8..12].copy_from_slice(&1i32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&24u16.to_le_bytes());
        dib[42] = 255;
        let bmp = dib_to_bmp(&dib).expect("bmp");
        assert!(bmp.starts_with(b"BM"));
        let png = bmp_bytes_to_png(&bmp).expect("png");
        assert!(png.starts_with(b"\x89PNG"));
    }

    #[test]
    fn plain_text_is_not_an_image_path() {
        assert!(image_paths_from_text("hello").is_empty());
        assert!(image_paths_from_text("C:\\nope\\missing.png").is_empty());
    }

    #[test]
    fn multiline_paste_and_unicode_edit_preserve_line_breaks() {
        let pasted = super::normalize_input_text("一行\r\n第二行\r末尾", true);
        assert_eq!(pasted, "一行\n第二行\n末尾");
        let prefix = "你好 ";
        let (edited, cursor) = super::edit_text("你好 old 后缀", prefix.len()..prefix.len() + 3, &pasted);
        assert_eq!(edited, "你好 一行\n第二行\n末尾 后缀");
        assert_eq!(&edited[..cursor], "你好 一行\n第二行\n末尾");
        assert_eq!(super::normalize_input_text("a\nb", false), "a b");
        assert_eq!(super::byte_offset_from_utf16("中😀文", 3), "中😀".len());
        let code = "```text\n  1. 字符";
        assert!(super::markdown_list_edit(code, code.len(), "\n").is_none());
        let code = "```text\n- 字符";
        assert!(super::markdown_list_edit(code, code.len(), "\n").is_none());
        let nested = "说明\n    12. 中文";
        assert_eq!(super::markdown_list_edit(nested, nested.len(), "\n").unwrap().1, "\n    13. ");
        let nested = "说明\n    + 中文";
        assert_eq!(super::markdown_list_edit(nested, nested.len(), "\n").unwrap().1, "\n    + ");
    }

    #[test]
    fn document_undo_redo_restores_multiline_selection_and_drops_an_abandoned_redo() {
        use super::{EditHistory, EditSnapshot};
        let original = EditSnapshot { content: "中文\n原文".into(), selection: 7..13, reversed: false };
        let (content, cursor) = super::edit_text(&original.content, original.selection.clone(), "新正文\n末尾");
        let edited = EditSnapshot { content: content.into(), selection: cursor..cursor, reversed: false };
        let mut history = EditHistory::default();
        history.record(original.clone());
        let undone = history.undo(edited.clone()).unwrap();
        assert_eq!(undone.content, original.content);
        assert_eq!(undone.selection, original.selection);
        assert_eq!(history.redo(undone).unwrap().content, edited.content);
        let undone = history.undo(edited).unwrap();
        history.record(undone.clone());
        assert!(history.redo(undone).is_none());
        history.clear();
        assert!(history.undo(original).is_none());
    }
}
