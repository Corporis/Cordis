//! What the workspace draws around the terminals: the dividers of a split
//! tab, and the clear hit areas that take the pointer for a terminal. The
//! cells are the terminals' own child surfaces. A split terminal has no row
//! of its own; the strip's chip is its name, and the selected one carries
//! the accent rule along its top edge (`SplitCanvas`).

use gpui::{
    ClipboardItem, Context, CursorStyle, ElementInputHandler, ExternalPaths, IntoElement,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MousePressureEvent, MouseUpEvent,
    PressureStage, Render, Rgba, ScrollDelta, ScrollEvent, Window, WindowAppearance, canvas, div,
    prelude::*, px, rgb,
};
use tether_desktop::split::{Direction, Divider, PaneId};
use tether_desktop::workspaces::drop_side;
use tether_ffi::{PointerButton, TerminalInput, TerminalLink};
use tether_plugin::draw::DraggedPaths;
use tether_plugin::{Wheel, WheelClaim};
use tether_ui::{Chrome, Ink, Kind, Rect, layout};

use crate::pane::Pane;
use crate::pointer::{Cursor, Press};
use crate::workspace::{Desktop, Drag};

/// The buttons a terminal hears, as AppKit's three mouse handlers do.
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
        let viewport = window.viewport_size();
        let (width, height) = (f32::from(viewport.width), f32::from(viewport.height));
        // A resize redraws the whole window, so the size needs no notify. Chips do: `sync`.
        let shape = self.chrome.update(cx, |view, _| {
            view.workspace.width = width;
            view.workspace.height = height;
            view.workspace.clone()
        });
        let frame = layout(&shape, &self.chrome.read(cx).tabs);
        let hole = frame.region(Kind::Terminal);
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
        let cover = palette
            .as_ref()
            .map(|(_, rect)| *rect)
            .or(popup.map(|(_, rect)| rect))
            .or_else(|| {
                let chrome = self.chrome.read(cx);
                chrome
                    .host_open
                    .then(|| tether_ui::host_picker_frame(height, &chrome.hosts))
                    .flatten()
                    .or_else(|| tether_ui::notes_frame(width, &chrome.notes))
            })
            .or(preview);
        self.place_surfaces(&placed, cover, window, cx);
        let ink = self.ink(cx);
        let plugin_rect = frame.region(Kind::Plugin);
        // The page, when the open plugin names one, is a child of the window
        // over this rect. The column under it stays empty.
        #[cfg(target_os = "macos")]
        self.place_plugin_page(
            popup
                .map(|(_, rect)| Rect {
                    x: rect.x + 1.0,
                    y: rect.y + 16.0,
                    width: (rect.width - 2.0).max(0.0),
                    height: (rect.height - 17.0).max(0.0),
                })
                .or(plugin_rect),
            palette.is_some(),
            window,
        );
        let show_page = self.plugins.page_is_up();
        // The inspector column: the plugin's own view when it painted one,
        // otherwise the panel the host draws.
        let inspector = plugin_rect.map(|rect| {
            // Over glass the column leaves the backdrop showing, as the bars do.
            let column = at(rect).overflow_hidden();
            let column =
                if self.chrome.read(cx).glass { column } else { column.bg(rgb(ink.surface)) };
            if show_page {
                column
            } else if let Some(drawn) = self.plugins.drawn.clone() {
                column.child(drawn)
            } else {
                column.child(self.plugins.panel.clone())
            }
        });
        let selected = self.workspaces.selected();
        let rules: Vec<gpui::Div> = placed
            .iter()
            .filter(|placed| Some(placed.pane) == selected)
            .filter_map(|placed| placed.rule)
            .map(|rect| at(rect).bg(rgb(ink.accent)))
            .collect();
        let areas: Vec<gpui::Div> =
            placed.iter().map(|placed| self.pane_area(placed, cx)).collect();
        let lines: Vec<gpui::Div> =
            dividers.iter().map(|divider| self.divider(divider, ink, cx)).collect();
        let targets: Vec<_> = placed.iter().map(|placed| (placed.pane, placed.terminal)).collect();
        let move_targets = targets.clone();
        let (backdrop, under_grid) = self.fills(ink);
        let root = div()
            .relative()
            .size_full()
            .bg(backdrop)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if !this.resize_plugin_popup(event.position, false, cx) {
                    this.drag_to(event, cx);
                }
                this.link_hover(
                    event.position,
                    &move_targets,
                    cover,
                    event.pressed_button.is_none() && event.modifiers.secondary(cx),
                    cx,
                );
            }))
            .on_modifiers_changed(cx.listener(
                move |this, event: &gpui::ModifiersChangedEvent, window, cx| {
                    this.link_hover(
                        window.mouse_position(),
                        &targets,
                        cover,
                        event.modifiers.secondary(cx),
                        cx,
                    );
                },
            ));
        // Ups are heard anywhere in the window: a drag that leaves its terminal still ends.
        BUTTONS
            .into_iter()
            .fold(root, |root, button| {
                root.on_mouse_up(
                    button,
                    cx.listener(move |this, event: &MouseUpEvent, _, cx| {
                        if button != MouseButton::Left
                            || !this.resize_plugin_popup(event.position, true, cx)
                        {
                            this.pointer_up(button, event, cx);
                        }
                    }),
                )
            })
            .children(hole.zip(under_grid).map(|(rect, fill)| at(rect).bg(fill)))
            .child(self.input_target(cx))
            .children(rules)
            .children(areas)
            .children(lines)
            .children(
                preview.map(|rect| at(rect).bg(rgb(ink.accent).opacity(SPLIT_PREVIEW_OPACITY))),
            )
            .children(inspector)
            .child(self.chrome.clone())
            .children(popup.map(|(anchor, rect)| {
                at(rect)
                    .id("status-plugin-popup")
                    .occlude()
                    .bg(rgb(ink.surface))
                    .border_1()
                    .border_color(rgb(ink.separator).opacity(ink.separator_alpha))
                    .rounded(px(6.0))
                    .child(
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
                            ),
                    )
                    .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        if !anchor
                            .contains(f32::from(event.position.x), f32::from(event.position.y))
                        {
                            this.dismiss_plugin_popup(cx);
                        }
                    }))
            }))
            .children(palette.map(|(view, rect)| {
                div()
                    .absolute()
                    .size_full()
                    .child(
                        div()
                            .id("dismiss-workspace-search")
                            .absolute()
                            .size_full()
                            .occlude()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_palette(window, cx)),
                            ),
                    )
                    .child(at(rect).child(view))
            }))
    }
}

