//! The GPU surface's visible text, exposed to Windows UI Automation.

use cordis_core::terminal::{Cell, Screen};
use gpui::accesskit::{Node, Rect, Role, TextDirection, TextPosition, TextSelection};
use gpui::{A11ySubtreeBuilder, Context, Div, Stateful, Window, prelude::*};

use super::TerminalView;
use crate::model::grid::Area;

impl TerminalView {
    /// The displayed pane name, as announced when it takes keyboard focus.
    pub fn set_accessible_name(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if self.accessible_name != name {
            self.accessible_name = name;
            cx.notify();
        }
    }

    pub(super) fn accessible_terminal(&mut self, root: Div, window: &Window) -> Stateful<Div> {
        self.accessibility_active = window.is_a11y_active();
        let name = self
            .accessible_name
            .as_deref()
            .or_else(|| (!self.title.trim().is_empty()).then_some(self.title.as_str()))
            .unwrap_or("Terminal");
        root.id(("terminal-view", self.session.id()))
            .accessibility_id(format!("terminal-{}", self.session.id()))
            .role(Role::Terminal)
            .aria_label(name.to_owned())
            .when(self.accessibility_active, |root| {
                let session = self.session.clone();
                let grid = self.grid.clone();
                let scale = window.scale_factor();
                root.a11y_synthetic_children(move |builder| {
                    let screen = session.screen();
                    let metrics = ((screen.size.columns, screen.size.rows) == grid.size
                        && grid.scale == scale)
                        .then(|| grid.cell_area(0, 0))
                        .flatten();
                    add_screen(builder, &screen, metrics, scale);
                })
            })
    }
}

fn add_screen(builder: &mut A11ySubtreeBuilder, screen: &Screen, cell: Option<Area>, scale: f32) {
    let parent = builder.parent_node();
    parent.set_read_only();
    let bounds = parent.bounds();
    let cursor =
        (screen.cursor.visible && screen.viewport.offset == 0).then_some(screen.cursor.position);
    for (row, cells) in screen.rows().enumerate() {
        let column = cursor.filter(|cursor| usize::from(cursor.row) == row).map(|p| p.column);
        let line = Line::new(cells, column, row + 1 < usize::from(screen.size.rows));
        let id = builder.synthetic_node_id(row);
        let mut node = Node::new(Role::TextRun);
        node.set_value(line.text);
        node.set_character_lengths(line.lengths);
        node.set_word_starts(line.words);
        node.set_text_direction(TextDirection::LeftToRight);
        if let Some((parent, cell)) = bounds.zip(cell) {
            let width = cell.width * scale;
            let height = f64::from(cell.height * scale);
            let x = parent.x0 + f64::from(cell.x * scale);
            let y = parent.y0 + f64::from(cell.y * scale) + row as f64 * height;
            let mut left = 0.0;
            node.set_character_positions(
                line.advances
                    .iter()
                    .map(|&advance| {
                        let at = left;
                        left += f32::from(advance) * width;
                        at
                    })
                    .collect::<Vec<_>>(),
            );
            node.set_character_widths(
                line.advances
                    .into_iter()
                    .map(|advance| f32::from(advance) * width)
                    .collect::<Vec<_>>(),
            );
            node.set_bounds(Rect { x0: x, y0: y, x1: x + f64::from(left), y1: y + height });
        }
        builder.push_child(id, node);
        if let Some(character_index) = line.caret {
            let position = TextPosition { node: id, character_index };
            builder
                .parent_node()
                .set_text_selection(TextSelection { anchor: position, focus: position });
        }
    }
}

#[derive(Default)]
struct Line {
    text: String,
    lengths: Vec<u8>,
    advances: Vec<u8>,
    words: Vec<u8>,
    caret: Option<usize>,
}

impl Line {
    fn new(cells: &[Cell], caret_column: Option<u16>, newline: bool) -> Self {
        let mut line = Self::default();
        let content =
            cells.iter().rposition(|cell| !cell.style.hidden && !cell.text.trim().is_empty());
        let mut column = 0;
        let mut previous_blank = true;
        for (index, cell) in cells.iter().enumerate() {
            if content.is_none_or(|last| index > last) && caret_column.is_none_or(|at| column > at)
            {
                break;
            }
            let next_column = column + u16::from(cell.width);
            if caret_column.is_some_and(|at| (column..next_column).contains(&at)) {
                line.caret = Some(line.lengths.len());
            }
            let value = if cell.style.hidden || cell.text.is_empty() { " " } else { &cell.text };
            let blank = value.trim().is_empty();
            if previous_blank
                && !blank
                && let Ok(start) = u8::try_from(line.lengths.len())
            {
                line.words.push(start);
            }
            line.push_cell(value, cell.width);
            previous_blank = blank;
            column = next_column;
        }
        if caret_column.is_some() && line.caret.is_none() {
            line.caret = Some(line.lengths.len());
        }
        if newline {
            line.push_cell("\n", 0);
        }
        line
    }

    fn push_cell(&mut self, mut value: &str, mut advance: u8) {
        // A terminal cell is usually one grapheme, but AccessKit stores
        // lengths as bytes. Preserve even a cluster too long for one length.
        while !value.is_empty() {
            let count = value.floor_char_boundary(usize::from(u8::MAX));
            self.text.push_str(&value[..count]);
            self.lengths.push(count as u8);
            self.advances.push(advance);
            value = &value[count..];
            advance = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_text_run_keeps_wide_graphemes_and_masks_hidden_cells() {
        let mut cells = [
            Cell { text: "你".into(), width: 2, ..Cell::blank() },
            Cell { text: "s".into(), ..Cell::blank() },
            Cell { text: "e\u{301}".into(), ..Cell::blank() },
            Cell::blank(),
            Cell::blank(),
        ];
        cells[1].style.hidden = true;
        let line = Line::new(&cells, Some(1), true);
        assert_eq!(line.text, "你 e\u{301}\n");
        assert_eq!(line.lengths, [3, 1, 3, 1]);
        assert_eq!(line.advances, [2, 1, 1, 0]);
        assert_eq!(line.words, [0, 2]);
        assert_eq!(line.caret, Some(0));
    }
}
