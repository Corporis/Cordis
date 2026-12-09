//! `TerminalView`: one session, shown and driven inside a GPUI program.
//!
//! A host makes one with a [`ChildSurface`] for its window and puts the
//! entity anywhere in its element tree. The view places its surface at its
//! own laid-out bounds — and hides it in a frame it is not drawn in — fits
//! the grid, redraws when the session changes, and takes keys, the input
//! method, the pointer, the wheel and dropped files.
//!
//! It talks to its host through [`TerminalEvent`]s. Where the host has to
//! answer at once there is a hook, and only there:
//!
//! - [`TerminalView::route_input`]: typed input goes through the host, which
//!   may queue it, rather than straight to the session.
//! - [`TerminalView::claim_wheel`]: the host may take a wheel, or have it
//!   reported to the program, before the view scrolls its history.
//! - [`TerminalView::set_covered`]: what the host draws over the view. The
//!   native surface covers GPUI's drawing, so it leaves a hole there.
//! - [`TerminalView::set_link_tip`]: how the hint over a link looks.
//! - [`TerminalView::show_note`]: a word by the press, in the hint's card,
//!   on what became of a link the host was asked to open.
//!
//! A host's own key bindings win by GPUI's capture phase: an ancestor's
//! `capture_key_down` that stops propagation keeps the key from the shell.

mod drawing;
mod element;
mod find;
mod handles;
mod input;
pub use input::{composing_keyboard, prefers_native_text};
mod link_tip;
pub use link_tip::LINK_HINT;
mod pacing;
mod pointer;
mod quick_select;
mod wheel;
#[cfg(windows)]
mod windows_accessibility;
#[cfg(windows)]
mod windows_preedit;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use cordis_core::terminal::{Input, Key, Link, Modifiers, Notice, Progress};
use cordis_core::{Ending, ScreenFrame, TerminalSession};
use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, Context, CursorStyle, EventEmitter, ExternalPaths,
    FocusHandle, Focusable, Hitbox, IntoElement, MouseButton, Pixels, Render, Subscription, Task,
    Window, div, prelude::*,
};

use self::element::SurfaceSlot;
use self::pointer::{Cursor, Pointer};
use crate::model::grid::Grid;

/// How much of the page lies over a dimmed screen.
const VEIL: f32 = 0.4;
use crate::model::retry::Retry;
use crate::model::wheel::Carry;
use crate::platform::ChildSurface;
use crate::selection::{self, Selection};
use crate::{RenderSurface, TerminalStyle};

/// What a terminal view tells its host.
#[derive(Clone, Debug, PartialEq)]
pub enum TerminalEvent {
    /// The person pressed on the terminal. A host showing several selects it.
    Pressed,
    /// The session's screen changed and was drawn.
    Changed,
    /// The program set the window title.
    TitleChanged(String),
    /// The program rang the bell or asked for a notification. Told whether
    /// or not the view is on screen: a hidden one is the one a person is
    /// not watching.
    Notice(Notice),
    /// The work the program says it is doing changed; `None` once done.
    Progress(Option<Progress>),
    /// The modifiers held for the next key changed: armed, released, or
    /// spent on a key ([`TerminalView::latch`]).
    Latched(Modifiers),
    /// The session stopped; `None` when it gave no reason.
    Ended(Option<Ending>),
    /// A link ⌘-clicked (Ctrl-clicked off a Mac). Only one that names a web
    /// page or a path ([`crate::links::can_open`]).
    LinkActivated(Link),
    /// The terminal's menu was asked for, over this link if any.
    ContextMenu(Option<Link>),
    /// The program asked for this text on the clipboard (`OSC 52`). Only
    /// while the view is on screen; the engine refuses reads and oversized
    /// copies. Whether it lands is the host's choice.
    Clipboard(String),
    /// Files from this machine dropped on the terminal. What their paths
    /// mean depends on where the shell is, which the host knows.
    FilesDropped(Vec<PathBuf>),
    /// The surface would not start, and why. Said once; not tried again
    /// until the view's size changes.
    SurfaceFailed(String),
    /// Quick Select picked this text: the host puts it on the clipboard.
    Picked(String),
    /// A pinch asked for the text a step bigger (`1`) or smaller (`-1`).
    /// The size is the host's: every terminal it shows is drawn alike.
    Zoom(i8),
}

