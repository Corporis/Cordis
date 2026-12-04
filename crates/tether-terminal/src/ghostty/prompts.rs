//! Shell prompts the far side marked (OSC 133): moving between them, and
//! the output of the command before the prompt in front.
//!
//! Rows here are the screen's, counted from the top of its history, as the
//! engine's scrollbar counts them. The engine reaches a row outside the
//! viewport by walking from the top, so the viewport is paged over the rows
//! to look at, as `scrollback_rows` does, and put back.

use ghostty_vt::screen::RowSemanticPrompt;
use ghostty_vt::terminal::{Point, ScrollViewport};

use super::Ghostty;

/// The prompt last moved to, and where the viewport was left: a second move
/// goes on from it while nobody has scrolled since.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Jumped {
    row: usize,
    offset: usize,
}

impl Ghostty {
    /// Shows the previous prompt (`older`) or the next at the top of the
    /// viewport, no further back than `limit` lines of history. `false`
    /// when there is none that way: the far side marks none, or this was
    /// the last.
    pub(crate) fn jump_to_prompt(&mut self, older: bool, limit: usize) -> bool {
        let Ok(bar) = self.terminal.scrollbar() else { return false };
        let (total, height) = (bar.total as usize, bar.len as usize);
        let depth = total.saturating_sub(height);
        let offset = self.viewport(usize::MAX).offset;
        let from = match self.jumped {
            Some(jumped) if jumped.offset == offset => jumped.row,
            // On the live screen the cursor is at the prompt in front.
            _ if offset == 0 && older => self.cursor_row(depth),
            _ => depth - offset,
        };
        let Some(row) = self.prompt_row(from, older) else { return false };
        let offset = depth - row.min(depth);
        if offset > limit {
            return false;
        }
        self.set_viewport(offset);
        self.jumped = Some(Jumped { row, offset });
        true
    }

    /// The text of the output of the command before the prompt the cursor
    /// is at: `None` when it printed nothing, or nothing is marked.
    pub(crate) fn last_output(&mut self) -> Option<String> {
        use ghostty_vt::fmt::{Format, Formatter, FormatterOptions};
        let depth = self.history_depth();
        let current = self.prompt_row(self.cursor_row(depth) + 1, true)?;
        let above = current.checked_sub(1)?;
        let grid = self.grid_ref(above, 0)?;
        if grid.row().ok()?.semantic_prompt().ok()? != RowSemanticPrompt::None {
            return None;
        }
        let selection = self.terminal.select_output(grid).ok()??;
        let options = FormatterOptions::new()
            .with_format(Format::Plain)
            .with_unwrap(true)
            .with_trim(true)
            .with_selection(&selection);
        let bytes = Formatter::new(&self.terminal, options).ok()?.format_alloc().ok()?;
        let text = String::from_utf8_lossy(&bytes).trim_end().to_owned();
        (!text.is_empty()).then_some(text)
    }

    /// Someone moved the viewport: a move between prompts starts over.
    pub(crate) fn forget_jump(&mut self) {
        self.jumped = None;
    }

    /// The cursor's row on the screen.
    fn cursor_row(&self, depth: usize) -> usize {
        depth + usize::from(self.terminal.cursor_y().unwrap_or_default())
    }

    /// The first row marked as a prompt's first line, from `from`
    /// (excluded) toward older rows or newer.
    fn prompt_row(&mut self, from: usize, older: bool) -> Option<usize> {
        let bar = self.terminal.scrollbar().ok()?;
        let (total, height) = (bar.total as usize, bar.len as usize);
        if height == 0 {
            return None;
        }
        let shown = self.shown_viewport();
        let found = if older {
            self.prompt_above(from.min(total), height)
        } else {
            self.prompt_below(from, total, height)
        };
        self.terminal.scroll_viewport(shown);
        found
    }

    fn prompt_above(&mut self, from: usize, height: usize) -> Option<usize> {
        let mut end = from;
        while end > 0 {
            let top = end.saturating_sub(height);
            self.terminal.scroll_viewport(ScrollViewport::Row(top));
            if let Some(row) = (top..end).rev().find(|row| self.is_prompt(row - top)) {
                return Some(row);
            }
            end = top;
        }
        None
    }

    fn prompt_below(&mut self, from: usize, total: usize, height: usize) -> Option<usize> {
        let mut start = from + 1;
        while start < total {
            let top = start.min(total - height);
            self.terminal.scroll_viewport(ScrollViewport::Row(top));
            let end = (top + height).min(total);
            if let Some(row) = (start..end).find(|row| self.is_prompt(row - top)) {
                return Some(row);
            }
            start = end;
        }
        None
    }

    /// Row `row` of the viewport begins a prompt.
    /// Whether the cursor is on a prompt the shell marked, its first line
    /// or one after. `false` too where nothing is marked.
    pub(crate) fn cursor_at_prompt(&self) -> bool {
        let Some(row) = self.terminal.cursor_y().ok() else { return false };
        matches!(
            self.grid_ref_in(Point::Active, usize::from(row), 0).and_then(|grid| grid
                .row()
                .ok()?
                .semantic_prompt()
                .ok()),
            Some(RowSemanticPrompt::Prompt | RowSemanticPrompt::Continuation)
        )
    }

    fn is_prompt(&self, row: usize) -> bool {
        self.grid_ref_in(Point::Viewport, row, 0)
            .and_then(|grid| grid.row().ok()?.semantic_prompt().ok())
            == Some(RowSemanticPrompt::Prompt)
    }
}