impl Desktop {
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

    /// Lays each visible terminal's surface over its rect and hides the rest.
    /// Starts a surface the first time a terminal has a size.
    fn place_surfaces(
        &mut self,
        placed: &[Placed],
        cover: Option<Rect>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let scale = window.scale_factor();
        let visible = window.is_visible();
        let dark =
            matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
        for (id, pane) in &mut self.panes {
            pane.set_window_dark(dark);
            let Some(rect) = placed.iter().find(|p| p.pane == *id).map(|p| p.terminal) else {
                pane.hide();
                continue;
            };
            let surface = pane.place(rect, scale, visible);
            pane.reveal(cover);
            let Some(surface) = surface else { continue };
            let (width, height) = pane.pixels();
            let session = pane.session.clone();
            let id = *id;
            cx.spawn_in(window, async move |this, cx| {
                let started = surface.initialize(width, height).await;
                let _ = this.update(cx, |this, _| {
                    let Some(pane) = this
                        .panes
                        .get_mut(&id)
                        .filter(|pane| std::sync::Arc::ptr_eq(&session, &pane.session))
                    else {
                        surface.close();
                        return;
                    };
                    match started {
                        Ok(()) => {
                            pane.ready(surface);
                            pane.draw();
                        }
                        Err(error) => {
                            eprintln!("tether-desktop: surface: {error}");
                            surface.close();
                            pane.failed();
                        }
                    }
                });
            })
            .detach();
        }
    }

    /// The root's fill, and the terminal rect's under a starting surface,
    /// from the terminal on screen. Over glass the root is that palette's
    /// background at the window's opacity and the rect stays clear.
    fn fills(&self, ink: Ink) -> (Rgba, Option<Rgba>) {
        let shown = self.shown().and_then(|id| self.panes.get(&id));
        match shown.map(Pane::backdrop) {
            Some((color, opacity)) if opacity < 1.0 => (rgb(color).opacity(opacity), None),
            Some((color, _)) => (rgb(ink.surface), Some(rgb(color))),
            None => (rgb(ink.surface), Some(rgb(ink.surface))),
        }
    }

