//! What the workspace draws around the terminals: each terminal's view in
//! its share of the terminal rect, the dividers of a split tab, and what is
//! drawn over them. A split terminal has no row of its own; the strip's chip
//! is its name, and the selected one carries the accent rule along its top
//! edge (`SplitCanvas`). The views place their own surfaces.

use cordis_desktop_core::split::{Direction, Divider, PaneId};
use cordis_desktop_core::workspaces::drop_side;
use cordis_plugin_draw::DraggedPaths;
use cordis_ui::pane::{PaneState, state_frame};
use cordis_ui::{Chrome, Kind, Rect, layout};
use cordis_ui_gpui::Ink;
use gpui::{
    Bounds, Context, CursorStyle, IntoElement, KeyDownEvent, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Render, Rgba, Window, div, point,
    prelude::*, px, rgb, size,
};

use crate::hosting::Stage;
use crate::workspace::{Desktop, Drag};

/// The buttons a terminal not yet showing hears, as AppKit's three mouse handlers do.
const BUTTONS: [MouseButton; 3] = [MouseButton::Left, MouseButton::Right, MouseButton::Middle];

/// The half a carried chip would take, in the accent (`TabDrag.mark`).
const SPLIT_PREVIEW_OPACITY: f32 = 0.35;

/// One terminal's share of the terminal rect.
struct Placed {
    pane: PaneId,
    /// The band above a split terminal's grid that holds its selection rule.
    /// Drawn beside the surface, not over it: the surface covers what is on top.
    rule: Option<Rect>,
    terminal: Rect,
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (width, height) = self.size_chrome(window, cx);
        // A terminal can go while nothing on the phone was pressed — a login
        // cancelled, a shell that ended: its screen goes with it.
        self.follow_screen(window, cx);
        let (frame, slide) = self.page(width, cx);
        let shifted = |rect: Rect| Rect { x: rect.x + slide, ..rect };
        let hole = frame.region(Kind::Terminal).map(shifted);
        let (placed, dividers) = self.arrange(hole);
        let palette = self
            .palette
            .as_ref()
            .map(|(view, _)| (view.clone(), crate::palette::bounds(width, height)));
        #[cfg(target_os = "macos")]
        let popup = frame.region(Kind::Status).and_then(|status| self.plugin_popup(status, width));
        #[cfg(not(target_os = "macos"))]
        let popup: Option<(Rect, Rect)> = None;
        let preview = self.split_preview(&placed, cx);
        let over = palette.as_ref().map(|(_, rect)| *rect).or(popup.map(|(_, rect)| rect));
        let cover = over.or_else(|| self.chrome_cover(width, height, cx)).or(preview);
        self.cover_terminals(cover, &placed, cx);
        self.follow_focus(window, cx);
        let ink = self.ink(cx);
        let plugin_rect = frame.region(Kind::Plugin).map(shifted);
        // The page, when the open plugin names one, is a child of the window
        // over this rect. The column under it stays empty.
        #[cfg(target_os = "macos")]
        self.place_plugin_page(
            popup.map(|(_, rect)| page_in(rect)).or(plugin_rect),
            palette.is_some(),
            window,
        );
        let inspector = plugin_rect.map(|rect| self.inspector(rect, ink, cx));
        let areas: Vec<gpui::Div> =
            placed.iter().map(|placed| self.pane_area(placed, cx)).collect();
        let states: Vec<gpui::AnyElement> =
            placed.iter().filter_map(|placed| self.pane_state_over(placed, ink, cx)).collect();
        let lines: Vec<gpui::Div> =
            dividers.iter().map(|divider| self.divider(divider, ink, cx)).collect();
        let popup = popup.map(|(anchor, rect)| self.popup(anchor, rect, ink, cx));
        let palette = palette.map(|(view, rect)| palette_over(view, rect, cx));
        let (backdrop, under_grid) = self.fills(ink);
        self.root(backdrop, cx)
            .children(hole.zip(under_grid).map(|(rect, fill)| at(rect).bg(fill)))
            .children(self.rules(&placed, ink))
            .children(areas)
            .children(states)
            .children(lines)
            .children(
                preview.map(|rect| at(rect).bg(rgb(ink.accent).opacity(SPLIT_PREVIEW_OPACITY))),
            )
            .children(inspector)
            .child(self.chrome.clone())
            .children(popup)
            .children(palette)
    }
}

