//! A pane's own state, painted where `tether_ui::pane` lays it out: a
//! spinner on a small rounded square over the last screen, or the end of
//! the session — its mark and its name — in place of the screen.

use gpui::{AnyElement, FontWeight, IntoElement, div, prelude::*, px};
use tether_ui::pane::{PaneState, state_frame};
use tether_ui::{Icon, Rect};

use crate::icons::{Style, Symbols, icon, spinner};
use crate::paint::{at, paint};
use crate::view::Ink;

/// What the session's end is called.
const ENDED: &str = "Session Ended";

/// `state` over the pane whose terminal is `pane`, on `backdrop` (the
/// terminal's own background).
pub fn pane_state(
    state: PaneState,
    pane: Rect,
    backdrop: u32,
    ink: Ink,
    symbols: Option<&dyn Symbols>,
) -> AnyElement {
    let frame = at(state_frame(state, pane)).flex().items_center().justify_center();
    match state {
        PaneState::Busy => frame
            .rounded(px(12.0))
            .bg(paint(backdrop, 1.0))
            .shadow_md()
            .child(spinner(ink.subtle, ink.subtle_alpha))
            .into_any_element(),
        PaneState::Ended => frame
            .bg(paint(backdrop, 1.0))
            .flex_col()
            .gap(px(8.0))
            .child(icon(symbols, Icon::Ended, Style::Tile, ink.subtle, ink.subtle_alpha))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(paint(ink.subtle, ink.subtle_alpha))
                    .child(ENDED),
            )
            .into_any_element(),
    }
}
