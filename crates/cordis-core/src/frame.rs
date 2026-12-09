//! The screen, in the shape a frontend draws (spec §14).
//!
//! Not a cell grid. Terminal rows are not random: they are long stretches of
//! identical style, so adjacent cells that look alike collapse into one run
//! with one string. That is also the shape a text renderer wants — a run is
//! one attributed string — so this is not a compression trick applied to an
//! unnatural model, it is the model. No UI toolkit type is here, and none of
//! `libghostty-vt`'s either: a run's style is the engine's own
//! [`Style`], whose colours are still names the consumer resolves.

use std::sync::Arc;

use cordis_terminal::{
    Cell, CursorShape, FrameDelta, Modes, MouseMotion, Screen, Style, TerminalImage,
};

/// A stretch of text on one row that looks the same all the way along, every
/// character of it covering the same number of columns.
///
/// Uniform width is part of the contract, not an accident of the data. A
/// frontend draws a run as one string and has to space that string to the
/// grid; it can only do that from `columns / characters`, which is a whole
/// number of columns per character exactly when the run does not mix widths.
/// So a row breaks where the width changes, as well as where the style does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyledRun {
    pub text: String,
    /// How many columns the run covers. Not the character count — a wide
    /// character is one grapheme over two columns, and a frontend laying out
    /// a monospaced grid needs the column count to place the next run.
    pub columns: u32,
    pub style: Style,
    /// Where each cell's text begins in `text`, in bytes, the first at 0.
    /// Empty when every cell holds one character, which is nearly every
    /// run: a combining mark, a joiner or a variation selector is what
    /// puts more than one in a cell. A frontend places text by these, not
    /// by segmenting it again: the terminal's cells are not Unicode's
    /// graphemes ([`StyledRun::cells`]).
    pub boundaries: Vec<u32>,
}

impl StyledRun {
    /// The text of each cell, left to right. Each covers `columns / count`
    /// columns.
    pub fn cells(&self) -> Cells<'_> {
        Cells { text: &self.text, boundaries: &self.boundaries, index: 0, at: 0 }
    }
}

/// The cells of a run ([`StyledRun::cells`]).
#[derive(Debug, Clone)]
pub struct Cells<'a> {
    text: &'a str,
    boundaries: &'a [u32],
    index: usize,
    at: usize,
}

impl<'a> Iterator for Cells<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let rest = self.text.get(self.at..).filter(|rest| !rest.is_empty())?;
        let end = if self.boundaries.is_empty() {
            self.at + rest.chars().next().map_or(0, char::len_utf8)
        } else {
            self.index += 1;
            self.boundaries.get(self.index).map_or(self.text.len(), |end| *end as usize)
        };
        let cell = self.text.get(self.at..end)?;
        self.at = end;
        Some(cell)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenRow {
    pub runs: Vec<StyledRun>,
}

/// One row of a partial update, named by its place on the visible screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatedRow {
    pub row: u32,
    pub line: ScreenRow,
}

/// What changed since the frontend last drew.
///
/// `Full` replaces the screen. `Rows` replaces those lines and the cursor.
/// `Idle` is a cursor or title change with no new cells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameUpdate {
    Full {
        frame: ScreenFrame,
    },
    Rows {
        rows: Vec<UpdatedRow>,
        cursor_row: u32,
        cursor_column: u32,
        cursor_shape: CursorShape,
        cursor_visible: bool,
        title: String,
        viewport_offset: u32,
        history_lines: u32,
        mouse: MouseTracking,
        images: Arc<[TerminalImage]>,
    },
    Idle {
        cursor_row: u32,
        cursor_column: u32,
        cursor_shape: CursorShape,
        cursor_visible: bool,
        title: String,
        viewport_offset: u32,
        history_lines: u32,
        mouse: MouseTracking,
        images: Arc<[TerminalImage]>,
    },
}

/// How much of the pointer the far side wants sent back.
///
/// `Off` leaves clicks and the wheel to this app: selection and its own
/// history. Anything else is a program — an editor, a pager, tmux — that
/// asked to handle the pointer itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseTracking {
    #[default]
    Off,
    /// Presses, releases and the wheel. No motion.
    Clicks,
    /// Motion while a button is held, as well as clicks.
    Drag,
    /// Every move, whether or not a button is held.
    Any,
}

impl MouseTracking {
    fn of(modes: Modes) -> Self {
        if !modes.mouse_reporting {
            return Self::Off;
        }
        match modes.mouse_motion {
            MouseMotion::None => Self::Clicks,
            MouseMotion::Drag => Self::Drag,
            MouseMotion::Any => Self::Any,
        }
    }
}