impl Desktop {
    /// The frame the terminal is laid out in, and how far across it is: on
    /// a phone whose stack is moving, the terminal's page slides over the
    /// host list, and its surface with it. At rest, the window's own frame.
    fn page(&self, width: f32, cx: &gpui::App) -> (cordis_ui::Frame, f32) {
        let chrome = self.chrome.read(cx);
        match chrome.stack_depth() {
            Some(depth) if depth.value() > 0.0 => (
                cordis_ui::phone::page(&chrome.workspace, cordis_ui::phone::Screen::Terminal),
                depth.top(width),
            ),
            _ => (layout(&chrome.workspace, &chrome.tabs), 0.0),
        }
    }

    /// The window's size, handed to the chrome. A resize redraws the whole
    /// window, so the size needs no notify. Chips do: `sync`.
    fn size_chrome(&self, window: &Window, cx: &mut Context<Self>) -> (f32, f32) {
        let viewport = window.viewport_size();
        let (width, height) = (f32::from(viewport.width), f32::from(viewport.height));
        self.size_phone(window, cx);
        self.chrome.update(cx, |view, _| {
            view.workspace.width = width;
            view.workspace.height = height;
        });
        (width, height)
    }

    /// What the chrome draws over the terminal rect: the host picker, a
    /// note, or a phone's open menu.
    fn chrome_cover(&self, width: f32, height: f32, cx: &gpui::App) -> Option<Rect> {
        let chrome = self.chrome.read(cx);
        chrome
            .host_open
            .then(|| cordis_ui_gpui::host_picker_frame(height, &chrome.hosts))
            .flatten()
            .or_else(|| cordis_ui_gpui::notes_frame(width, &chrome.notes))
            .or_else(|| chrome.phone_menu_frame())
    }

