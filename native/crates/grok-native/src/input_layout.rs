//! Incremental layout for multiline input, with bounded work for long paragraphs.
use super::*;

const WRAP_CHUNK_BYTES: usize = 4096;

#[derive(Clone)]
struct InputLine {
    start: usize,
    next_start: usize,
    y: Pixels,
    line: Rc<WrappedLine>,
}

impl InputLine {
    fn end(&self) -> usize {
        self.start + self.line.len()
    }
}

#[derive(Clone)]
pub(super) struct InputLayout {
    lines: Rc<[InputLine]>,
    text: SharedString,
    run: TextRun,
    marked: Option<Range<usize>>,
    width: Option<Pixels>,
    font_size: Pixels,
    pub height: Pixels,
    pub line_height: Pixels,
    pub scroll_y: Pixels,
}

impl InputLayout {
    pub fn wraps_at(&self, width: Option<Pixels>) -> bool {
        self.width == width
    }

    fn visible_lines(&self, height: Pixels) -> &[InputLine] {
        let first = self.lines.partition_point(|line| {
            line.y + line.line.size(self.line_height).height <= self.scroll_y
        });
        let end = self
            .lines
            .partition_point(|line| line.y < self.scroll_y + height);
        &self.lines[first.min(end)..end]
    }

    pub fn position_for_index(&self, index: usize) -> Point<Pixels> {
        let first = self.lines.partition_point(|line| {
            line.end() < index || (line.end() == index && line.next_start == index)
        });
        let Some(line) = self.lines.get(first).or_else(|| self.lines.last()) else {
            return Point::default();
        };
        let local = index.saturating_sub(line.start).min(line.line.len());
        let at = line
            .line
            .position_for_index(local, self.line_height)
            .unwrap_or_default();
        point(at.x, line.y + at.y)
    }

    pub fn index_for_position(&self, position: Point<Pixels>, text_len: usize) -> usize {
        if position.y < px(0.) {
            return 0;
        }
        let first = self
            .lines
            .partition_point(|line| line.y + line.line.size(self.line_height).height <= position.y);
        if let Some(line) = self.lines.get(first) {
            let local = point(position.x, position.y - line.y);
            let index = line
                .line
                .closest_index_for_position(local, self.line_height)
                .unwrap_or_else(|index| index);
            return (line.start + index).min(text_len);
        }
        text_len
    }

    pub fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        for line in self.visible_lines(bounds.size.height) {
            let origin = point(bounds.left(), bounds.top() + line.y - self.scroll_y);
            let _ = line.line.paint(
                origin,
                self.line_height,
                TextAlign::Left,
                Some(bounds),
                window,
                cx,
            );
        }
    }

    pub fn selection_quads(
        &self,
        selection: &Range<usize>,
        bounds: Bounds<Pixels>,
    ) -> Vec<PaintQuad> {
        let mut result = Vec::new();
        if selection.is_empty() {
            return result;
        }
        for line in self.visible_lines(bounds.size.height) {
            if selection.end <= line.start || selection.start > line.end() {
                continue;
            }
            let wraps = line.line.wrap_boundaries();
            let row_start = |row: usize| {
                if row == 0 {
                    return 0;
                }
                wraps.get(row - 1).map_or(line.line.len(), |boundary| {
                    line.line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index
                })
            };
            let row_at = |y: Pixels| f32::from(y - line.y) / f32::from(self.line_height);
            let first = row_at(self.scroll_y).floor().max(0.) as usize;
            let end = (row_at(self.scroll_y + bounds.size.height).ceil().max(0.) as usize)
                .min(wraps.len() + 1);
            for row in first..end {
                let left = row_start(row);
                let right = row_start(row + 1);
                let start = selection.start.max(line.start + left);
                let end = selection.end.min(line.start + right);
                let newline_selected = row == wraps.len()
                    && line.next_start > line.end()
                    && selection.start <= line.end()
                    && selection.end > line.end();
                if start >= end && !newline_selected {
                    continue;
                }
                let base = line.line.unwrapped_layout.x_for_index(left);
                let x1 = line
                    .line
                    .unwrapped_layout
                    .x_for_index(start.saturating_sub(line.start))
                    - base;
                let mut x2 = line
                    .line
                    .unwrapped_layout
                    .x_for_index(end.saturating_sub(line.start))
                    - base;
                if newline_selected {
                    x2 += px(4.);
                }
                let y = bounds.top() + line.y + self.line_height * row as f32 - self.scroll_y;
                result.push(fill(
                    Bounds::from_corners(
                        point(bounds.left() + x1, y),
                        point(bounds.left() + x2.max(x1 + px(1.)), y + self.line_height),
                    ),
                    rgba(0x6a93d177),
                ));
            }
        }
        result
    }
}

