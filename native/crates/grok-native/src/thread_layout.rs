//! Retain the geometry and selectable text of offscreen chat rows.
use super::*;
use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use text_selection::{Selection, SelectionBlock};

#[derive(PartialEq, Eq)]
pub(super) enum RowKind {
    User,
    Assistant(AssistantKind),
    Thought,
    Tools,
    Files,
    Gallery,
    System,
}

#[derive(PartialEq, Eq)]
pub(super) struct RowKey {
    pub kind: RowKind,
    pub start: usize,
    pub end: usize,
    pub revision: (usize, usize, usize),
}

struct MeasuredRow {
    key: RowKey,
    selection: Rc<[SelectionBlock]>,
}

#[derive(PartialEq)]
pub(super) struct LayoutKey {
    pub session: Option<String>,
    pub width: f32,
    pub locale: String,
    pub compact: bool,
    pub avatar: bool,
    pub show_thinking: bool,
    pub collapse_thinking: bool,
}

#[derive(Default)]
pub(super) struct ThreadLayout {
    key: Option<LayoutKey>,
    previous: Vec<Option<MeasuredRow>>,
    reveal: Option<usize>,
    inner_scrolls: HashMap<SharedString, ScrollHandle>,
    workspace_turn: Option<usize>,
    workspace_scrolls: HashMap<&'static str, ScrollHandle>,
    markdown_rows: VecDeque<(usize, MarkdownRow)>,
}

impl ThreadLayout {
    pub fn reset(&mut self) { *self = Self::default(); }
    pub fn reveal(&mut self, index: usize) { self.reveal = Some(index); }
    pub fn inner_scroll(&mut self, key: &SharedString) -> ScrollHandle {
        self.inner_scrolls.entry(key.clone()).or_default().clone()
    }

    pub fn begin_workspace(&mut self, turn: Option<usize>) {
        if self.workspace_turn != turn {
            self.workspace_scrolls.clear();
            self.workspace_turn = turn;
        }
    }

    pub fn workspace_scroll(&mut self, id: &'static str) -> ScrollHandle {
        self.workspace_scrolls.entry(id).or_default().clone()
    }

    pub fn markdown_row(&mut self, mark: usize) -> Option<MarkdownRow> {
        let at = self.markdown_rows.iter().position(|(index, _)| *index == mark)?;
        self.markdown_rows.remove(at).map(|(_, row)| row)
    }

    pub fn retain_markdown_row(&mut self, mark: usize, row: MarkdownRow) {
        self.markdown_rows.push_front((mark, row));
        self.markdown_rows.truncate(4);
    }

    pub fn begin(&mut self, key: LayoutKey, scroll: &ScrollHandle, follow_bottom: bool) -> ThreadFrame {
        if self.key.as_ref().is_some_and(|previous| previous.session != key.session) { self.inner_scrolls.clear(); }
        let previous = if self.key.as_ref() == Some(&key) {
            std::mem::take(&mut self.previous)
        } else {
            self.markdown_rows.clear();
            Vec::new()
        };
        let viewport = scroll.bounds();
        let max = scroll.max_offset().height;
        let offset = if let Some(bounds) = self.reveal.take().and_then(|index| scroll.bounds_for_item(index)) {
            viewport.top() - bounds.top()
        } else if follow_bottom {
            -max
        } else {
            scroll.offset().y
        }.clamp(-max, px(0.));
        self.key = Some(key);
        ThreadFrame { previous, current: Vec::new(), children: Vec::new(), viewport, offset }
    }
}

pub(super) struct MarkdownRow {
    blocks: Rc<[Rc<Block>]>,
    measurements: Vec<Option<MeasuredBlock>>,
    metrics: (f32, f32, f32),
}

struct MeasuredBlock {
    height: Rc<Cell<Option<gpui::Pixels>>>,
    serial: std::ops::Range<usize>,
    selection: Rc<[SelectionBlock]>,
}

pub(super) struct MarkdownFrame {
    previous: Option<MarkdownRow>,
    current: MarkdownRow,
    visible: std::ops::Range<gpui::Pixels>,
    top: Option<gpui::Pixels>,
}