    /// What a terminal takes besides presses: a force click opens the link
    /// under it; a row dragged out of a plugin types its paths; files from
    /// this machine type theirs on a shell here, and elsewhere go to the
    /// tab's plugins (`TerminalDrop`).
    fn links_and_drops(&self, area: gpui::Div, pane: PaneId, cx: &mut Context<Self>) -> gpui::Div {
        let local =
            self.host_of.get(&pane).is_some_and(|host| host == tether_desktop::hosts::LOCAL_ID);
        area.on_mouse_pressure(cx.listener(move |this, event: &MousePressureEvent, _, cx| {
            let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
            let forced = event.stage == PressureStage::Force;
            let Some(link) =
                this.panes.get_mut(&pane).and_then(|target| target.force(forced, x, y))
            else {
                return;
            };
            this.open_link(pane, &link, cx);
        }))
        .can_drop(|dragged, _, _| dragged.is::<ExternalPaths>() || dragged.is::<DraggedPaths>())
        .on_drop(cx.listener(move |this, dragged: &DraggedPaths, window, cx| {
            this.paste_paths(pane, &dragged.0);
            this.select(pane, cx);
            window.focus(&this.focus, cx);
        }))
        .on_drop(cx.listener(move |this, dropped: &ExternalPaths, window, cx| {
            this.drop_files(pane, local, dropped);
            this.select(pane, cx);
            window.focus(&this.focus, cx);
        }))
    }

    /// Paths on the shell's machine, typed at its prompt as words, with no
    /// Return, behind any key still waiting for it.
    fn paste_paths(&self, pane: PaneId, paths: &[String]) {
        let text = tether_plugin::text::shell_words(paths);
        if text.is_empty() {
            return;
        }
        let Some(session) = self.panes.get(&pane).map(|target| target.session.clone()) else {
            return;
        };
        let waits = self.plugins.input_waits(pane);
        self.plugins.dispatch_key(pane, TerminalInput::Paste { text }, waits, move |input| {
            if let Err(error) = session.send(input) {
                eprintln!("tether-desktop: drop: {error}");
            }
        });
    }

    /// Files from this machine: a local shell types their paths; elsewhere a
    /// path here means nothing there, so the first plugin to take them decides.
    fn drop_files(&mut self, pane: PaneId, local: bool, dropped: &ExternalPaths) {
        if local {
            let paths: Vec<_> = dropped.paths().iter().map(|path| path.as_path()).collect();
            if let Some(target) = self.panes.get(&pane) {
                target.type_paths(&paths);
            }
            return;
        }
        let paths: Vec<String> =
            dropped.paths().iter().map(|path| path.display().to_string()).collect();
        self.plugins.offer_files(pane, &paths);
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
        if target == dragged || self.host_of.get(&target) != self.host_of.get(&dragged) {
            return None;
        }
        let side = drop_side(carried.x - whole.x, carried.y - whole.y, whole.width, whole.height)?;
        Some(half(whole, side))
    }

    /// A web page opens in the browser; a path, with the tab's plugins.
    fn open_link(&mut self, pane: PaneId, link: &TerminalLink, cx: &mut Context<Self>) {
        if let Some(address) = tether_desktop::links::web_address(link) {
            cx.open_url(address);
        } else if let Some(file) = self.file_link(pane, link) {
            self.open_printed_path(pane, file, None);
        }
    }

