//! Finding things in what the terminal shows and keeps — text, and the
//! prompts the far side marks: the host asks, the view moves to them and
//! marks matches as it draws.

use cordis_core::terminal::Found;
use cordis_render::{CellSpan, Overlay};
use gpui::Context;

use super::TerminalView;

impl TerminalView {
    /// Looks for `needle` on the screen and in its history, and shows the
    /// newest match; `None` or an empty needle stops looking.
    pub fn find(&mut self, needle: Option<&str>, cx: &mut Context<Self>) -> Found {
        let needle = needle.filter(|needle| !needle.is_empty());
        self.finding = needle.is_some();
        let found = self.session.find(needle);
        self.full_redraw = true;
        cx.notify();
        found
    }

    /// Shows the next match toward older output, or toward newer.
    pub fn find_step(&mut self, older: bool, cx: &mut Context<Self>) -> Found {
        let found = self.session.find_step(older);
        self.full_redraw = true;
        cx.notify();
        found
    }

    /// Where the search stands, counting output written since it began.
    pub fn found(&self) -> Found {
        if self.finding { self.session.found() } else { Found::default() }
    }

    /// Shows the previous shell prompt (`older`) or the next at the top;
    /// `false` when the far side marks none that way.
    pub fn jump_to_prompt(&mut self, older: bool, cx: &mut Context<Self>) -> bool {
        let moved = self.session.jump_to_prompt(older);
        if moved {
            self.full_redraw = true;
            cx.notify();
        }
        moved
    }

    /// The output of the command before the prompt in front, as text.
    pub fn last_output(&self) -> Option<String> {
        self.session.last_output()
    }

    /// The matches in view, laid into `overlay`.
    pub(super) fn mark_found(&self, overlay: &mut Overlay) {
        if !self.finding {
            return;
        }
        let view = self.session.found_in_view();
        let cells = |spans: Vec<cordis_core::terminal::FoundSpan>| {
            spans
                .into_iter()
                .map(|span| CellSpan {
                    row: span.row.into(),
                    start: span.start.into(),
                    end: span.end.into(),
                })
                .collect()
        };
        overlay.found = cells(view.all);
        overlay.chosen = cells(view.chosen);
        (overlay.found_color, overlay.chosen_color) = self.style.found_colors();
    }
}