/// How far a pinch travels for one step of text size.
const PINCH_STEP: f32 = 0.12;

/// Whole lines of wheel travel over a cell, offered to the host first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wheel {
    /// Positive toward history.
    pub lines: i32,
    pub row: u16,
    pub column: u16,
}

/// What becomes of a wheel the host was offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelRoute {
    /// The view's own: the program's when it takes the mouse, else history.
    Pass,
    /// The host used it.
    Taken,
    /// Reported to the program as wheel presses, whatever its modes.
    Report,
}

/// Where a link's first row sits on the live screen, and its text there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkPlace {
    pub row: u16,
    pub column: u16,
    pub fragment: String,
    pub alternate_screen: bool,
}

type InputRouter = Box<dyn Fn(Input, &mut App)>;
type WheelClaim = Box<dyn FnMut(Wheel, &mut App) -> WheelRoute>;
type TipBuilder = Rc<dyn Fn(&str, &mut Window, &mut App) -> AnyElement>;

/// A host overlay in window points, with the corner radius used to paint it.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceOverlay {
    pub bounds: Bounds<Pixels>,
    pub radius: Pixels,
}

#[cfg(windows)]
impl From<Bounds<Pixels>> for SurfaceOverlay {
    fn from(bounds: Bounds<Pixels>) -> Self {
        Self { bounds, radius: gpui::px(0.0) }
    }
}

