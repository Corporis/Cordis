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
#[cfg(windows)]
use cordis_view::SurfaceOverlay;
use gpui::{
    Bounds, Context, CursorStyle, IntoElement, KeyDownEvent, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Render, Rgba, Window, div, point,
    prelude::*, px, rgb, size,
};

use crate::hosting::Stage;
#[cfg(windows)]
use crate::plugin_host::PopupGrip;
use crate::workspace::{Desktop, Drag};

/// The buttons a terminal not yet showing hears, as AppKit's three mouse handlers do.
const BUTTONS: [MouseButton; 3] = [MouseButton::Left, MouseButton::Right, MouseButton::Middle];

/// The half a carried chip would take, in the accent (`TabDrag.mark`).
const SPLIT_PREVIEW_OPACITY: f32 = 0.35;
const PAGE_POPUP_RADIUS: f32 = 6.0;
pub(crate) const PAGE_POPUP_HEADER: f32 = if cfg!(windows) { 24.0 } else { 16.0 };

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
        let _doing = cordis_desktop_core::stall::doing("draw");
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
        #[cfg(any(target_os = "macos", target_os = "ios", windows))]
        let popup = frame.region(Kind::Status).and_then(|status| self.plugin_popup(status, width));
        #[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
        let popup: Option<(Rect, Rect)> = None;
        let preview = self.split_preview(&placed, cx);
        let chrome = self.chrome.read(cx);
        let picker = chrome
            .host_open
            .then(|| cordis_ui_gpui::host_picker_frame(height, &chrome.hosts))
            .flatten();
        // In a window of its own the picker is over the terminals, and
        // covers none of them; drawn in the chrome, it is under them.
        let (picker_apart, picker) =
            if chrome.picker_window { (picker, None) } else { (None, picker) };
        // A dialog covers its card, not the window: the terminals around
        // it stay drawn. Until the card is laid out it covers nothing.
        let prompted = window.has_active_prompt();
        // A phone's dialog is UIKit's, above the whole scene.
        #[cfg(any(windows, target_os = "macos"))]
        let modal = prompted.then(|| crate::dialog::card(window, cx)).flatten().map(rect_of);
        #[cfg(not(any(windows, target_os = "macos")))]
        let modal: Option<Rect> = None;
        #[cfg(not(windows))]
        let covers = [
            modal,
            palette.as_ref().map(|(_, rect)| *rect),
            popup.map(|(_, rect)| rect),
            picker,
            cordis_ui_gpui::notes_frame(width, &chrome.notes),
            chrome.phone_menu_frame(),
            preview,
        ];
        #[cfg(windows)]
        let popover = crate::theme::current(cx).chrome.radius.popover;
        #[cfg(windows)]
        let rounded = |rect, radius| SurfaceOverlay { bounds: bounds(rect), radius: px(radius) };
        #[cfg(windows)]
        let palette_overlay = palette.as_ref().map(|(_, rect)| rounded(*rect, Chrome::SPACE_GROUP));
        #[cfg(windows)]
        let chrome_overlays: Vec<_> = picker
            .into_iter()
            .chain(cordis_ui_gpui::note_card_frames(width, height, &chrome.notes))
            .map(|rect| rounded(rect, popover))
            .collect();
        #[cfg(windows)]
        let covers: Vec<_> = {
            [
                modal.map(|rect| SurfaceOverlay::from(bounds(rect))),
                palette_overlay,
                popup.map(|(_, rect)| {
                    let radius = if self.plugins.popup_menu().is_some() {
                        popover
                    } else {
                        PAGE_POPUP_RADIUS
                    };
                    rounded(rect, radius)
                }),
                preview.map(|rect| SurfaceOverlay::from(bounds(rect))),
            ]
            .into_iter()
            .flatten()
            .chain(chrome_overlays.iter().copied())
            .collect()
        };
        self.cover_terminals(&covers, &placed, cx);
        #[cfg(any(target_os = "macos", windows))]
        self.place_picker(picker_apart, window, cx);
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = picker_apart;
        if !prompted {
            self.follow_focus(window, cx);
        }
        let ink = self.ink(cx);
        let plugin_rect = frame.region(Kind::Plugin).map(shifted);
        #[cfg(windows)]
        let page_overlays = {
            let mut overlays = chrome_overlays;
            if popup.is_some() {
                overlays.clear();
            }
            overlays.extend(palette_overlay);
            overlays.extend(modal.map(|rect| SurfaceOverlay::from(bounds(rect))));
            overlays
        };
        // The page, when the open plugin names one, is a child of the window
        // over this rect. The column under it stays empty.
        #[cfg(any(target_os = "macos", target_os = "ios", windows))]
        self.place_plugin_page(
            popup
                .map(|(_, rect)| page_in(rect))
                .or(plugin_rect)
                .filter(|page| !prompted || modal.is_some_and(|card| !card.intersects(*page))),
            #[cfg(target_os = "macos")]
            palette.is_some(),
            #[cfg(windows)]
            palette.is_none(),
            window,
            #[cfg(windows)]
            &page_overlays,
            #[cfg(windows)]
            crate::platform::PageLook::new(
                ink,
                crate::theme::current(cx).dark,
                crate::theme::current(cx).glass.is_some(),
            ),
        );
        let inspector = plugin_rect.map(|rect| self.inspector(rect, cx));
        let areas: Vec<gpui::Div> =
            placed.iter().map(|placed| self.pane_area(placed, cx)).collect();
        let terminal_backdrop = self.backdrop(cx);
        let states: Vec<gpui::AnyElement> = placed
            .iter()
            .filter_map(|placed| self.pane_state_over(placed, terminal_backdrop, ink, cx))
            .collect();
        let lines: Vec<gpui::Div> =
            dividers.iter().map(|divider| self.divider(divider, ink, cx)).collect();
        let popup = popup.map(|(anchor, rect)| {
            self.popup(anchor, rect, self.chrome.read(cx).chrome_ink(cx), cx)
        });
        let palette = palette.map(|(view, rect)| palette_over(view, rect, cx));
        let (backdrop, under_grid) = self.fills(ink, terminal_backdrop);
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
            #[cfg(windows)]
            {
                view.workspace.fullscreen = window.is_fullscreen();
            }
        });
        (width, height)
    }

    /// The window's root: the backdrop, the keyboard ahead of the terminal
    /// in front, and a divider or a popup's grip being dragged. Every key
    /// and press is followed by a frame (`expect_frame`).
    fn root(&self, backdrop: Rgba, cx: &mut Context<Self>) -> gpui::Div {
        let root = div()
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
                #[cfg(not(windows))]
                if this.resize_plugin_popup(event.position, false, cx) {
                    return;
                }
                this.drag_to(event, cx);
            }))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, window, cx| {
                this.pass_modifiers(event, window, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _event: &MouseUpEvent, _, _cx| {
                    #[cfg(not(windows))]
                    if this.resize_plugin_popup(_event.position, true, _cx) {
                        return;
                    }
                    this.end_divider_drag();
                }),
            );
        #[cfg(windows)]
        let root = {
            let desktop = cx.entity().downgrade();
            root.child(
                gpui::canvas(
                    |_, _, _| (),
                    move |_, (), window, cx| {
                        let _ = desktop.update(cx, |this, cx| {
                            // GPUI places the tooltip after root layout and before painting.
                            let radius = crate::theme::current(cx).chrome.radius.popover;
                            let tooltip = this
                                .tooltip_bounds
                                .take()
                                .map(|bounds| SurfaceOverlay { bounds, radius: px(radius) });
                            for (_, pane) in this.terminals.lives() {
                                pane.view.update(cx, |view, _| view.set_tooltip_overlay(tooltip));
                            }
                            this.set_plugin_tooltip(tooltip, window);
                        });
                    },
                )
                .absolute()
                .size(px(0.0)),
            )
        };
        root
    }

    #[cfg(windows)]
    pub(crate) fn report_tooltip(window: &Window, bounds: Bounds<Pixels>, cx: &mut gpui::App) {
        if let Some(desktop) = window.root::<Self>().flatten() {
            desktop.update(cx, |desktop, _| desktop.tooltip_bounds = Some(bounds));
        }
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
    fn inspector(&self, rect: Rect, cx: &gpui::App) -> gpui::Div {
        let chrome = self.chrome.read(cx);
        let column = at(rect).overflow_hidden();
        #[cfg(windows)]
        let column = column.bg(chrome.bar_fill(cx));
        #[cfg(not(windows))]
        let column = if chrome.glass(cx) { column } else { column.bg(rgb(chrome.ink(cx).surface)) };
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
            let fill = self.chrome.read(cx).popover_fill(cx);
            return cordis_ui_gpui::menu::menu_at(rect, ink, fill)
                .id("status-plugin-popup")
                .child(menu)
                .on_mouse_down_out(dismiss)
                .into_any_element();
        }
        // A page sits under a band that holds the grip.
        #[cfg(windows)]
        let grip_on_left =
            PopupGrip::at(anchor, self.chrome.read(cx).workspace.width) == PopupGrip::Left;
        #[cfg(not(windows))]
        let grip_on_left = false;
        // The transparent WebView shares the tint of the workspace's other popovers.
        #[cfg(windows)]
        let fill = self.chrome.read(cx).popover_fill(cx);
        #[cfg(not(windows))]
        let fill = rgb(ink.surface);
        let panel = at(rect)
            .id("status-plugin-popup")
            .occlude()
            .bg(fill)
            .border_1()
            .border_color(rgb(ink.separator).opacity(ink.separator_alpha))
            .rounded(px(PAGE_POPUP_RADIUS))
            .child(popup_grip(rect, grip_on_left, ink, cx))
            .on_mouse_down_out(dismiss);
        #[cfg(windows)]
        let panel = panel.child(
            cordis_ui_gpui::menu::menu_action(
                "dismiss-status-plugin",
                "dismiss-status-plugin",
                "Close plugin panel",
                div()
                    .text_size(px(Chrome::POPUP_CLOSE_GLYPH))
                    .text_color(rgb(ink.text).opacity(ink.text_alpha))
                    .child("×")
                    .into_any_element(),
                true,
                ink,
                cx.listener(|this, _, window, cx| {
                    this.dismiss_plugin_popup_and_focus(window, cx);
                }),
            )
            .absolute()
            .top_0()
            .h(px(PAGE_POPUP_HEADER))
            .when(grip_on_left, |close| close.right(px(Chrome::SPACE_TIGHT)))
            .when(!grip_on_left, |close| close.left(px(Chrome::SPACE_TIGHT))),
        );
        panel.into_any_element()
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
    /// background at the window's opacity and the rect stays clear — before
    /// any terminal is live too: launching, connecting and a host that did
    /// not answer keep the window's material, not a look of their own.
    fn fills(&self, ink: Ink, backdrop: (u32, f32)) -> (Rgba, Option<Rgba>) {
        let shown = self.shown().is_some_and(|id| self.terminals.live(id).is_some());
        window_fills(ink.surface, backdrop, shown)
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
        #[cfg(windows)]
        let line_rect = divider.line;
        #[cfg(windows)]
        let horizontal = divider.horizontal;
        let handle = at(divider.handle).cursor(cursor).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _event: &MouseDownEvent, _, cx| {
                if let Some(page) = this.workspaces.current().map(|page| page.id) {
                    this.drag = Some(Drag {
                        page,
                        path: path.clone(),
                        #[cfg(windows)]
                        grip: if horizontal {
                            f32::from(_event.position.x) - line_rect.x
                        } else {
                            f32::from(_event.position.y) - line_rect.y
                        },
                        #[cfg(windows)]
                        moved: false,
                    });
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
    fn cover_terminals(
        &self,
        #[cfg(windows)] covers: &[SurfaceOverlay],
        #[cfg(not(windows))] covers: &[Option<Rect>],
        placed: &[Placed],
        cx: &mut Context<Self>,
    ) {
        for (id, pane) in self.terminals.lives() {
            let terminal = placed.iter().find(|placed| placed.pane == id).map(|p| p.terminal);
            let own =
                terminal.zip(self.pane_state(id)).map(|(rect, state)| state_frame(state, rect));
            let stage = self.terminals.stage(id);
            let dimmed = matches!(stage, Some(Stage::Down(_) | Stage::Ended))
                || (cfg!(windows) && matches!(stage, Some(Stage::Connecting | Stage::Asking)));
            pane.view.update(cx, |view, _| {
                #[cfg(windows)]
                {
                    let terminal = terminal.map(bounds);
                    let visible = covers.iter().copied().filter(|cover| {
                        terminal.is_none_or(|terminal| cover.bounds.intersects(&terminal))
                    });
                    view.set_surface_overlays(
                        visible.chain(own.map(|rect| SurfaceOverlay::from(bounds(rect)))),
                    );
                }
                #[cfg(not(windows))]
                {
                    let on_terminal =
                        |cover: &Rect| terminal.is_none_or(|rect| cover.intersects(rect));
                    // Every cover on the terminal, not only the first
                    // listed: a dialog over a note leaves both open.
                    let over = covers.iter().flatten().copied().filter(on_terminal);
                    view.set_overlays(over.chain(own).map(bounds));
                }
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
        backdrop: (u32, f32),
        ink: Ink,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let state = self.pane_state(placed.pane)?;
        let symbols = self.chrome.read(cx).symbols.clone();
        Some(cordis_ui_gpui::pane_state_with_fill(
            state,
            placed.terminal,
            pane_state_fill(state, backdrop),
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
        let Some(_drag) = self.drag.take() else { return };
        #[cfg(windows)]
        if !_drag.moved {
            return;
        }
        self.persist_history();
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        let changed_tab =
            cfg!(windows) && self.workspaces.current().is_none_or(|page| page.id != drag.page);
        if event.pressed_button != Some(MouseButton::Left) || changed_tab {
            #[cfg(windows)]
            self.end_divider_drag();
            #[cfg(not(windows))]
            {
                self.drag = None;
            }
            return;
        }
        let chrome = self.chrome.read(cx);
        let hole = layout(&chrome.workspace, &chrome.tabs).region(Kind::Terminal);
        let (_, dividers) = self.arrange(hole);
        let Some(divider) = dividers.iter().find(|divider| divider.path == drag.path) else {
            return;
        };
        let x = f32::from(event.position.x);
        let y = f32::from(event.position.y);
        #[cfg(windows)]
        let Some(fraction) = moved_split_fraction(divider, x, y, drag.grip) else { return };
        #[cfg(not(windows))]
        let fraction = divider.fraction_at(x, y);
        self.resize_split(fraction, cx);
    }
}

#[cfg(windows)]
fn moved_split_fraction(divider: &Divider, x: f32, y: f32, grip: f32) -> Option<f32> {
    let (x, y, extent) = if divider.horizontal {
        (x - grip, y, divider.span.width)
    } else {
        (x, y - grip, divider.span.height)
    };
    let before = divider.fraction_at(divider.line.x, divider.line.y);
    let after = divider.fraction_at(x, y);
    ((after - before).abs() * (extent - Chrome::HAIRLINE) >= 0.5).then_some(after)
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

/// The root's fill and the terminal rect's ([`Desktop::fills`]): `shown`, a
/// live terminal is on screen.
fn window_fills(surface: u32, (color, opacity): (u32, f32), shown: bool) -> (Rgba, Option<Rgba>) {
    if opacity < 1.0 {
        (rgb(color).opacity(opacity), None)
    } else if shown {
        (rgb(surface), Some(rgb(color)))
    } else {
        (rgb(surface), Some(rgb(surface)))
    }
}

fn pane_state_fill(state: PaneState, (color, opacity): (u32, f32)) -> Rgba {
    // The canvas already tints the whole window. The hole left by an ended
    // terminal shows that same tint across the split.
    let use_window_fill = state == PaneState::Ended && opacity < 1.0;
    rgb(color).opacity(if use_window_fill { 0.0 } else { 1.0 })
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
fn popup_grip(rect: Rect, left: bool, ink: Ink, cx: &mut Context<Desktop>) -> impl IntoElement {
    let grip = div()
        .absolute()
        .when(left, |grip| grip.left(px(Chrome::SPACE_TIGHT)))
        .when(!left, |grip| grip.right(px(Chrome::SPACE_TIGHT)))
        .top_0()
        .w(px(Chrome::POPUP_GRIP))
        .h(px(PAGE_POPUP_HEADER))
        .id("resize-status-plugin")
        .aria_label("Resize plugin panel")
        .cursor(if left {
            CursorStyle::ResizeUpLeftDownRight
        } else {
            CursorStyle::ResizeUpRightDownLeft
        })
        .text_size(px(Chrome::POPUP_GRIP_GLYPH))
        .text_color(rgb(ink.subtle).opacity(ink.subtle_alpha))
        .flex()
        .items_center()
        .justify_center()
        .child(if left { "↖" } else { "↗" })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                this.begin_plugin_popup_resize(event, rect, cx);
                cx.stop_propagation();
            }),
        );
    #[cfg(windows)]
    let grip = grip.child(popup_resize_events(cx));
    grip
}

/// A grabbed grip keeps receiving movement and release through other hitboxes.
#[cfg(windows)]
fn popup_resize_events(cx: &Context<Desktop>) -> impl IntoElement + use<> {
    use gpui::DispatchPhase;

    let desktop = cx.entity().downgrade();
    gpui::canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            let moved = desktop.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let handled = moved.update(cx, |this, cx| {
                    if event.pressed_button != Some(MouseButton::Left) {
                        this.cancel_plugin_popup_resize(cx);
                        return false;
                    }
                    this.resize_plugin_popup(event.position, false, cx)
                });
                if handled.unwrap_or(false) {
                    cx.stop_propagation();
                }
            });
            let released = desktop.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    let handled = released
                        .update(cx, |this, cx| this.resize_plugin_popup(event.position, true, cx));
                    if handled.unwrap_or(false) {
                        cx.stop_propagation();
                    }
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The page inside a popup at `rect`, under the band that holds its grip.
#[cfg(any(target_os = "macos", target_os = "ios", windows))]
fn page_in(rect: Rect) -> Rect {
    Rect {
        x: rect.x + 1.0,
        y: rect.y + PAGE_POPUP_HEADER,
        width: (rect.width - 2.0).max(0.0),
        height: (rect.height - PAGE_POPUP_HEADER - 1.0).max(0.0),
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

#[cfg(any(windows, target_os = "macos"))]
fn rect_of(bounds: Bounds<Pixels>) -> Rect {
    Rect {
        x: bounds.origin.x.into(),
        y: bounds.origin.y.into(),
        width: bounds.size.width.into(),
        height: bounds.size.height.into(),
    }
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

    #[cfg(windows)]
    #[test]
    fn a_split_at_its_minimum_does_not_replace_the_saved_fraction() {
        use cordis_desktop_core::split::Split;

        let split = Split::Pane(PaneId(1))
            .splitting(PaneId(1), PaneId(2), Direction::Right)
            .with_fraction(&[], 0.65);
        let narrow = split.layout(Rect { x: 10.0, y: 30.0, width: 240.0, height: 300.0 });
        let line = &narrow.dividers[0];
        assert_eq!(moved_split_fraction(line, line.line.x + 80.0, 40.0, 2.0), None);

        let wide = split.layout(Rect { x: 10.0, y: 30.0, width: 500.0, height: 300.0 });
        let line = &wide.dividers[0];
        assert_eq!(moved_split_fraction(line, line.line.x + 2.0, 40.0, 2.0), None);
        let fraction = moved_split_fraction(line, line.line.x + 24.0, 40.0, 2.0).unwrap();
        assert!((fraction - (0.65 + 22.0 / 499.0)).abs() < 0.0001);
    }

    /// Frosted Glass is the window's from launch: no terminal yet, or one
    /// still connecting, shows the glass rather than an opaque surface.
    #[test]
    fn glass_is_the_windows_before_any_terminal_is_live() {
        let (surface, dark) = (0x1E1E1E, 0x202327);
        for shown in [false, true] {
            assert_eq!(window_fills(surface, (dark, 0.6), shown), (rgb(dark).opacity(0.6), None));
        }
        assert_eq!(window_fills(surface, (dark, 1.0), false), (rgb(surface), Some(rgb(surface))));
        assert_eq!(window_fills(surface, (dark, 1.0), true), (rgb(surface), Some(rgb(dark))));
    }

    #[test]
    fn an_ended_pane_keeps_the_windows_glass_while_the_spinner_keeps_its_tile() {
        let dark = 0x202327;
        assert_eq!(pane_state_fill(PaneState::Ended, (dark, 0.65)).a, 0.0);
        assert_eq!(pane_state_fill(PaneState::Ended, (dark, 1.0)), rgb(dark));
        assert_eq!(pane_state_fill(PaneState::Busy, (dark, 0.65)), rgb(dark));
    }

    #[cfg(all(windows, feature = "snapshot"))]
    #[gpui::test]
    fn windows_native_bounds_match_painted_edges_at_fractional_scales(
        cx: &mut gpui::TestAppContext,
    ) {
        const COLOR: u32 = 0x3278A0;
        struct Overlay(Bounds<Pixels>);

        impl Render for Overlay {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let area = self.0;
                gpui::canvas(
                    |_, _, _| (),
                    move |_, (), window, _| window.paint_quad(gpui::fill(area, rgb(COLOR))),
                )
                .size_full()
            }
        }

        let (view, cx) = cx.add_window_view(|_, _| Overlay(Bounds::default()));
        for (scale, x, y) in [
            (1.0, 10.5, 20.5),
            (1.25, 10.0, 18.0),
            (1.5, 11.0, 15.0),
            (1.75, -10.0, 18.0),
            (2.0, 10.25, 20.25),
        ] {
            let area = bounds(Rect { x, y, width: 100.0, height: 80.0 });
            cx.update(|window, cx| {
                window.set_scale_factor(scale);
                view.update(cx, |view, cx| {
                    view.0 = area;
                    cx.notify();
                });
            });
            cx.run_until_parked();
            cx.update(|window, _| {
                let native = cordis_view::snap_device_bounds(area, scale);
                let painted = window
                    .painted_quads()
                    .into_iter()
                    .find(|quad| quad.background.as_solid() == Some(rgb(COLOR).into()))
                    .expect("overlay was painted")
                    .bounds
                    .map(|scaled| gpui::DevicePixels(scaled.as_f32() as i32));
                assert_eq!(native, painted, "scale {scale}");
            });
        }
    }

    #[cfg(all(windows, feature = "snapshot"))]
    #[test]
    #[ignore = "requires the Windows desktop and GPUI compositor"]
    fn a_frosted_split_has_the_same_painted_backdrop_on_both_sides() {
        use gpui::{AppContext, WindowBackgroundAppearance, WindowBounds, WindowOptions};

        if !crate::tests::in_compositor_process() {
            return;
        }

        struct Split {
            opacity: f32,
        }

        impl Render for Split {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let backdrop = (0x202327, self.opacity);
                div().relative().size_full().bg(rgb(backdrop.0).opacity(backdrop.1)).child(
                    cordis_ui_gpui::pane_state_with_fill(
                        PaneState::Ended,
                        Rect { x: 0.0, y: 0.0, width: 200.0, height: 240.0 },
                        pane_state_fill(PaneState::Ended, backdrop),
                        Ink::for_dark(true),
                        None,
                    ),
                )
            }
        }

        gpui_platform::application().run(|cx| {
            let frame = Bounds::new(point(px(120.0), px(120.0)), size(px(400.0), px(240.0)));
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(frame)),
                        window_background: WindowBackgroundAppearance::Blurred,
                        focus: false,
                        ..Default::default()
                    },
                    |_, cx| cx.new(|_| Split { opacity: 0.65 }),
                )
                .unwrap();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                use WindowBackgroundAppearance::{Blurred, Opaque};
                for (background, opacity, expected_alpha) in
                    [(Blurred, 0.65, 120..200), (Opaque, 1.0, 255..256), (Blurred, 0.65, 120..200)]
                {
                    window
                        .update(cx, |view, window, cx| {
                            window.set_background_appearance(background);
                            view.opacity = opacity;
                            cx.notify();
                        })
                        .unwrap();
                    cx.update_window(window.into(), |_, window, cx| {
                        window.draw(cx).clear(cx);
                        let image = window.render_to_image().unwrap();
                        let pixel = |points: f32| (points * window.scale_factor()).round() as u32;
                        let ended = image.get_pixel(pixel(100.0), pixel(48.0));
                        let adjacent = image.get_pixel(pixel(300.0), pixel(48.0));
                        assert!(expected_alpha.contains(&u16::from(adjacent.0[3])), "{adjacent:?}");
                        assert_eq!(ended, adjacent);
                    })
                    .unwrap();
                }
                cx.update_window(window.into(), |_, window, cx| {
                    window.remove_window();
                    cx.quit();
                })
                .unwrap();
            })
            .detach();
        });
    }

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
