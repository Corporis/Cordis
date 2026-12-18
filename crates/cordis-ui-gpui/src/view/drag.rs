//! What the pointer carries across the chrome (`TabDrag`, `SideColumn`).
//!
//! A chip dragged onto another chip reorders the strip: a 2pt accent line
//! marks the side it will land on. Dropped on the terminal, it asks the
//! host to split there; the host knows the panes. A column's edge drags
//! its width. The view reports each as a [`ChromeEvent`]; the host moves
//! its model and keeps the width.

use gpui::{
    Context, CursorStyle, DragMoveEvent, IntoElement, MouseButton, MouseDownEvent, Render, Window,
    div, prelude::*, px,
};

use super::{ChromeEvent, ChromeView};
use crate::paint::{at, paint};
use cordis_ui::{Chrome, Frame, Hit, Kind, Rect, Side};

/// The drag image: 88 by 24, the accent at a third.
const GHOST: (f32, f32) = (88.0, 24.0);
const GHOST_OPACITY: f32 = 0.35;

/// The chip being carried: its index in the strip.
#[derive(Clone, Copy, Debug)]
pub(super) struct DraggedChip {
    index: usize,
    accent: u32,
}

impl Render for DraggedChip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(GHOST.0))
            .h(px(GHOST.1))
            .rounded(px(crate::tokens(cx).chrome.radius.row))
            .bg(paint(self.accent, GHOST_OPACITY))
    }
}

/// A column's edge in the pointer's hand. It draws nothing.
#[derive(Clone, Copy, Debug)]
struct ColumnEdge(Side);

impl Render for ColumnEdge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// What a drag in the chrome is over now: the chip and which side of it,
/// or the point on the terminal a carried chip is over.
#[derive(Default)]
pub struct Dragging {
    over: Option<(usize, bool)>,
    canvas: Option<CarriedChip>,
    column_grip: f32,
}

/// A chip carried over the terminal: its index in the strip, and where the
/// pointer is, in window points. The host draws the half it would take,
/// since anything the chrome draws there is under the terminal's surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CarriedChip {
    pub index: usize,
    pub x: f32,
    pub y: f32,
}

impl ChromeView {
    /// The chip `index` and the side it is marked on, while one is carried over it.
    pub(super) fn drop_mark(&self, index: usize, cx: &gpui::App) -> Option<bool> {
        let (over, before) = self.dragging.over.filter(|_| cx.has_active_drag())?;
        (over == index).then_some(before)
    }

    /// The chip carried over the terminal now, while one is.
    pub fn chip_on_canvas(&self, cx: &gpui::App) -> Option<CarriedChip> {
        self.dragging.canvas.filter(|_| cx.has_active_drag())
    }

    fn drag_over_chip(
        &mut self,
        index: usize,
        horizontal: bool,
        event: &DragMoveEvent<DraggedChip>,
        cx: &mut Context<Self>,
    ) {
        let bounds = event.bounds;
        let position = event.event.position;
        let next = if !bounds.contains(&position) {
            self.dragging.over.filter(|(over, _)| *over != index)
        } else if event.drag(cx).index == index {
            None
        } else if horizontal {
            Some((index, position.x < bounds.center().x))
        } else {
            Some((index, position.y < bounds.center().y))
        };
        if next != self.dragging.over {
            self.dragging.over = next;
            cx.notify();
        }
    }

    fn drop_on_chip(&mut self, dragged: &DraggedChip, cx: &mut Context<Self>) {
        let Some((to, before)) = self.dragging.over.take() else { return };
        if to != dragged.index {
            self.send(ChromeEvent::Reorder { from: dragged.index, to, before }, cx);
        }
    }
}

/// A chip as a drag source and a drop target.
pub(super) fn draggable_chip(
    chip: gpui::Div,
    index: usize,
    horizontal: bool,
    view: &ChromeView,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let mark = view.drop_mark(index, cx).map(|before| drop_line(horizontal, before, view, cx));
    chip.on_drag_move(cx.listener(move |this, event: &DragMoveEvent<DraggedChip>, _, cx| {
        this.drag_over_chip(index, horizontal, event, cx)
    }))
    .on_drop(cx.listener(|this, dragged: &DraggedChip, _, cx| this.drop_on_chip(dragged, cx)))
    .children(mark)
}

/// The face a chip is picked up by.
pub(super) fn chip_source(
    face: gpui::Stateful<gpui::Div>,
    index: usize,
    accent: u32,
) -> gpui::Stateful<gpui::Div> {
    face.on_drag(DraggedChip { index, accent }, |chip, _, _, cx| cx.new(|_| *chip))
}

/// A reorder is a line on the near side (`TabDrag.mark`).
fn drop_line(horizontal: bool, before: bool, view: &ChromeView, cx: &gpui::App) -> gpui::Div {
    let line = div().absolute().bg(paint(view.ink(cx).accent, 1.0));
    match (horizontal, before) {
        (true, true) => line.left_0().top_0().bottom_0().w(px(Chrome::RULE)),
        (true, false) => line.right_0().top_0().bottom_0().w(px(Chrome::RULE)),
        (false, true) => line.left_0().right_0().top_0().h(px(Chrome::RULE)),
        (false, false) => line.left_0().right_0().bottom_0().h(px(Chrome::RULE)),
    }
}