    /// The window's root: the backdrop, the keyboard ahead of the terminal
    /// in front, and a divider or a popup's grip being dragged. Every key
    /// and press is followed by a frame (`expect_frame`).
    fn root(&self, backdrop: Rgba, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .relative()
            .size_full()
            .bg(backdrop)
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, _: &KeyDownEvent, window, cx| {
                this.expect_frame(window, cx);
            }))
            .capture_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, window, cx| {
                this.expect_frame(window, cx);
            }))
            .capture_key_down(cx.listener(Self::key_down))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if !this.resize_plugin_popup(event.position, false, cx) {
                    this.drag_to(event, cx);
                }
            }))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, window, cx| {
                this.pass_modifiers(event, window, cx);
            }))
            // Ups are heard anywhere in the window: a drag that leaves its divider still ends.
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    if !this.resize_plugin_popup(event.position, true, cx) {
                        this.end_divider_drag();
                    }
                }),
            )
    }

    /// The accent rule over the selected terminal of a split tab.
    fn rules(&self, placed: &[Placed], ink: Ink) -> Vec<gpui::Div> {
        let selected = self.workspaces.selected();
        placed
            .iter()
            .filter(|placed| Some(placed.pane) == selected)
            .filter_map(|placed| placed.rule)
            .map(|rect| at(rect).bg(rgb(ink.accent)))
            .collect()
    }

    /// The inspector column: the plugin's own view when it painted one,
    /// otherwise the panel the host draws.
    fn inspector(&self, rect: Rect, ink: Ink, cx: &gpui::App) -> gpui::Div {
        // Over glass the column leaves the backdrop showing, as the bars do.
        let column = at(rect).overflow_hidden();
        let column = if self.chrome.read(cx).glass { column } else { column.bg(rgb(ink.surface)) };
        if self.plugins.page_is_up() {
            column
        } else if let Some(drawn) = self.plugins.drawn.clone() {
            column.child(drawn)
        } else {
            column.child(self.plugins.panel.clone())
        }
    }

    /// The status plugin's popup at `rect`, dismissed by a press outside it
    /// and `anchor`: a menu the host draws, or a page under a grip.
    fn popup(
        &self,
        anchor: Rect,
        rect: Rect,
        ink: Ink,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let dismiss = cx.listener(move |this: &mut Self, event: &MouseDownEvent, _, cx| {
            if !anchor.contains(f32::from(event.position.x), f32::from(event.position.y)) {
                this.dismiss_plugin_popup(cx);
            }
        });
        // A list the host draws is a menu, as the host picker is.
        if let Some(menu) = self.plugins.popup_menu() {
            let fill = self.chrome.read(cx).popover_fill();
            return cordis_ui_gpui::menu::menu_at(rect, ink, fill)
                .id("status-plugin-popup")
                .child(menu)
                .on_mouse_down_out(dismiss)
                .into_any_element();
        }
        // A page sits under a band that holds the grip.
        at(rect)
            .id("status-plugin-popup")
            .occlude()
            .bg(rgb(ink.surface))
            .border_1()
            .border_color(rgb(ink.separator).opacity(ink.separator_alpha))
            .rounded(px(6.0))
            .child(popup_grip(rect, ink, cx))
            .on_mouse_down_out(dismiss)
            .into_any_element()
    }
    /// The selected tab's terminals, each filling its share of the terminal rect.
    fn arrange(&self, hole: Option<Rect>) -> (Vec<Placed>, Vec<Divider>) {
        // Nothing of another host's: a host with no terminal shows an empty canvas.
        let page = self.shown().and_then(|id| self.workspaces.containing(id));
        let (Some(hole), Some(page)) = (hole, page) else { return (Vec::new(), Vec::new()) };
        let arranged = page.visible().layout(hole);
        let split = arranged.panes.len() > 1;
        let placed = arranged
            .panes
            .into_iter()
            .map(|(pane, rect)| {
                if !split {
                    return Placed { pane, rule: None, terminal: rect };
                }
                let band = Chrome::RULE.min(rect.height);
                Placed {
                    pane,
                    rule: Some(Rect { height: band, ..rect }),
                    terminal: Rect { y: rect.y + band, height: rect.height - band, ..rect },
                }
            })
            .collect();
        (placed, arranged.dividers)
    }

    /// The root's fill, and the terminal rect's under a starting surface,
    /// from the terminal on screen. Over glass the root is that palette's
    /// background at the window's opacity and the rect stays clear.
    fn fills(&self, ink: Ink) -> (Rgba, Option<Rgba>) {
        let shown = self.shown().filter(|id| self.terminals.live(*id).is_some());
        match shown.map(|_| self.backdrop()) {
            Some((color, opacity)) if opacity < 1.0 => (rgb(color).opacity(opacity), None),
            Some((color, _)) => (rgb(ink.surface), Some(rgb(color))),
            None => (rgb(ink.surface), Some(rgb(ink.surface))),
        }
    }

    /// The half of a terminal a chip carried over it would take. Drawn
    /// here, in the surface's hole: the chrome's paint is under the surface.
    /// Only another terminal on the dragged chip's host splits.
    fn split_preview(&self, placed: &[Placed], cx: &gpui::App) -> Option<Rect> {
        let carried = self.chrome.read(cx).chip_on_canvas(cx)?;
        let dragged = *self.strip().get(carried.index)?;
        let (target, whole) = placed
            .iter()
            .map(|placed| (placed.pane, placed.whole()))
            .find(|(_, rect)| rect.contains(carried.x, carried.y))?;
        if target == dragged || self.terminals.host(target) != self.terminals.host(dragged) {
            return None;
        }
        let side = drop_side(carried.x - whole.x, carried.y - whole.y, whole.width, whole.height)?;
        Some(half(whole, side))
    }

    /// A terminal's share of the rect: its view, which takes the pointer,
    /// the wheel and files from this machine. A row dragged out of a plugin
    /// types its paths. A terminal still connecting has no view yet; a
    /// press on its share selects it.
    fn pane_area(&self, placed: &Placed, cx: &mut Context<Self>) -> gpui::Div {
        let pane = placed.pane;
        let area = at(placed.terminal)
            .can_drop(|dragged, _, _| dragged.is::<DraggedPaths>())
            .on_drop(cx.listener(move |this, dragged: &DraggedPaths, window, cx| {
                this.paste_paths(pane, &dragged.0);
                this.select(pane, cx);
                window.focus(&this.focus, cx);
            }));
        if let Some(view) = self.terminals.live(pane).map(|target| target.view.clone()) {
            return area.child(view);
        }
        BUTTONS.into_iter().fold(area.cursor(CursorStyle::IBeam), |area, button| {
            area.on_mouse_down(
                button,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| this.select(pane, cx)),
            )
        })
    }

    fn divider(&self, divider: &Divider, ink: Ink, cx: &mut Context<Self>) -> gpui::Div {
        let line = at(divider.line).bg(rgb(ink.separator).opacity(ink.separator_alpha));
        let path = divider.path.clone();
        let cursor =
            if divider.horizontal { CursorStyle::ResizeColumn } else { CursorStyle::ResizeRow };
        let handle = at(divider.handle).cursor(cursor).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                if let Some(page) = this.workspaces.current().map(|page| page.id) {
                    this.drag = Some(Drag { page, path: path.clone() });
                }
                cx.stop_propagation();
            }),
        );
        div().child(line).child(handle)
    }

    /// What the surfaces leave a hole for: whatever is drawn over the
    /// terminal rect, else a pane's own state over it. A link under it is
    /// not hovered either. A session that went away shows its last screen
    /// faded.
    fn cover_terminals(&self, cover: Option<Rect>, placed: &[Placed], cx: &mut Context<Self>) {
        for (id, pane) in self.terminals.lives() {
            let terminal = placed.iter().find(|placed| placed.pane == id).map(|p| p.terminal);
            let own =
                terminal.zip(self.pane_state(id)).map(|(rect, state)| state_frame(state, rect));
            let covered = match terminal {
                Some(rect) => cover.filter(|cover| cover.intersects(rect)).or(own),
                None => cover,
            };
            let dimmed = matches!(self.terminals.stage(id), Some(Stage::Down(_) | Stage::Ended));
            pane.view.update(cx, |view, _| {
                view.set_covered(covered.map(bounds));
                view.set_dimmed(dimmed);
            });
        }
    }

    /// What a pane shows over itself, as the session view did: a spinner
    /// while it connects or asks. Keep a finished terminal available for copying.
    fn pane_state(&self, id: PaneId) -> Option<PaneState> {
        match self.terminals.stage(id)? {
            Stage::Connecting | Stage::Asking => Some(PaneState::Busy),
            Stage::Ended if self.terminals.live(id).is_none() => Some(PaneState::Ended),
            Stage::Connected | Stage::Down(_) | Stage::Ended => None,
        }
    }

    fn pane_state_over(
        &self,
        placed: &Placed,
        ink: Ink,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let state = self.pane_state(placed.pane)?;
        let symbols = self.chrome.read(cx).symbols.clone();
        Some(cordis_ui_gpui::pane_state(
            state,
            placed.terminal,
            self.backdrop().0,
            ink,
            symbols.as_deref(),
        ))
    }

    /// ⌘ held or let go, for every terminal: one hovered in a split that
    /// does not have the keyboard shows its link's hand as well.
    fn pass_modifiers(
        &self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (_, pane) in self.terminals.lives() {
            pane.view.update(cx, |view, cx| view.modifiers_changed(event.modifiers, window, cx));
        }
    }

    /// A divider let go: the split's fractions are kept.
    fn end_divider_drag(&mut self) {
        if self.drag.take().is_some() {
            self.persist_history();
        }
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            return;
        }
        let chrome = self.chrome.read(cx);
        let hole = layout(&chrome.workspace, &chrome.tabs).region(Kind::Terminal);
        let (_, dividers) = self.arrange(hole);
        let Some(divider) = dividers.iter().find(|divider| divider.path == drag.path) else {
            return;
        };
        let fraction =
            divider.fraction_at(f32::from(event.position.x), f32::from(event.position.y));
        self.resize_split(fraction, cx);
    }
}