fn same_text(left: &SharedString, right: &SharedString) -> bool {
    std::ptr::eq(left.as_ref(), right.as_ref()) || left == right
}

/// Byte lengths of unchanged text at both ends. IME decorations count as an edit.
fn unchanged_edges(
    old: &InputLayout,
    text: &SharedString,
    marked: &Option<Range<usize>>,
) -> (usize, usize) {
    let old_bytes = old.text.as_bytes();
    let bytes = text.as_bytes();
    let limit = old_bytes.len().min(bytes.len());
    let mut prefix = if old_bytes[..limit] == bytes[..limit] {
        limit
    } else {
        old_bytes
            .iter()
            .zip(bytes)
            .take_while(|(a, b)| a == b)
            .count()
    };
    let mut suffix = old_bytes
        .iter()
        .rev()
        .zip(bytes.iter().rev())
        .take(limit - prefix)
        .take_while(|(a, b)| a == b)
        .count();
    if old.marked != *marked || old.marked.is_some() {
        for (len, range) in [
            (old_bytes.len(), old.marked.as_ref()),
            (bytes.len(), marked.as_ref()),
        ] {
            if let Some(range) = range {
                prefix = prefix.min(range.start);
                suffix = suffix.min(len.saturating_sub(range.end));
            }
        }
    }
    (prefix, suffix)
}

fn shape_line(
    text: &str,
    range: Range<usize>,
    run: &TextRun,
    marked: Option<&Range<usize>>,
    font_size: Pixels,
    width: Option<Pixels>,
    window: &mut Window,
) -> Rc<WrappedLine> {
    let mut runs = Vec::new();
    if let Some(mark) = marked {
        let start = mark.start.max(range.start);
        let end = mark.end.min(range.end);
        if start < end {
            runs.extend([
                TextRun {
                    len: start - range.start,
                    ..run.clone()
                },
                TextRun {
                    len: end - start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: range.end - end,
                    ..run.clone()
                },
            ]);
        }
    }
    if runs.is_empty() {
        runs.push(TextRun {
            len: range.len(),
            ..run.clone()
        });
    }
    let line = window
        .text_system()
        .shape_text(
            text[range].to_string().into(),
            font_size,
            &runs,
            width,
            None,
        )
        .expect("input line has valid UTF-8 runs")
        .into_iter()
        .next()
        .expect("a line is always returned");
    Rc::new(line)
}