/// While a chip is carried, the terminal takes it: the host splits where it lands.
pub(super) fn canvas_target(frame: &Frame, cx: &mut Context<ChromeView>) -> Option<gpui::Div> {
    if !cx.has_active_drag() {
        return None;
    }
    let rect = frame.region(Kind::Terminal)?;
    let target = at(rect).debug_selector(|| "terminal-drop".to_owned());
    Some(
        target
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<DraggedChip>, _, cx| {
                let point = event.event.position;
                this.dragging.canvas = event.bounds.contains(&point).then(|| CarriedChip {
                    index: event.drag(cx).index,
                    x: f32::from(point.x),
                    y: f32::from(point.y),
                });
            }))
            .on_drop(cx.listener(|this, dragged: &DraggedChip, window, cx| {
                this.dragging.over = None;
                this.dragging.canvas = None;
                let point = window.mouse_position();
                let (x, y) = (f32::from(point.x), f32::from(point.y));
                this.send(ChromeEvent::DropOnCanvas { from: dragged.index, x, y }, cx);
            })),
    )
}

/// The grab strips on the columns' edges (`Chrome::COLUMN_HANDLE`).
pub(super) fn column_handles(
    windows: bool,
    frame: &Frame,
    cx: &mut Context<ChromeView>,
) -> Vec<gpui::Stateful<gpui::Div>> {
    frame
        .hits
        .iter()
        .filter_map(|(hit, rect)| match hit {
            Hit::Column(side) => Some((*side, *rect)),
            _ => None,
        })
        .map(|(side, rect)| column_handle(side, rect, windows, cx))
        .collect()
}

fn column_handle(
    side: Side,
    rect: Rect,
    windows: bool,
    cx: &mut Context<ChromeView>,
) -> gpui::Stateful<gpui::Div> {
    let name = match side {
        Side::Leading => "column-leading",
        Side::Trailing => "column-trailing",
    };
    at(rect)
        .id(name)
        .debug_selector(move || name.to_owned())
        .cursor(CursorStyle::ResizeColumn)
        .when(windows, |handle| {
            handle.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, event: &MouseDownEvent, _, _| {
                    view.dragging.column_grip =
                        f32::from(event.position.x) - rect.x - rect.width / 2.0;
                }),
            )
        })
        .on_drag(ColumnEdge(side), |edge, _, _, cx| cx.new(|_| *edge))
}

/// The root hears a column's edge wherever the pointer goes.
pub(super) fn follow_columns(root: gpui::Div, cx: &mut Context<ChromeView>) -> gpui::Div {
    root.on_drag_move(cx.listener(|this, event: &DragMoveEvent<ColumnEdge>, _, cx| {
        let ColumnEdge(side) = *event.drag(cx);
        let x = f32::from(event.event.position.x);
        if this.workspace.caption_buttons {
            let edge = x - this.dragging.column_grip;
            let x = if side == Side::Leading { edge - Chrome::HAIRLINE / 2.0 } else { edge };
            let width = column_width(side, x, this.workspace.width);
            let mut desired = this.workspace.clone();
            match side {
                Side::Leading => desired.tab_sidebar_width = width,
                Side::Trailing => desired.inspector_width = width,
            }
            let shown = desired.column_width(side);
            if (shown - this.workspace.column_width(side)).abs() >= 0.5 {
                cx.emit(ChromeEvent::ColumnWidth { side, width: shown });
            }
            return;
        }
        let width = column_width(side, x, this.workspace.width);
        let current = match side {
            Side::Leading => this.workspace.tab_sidebar_width,
            Side::Trailing => this.workspace.inspector_width,
        };
        if (width - current).abs() >= 0.5 {
            cx.emit(ChromeEvent::ColumnWidth { side, width });
        }
    }))
}

/// The width a column has with its edge at `x`, inside its range.
fn column_width(side: Side, x: f32, window_width: f32) -> f32 {
    let (raw, min, max) = match side {
        Side::Leading => (x, Chrome::TAB_SIDEBAR_MIN, Chrome::TAB_SIDEBAR_MAX),
        Side::Trailing => (
            window_width - x - Chrome::HAIRLINE / 2.0,
            Chrome::INSPECTOR_MIN,
            Chrome::INSPECTOR_MAX,
        ),
    };
    if raw.is_finite() { raw.clamp(min, max) } else { min }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_edge_sets_its_width_inside_its_range() {
        assert_eq!(column_width(Side::Trailing, 800.5, 1100.0), 299.0);
        assert_eq!(column_width(Side::Trailing, 100.0, 1100.0), Chrome::INSPECTOR_MAX);
        assert_eq!(column_width(Side::Leading, 250.0, 1100.0), 250.0);
        assert_eq!(column_width(Side::Leading, 10.0, 1100.0), Chrome::TAB_SIDEBAR_MIN);
        assert_eq!(column_width(Side::Leading, f32::NAN, 1100.0), Chrome::TAB_SIDEBAR_MIN);
    }
}