impl Placed {
    /// The terminal's whole share, its selection band included: what a drop lands on.
    fn whole(&self) -> Rect {
        match self.rule {
            Some(rule) => Rect { y: rule.y, height: rule.height + self.terminal.height, ..rule },
            None => self.terminal,
        }
    }
}

/// The half of `rect` on `side` (`TabDrag.mark`).
fn half(rect: Rect, side: Direction) -> Rect {
    let (width, height) = (rect.width / 2.0, rect.height / 2.0);
    match side {
        Direction::Left => Rect { width, ..rect },
        Direction::Right => Rect { x: rect.x + width, width, ..rect },
        Direction::Up => Rect { height, ..rect },
        Direction::Down => Rect { y: rect.y + height, height, ..rect },
    }
}

/// The grip a page popup is resized by.
fn popup_grip(rect: Rect, ink: Ink, cx: &mut Context<Desktop>) -> impl IntoElement {
    div()
        .absolute()
        .right(px(2.0))
        .top_0()
        .w(px(22.0))
        .h(px(16.0))
        .id("resize-status-plugin")
        .aria_label("Resize plugin panel")
        .cursor(CursorStyle::ResizeUpRightDownLeft)
        .text_size(px(11.0))
        .text_color(rgb(ink.subtle).opacity(ink.subtle_alpha))
        .flex()
        .items_center()
        .justify_center()
        .child("↗")
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                this.begin_plugin_popup_resize(event, rect, cx);
                cx.stop_propagation();
            }),
        )
}

