//! The screen a view keeps between draws: patched from the session's
//! damage, and what a selection is read from.

use cordis_core::{FrameUpdate, ScreenFrame};

use crate::selection::Selection;

/// Whether `selection`'s rows show in `after` the text they showed in
/// `before`. Scrolled back, history growing under the viewport moves
/// neither; anything else that moves the viewport does.
pub(crate) fn selection_holds(
    before: &ScreenFrame,
    after: &ScreenFrame,
    selection: Selection,
) -> bool {
    let grown = i64::from(after.history_lines) - i64::from(before.history_lines);
    let moved = i64::from(after.viewport_offset) - i64::from(before.viewport_offset);
    let pinned = before.viewport_offset > 0 && moved == grown;
    before.columns == after.columns
        && before.alternate_screen == after.alternate_screen
        && (pinned || (grown == 0 && moved == 0))
        && (selection.start().row..=selection.end().row)
            .all(|row| before.lines.get(row).is_some_and(|line| after.lines.get(row) == Some(line)))
}

/// Patches the view's kept frame from the session's damage feed. The rows
/// changed, or `None` when the whole frame is new.
pub(crate) fn apply_update(
    frame: &mut Option<ScreenFrame>,
    update: FrameUpdate,
) -> Option<Vec<u32>> {
    let (rows, rest) = match update {
        FrameUpdate::Full { frame: full } => {
            *frame = Some(full);
            return None;
        }
        FrameUpdate::Rows {
            rows,
            cursor_row,
            cursor_column,
            cursor_shape,
            cursor_visible,
            title,
            viewport_offset,
            history_lines,
            mouse,
            images,
        } => (
            rows,
            FrameUpdate::Idle {
                cursor_row,
                cursor_column,
                cursor_shape,
                cursor_visible,
                title,
                viewport_offset,
                history_lines,
                mouse,
                images,
            },
        ),
        idle => (Vec::new(), idle),
    };
    let line_count = frame.as_ref()?.lines.len();
    if rows.iter().any(|row| row.row as usize >= line_count) {
        *frame = None;
        return None;
    }
    let frame = frame.as_mut()?;
    let dirty = rows.iter().map(|row| row.row).collect();
    for row in rows {
        frame.lines[row.row as usize] = row.line;
    }
    settle(frame, rest);
    Some(dirty)
}

/// What an update carries besides rows: the caret, the title, the
/// viewport and the mouse mode.
fn settle(frame: &mut ScreenFrame, rest: FrameUpdate) {
    let FrameUpdate::Idle {
        cursor_row,
        cursor_column,
        cursor_shape,
        cursor_visible,
        title,
        viewport_offset,
        history_lines,
        mouse,
        images,
    } = rest
    else {
        return;
    };
    frame.cursor_row = cursor_row;
    frame.cursor_column = cursor_column;
    frame.cursor_shape = cursor_shape;
    frame.cursor_visible = cursor_visible;
    frame.title = title;
    frame.viewport_offset = viewport_offset;
    frame.history_lines = history_lines;
    frame.mouse = mouse;
    frame.images = images;
}

#[cfg(test)]
mod tests {
    use cordis_core::terminal::{Color, CursorShape, NamedColor, Style, Underline};
    use cordis_core::{MouseTracking, ScreenRow, StyledRun, UpdatedRow};

    use super::*;
    use crate::selection;

    #[test]
    fn a_row_delta_preserves_the_other_lines_and_updates_the_caret() {
        let line = ScreenRow { runs: Vec::new() };
        let mut frame = None;
        let full = ScreenFrame {
            columns: 80,
            rows: 2,
            cursor_row: 0,
            cursor_column: 0,
            cursor_shape: CursorShape::Block,
            cursor_visible: true,
            alternate_screen: false,
            mouse: MouseTracking::Off,
            viewport_offset: 0,
            history_lines: 0,
            title: String::new(),
            lines: vec![line.clone(), line.clone()],
            images: Default::default(),
        };
        assert_eq!(apply_update(&mut frame, FrameUpdate::Full { frame: full }), None);
        let delta = FrameUpdate::Rows {
            rows: vec![UpdatedRow { row: 1, line: line.clone() }],
            cursor_row: 1,
            cursor_column: 12,
            cursor_shape: CursorShape::Block,
            cursor_visible: false,
            title: "editor".into(),
            viewport_offset: 3,
            history_lines: 20,
            mouse: MouseTracking::Drag,
            images: Default::default(),
        };
        assert_eq!(apply_update(&mut frame, delta), Some(vec![1]));
        let frame = frame.unwrap();
        assert_eq!(frame.lines[0], line);
        assert_eq!((frame.cursor_row, frame.cursor_column), (1, 12));
        assert!(!frame.cursor_visible);
        assert_eq!(frame.title, "editor");
        assert_eq!((frame.viewport_offset, frame.history_lines), (3, 20));
        assert_eq!(frame.mouse, MouseTracking::Drag);
    }

    fn screen(lines: &[&str], viewport_offset: u32, history_lines: u32) -> ScreenFrame {
        let line = |text: &&str| ScreenRow {
            runs: vec![StyledRun {
                text: (*text).to_owned(),
                columns: text.chars().count() as u32,
                boundaries: Vec::new(),
                style: Style {
                    foreground: Color::Named(NamedColor::Foreground),
                    background: Color::Named(NamedColor::Background),
                    underline: Underline::None,
                    underline_color: None,
                    bold: false,
                    dim: false,
                    italic: false,
                    strikethrough: false,
                    inverse: false,
                    hidden: false,
                },
            }],
        };
        ScreenFrame {
            columns: 80,
            rows: lines.len() as u32,
            cursor_row: 0,
            cursor_column: 0,
            cursor_shape: CursorShape::Block,
            cursor_visible: true,
            alternate_screen: false,
            mouse: MouseTracking::Off,
            viewport_offset,
            history_lines,
            title: String::new(),
            lines: lines.iter().map(line).collect(),
            images: Default::default(),
        }
    }

    #[test]
    fn a_selection_does_not_outlive_the_text_under_it() {
        use selection::Point;
        let chosen = Selection { anchor: Point::new(1, 4), head: Point::new(1, 0) };
        let before = screen(&["one", "two", "three"], 0, 10);
        // Output elsewhere on the screen leaves it.
        assert!(selection_holds(&before, &screen(&["one", "two", "more"], 0, 10), chosen));
        // New output scrolled other text under it, or rewrote its row.
        assert!(!selection_holds(&before, &screen(&["two", "three", ""], 0, 11), chosen));
        assert!(!selection_holds(&before, &screen(&["one", "TWO", "three"], 0, 10), chosen));
        // The same rows after a scroll are other lines, even when they read the same.
        assert!(!selection_holds(&before, &screen(&["one", "two", "three"], 3, 10), chosen));
        assert!(!selection_holds(&before, &screen(&["one", "two", "three"], 0, 11), chosen));
        // Scrolled back, output arriving below pushes history and the viewport alike.
        let back = screen(&["one", "two", "three"], 5, 10);
        assert!(selection_holds(&back, &screen(&["one", "two", "three"], 7, 12), chosen));
        assert!(!selection_holds(&back, &screen(&["one", "two", "three"], 4, 10), chosen));
        // A row that is no longer on the screen.
        assert!(!selection_holds(&before, &screen(&["one"], 0, 10), chosen));
    }
}
