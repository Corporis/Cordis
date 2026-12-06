//! The hint over a hovered terminal link, as VS Code's terminal gives one:
//! once the pointer rests on a link, it says that ⌘-click opens it. Every
//! kind of link — a program's `OSC 8`, a printed address, a printed path —
//! is underlined on hover and opens the same way, so the hint is one line.
//!
//! The same card carries a host's note on a link it was asked to open —
//! that the file is not there — by the press, for a moment.
//!
//! The surface covers whatever GPUI draws over the view, so the card is
//! measured where it is drawn and the surface leaves a hole there.

use std::time::Duration;

use cordis_core::terminal::{Link, Rgb};
use gpui::{
    AnyElement, Bounds, Context, IntoElement, Pixels, Point, SharedString, Window, anchored,
    canvas, deferred, div, point, prelude::*, px, rgb,
};

use super::TerminalView;
use super::drawing::area;
use crate::model::grid::Area;

/// What ⌘-click does with any link: the hint a hovered link shows.
#[cfg(target_os = "macos")]
pub const LINK_HINT: &str = "Open Link (⌘-click)";
#[cfg(not(target_os = "macos"))]
pub const LINK_HINT: &str = "Open Link (Ctrl-click)";

/// How long the pointer rests on a link before the hint shows, as a
/// control's tooltip waits.
const DELAY: Duration = Duration::from_millis(500);

/// How long a note stays.
const NOTE_FOR: Duration = Duration::from_millis(2500);

/// How far below the pointer the hint sits, clear of the cursor's own shape.
const BELOW_POINTER: f32 = 18.0;

/// How far the hint keeps from the window's edges.
const EDGE_MARGIN: f32 = 4.0;

/// The link the pointer rests on, and whether it has rested long enough.
#[derive(Default)]
pub(super) struct LinkTip {
    resting: Option<(Link, Point<Pixels>)>,
    shown: bool,
    /// Bumped whenever the pointer comes to rest elsewhere, so a timer
    /// started for an earlier link does nothing.
    generation: u64,
    /// Where the last press was: a note is about the link pressed there.
    pressed: Point<Pixels>,
    note: Option<(SharedString, Point<Pixels>)>,
    /// Bumped with each note, so an earlier note's timer does nothing.
    note_generation: u64,
    /// Where the card was last drawn, in window points.
    drawn: Option<Bounds<Pixels>>,
}

impl TerminalView {
    /// Says `note` by the last press, in the hint's place, for a moment:
    /// what became of a link the host was asked to open.
    pub fn show_note(&mut self, note: impl Into<SharedString>, cx: &mut Context<Self>) {
        let tip = &mut self.tip;
        tip.note = Some((note.into(), tip.pressed));
        tip.note_generation += 1;
        let generation = tip.note_generation;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTE_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if this.tip.note_generation == generation && this.tip.note.take().is_some() {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn pressed_at(&mut self, at: Point<Pixels>) {
        self.tip.pressed = at;
    }

    /// After the pointer moved to `at`: the link under it now.
    pub(super) fn rest_on_link(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let link = self.hovered.clone();
        let tip = &mut self.tip;
        if tip.resting.as_ref().map(|(resting, _)| resting) == link.as_ref() {
            return;
        }
        if tip.shown || tip.note.take().is_some() {
            cx.notify();
        }
        tip.generation += 1;
        tip.shown = false;
        tip.resting = link.map(|link| (link, at));
        if tip.resting.is_none() {
            return;
        }
        let generation = tip.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DELAY).await;
            // A view gone in the meantime has no hint to show.
            let _ = this.update(cx, |this, cx| {
                if this.tip.generation == generation {
                    this.tip.shown = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The note, or the hint once the pointer has rested on a link that is
    /// still there. When there is neither, the surface closes the card's hole.
    pub(super) fn link_tip(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let Some((text, at)) = self.tip_text() else {
            if self.tip.drawn.take().is_some() {
                self.reveal();
            }
            return None;
        };
        let card = match &self.tip_builder {
            Some(builder) => builder(&text, window, cx),
            None => self.plain_tip(text),
        };
        let view = cx.entity().downgrade();
        let measured = canvas(
            move |bounds, _, cx| {
                let _ = view.update(cx, |this, _| this.tip_drawn(bounds));
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let at = point(at.x, at.y + px(BELOW_POINTER));
        Some(deferred(
            anchored()
                .position(at)
                .snap_to_window_with_margin(px(EDGE_MARGIN))
                .child(div().relative().child(card).child(measured)),
        ))
    }

    fn tip_text(&self) -> Option<(SharedString, Point<Pixels>)> {
        if let Some(note) = &self.tip.note {
            return Some(note.clone());
        }
        let (link, at) = self.tip.resting.as_ref().filter(|_| self.tip.shown)?;
        // The screen may have changed under a pointer that stayed put.
        (self.hovered.as_ref() == Some(link)).then(|| (LINK_HINT.into(), *at))
    }

    fn tip_drawn(&mut self, bounds: Bounds<Pixels>) {
        if self.tip.drawn != Some(bounds) {
            self.tip.drawn = Some(bounds);
            self.reveal();
        }
    }

    /// The surface's holes now: what the host covers, and the card.
    pub(super) fn holes(&self) -> Vec<Area> {
        holes(self.covered.map(area), self.tip.drawn.map(area))
    }

    fn reveal(&self) {
        self.layer.reveal(area(self.bounds), &self.holes());
    }

    /// The card in the terminal's own colours, for a host that drew none.
    fn plain_tip(&self, text: SharedString) -> AnyElement {
        let colors = &self.style.colors;
        div()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .text_size(px(12.0))
            .bg(rgb(hex(colors.foreground)))
            .text_color(rgb(hex(colors.background)))
            .child(text)
            .into_any_element()
    }
}

/// What the host covers and the card, as holes that do not overlap: the
/// surface's even-odd mask would close an overlap again, so two that meet
/// are one hole round both.
fn holes(covered: Option<Area>, card: Option<Area>) -> Vec<Area> {
    match (covered, card) {
        (Some(a), Some(b)) if meet(a, b) => {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            let right = (a.x + a.width).max(b.x + b.width);
            let bottom = (a.y + a.height).max(b.y + b.height);
            vec![Area { x, y, width: right - x, height: bottom - y }]
        }
        (a, b) => a.into_iter().chain(b).collect(),
    }
}

fn meet(a: Area, b: Area) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

fn hex(color: Rgb) -> u32 {
    u32::from(color.red) << 16 | u32::from(color.green) << 8 | u32::from(color.blue)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_and_the_cover_are_holes_apart_and_one_where_they_meet() {
        let cover = Area { x: 0.0, y: 0.0, width: 100.0, height: 50.0 };
        let card = Area { x: 200.0, y: 200.0, width: 80.0, height: 20.0 };
        assert_eq!(holes(None, None), []);
        assert_eq!(holes(Some(cover), None), [cover]);
        assert_eq!(holes(None, Some(card)), [card]);
        assert_eq!(holes(Some(cover), Some(card)), [cover, card]);
        let over = Area { x: 90.0, y: 40.0, width: 80.0, height: 20.0 };
        assert_eq!(
            holes(Some(cover), Some(over)),
            [Area { x: 0.0, y: 0.0, width: 170.0, height: 60.0 }]
        );
    }
}