    /// A clear area over the grid. Pressing it selects the terminal; the
    /// wheel over it scrolls it.
    fn pane_area(&self, placed: &Placed, cx: &mut Context<Self>) -> gpui::Div {
        let pane = placed.pane;
        let area = BUTTONS.into_iter().fold(at(placed.terminal), |area, button| {
            area.on_mouse_down(
                button,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.pointer_down(pane, button, event, window, cx);
                }),
            )
        });
        let cursor = match self.panes.get(&pane).map(|target| target.cursor()) {
            Some(Cursor::Arrow) => CursorStyle::Arrow,
            Some(Cursor::Hand) => CursorStyle::PointingHand,
            _ => CursorStyle::IBeam,
        };
        self.links_and_drops(area, pane, cx)
            .cursor(cursor)
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, _| {
                // A program that wants every move hears it.
                if this.pointer_pane.is_none()
                    && event.pressed_button.is_none()
                    && let Some(target) = this.panes.get_mut(&pane)
                {
                    let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
                    target.moved(x, y, false, press(event.modifiers, 0));
                }
            }))
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                let shift = event.modifiers.shift;
                let rows = {
                    let Some(target) = this.panes.get(&pane) else { return };
                    // A trackpad's travel is points, divided by the row; a wheel's is rows.
                    match event.delta {
                        ScrollDelta::Pixels(delta) => match target.line_points() {
                            Some(line) => f32::from(delta.y) / line,
                            None => return,
                        },
                        ScrollDelta::Lines(delta) => delta.y,
                    }
                };
                let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
                let Some((lines, row, column)) = this.panes.get_mut(&pane).and_then(|target| {
                    let lines = target.take_lines(rows)?;
                    let (row, column) = target.cell_at(x, y);
                    Some((lines, row, column))
                }) else {
                    return;
                };
                // Shift is this terminal's history. Anything else is offered to a plugin.
                let claim = if shift {
                    WheelClaim::Pass
                } else {
                    this.plugins.claim_wheel(pane, Wheel { lines, column, row })
                };
                if let Some(target) = this.panes.get(&pane) {
                    match claim {
                        WheelClaim::Pass => target.apply_wheel(lines, row, column, shift),
                        WheelClaim::Taken => {}
                        WheelClaim::Report => target.report_wheel(lines, column, row),
                    }
                }
                cx.stop_propagation();
            }))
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

    /// Where the input method's text arrives: the whole window while it has
    /// the keyboard, as the terminal's capture view is on a Mac.
    fn input_target(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self.focus.clone();
        let entity = cx.entity();
        canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
            },
        )
        .absolute()
        .size_full()
    }

    /// Changes the link under the stationary pointer as well as during motion.
    fn link_hover(
        &mut self,
        point: gpui::Point<gpui::Pixels>,
        targets: &[(PaneId, Rect)],
        cover: Option<Rect>,
        active: bool,
        cx: &mut Context<Self>,
    ) {
        let (x, y) = (f32::from(point.x), f32::from(point.y));
        let pointed = if active
            && self.pointer_pane.is_none()
            && !cover.is_some_and(|rect| rect.contains(x, y))
        {
            targets.iter().find(|(_, rect)| rect.contains(x, y)).map(|(pane, _)| *pane)
        } else {
            None
        };
        for (&id, pane) in &mut self.panes {
            let active = Some(id) == pointed;
            if active || pane.hover_cell.is_some() {
                let cursor = pane.cursor();
                pane.hover(x, y, active);
                if pane.cursor() != cursor {
                    cx.notify();
                }
            }
        }
    }

    /// A press on a terminal selects it, and the terminal takes the press.
    fn pointer_down(
        &mut self,
        pane: PaneId,
        button: MouseButton,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(pane, cx);
        let Some(target) = self.panes.get_mut(&pane) else { return };
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        let modifiers = event.modifiers;
        if button == MouseButton::Left
            && modifiers.secondary(cx)
            && let Some(link) = target.link_at(x, y).filter(tether_desktop::links::can_open)
        {
            self.open_link(pane, &link, cx);
            return;
        }
        // A right click is the menu, unless a program has the mouse and Shift is up.
        let program = target.tracking() != tether_ffi::MouseTracking::Off && !modifiers.shift;
        if button == MouseButton::Right && !program {
            let link = target.link_at(x, y);
            self.open_terminal_menu(pane, link, window, cx);
            return;
        }
        target.press(pointer_button(button), x, y, press(modifiers, event.click_count));
        self.pointer_pane = Some(pane);
    }

    /// The press ends wherever the pointer is; a drag that selected copies.
    fn pointer_up(&mut self, button: MouseButton, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if button == MouseButton::Left && self.drag.take().is_some() {
            self.persist_history();
        }
        let Some(pane) = self.pointer_pane.take() else { return };
        let Some(target) = self.panes.get_mut(&pane) else { return };
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        let modifiers = press(event.modifiers, event.click_count);
        if let Some(text) = target.release(pointer_button(button), x, y, modifiers) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.drag.is_none() {
            if let Some(target) = self.pointer_pane.and_then(|pane| self.panes.get_mut(&pane)) {
                let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
                target.moved(x, y, event.pressed_button.is_some(), press(event.modifiers, 0));
            }
            return;
        }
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

fn pointer_button(button: MouseButton) -> PointerButton {
    match button {
        MouseButton::Right => PointerButton::Right,
        MouseButton::Middle => PointerButton::Middle,
        _ => PointerButton::Left,
    }
}

fn press(modifiers: Modifiers, clicks: usize) -> Press {
    Press { clicks, shift: modifiers.shift, alt: modifiers.alt, control: modifiers.control }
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