/// The page inside a popup at `rect`, under the band that holds its grip.
#[cfg(target_os = "macos")]
fn page_in(rect: Rect) -> Rect {
    Rect {
        x: rect.x + 1.0,
        y: rect.y + 16.0,
        width: (rect.width - 2.0).max(0.0),
        height: (rect.height - 17.0).max(0.0),
    }
}

/// The palette at `rect`, over a layer that closes it when pressed.
fn palette_over(
    view: gpui::Entity<crate::palette::Palette>,
    rect: Rect,
    cx: &mut Context<Desktop>,
) -> gpui::Div {
    div()
        .absolute()
        .size_full()
        .child(
            div()
                .id("dismiss-workspace-search")
                .absolute()
                .size_full()
                .occlude()
                .on_click(cx.listener(|this, _, window, cx| this.close_palette(window, cx))),
        )
        .child(at(rect).child(view))
}

fn bounds(rect: Rect) -> Bounds<Pixels> {
    Bounds::new(point(px(rect.x), px(rect.y)), size(px(rect.width), px(rect.height)))
}

fn at(rect: Rect) -> gpui::Div {
    div().absolute().left(px(rect.x)).top(px(rect.y)).w(px(rect.width)).h(px(rect.height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_carried_chip_previews_the_half_it_would_take() {
        let rect = Rect { x: 10.0, y: 20.0, width: 400.0, height: 300.0 };
        let at = |x, y| Rect { x, y, ..rect };
        assert_eq!(half(rect, Direction::Left), Rect { width: 200.0, ..at(10.0, 20.0) });
        assert_eq!(half(rect, Direction::Right), Rect { width: 200.0, ..at(210.0, 20.0) });
        assert_eq!(half(rect, Direction::Up), Rect { height: 150.0, ..at(10.0, 20.0) });
        assert_eq!(half(rect, Direction::Down), Rect { height: 150.0, ..at(10.0, 170.0) });
    }

    #[test]
    fn a_split_terminal_is_dropped_on_with_its_band() {
        let terminal = Rect { x: 0.0, y: 22.0, width: 100.0, height: 78.0 };
        let rule = Some(Rect { x: 0.0, y: 20.0, width: 100.0, height: 2.0 });
        let placed = Placed { pane: PaneId(1), rule, terminal };
        assert_eq!(placed.whole(), Rect { x: 0.0, y: 20.0, width: 100.0, height: 80.0 });
        assert_eq!(Placed { rule: None, ..placed }.whole(), terminal);
    }
}
