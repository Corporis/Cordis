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
#[cfg(not(windows))]
use gpui::anchored;
use gpui::{
    AnyElement, Bounds, Context, IntoElement, Pixels, Point, SharedString, Window, canvas,
    deferred, div, point, prelude::*, px, rgb,
};
#[cfg(windows)]
use gpui::{AvailableSpace, ContentMask, Size, size};

#[cfg(windows)]
use super::SurfaceOverlay;
use super::TerminalView;
#[cfg(any(not(windows), test))]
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
const PLAIN_RADIUS: f32 = 4.0;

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
    #[cfg(windows)]
    pub(super) radius: Pixels,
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

    /// The screen can replace a link while the pointer stays in its cell.
    #[cfg(windows)]
    pub(super) fn refresh_link_tip(&mut self, cx: &mut Context<Self>) {
        if self.tip.note.is_none()
            && let Some((link, at)) = &self.tip.resting
            && self.hovered.as_ref() != Some(link)
        {
            self.rest_on_link(*at, cx);
        }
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
        #[cfg(windows)]
        return Some(self.pane_link_tip(card, at, cx));
        #[cfg(not(windows))]
        {
            let view = cx.entity().downgrade();
            let measured = canvas(
                move |bounds, _, cx| {
                    let _ = view.update(cx, |this, _| this.tip_drawn(Some(bounds)));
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
    }

    #[cfg(windows)]
    fn pane_link_tip(
        &self,
        card: AnyElement,
        at: Point<Pixels>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = cx.entity().downgrade();
        deferred(
            canvas(
                move |pane, window, cx| {
                    // This runs after the surface slot has placed the current pane.
                    let room = pane.inset(px(EDGE_MARGIN));
                    let mut card = div()
                        .flex()
                        .flex_col()
                        .max_w(room.size.width.max(px(0.0)))
                        .max_h(room.size.height.max(px(0.0)))
                        .child(card)
                        .into_any_element();
                    let measured = card.layout_as_root(
                        size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                        window,
                        cx,
                    );
                    let position = tip_bounds(room, measured, at);
                    let shown = view
                        .update(cx, |this, _| {
                            let hovering = this.tip.note.is_none();
                            let shown = position.filter(|bounds| {
                                (!hovering || pane.contains(&at))
                                    && this.tip_text().is_some_and(|(_, position)| position == at)
                                    && !this.covered.iter().any(|overlay| {
                                        overlay.bounds.intersects(bounds)
                                            || (hovering && overlay.bounds.contains(&at))
                                    })
                            });
                            this.tip_drawn(shown);
                            shown
                        })
                        .ok()
                        .flatten()?;
                    window.with_content_mask(Some(ContentMask { bounds: shown }), |window| {
                        card.prepaint_at(shown.origin, window, cx);
                    });
                    Some((card, shown))
                },
                |_, card: Option<(AnyElement, Bounds<Pixels>)>, window, cx| {
                    if let Some((mut card, bounds)) = card {
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            card.paint(window, cx);
                        });
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }

    fn tip_text(&self) -> Option<(SharedString, Point<Pixels>)> {
        if let Some(note) = &self.tip.note {
            return Some(note.clone());
        }
        let (link, at) = self.tip.resting.as_ref().filter(|_| self.tip.shown)?;
        // The screen may have changed under a pointer that stayed put.
        (self.hovered.as_ref() == Some(link)).then(|| (LINK_HINT.into(), *at))
    }

    fn tip_drawn(&mut self, bounds: Option<Bounds<Pixels>>) {
        if self.tip.drawn != bounds {
            self.tip.drawn = bounds;
            self.reveal();
        }
    }

    /// The surface's holes now: what the host covers, and the card.
    #[cfg(windows)]
    pub(super) fn holes(&self) -> Vec<SurfaceOverlay> {
        let tip = self.tip.drawn.map(|bounds| SurfaceOverlay {
            bounds,
            radius: if self.tip_builder.is_some() { self.tip.radius } else { px(PLAIN_RADIUS) },
        });
        let preedit = self.painted_preedit.map(|ime| SurfaceOverlay::from(ime.bounds));
        self.covered.iter().copied().chain(tip).chain(preedit).chain(self.tooltip_overlay).collect()
    }

    #[cfg(not(windows))]
    pub(super) fn holes(&self) -> Vec<Area> {
        holes(self.covered.iter().copied().chain(self.tip.drawn).map(Area::from))
    }

    pub(super) fn reveal(&self) {
        self.layer.reveal(self.bounds.into(), &self.holes());
    }

    /// The card in the terminal's own colours, for a host that drew none.
    fn plain_tip(&self, text: SharedString) -> AnyElement {
        let colors = &self.style.colors;
        div()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(PLAIN_RADIUS))
            .text_size(px(12.0))
            .bg(rgb(hex(colors.foreground)))
            .text_color(rgb(hex(colors.background)))
            .child(text)
            .into_any_element()
    }
}

#[cfg(windows)]
fn tip_bounds(
    room: Bounds<Pixels>,
    card: Size<Pixels>,
    at: Point<Pixels>,
) -> Option<Bounds<Pixels>> {
    let card = size(card.width.min(room.size.width), card.height.min(room.size.height));
    if card.width <= px(0.0) || card.height <= px(0.0) {
        return None;
    }
    let below = at.y + px(BELOW_POINTER);
    let above = at.y - px(EDGE_MARGIN) - card.height;
    let y = if below + card.height > room.bottom() && above >= room.top() { above } else { below };
    Some(Bounds::new(
        point(
            at.x.clamp(room.left(), room.right() - card.width),
            y.clamp(room.top(), room.bottom() - card.height),
        ),
        card,
    ))
}

/// Everything the host covers and the card, as holes that do not overlap:
/// the surface's even-odd mask would close an overlap again, so those that
/// meet are one hole round them all.
#[cfg(any(not(windows), test))]
fn holes(areas: impl IntoIterator<Item = Area>) -> Vec<Area> {
    let mut holes: Vec<Area> = Vec::new();
    for area in areas {
        let mut hole = area;
        // A hole grown round one it met may now meet another.
        while let Some(at) = holes.iter().position(|other| meet(hole, *other)) {
            hole = round(hole, holes.remove(at));
        }
        holes.push(hole);
    }
    holes
}

#[cfg(any(not(windows), test))]
fn round(a: Area, b: Area) -> Area {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let right = (a.x + a.width).max(b.x + b.width);
    let bottom = (a.y + a.height).max(b.y + b.height);
    Area { x, y, width: right - x, height: bottom - y }
}

#[cfg(any(not(windows), test))]
fn meet(a: Area, b: Area) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

pub(super) fn hex(color: Rgb) -> u32 {
    u32::from(color.red) << 16 | u32::from(color.green) << 8 | u32::from(color.blue)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_tip_uses_the_room_under_its_pointer_then_flips_above_at_the_bottom() {
        let room = Bounds::new(point(px(104.0), px(52.0)), size(px(180.0), px(110.0)));
        let card = size(px(100.0), px(30.0));
        let near_top = tip_bounds(room, card, point(px(140.0), px(65.0))).unwrap();
        assert_eq!(near_top.origin, point(px(140.0), px(83.0)));
        let corner = tip_bounds(room, card, point(px(283.5), px(161.5))).unwrap();
        assert_eq!(corner.right(), room.right());
        assert_eq!(corner.bottom(), px(157.5));
        let wide = tip_bounds(room, size(px(181.0), px(30.0)), corner.origin).unwrap();
        assert_eq!((wide.left(), wide.right()), (room.left(), room.right()));
    }

    #[test]
    fn the_card_and_the_cover_are_holes_apart_and_one_where_they_meet() {
        let cover = Area { x: 0.0, y: 0.0, width: 100.0, height: 50.0 };
        let card = Area { x: 200.0, y: 200.0, width: 80.0, height: 20.0 };
        assert_eq!(holes([]), []);
        assert_eq!(holes([cover]), [cover]);
        assert_eq!(holes([cover, card]), [cover, card]);
        let over = Area { x: 90.0, y: 40.0, width: 80.0, height: 20.0 };
        assert_eq!(holes([cover, over]), [Area { x: 0.0, y: 0.0, width: 170.0, height: 60.0 }]);
    }

    /// The host picker open over a terminal while another cover is listed
    /// before it: each gets its hole, not only the first.
    #[test]
    fn every_cover_is_a_hole_and_those_that_meet_are_one() {
        let popup = Area { x: 300.0, y: 0.0, width: 50.0, height: 50.0 };
        let picker = Area { x: 0.0, y: 100.0, width: 100.0, height: 100.0 };
        assert_eq!(holes([popup, picker]), [popup, picker]);
        // A third that bridges two makes one hole round all three.
        let bridge = Area { x: 90.0, y: 40.0, width: 220.0, height: 70.0 };
        assert_eq!(
            holes([popup, picker, bridge]),
            [Area { x: 0.0, y: 0.0, width: 350.0, height: 200.0 }]
        );
    }
}
