//! A pane's own state, painted where `cordis_ui::pane` lays it out: a
//! spinner on a small rounded square over the last screen, or the end of
//! the session — its mark and its name — in place of the screen.

use cordis_ui::pane::{PaneState, state_frame};
use cordis_ui::{Chrome, Icon, Rect};
use gpui::{AnyElement, FontWeight, IntoElement, Rgba, div, prelude::*, px};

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
    pane_state_with_fill(state, pane, paint(backdrop, 1.0), ink, symbols)
}

/// Paints a pane's state over an explicit fill. A clear fill lets the
/// window's backdrop show through the hole left by the terminal surface.
pub fn pane_state_with_fill(
    state: PaneState,
    pane: Rect,
    fill: Rgba,
    ink: Ink,
    symbols: Option<&dyn Symbols>,
) -> AnyElement {
    let frame = at(state_frame(state, pane)).flex().items_center().justify_center();
    match state {
        PaneState::Busy => frame
            .rounded(px(Chrome::CARD_RADIUS))
            .bg(fill)
            .shadow_md()
            .child(spinner(ink.subtle, ink.subtle_alpha))
            .into_any_element(),
        PaneState::Ended => frame
            .bg(fill)
            .flex_col()
            .gap(px(Chrome::SPACE_GROUP))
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