/// One frame: everything a frontend needs to draw the screen once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenFrame {
    pub columns: u32,
    pub rows: u32,
    pub cursor_row: u32,
    pub cursor_column: u32,
    pub cursor_shape: CursorShape,
    pub cursor_visible: bool,
    /// A full-screen program is running, so scrollback must not be shown.
    pub alternate_screen: bool,
    /// What to do with the pointer. Read on every event: a program turns
    /// tracking on without otherwise changing the grid.
    pub mouse: MouseTracking,
    /// Lines between the bottom of this frame and the live screen. Zero means
    /// new output appears on what is being shown.
    pub viewport_offset: u32,
    /// How many lines of history exist behind the live screen. Zero on the
    /// alternate screen, which keeps none.
    pub history_lines: u32,
    pub title: String,
    pub lines: Vec<ScreenRow>,
    pub images: Arc<[TerminalImage]>,
}

/// A count the engine keeps as `usize`, as the frame carries it.
fn clamped(count: usize) -> u32 {
    count.min(u32::MAX as usize) as u32
}

impl ScreenFrame {
    /// Builds a frame from a snapshot.
    ///
    /// Public because the arithmetic here — how runs collapse and how many
    /// columns each covers — is the contract a frontend lays out against,
    /// and a contract that cannot be tested from outside is not one.
    pub fn of(screen: &Screen, title: String) -> Self {
        Self {
            columns: screen.size.columns as u32,
            rows: screen.size.rows as u32,
            cursor_row: screen.cursor.position.row as u32,
            cursor_column: screen.cursor.position.column as u32,
            cursor_shape: screen.cursor.shape,
            cursor_visible: screen.cursor.visible,
            alternate_screen: screen.modes.alternate_screen,
            mouse: MouseTracking::of(screen.modes),
            viewport_offset: clamped(screen.viewport.offset),
            history_lines: clamped(screen.viewport.history),
            title,
            lines: screen.rows().map(row_of).collect(),
            images: Arc::default(),
        }
    }
}

impl FrameUpdate {
    /// The next frame, copying only the rows the damage named.
    pub fn from_delta(delta: &FrameDelta) -> Self {
        if let Some(screen) = &delta.full {
            let mut frame = ScreenFrame::of(screen, delta.title.clone());
            frame.images = Arc::clone(&delta.images);
            return Self::Full { frame };
        }
        let cursor_row = delta.cursor.position.row as u32;
        let cursor_column = delta.cursor.position.column as u32;
        let cursor_shape = delta.cursor.shape;
        let cursor_visible = delta.cursor.visible;
        let title = delta.title.clone();
        let viewport_offset = clamped(delta.viewport.offset);
        let history_lines = clamped(delta.viewport.history);
        let mouse = MouseTracking::of(delta.modes);
        if delta.rows.is_empty() {
            return Self::Idle {
                cursor_row,
                cursor_column,
                cursor_shape,
                cursor_visible,
                title,
                viewport_offset,
                history_lines,
                mouse,
                images: Arc::clone(&delta.images),
            };
        }
        let rows = delta
            .rows
            .iter()
            .map(|(row, cells)| UpdatedRow { row: *row as u32, line: row_of(cells) })
            .collect();
        Self::Rows {
            rows,
            cursor_row,
            cursor_column,
            cursor_shape,
            cursor_visible,
            title,
            viewport_offset,
            history_lines,
            mouse,
            images: Arc::clone(&delta.images),
        }
    }
}

/// Collapses a row's cells into runs of identical style and identical width.
fn row_of(cells: &[Cell]) -> ScreenRow {
    let mut runs: Vec<StyledRun> = Vec::new();
    // The width the run being built is made of. A wide character next to a
    // narrow one starts a new run even in the same style, because a run is
    // what a frontend spaces to the grid in one piece.
    let mut width = 0;

    for cell in cells {
        match runs.last_mut() {
            // Extending in place rather than rebuilding: a full row of plain
            // text is one allocation that grows, not eighty.
            Some(run) if run.style == cell.style && width == cell.width => {
                let start = run.text.len() as u32;
                if !run.boundaries.is_empty() {
                    run.boundaries.push(start);
                } else if !one_character(&cell.text) {
                    // The first cell of more than one: the cells before it
                    // were a character each.
                    run.boundaries = run.text.char_indices().map(|(at, _)| at as u32).collect();
                    run.boundaries.push(start);
                }
                run.text.push_str(&cell.text);
                run.columns += cell.width as u32;
            }
            _ => {
                width = cell.width;
                runs.push(StyledRun {
                    text: cell.text.clone(),
                    columns: cell.width as u32,
                    style: cell.style,
                    boundaries: if one_character(&cell.text) { Vec::new() } else { vec![0] },
                })
            }
        }
    }

    ScreenRow { runs }
}

fn one_character(text: &str) -> bool {
    let mut characters = text.chars();
    characters.next().is_some() && characters.next().is_none()
}