pub(super) fn shape_input_layout(
    text: SharedString,
    font_size: Pixels,
    run: &TextRun,
    marked: Option<Range<usize>>,
    width: Option<Pixels>,
    line_height: Pixels,
    previous: Option<&InputLayout>,
    window: &mut Window,
) -> InputLayout {
    let previous = previous.filter(|layout| {
        layout.width == width
            && layout.line_height == line_height
            && layout.font_size == font_size
            && layout.run == *run
    });
    if let Some(layout) =
        previous.filter(|layout| layout.marked == marked && same_text(&layout.text, &text))
    {
        return layout.clone();
    }
    let mut lines = Vec::new();
    let mut start = 0;
    let mut y = px(0.);
    let mut suffix_lines = &[][..];
    let mut suffix_start = text.len();
    if let Some(old) = previous {
        let (prefix, suffix) = unchanged_edges(old, &text, &marked);
        let prefix_count = old.lines.partition_point(|line| {
            line.next_start < prefix || (line.next_start == prefix && line.next_start > line.end())
        });
        lines.extend_from_slice(&old.lines[..prefix_count]);
        if let Some(line) = lines.last() {
            start = line.next_start;
            y = line.y + line.line.size(line_height).height;
        }
        let suffix_index = old
            .lines
            .partition_point(|line| line.start < old.text.len() - suffix)
            .max(prefix_count);
        if suffix > 0 {
            for (index, line) in old.lines.iter().enumerate().skip(suffix_index) {
                let shifted = text.len() - (old.text.len() - line.start);
                let was_hard = line.start == 0 || old.text.as_bytes()[line.start - 1] == b'\n';
                let still_hard = shifted == 0 || text.as_bytes()[shifted - 1] == b'\n';
                if shifted >= start && (!was_hard || still_hard) {
                    suffix_start = shifted;
                    suffix_lines = &old.lines[index..];
                    break;
                }
            }
        }
    }

    while start < suffix_start {
        let mut end = if width.is_some() {
            (start + WRAP_CHUNK_BYTES).min(suffix_start)
        } else {
            suffix_start
        };
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let bytes = text.as_bytes();
        let newline = bytes[start..end]
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|at| start + at)
            .or_else(|| (end < suffix_start && bytes.get(end) == Some(&b'\n')).then_some(end));
        if let Some(at) = newline {
            end = at;
        }
        let mut line = shape_line(
            &text,
            start..end,
            run,
            marked.as_ref(),
            font_size,
            width,
            window,
        );
        if newline.is_none() && end < suffix_start {
            if let Some(boundary) = line.wrap_boundaries().last() {
                let split = start + line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index;
                if split > start && split < end {
                    end = split;
                    line = shape_line(
                        &text,
                        start..end,
                        run,
                        marked.as_ref(),
                        font_size,
                        width,
                        window,
                    );
                }
            }
        }
        let next_start = end + usize::from(newline.is_some());
        let height = line.size(line_height).height;
        lines.push(InputLine {
            start,
            next_start,
            y,
            line,
        });
        start = next_start;
        y += height;
    }
    if let Some(first) = suffix_lines.first() {
        for old in suffix_lines {
            let line = InputLine {
                start: suffix_start + old.start - first.start,
                next_start: suffix_start + old.next_start - first.start,
                y,
                line: old.line.clone(),
            };
            y += line.line.size(line_height).height;
            lines.push(line);
        }
    } else if text.is_empty() || text.ends_with('\n') {
        let line = shape_line(
            &text,
            text.len()..text.len(),
            run,
            None,
            font_size,
            width,
            window,
        );
        lines.push(InputLine {
            start: text.len(),
            next_start: text.len(),
            y,
            line,
        });
        y += line_height;
    }
    InputLayout {
        lines: lines.into(),
        text,
        run: run.clone(),
        marked,
        width,
        font_size,
        height: y,
        line_height,
        scroll_y: px(0.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn long_composer_edit_reuses_unchanged_layout_and_preserves_ime(cx: &mut gpui::TestAppContext) {
        let (input, cx) = cx.add_window_view(|_, cx| TextInput::new("", true, cx).roomy());
        cx.simulate_resize(gpui::size(px(580.), px(340.)));
        let head = "开头😀\n";
        let middle = "这是没有实际换行的一段中文。".repeat(2200);
        let original = format!("{head}{middle}\n末尾😀\n");
        let original_units = original.encode_utf16().count();
        let before = cx.update(|window, app| {
            app.write_to_clipboard(gpui::ClipboardItem::new_string(
                original.replace('\n', "\r\n"),
            ));
            input.update(app, |input, cx| input.paste(&Paste, window, cx));
            window.draw(app).clear();
            let input = input.read(app);
            assert_eq!(input.text(), original);
            let layout = input.last_layout.clone().unwrap();
            let quads =
                layout.selection_quads(&(0..input.text().len()), input.last_bounds.unwrap());
            assert!(!quads.is_empty() && quads.len() <= 8);
            assert!(layout.lines.len() > 12);
            assert!(layout.scroll_y > px(0.));
            assert!(layout
                .lines
                .iter()
                .all(|line| line.line.len() <= WRAP_CHUNK_BYTES));
            let soft = layout
                .lines
                .iter()
                .enumerate()
                .find(|(index, line)| {
                    line.next_start == line.end() && *index + 1 < layout.lines.len()
                })
                .unwrap();
            assert_eq!(
                layout.position_for_index(soft.1.end()).y,
                layout.lines[soft.0 + 1].y
            );
            layout
        });
        let edit = head.encode_utf16().count();
        let marked = cx.update(|window, app| {
            input.update(app, |input, cx| {
                input.replace_and_mark_text_in_range(
                    Some(edit..edit),
                    "候选😀",
                    Some(4..4),
                    window,
                    cx,
                );
                assert_eq!(
                    input.selected_text_range(false, window, cx).unwrap().range,
                    edit + 4..edit + 4
                );
            });
            window.draw(app).clear();
            let input = input.read(app);
            assert_eq!(input.text(), format!("{head}候选😀{middle}\n末尾😀\n"));
            let layout = input.last_layout.clone().unwrap();
            assert!(Rc::ptr_eq(&before.lines[0].line, &layout.lines[0].line));
            assert!(Rc::ptr_eq(
                &before.lines.last().unwrap().line,
                &layout.lines.last().unwrap().line
            ));
            assert!(layout.marked.is_some());
            layout
        });
        cx.update(|window, app| {
            input.update(app, |input, cx| {
                input.replace_text_in_range(None, "确认😀", window, cx)
            });
            window.draw(app).clear();
            let layout = input.read(app).last_layout.as_ref().unwrap();
            assert!(Rc::ptr_eq(
                &marked.lines.last().unwrap().line,
                &layout.lines.last().unwrap().line
            ));
            assert!(layout.marked.is_none());
            input.update(app, |input, cx| {
                assert_eq!(input.len_utf16, original_units + 4);
                assert_eq!(input.text(), format!("{head}确认😀{middle}\n末尾😀\n"));
                input.undo(&Undo, window, cx);
                assert_eq!(input.text(), original);
                input.redo(&Redo, window, cx);
                assert_eq!(input.len_utf16, original_units + 4);
            });
        });
    }
}
