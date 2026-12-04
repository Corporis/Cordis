//! The engine's search, bound to this terminal and kept caught up with it.

use ghostty_vt::search::Search;
use ghostty_vt::selection::Selection;
use ghostty_vt::terminal::PointSpace;

use super::Ghostty;
use crate::find::{Found, FoundInView, spans};

impl Ghostty {
    /// Starts looking for `needle`, or stops looking when it is `None` or
    /// empty, and chooses the newest match. The viewport moves to it.
    pub(crate) fn find(&mut self, needle: Option<&str>) -> Found {
        let Some(needle) = needle.filter(|needle| !needle.is_empty()) else {
            self.search = None;
            return Found::default();
        };
        if self.search.is_none() {
            self.search = Search::new(&self.terminal).ok();
        }
        let Some(search) = self.search.as_mut() else { return Found::default() };
        if search.needle().ok().flatten() != Some(needle) {
            let _ = search.set_needle(&self.terminal, Some(needle));
        }
        let _ = search.run(&self.terminal);
        if search.selected_index().ok().flatten().is_none() {
            let _ = search.select_next(&self.terminal);
        }
        self.display.borrow_mut().dirty = true;
        self.found()
    }

    /// Chooses the next match toward older output, or toward newer, each
    /// wrapping past the last. The viewport moves to it.
    pub(crate) fn find_step(&mut self, older: bool) -> Found {
        let Some(search) = self.search.as_mut() else { return Found::default() };
        let _ = search.run(&self.terminal);
        let _ = if older {
            search.select_next(&self.terminal)
        } else {
            search.select_prev(&self.terminal)
        };
        self.display.borrow_mut().dirty = true;
        self.found()
    }

    /// Where the search stands, caught up with what was written since.
    pub(crate) fn found(&mut self) -> Found {
        let Some(search) = self.search.as_mut() else { return Found::default() };
        let _ = search.run(&self.terminal);
        let total = search.total_matches().unwrap_or_default();
        let chosen = search.selected_index().ok().flatten().filter(|index| *index < total);
        Found { total, chosen }
    }

    /// The matches on the rows in view, the chosen one apart.
    pub(crate) fn found_in_view(&mut self) -> FoundInView {
        let Some(search) = self.search.as_mut() else { return FoundInView::default() };
        let _ = search.run(&self.terminal);
        let terminal = &self.terminal;
        let (Ok(rows), Ok(columns), Ok(bar)) =
            (terminal.rows(), terminal.cols(), terminal.scrollbar())
        else {
            return FoundInView::default();
        };
        let top = u32::try_from(bar.offset).unwrap_or(u32::MAX);
        let cover = |selection: &Selection<'_>| {
            let point =
                |grid| terminal.point_from_grid_ref(&grid, PointSpace::Screen).ok().flatten();
            match (point(selection.start()), point(selection.end())) {
                (Some(start), Some(end)) => {
                    spans((start.x, start.y), (end.x, end.y), top, rows, columns)
                }
                _ => Vec::new(),
            }
        };
        let all =
            search.viewport_matches(terminal).unwrap_or_default().iter().flat_map(cover).collect();
        let chosen = search
            .selected_match(terminal)
            .ok()
            .flatten()
            .map(|selection| cover(&selection))
            .unwrap_or_default();
        FoundInView { all, chosen }
    }
}