impl MarkdownFrame {
    pub fn new(blocks: Rc<[Rc<Block>]>, metrics: (f32, f32, f32), visible: std::ops::Range<gpui::Pixels>,
        previous: Option<MarkdownRow>) -> Self {
        Self {
            previous: previous.filter(|row| row.metrics == metrics),
            current: MarkdownRow { measurements: Vec::with_capacity(blocks.len()), blocks, metrics },
            visible, top: Some(px(0.)),
        }
    }

    pub fn reuse(&mut self, index: usize, serial: &mut usize, margin: gpui::Pixels, selection: &RefCell<Selection>) -> Option<gpui::Pixels> {
        let top = self.top.take()? + margin;
        let previous = self.previous.as_mut()?;
        if previous.blocks.get(index) != self.current.blocks.get(index) { return None; }
        let old = previous.measurements.get_mut(index)?;
        let measured = old.as_ref().filter(|measured| measured.serial.start == *serial)?;
        let height = measured.height.get()?;
        self.top = Some(top + height);
        if top + height > self.visible.start && top < self.visible.end { return None; }
        let measured = old.take()?;
        *serial = measured.serial.end;
        selection.borrow_mut().register_blocks(&measured.selection);
        self.current.measurements.push(Some(measured));
        Some(height)
    }

    pub fn measure(&mut self, serial: std::ops::Range<usize>, blocks: Rc<[SelectionBlock]>, child: AnyElement) -> AnyElement {
        let height = Rc::new(Cell::new(None));
        self.current.measurements.push(Some(MeasuredBlock { height: height.clone(), serial, selection: blocks }));
        div().relative().flex().flex_col().flex_shrink_0().w_full().min_w_0().child(child)
            .child(canvas(move |bounds, _, _| height.set(Some(bounds.size.height)), |_, _, _, _| {}).absolute().inset_0())
            .into_any_element()
    }

    pub fn finish(self) -> MarkdownRow { self.current }
}

pub(super) struct ThreadFrame {
    previous: Vec<Option<MeasuredRow>>,
    current: Vec<Option<MeasuredRow>>,
    children: Vec<AnyElement>,
    pub viewport: gpui::Bounds<gpui::Pixels>,
    pub offset: gpui::Pixels,
}

impl ThreadFrame {
    pub fn len(&self) -> usize { self.children.len() }

    pub fn push(&mut self, child: AnyElement) {
        self.children.push(child);
        self.current.push(None);
    }

    pub fn push_row(
        &mut self,
        key: RowKey,
        scroll: &ScrollHandle,
        selection: &RefCell<Selection>,
        render: impl FnOnce() -> AnyElement,
    ) {
        let index = self.children.len();
        let overscan = self.viewport.size.height.max(px(320.));
        if let Some(bounds) = scroll.bounds_for_item(index).filter(|bounds| {
            self.viewport.size.height > px(0.) && bounds.size.height > px(0.)
                && (bounds.bottom() + self.offset <= self.viewport.top() - overscan
                    || bounds.top() + self.offset >= self.viewport.bottom() + overscan)
        }) {
            if let Some(row) = self.previous.get_mut(index).and_then(Option::take) {
                if row.key == key {
                    selection.borrow_mut().register_blocks(&row.selection);
                    self.current.push(Some(row));
                    self.children.push(div().flex_shrink_0().w_full().h(bounds.size.height).into_any_element());
                    return;
                }
            }
        }

        let checkpoint = selection.borrow().checkpoint();
        let child = render();
        self.current.push(Some(MeasuredRow { key, selection: selection.borrow().blocks_since(checkpoint) }));
        // The wrapper includes the row's margins in the tracked height.
        self.children.push(div().flex().flex_col().flex_shrink_0().w_full().min_w_0().child(child).into_any_element());
    }

    pub fn finish(self, layout: &mut ThreadLayout) -> Vec<AnyElement> {
        layout.previous = self.current;
        self.children
    }
}