/// One terminal: its session, its surface, and the grid that fits it.
pub struct TerminalView {
    session: Arc<TerminalSession>,
    layer: Rc<ChildSurface>,
    focus: FocusHandle,
    style: TerminalStyle,
    surface: Option<Arc<RenderSurface>>,
    starting: bool,
    /// A surface that would not start, not tried again at the same size.
    retry: Retry,
    #[cfg(windows)]
    lost_surface: Option<cordis_render::RenderError>,
    /// The whole screen is to be drawn: the first time, after a change of
    /// size or style, and when the last frame did not reach the screen.
    full_redraw: bool,
    /// The compositor took no frame, and whether it is about to be asked again.
    skipped: bool,
    retrying: bool,
    remeasure: bool,
    grid: Grid,
    /// Where the view was last laid out, in window points.
    bounds: Bounds<Pixels>,
    hitbox: Option<Hitbox>,
    /// What the host draws over the view, in window points.
    #[cfg(not(windows))]
    covered: Vec<Bounds<Pixels>>,
    #[cfg(windows)]
    covered: Vec<SurfaceOverlay>,
    /// A window-level tooltip, drawn outside this view's layout.
    #[cfg(windows)]
    tooltip_overlay: Option<SurfaceOverlay>,
    /// Which placement of the view is the current one (`element::Mount`).
    mounts: Rc<Cell<u64>>,
    /// The screen last drawn: what a selection is read from.
    frame: Option<ScreenFrame>,
    title: String,
    /// The program's progress, as last told to the host.
    progress: Option<Progress>,
    #[cfg(windows)]
    accessible_name: Option<String>,
    #[cfg(windows)]
    accessibility_active: bool,
    /// The highlighted cells, if any, and the press or drag in progress.
    selection: Option<Selection>,
    pointer: Pointer,
    /// The screen is a session's that went away (`set_dimmed`).
    dimmed: bool,
    /// A search is running: its matches are marked as the screen is drawn.
    finding: bool,
    /// The pinch under way, not yet a whole step ([`PINCH_STEP`]).
    pinched: f32,
    /// Quick Select's labels, while they are up.
    picking: Option<quick_select::Picking>,
    /// A finger's drag: the wheel, or the program's mouse (`pointer::TouchPan`).
    touch_pan: pointer::TouchPan,
    /// The cell and the openable link under the pointer.
    hover_cell: Option<(u16, u16)>,
    hovered: Option<Link>,
    /// Whether ⌘, which opens a link, is held.
    follow: bool,
    carry: Carry,
    #[cfg(windows)]
    history_carry: Carry,
    /// What the input method is composing, drawn at the cursor and not sent.
    marked: String,
    #[cfg(windows)]
    marked_selection: std::ops::Range<usize>,
    #[cfg(windows)]
    painted_preedit: Option<windows_preedit::Painted>,
    /// A native key may wait for a second key before it commits a character.
    #[cfg(windows)]
    native_text_pending: bool,
    /// Modifiers held for the next key: a phone's key bar has no keys to hold.
    latch: Modifiers,
    /// The modifier keys down, as last heard: which went down or up next.
    held: Modifiers,
    /// Which Option keys are Meta, as the host said.
    option_as_meta: crate::keys::OptionAsMeta,
    tip: link_tip::LinkTip,
    router: Option<InputRouter>,
    wheel_claim: Option<WheelClaim>,
    tip_builder: Option<TipBuilder>,
    /// The window it was last laid out in, and that window's visibility.
    window: Option<AnyWindowHandle>,
    _visibility: Option<Subscription>,
    _wake: Task<()>,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl TerminalView {
    /// A view of `session` drawn into `surface`, which must have been made
    /// for the window the view is shown in. The view tells the far side
    /// `style`'s colours.
    pub fn new(
        session: Arc<TerminalSession>,
        surface: ChildSurface,
        style: TerminalStyle,
        cx: &mut Context<Self>,
    ) -> Self {
        let wake = Self::watch(session.clone(), cx);
        session.set_palette(Some(style.colors));
        let view = Self {
            session,
            layer: Rc::new(surface),
            focus: cx.focus_handle(),
            style,
            surface: None,
            starting: false,
            retry: Retry::default(),
            #[cfg(windows)]
            lost_surface: None,
            full_redraw: true,
            skipped: false,
            retrying: false,
            remeasure: false,
            grid: Grid::default(),
            bounds: Bounds::default(),
            hitbox: None,
            covered: Vec::new(),
            #[cfg(windows)]
            tooltip_overlay: None,
            mounts: Rc::default(),
            frame: None,
            title: String::new(),
            progress: None,
            #[cfg(windows)]
            accessible_name: None,
            #[cfg(windows)]
            accessibility_active: false,
            selection: None,
            pointer: Pointer::default(),
            dimmed: false,
            finding: false,
            pinched: 0.0,
            picking: None,
            touch_pan: pointer::TouchPan::default(),
            hover_cell: None,
            hovered: None,
            follow: false,
            carry: Carry::default(),
            #[cfg(windows)]
            history_carry: Carry::default(),
            marked: String::new(),
            #[cfg(windows)]
            marked_selection: 0..0,
            #[cfg(windows)]
            painted_preedit: None,
            #[cfg(windows)]
            native_text_pending: false,
            latch: Modifiers::NONE,
            held: Modifiers::NONE,
            option_as_meta: Default::default(),
            tip: Default::default(),
            router: None,
            wheel_claim: None,
            tip_builder: None,
            window: None,
            _visibility: None,
            _wake: wake,
        };
        view.apply_glass();
        view
    }

    fn wake(&mut self, cx: &mut Context<Self>) {
        // Taken even while hidden, so showing this view later does not copy
        // a stale one; given out only while it is on screen.
        if let Some(copied) = self.session.take_clipboard().filter(|_| self.layer.shown()) {
            cx.emit(TerminalEvent::Clipboard(copied));
        }
        let cursor = self.cursor();
        #[cfg(windows)]
        let previous_caret = self.caret();
        self.draw();
        #[cfg(windows)]
        self.refresh_link_tip(cx);
        self.retry_skipped(cx);
        if self.cursor() != cursor {
            cx.notify();
        }
        #[cfg(windows)]
        if !self.marked.is_empty() && self.caret() != previous_caret {
            cx.notify();
        }
        #[cfg(windows)]
        if self.accessibility_active && self.layer.shown() {
            cx.notify();
        }
        let title = self.session.title();
        if title != self.title {
            self.title = title.clone();
            cx.emit(TerminalEvent::TitleChanged(title));
        }
        for notice in self.session.take_notices() {
            cx.emit(TerminalEvent::Notice(notice));
        }
        let progress = self.session.progress();
        if progress != self.progress {
            self.progress = progress;
            cx.emit(TerminalEvent::Progress(progress));
        }
        cx.emit(TerminalEvent::Changed);
    }

    pub fn session(&self) -> &Arc<TerminalSession> {
        &self.session
    }

    pub fn style(&self) -> &TerminalStyle {
        &self.style
    }

    /// Draws in `style` from now on; new colours are told to the far side.
    pub fn set_style(&mut self, style: TerminalStyle, cx: &mut Context<Self>) {
        if style == self.style {
            return;
        }
        self.remeasure |= self.style.remeasures(&style);
        let fonts = style.fonts != self.style.fonts;
        let colors = style.colors != self.style.colors;
        self.style = style;
        if fonts && let Some(surface) = &self.surface {
            drawing::apply_fonts(surface, &self.style.fonts);
        }
        if colors {
            self.session.set_palette(Some(self.style.colors));
        }
        self.apply_glass();
        self.full_redraw = true;
        self.draw();
        #[cfg(windows)]
        self.retry_skipped(cx);
        cx.notify();
    }

    /// Typed input — keys, the input method's text, a paste — goes to
    /// `router` instead of the session. The router runs inside this view's
    /// update: it must not update this view.
    pub fn route_input(&mut self, router: impl Fn(Input, &mut App) + 'static) {
        self.router = Some(Box::new(router));
    }

    /// Each wheel without Shift is offered to `claim` first. It runs inside
    /// this view's update: it must not update this view.
    pub fn claim_wheel(&mut self, claim: impl FnMut(Wheel, &mut App) -> WheelRoute + 'static) {
        self.wheel_claim = Some(Box::new(claim));
    }

    /// What the host draws over this view, in window points: the surface
    /// leaves a hole there, and a link under it is not hovered. Applied
    /// when the view is next laid out.
    pub fn set_covered(&mut self, covered: Option<Bounds<Pixels>>) {
        self.covered.clear();
        #[cfg(windows)]
        let covered = covered.map(SurfaceOverlay::from);
        self.covered.extend(covered);
    }

    /// What the host paints above this terminal. Windows subtracts the union
    /// of these rectangles from its native surface.
    #[cfg(windows)]
    pub fn set_overlays(&mut self, overlays: impl IntoIterator<Item = Bounds<Pixels>>) {
        self.set_surface_overlays(overlays.into_iter().map(SurfaceOverlay::from));
    }

    /// What the Windows surface leaves open beneath the host's overlays.
    #[cfg(windows)]
    pub fn set_surface_overlays(&mut self, overlays: impl IntoIterator<Item = SurfaceOverlay>) {
        self.covered.clear();
        self.covered.extend(overlays);
    }

    /// Applies a tooltip's cutout after it has been placed over the window.
    #[cfg(windows)]
    pub fn set_tooltip_overlay(&mut self, tooltip: Option<SurfaceOverlay>) {
        let tooltip = tooltip.filter(|tooltip| self.bounds.intersects(&tooltip.bounds));
        if self.tooltip_overlay != tooltip {
            self.tooltip_overlay = tooltip;
            self.reveal();
        }
    }

    /// Whether the screen is a session's that went away: shown faded, as
    /// the last of it, until a new session takes its place.
    pub fn set_dimmed(&mut self, dimmed: bool) {
        if self.dimmed == dimmed {
            return;
        }
        self.dimmed = dimmed;
        if let Some(surface) = &self.surface {
            surface.set_veil(self.veil());
        }
        self.draw();
    }

    /// The page over a dimmed screen: what of it still shows is the
    /// session view's 0.6, as a Mac's faded layer showed it.
    fn veil(&self) -> f32 {
        if self.dimmed { VEIL } else { 0.0 }
    }

    /// How the hint over a hovered link is drawn; it is given the hint's text.
    pub fn set_link_tip(
        &mut self,
        tip: impl Fn(&str, &mut Window, &mut App) -> AnyElement + 'static,
    ) {
        self.tip_builder = Some(Rc::new(tip));
        #[cfg(windows)]
        {
            self.tip.radius = gpui::px(0.0);
        }
    }

    /// Shapes the Windows child-surface opening to match a rounded hint card.
    #[cfg(windows)]
    pub fn set_rounded_link_tip(
        &mut self,
        radius: Pixels,
        tip: impl Fn(&str, &mut Window, &mut App) -> AnyElement + 'static,
    ) {
        self.set_link_tip(tip);
        self.tip.radius = radius;
    }

    /// ⌘C: the selection on screen.
    pub fn copy(&self) -> Option<String> {
        let text = selection::text(self.frame.as_ref()?, self.selection?);
        (!text.is_empty()).then_some(text)
    }

    /// Where a keyboard-opened menu belongs, in window points.
    #[cfg(windows)]
    pub fn keyboard_menu_position(&self) -> gpui::Point<Pixels> {
        let selected = self.selection.and_then(|selection| {
            let row = u32::try_from(selection.head.row).ok()?;
            let column = u32::try_from(selection.head.column).ok()?;
            self.grid.cell_area(row, column)
        });
        let caret = || {
            self.frame
                .as_ref()
                .filter(|frame| frame.viewport_offset == 0)
                .and_then(|_| self.caret())
        };
        selected.or_else(caret).map_or_else(
            || self.bounds.center(),
            |cell| {
                let point = self.bounds.origin
                    + gpui::point(gpui::px(cell.x), gpui::px(cell.y + cell.height));
                gpui::point(
                    point.x.clamp(self.bounds.left(), self.bounds.right()),
                    point.y.clamp(self.bounds.top(), self.bounds.bottom()),
                )
            },
        )
    }

    /// Pastes `text` as typed input.
    pub fn paste(&mut self, text: String, cx: &mut Context<Self>) {
        self.type_input(Input::Paste(text), cx);
    }

    /// Where `link` starts on the live screen, and its text on that row.
    /// `None` while scrolled back, or for a link with no cells.
    pub fn link_location(&self, link: &Link) -> Option<LinkPlace> {
        let frame = self.frame.as_ref().filter(|frame| frame.viewport_offset == 0)?;
        let span = link.spans.first()?;
        let row = usize::from(span.row);
        let fragment = selection::text(
            frame,
            Selection {
                anchor: selection::Point::new(row, usize::from(span.start)),
                head: selection::Point::new(row, usize::from(span.end.checked_sub(1)?)),
            },
        );
        Some(LinkPlace {
            row: span.row,
            column: span.start,
            fragment,
            alternate_screen: frame.alternate_screen,
        })
    }

    /// Typed input, through the host's router when it set one.
    /// Sends `key` with `modifiers`, as if pressed on a keyboard that has
    /// it, and whatever is latched besides.
    pub fn press_key(&mut self, key: Key, modifiers: Modifiers, cx: &mut Context<Self>) {
        self.type_input(Input::chord(key, modifiers), cx);
    }

    /// Holds `modifiers` for the next key or typed character, or lets go of
    /// them when they are already held. A key spends the latch.
    pub fn latch(&mut self, modifiers: Modifiers, cx: &mut Context<Self>) {
        let held = |on: bool, toggled: bool| on != toggled;
        self.latch = Modifiers {
            shift: held(self.latch.shift, modifiers.shift),
            alt: held(self.latch.alt, modifiers.alt),
            control: held(self.latch.control, modifiers.control),
        };
        cx.emit(TerminalEvent::Latched(self.latch));
    }

    /// The modifiers held for the next key.
    pub fn latched(&self) -> Modifiers {
        self.latch
    }

    /// Which Option keys are Meta from now on. Both, until a host says:
    /// a keyboard without Option has Alt, and Alt is Meta.
    pub fn set_option_as_meta(&mut self, meta: crate::keys::OptionAsMeta) {
        self.option_as_meta = meta;
    }

    fn type_input(&mut self, input: Input, cx: &mut Context<Self>) {
        let input = if self.latch == Modifiers::NONE || !crate::keys::spends_latch(&input) {
            input
        } else {
            let input = crate::keys::latched(input, self.latch);
            self.latch = Modifiers::NONE;
            cx.emit(TerminalEvent::Latched(self.latch));
            input
        };
        match &self.router {
            Some(router) => router(input, cx),
            None => {
                if let Err(error) = self.session.send(&input) {
                    eprintln!("cordis-view: input: {error}");
                }
            }
        }
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cursor = match self.cursor() {
            Cursor::Arrow => CursorStyle::Arrow,
            Cursor::Hand => CursorStyle::PointingHand,
            Cursor::Text => CursorStyle::IBeam,
        };
        let pressed = [MouseButton::Left, MouseButton::Right, MouseButton::Middle];
        let root = pressed.into_iter().fold(div(), |root, button| {
            root.on_mouse_down(
                button,
                cx.listener(move |this, event, window, cx| {
                    this.mouse_down(button, event, window, cx)
                }),
            )
        });
        let root = root
            .key_context("TerminalView")
            .track_focus(&self.focus)
            .size_full()
            .cursor(cursor)
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .on_modifiers_changed(cx.listener(
                |this, event: &gpui::ModifiersChangedEvent, window, cx| {
                    this.modifier_keys(event.modifiers, window, cx);
                    this.modifiers_changed(event.modifiers, window, cx)
                },
            ))
            .on_scroll(cx.listener(Self::scrolled))
            .on_pinch(cx.listener(Self::pinch))
            .on_drop(cx.listener(|this, dropped: &ExternalPaths, window, cx| {
                window.focus(&this.focus, cx);
                cx.emit(TerminalEvent::FilesDropped(dropped.paths().to_vec()));
            }))
            .child(SurfaceSlot::new(cx.entity()))
            .child(long_press(cx.entity()));
        #[cfg(windows)]
        let root = root.children(self.preedit(window, cx));
        #[cfg(windows)]
        let root = self.accessible_terminal(root, window);
        root.children(self.link_tip(window, cx))
    }
}

impl TerminalView {
    /// A trackpad's pinch, a step of text size at a time.
    fn pinch(&mut self, event: &gpui::PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.phase == gpui::TouchPhase::Started {
            self.pinched = 0.0;
        }
        self.pinched += event.delta;
        while self.pinched.abs() >= PINCH_STEP {
            let step: i8 = if self.pinched > 0.0 { 1 } else { -1 };
            self.pinched -= f32::from(step) * PINCH_STEP;
            cx.emit(TerminalEvent::Zoom(step));
        }
        if event.phase == gpui::TouchPhase::Ended {
            self.pinched = 0.0;
        }
    }
}

/// Hears a finger pressed and held anywhere over the view: its menu
/// ([`TerminalView::long_pressed`]). Painting nothing, it hides nothing.
fn long_press(view: gpui::Entity<TerminalView>) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let view = view.downgrade();
            window.on_mouse_event(move |event: &gpui::LongPressEvent, phase, window, cx| {
                if !phase.bubble()
                    || event.phase != gpui::TouchPhase::Started
                    || window.default_prevented()
                {
                    return;
                }
                let claimed = view
                    .update(cx, |view, cx| view.long_pressed(event.start_position, window, cx))
                    .unwrap_or(false);
                if claimed {
                    window.prevent_default();
                }
            });
        },
    )
    .absolute()
    .size_full()
}

impl Drop for TerminalView {
    fn drop(&mut self) {
        if let Some(surface) = self.surface.take() {
            surface.close();
        }
    }
}
