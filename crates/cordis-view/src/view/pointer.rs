//! The pointer over a terminal: the Mac `KeyCaptureView` mouse handling.
//!
//! A program that turned mouse reporting on hears presses, releases and
//! (by mode) motion, unless Shift is held. Otherwise a drag selects: past a
//! 4pt slop for a single click, by word on a double click, by line on a
//! triple, and Shift extends the selection on screen. A drag that ends
//! copies; a click that never moved clears. ⌘-click opens a link, and a
//! right click is the terminal's menu unless a program has the mouse.
//!
//! A finger's drag is the wheel, as on the phone app: up and down read the
//! history, or scroll tmux. Sideways, while a program has the mouse, it is
//! that program's pointer — pressed where it began, dragged, let go where
//! it ended — as a pane's border is dragged. A second finger changes nothing.

use cordis_core::MouseTracking;
use cordis_core::terminal::{Input, Link, Modifiers, PointerButton, PointerPhase, Position};
use gpui::{
    ClipboardItem, Context, Modifiers as Keys, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point as WindowPoint, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase,
    Window,
};

use super::{TerminalEvent, TerminalView};
use crate::links;
use crate::selection::{self, Kind, Point, Selection};

/// `dragSlop`.
const DRAG_SLOP: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cursor {
    Arrow,
    Hand,
    Text,
}

/// The press or drag in progress.
#[derive(Default)]
pub(super) struct Pointer {
    /// A press began here and has not been released.
    pressing: bool,
    #[cfg(windows)]
    mouse_button: Option<MouseButton>,
    /// The button a program heard pressed. `None` while a drag selects instead.
    held: Option<PointerButton>,
    /// The last cell a move was reported at, so a pointer in one cell is quiet.
    reported: Option<(u16, u16)>,
    kind: Option<Kind>,
    anchor: Option<Point>,
    head: Option<Point>,
    /// A click that never moved stays unarmed.
    armed: bool,
    start: (f32, f32),
    /// The cell a finger pressed and held, which the menu it opened selects
    /// from ([`TerminalView::select_held`]).
    held_cell: Option<Point>,
}

/// What a finger's drag is, decided as it sets off.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum TouchPan {
    #[default]
    Wheel,
    /// The program's pointer, the finger at this point of the view.
    Pointer { x: f32, y: f32 },
    /// A pointer drag let go: the fling after it moves nothing.
    Released,
    /// A selection handle, held.
    Handle(super::handles::Grab),
}

impl TouchPan {
    /// Sideways, while a program has the mouse, a drag is its pointer;
    /// anything else is the wheel.
    fn set_off(tracking: MouseTracking, start: (f32, f32), dx: f32, dy: f32) -> Self {
        if tracking != MouseTracking::Off && dx.abs() > dy.abs() {
            Self::Pointer { x: start.0, y: start.1 }
        } else {
            Self::Wheel
        }
    }
}

/// What a press carried besides its place.
#[derive(Clone, Copy, Default)]
struct Press {
    clicks: usize,
    shift: bool,
    alt: bool,
    control: bool,
}

impl Press {
    fn of(keys: Keys, clicks: usize) -> Self {
        Self { clicks, shift: keys.shift, alt: keys.alt, control: keys.control }
    }

    fn modifiers(self) -> Modifiers {
        Modifiers { shift: self.shift, alt: self.alt, control: self.control }
    }
}

impl TerminalView {
    /// A press on the terminal focuses it, and the terminal takes the press.
    pub(super) fn mouse_down(
        &mut self,
        button: MouseButton,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (x, y) = self.local(event.position);
        let keys = event.modifiers;
        let press = Press::of(keys, event.click_count);
        #[cfg(windows)]
        if let Some(owner) = self.pointer.mouse_button {
            if owner != button {
                return;
            }
            self.cancel_mouse_press(x, y, press);
        }
        window.focus(&self.focus, cx);
        cx.emit(TerminalEvent::Pressed);
        self.pressed_at(event.position);
        if button == MouseButton::Left
            && keys.secondary(cx)
            && let Some(link) = self.link_at(x, y).filter(links::can_open)
        {
            cx.emit(TerminalEvent::LinkActivated(link));
            return;
        }
        // A right click is the menu, unless a program has the mouse and Shift is up.
        let program = self.tracking() != MouseTracking::Off && !keys.shift;
        if button == MouseButton::Right && !program {
            cx.emit(TerminalEvent::ContextMenu(self.link_at(x, y)));
            return;
        }
        self.press(pointer_button(button), x, y, press);
        #[cfg(windows)]
        {
            self.pointer.mouse_button = Some(button);
            self.retry_skipped(cx);
        }
    }

    /// A finger pressed and held on the terminal: its menu, over the link
    /// there if any — a touch screen's right click. Even while a program
    /// has the mouse: taps and drags are the program's, and holding is how
    /// a finger gets back to selecting text (the menu's Select Text).
    pub(super) fn long_pressed(
        &mut self,
        at: WindowPoint<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.bounds.contains(&at) || self.is_covered(at) {
            return false;
        }
        // Not a press: the host is told of the menu alone, and a phone
        // does not raise its keyboard under it.
        window.focus(&self.focus, cx);
        let (x, y) = self.local(at);
        self.pointer = Pointer::default();
        self.pointer.held_cell =
            self.grid.cell_within(x, y).map(|(row, column)| Point::new(row.into(), column.into()));
        cx.emit(TerminalEvent::ContextMenu(self.link_at(x, y)));
        true
    }

    /// Selects the word, or the line, at the cell last pressed and held:
    /// the menu's Select Text and Select Line.
    pub fn select_held(&mut self, line: bool) {
        let Some(point) = self.pointer.held_cell else { return };
        let kind = if line { Kind::Line } else { Kind::Word };
        self.highlight(kind, point, point);
    }

    /// Any move in the window: a drag begun here, a program that wants every
    /// move, and the link under the pointer.
    pub(super) fn mouse_moved(
        &mut self,
        event: &MouseMoveEvent,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        let (x, y) = self.local(event.position);
        let free = event.pressed_button.is_none();
        let press = Press::of(event.modifiers, 0);
        #[cfg(windows)]
        if free {
            self.cancel_mouse_press(x, y, press);
        }
        if self.pointer.pressing {
            self.moved(x, y, !free, press);
        } else if hovered && free {
            self.moved(x, y, false, press);
        }
        let active = hovered && free && !self.pointer.pressing && !self.is_covered(event.position);
        self.hover(event.position, active, event.modifiers.secondary(cx), cx);
        #[cfg(windows)]
        self.retry_skipped(cx);
    }

    /// The press ends wherever the pointer is; a drag that selected copies.
    pub(super) fn mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if !self.pointer.pressing {
            return;
        }
        if let Some(text) = self.finish_mouse_press(event) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        #[cfg(windows)]
        self.retry_skipped(cx);
    }

    pub(super) fn finish_mouse_press(&mut self, event: &MouseUpEvent) -> Option<String> {
        #[cfg(windows)]
        if self.pointer.mouse_button != Some(event.button) {
            return None;
        }
        let (x, y) = self.local(event.position);
        let press = Press::of(event.modifiers, event.click_count);
        #[cfg(windows)]
        if self.pointer.kind.is_some() {
            self.moved(x, y, true, press);
        }
        self.release(pointer_button(event.button), x, y, press)
    }

    #[cfg(windows)]
    fn cancel_mouse_press(&mut self, x: f32, y: f32, press: Press) {
        if self.pointer.mouse_button.is_some()
            && let Some(held) = std::mem::take(&mut self.pointer).held
        {
            let (row, column) = self.grid.cell_at(x, y);
            self.report(held, PointerPhase::Release, row, column, press.modifiers());
        }
    }

    /// Whether ⌘, which opens a link, is held. A view hears this itself
    /// while it has the keyboard; a host showing several can pass it on to
    /// the others, so a link hovered in one of them follows ⌘ as well.
    pub fn modifiers_changed(&mut self, keys: Keys, window: &mut Window, cx: &mut Context<Self>) {
        let position = window.mouse_position();
        let hovered = self.hitbox.as_ref().is_some_and(|hitbox| hitbox.is_hovered(window));
        let active = hovered && !self.pointer.pressing && !self.is_covered(position);
        self.hover(position, active, keys.secondary(cx), cx);
        #[cfg(windows)]
        self.retry_skipped(cx);
    }

    /// The link under the pointer, underlined whatever is held: every kind
    /// of link is found and shown the same way, and opens the same way, with
    /// ⌘-click (`follow`, held now). Repeated pointer events in one cell
    /// reuse the result until the screen changes.
    fn hover(
        &mut self,
        at: WindowPoint<Pixels>,
        active: bool,
        follow: bool,
        cx: &mut Context<Self>,
    ) {
        if !active && self.hover_cell.is_none() && self.follow == follow {
            return;
        }
        let cursor = self.cursor();
        self.follow = follow;
        let (x, y) = self.local(at);
        let cell = if active { self.grid.cell_within(x, y) } else { None };
        if cell != self.hover_cell {
            self.hover_cell = cell;
            let link = cell.and_then(|cell| self.link_at_cell(cell));
            if link != self.hovered {
                self.hovered = link;
                self.draw();
            }
        }
        if self.cursor() != cursor {
            cx.notify();
        }
        self.rest_on_link(at, cx);
    }

    /// What the pointer looks like here (`resetCursorRects`): a hand over a
    /// link while ⌘ is held, since that is when a press opens it; an arrow
    /// for a program that takes the mouse; a text beam otherwise.
    pub(super) fn cursor(&self) -> Cursor {
        if self.follow && self.hovered.is_some() {
            Cursor::Hand
        } else if self.tracking() != MouseTracking::Off {
            Cursor::Arrow
        } else {
            Cursor::Text
        }
    }

    /// A finger's drag the wheel does not take: `true` when it was the
    /// program's pointer, and is done with.
    pub(super) fn touch_panned(&mut self, event: &ScrollEvent) -> bool {
        let (ScrollSource::Touch, ScrollDelta::Pixels(delta)) = (event.source, event.delta) else {
            return false;
        };
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
        let press = Press { clicks: 1, ..Press::default() };
        if event.touch_phase == TouchPhase::Started {
            let start = self.local(event.position);
            self.touch_pan = match self.grab_handle(start) {
                Some(grab) => TouchPan::Handle(grab),
                None => TouchPan::set_off(self.tracking(), start, dx, dy),
            };
            if let TouchPan::Pointer { x, y } = self.touch_pan {
                self.press(PointerButton::Left, x, y, press);
            }
        }
        match self.touch_pan {
            TouchPan::Wheel => false,
            TouchPan::Released => true,
            TouchPan::Handle(grab) => {
                let held = self.drag_handle(grab, dx, dy);
                let done = matches!(event.touch_phase, TouchPhase::Ended | TouchPhase::Cancelled);
                self.touch_pan = if done { TouchPan::Released } else { TouchPan::Handle(held) };
                true
            }
            TouchPan::Pointer { x, y } => {
                let (x, y) = (x + dx, y + dy);
                if matches!(event.touch_phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                    self.release(PointerButton::Left, x, y, press);
                    self.touch_pan = TouchPan::Released;
                } else {
                    self.moved(x, y, true, press);
                    self.touch_pan = TouchPan::Pointer { x, y };
                }
                true
            }
        }
    }

    fn tracking(&self) -> MouseTracking {
        self.frame.as_ref().filter(|_| !self.dimmed).map(|frame| frame.mouse).unwrap_or_default()
    }

    /// A window point, in this view's points from its top left.
    fn local(&self, at: WindowPoint<Pixels>) -> (f32, f32) {
        (f32::from(at.x - self.bounds.origin.x), f32::from(at.y - self.bounds.origin.y))
    }

    fn is_covered(&self, at: WindowPoint<Pixels>) -> bool {
        self.covered.iter().any(|covered| {
            #[cfg(windows)]
            let covered = &covered.bounds;
            covered.contains(&at)
        })
    }

    /// The link at a point of this view, if the text there names one.
    fn link_at(&self, x: f32, y: f32) -> Option<Link> {
        let (row, column) = self.grid.cell_within(x, y)?;
        self.session.link_at(Position::new(row, column))
    }

    pub(super) fn link_at_cell(&self, (row, column): (u16, u16)) -> Option<Link> {
        self.session.link_at(Position::new(row, column)).filter(links::can_open)
    }

    /// `mouseDown`, `rightMouseDown`, `otherMouseDown`.
    fn press(&mut self, button: PointerButton, x: f32, y: f32, press: Press) {
        self.pointer = Pointer { pressing: true, start: (x, y), ..Pointer::default() };
        let reports = self.tracking() != MouseTracking::Off && !press.shift;
        if reports && let Some((row, column)) = self.grid.cell_within(x, y) {
            self.pointer.held = Some(button);
            self.report(button, PointerPhase::Press, row, column, press.modifiers());
            return;
        }
        if button != PointerButton::Left {
            return;
        }
        let Some((row, column)) = self.grid.cell_within(x, y) else { return };
        let point = Point::new(row.into(), column.into());
        let (kind, anchor, armed) = match (press.clicks, press.shift, self.selection) {
            (clicks, _, _) if clicks >= 3 => (Kind::Line, point, true),
            (2, _, _) => (Kind::Word, point, true),
            (_, true, Some(existing)) => (Kind::Character, existing.anchor, true),
            _ => (Kind::Character, point, false),
        };
        self.pointer.kind = Some(kind);
        self.pointer.anchor = Some(anchor);
        self.pointer.head = Some(point);
        self.pointer.armed = armed;
        if armed {
            self.highlight(kind, anchor, point);
        }
    }

    /// `mouseDragged`, and `mouseMoved` while the program wants every move.
    fn moved(&mut self, x: f32, y: f32, pressed: bool, press: Press) {
        if let Some(button) = self.pointer.held {
            if matches!(self.tracking(), MouseTracking::Drag | MouseTracking::Any) {
                self.report_move(button, x, y, press);
            }
            return;
        }
        if !pressed {
            if self.tracking() == MouseTracking::Any && self.grid.cell_within(x, y).is_some() {
                self.report_move(PointerButton::None, x, y, press);
            }
            return;
        }
        let (Some(anchor), Some(kind)) = (self.pointer.anchor, self.pointer.kind) else { return };
        let (dx, dy) = (x - self.pointer.start.0, y - self.pointer.start.1);
        if !self.pointer.armed && dx.hypot(dy) < DRAG_SLOP {
            return;
        }
        let (row, column) = self.grid.cell_at(x, y);
        let head = Point::new(row.into(), column.into());
        self.pointer.armed = true;
        self.pointer.head = Some(head);
        self.highlight(kind, anchor, head);
    }

    /// `mouseUp`. Returns the text a finished drag copies.
    fn release(&mut self, button: PointerButton, x: f32, y: f32, press: Press) -> Option<String> {
        let pointer = std::mem::take(&mut self.pointer);
        if let Some(held) = pointer.held {
            let (row, column) = self.grid.cell_at(x, y);
            self.report(held, PointerPhase::Release, row, column, press.modifiers());
            return None;
        }
        if button != PointerButton::Left {
            return None;
        }
        let (Some(anchor), Some(kind)) = (pointer.anchor, pointer.kind) else { return None };
        if !pointer.armed {
            self.set_selection(None);
            return None;
        }
        self.highlight(kind, anchor, pointer.head.unwrap_or(anchor));
        self.copy()
    }

    pub(super) fn highlight(&mut self, kind: Kind, from: Point, to: Point) {
        let chosen = self.frame.as_ref().and_then(|frame| selection::select(kind, from, to, frame));
        self.set_selection(chosen);
    }

    fn set_selection(&mut self, selection: Option<Selection>) {
        if self.selection != selection {
            self.selection = selection;
            self.draw();
        }
    }

    fn report_move(&mut self, button: PointerButton, x: f32, y: f32, press: Press) {
        let cell = self.grid.cell_at(x, y);
        if self.pointer.reported == Some(cell) {
            return;
        }
        self.pointer.reported = Some(cell);
        self.report(button, PointerPhase::Move, cell.0, cell.1, press.modifiers());
    }

    fn report(
        &self,
        button: PointerButton,
        phase: PointerPhase,
        row: u16,
        column: u16,
        modifiers: Modifiers,
    ) {
        let input = Input::Pointer { button, phase, column, row, modifiers };
        if let Err(error) = self.session.send(&input) {
            eprintln!("cordis-view: pointer: {error}");
        }
    }
}

fn pointer_button(button: MouseButton) -> PointerButton {
    match button {
        MouseButton::Right => PointerButton::Right,
        MouseButton::Middle => PointerButton::Middle,
        _ => PointerButton::Left,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sideways_finger_is_the_programs_pointer_and_the_rest_is_the_wheel() {
        let start = (40.0, 60.0);
        for tracking in [MouseTracking::Clicks, MouseTracking::Drag, MouseTracking::Any] {
            assert_eq!(
                TouchPan::set_off(tracking, start, 12.0, 2.0),
                TouchPan::Pointer { x: 40.0, y: 60.0 },
                "{tracking:?}"
            );
            assert_eq!(TouchPan::set_off(tracking, start, 2.0, -12.0), TouchPan::Wheel);
        }
        // Nothing has the mouse: every drag reads the history.
        assert_eq!(TouchPan::set_off(MouseTracking::Off, start, 12.0, 0.0), TouchPan::Wheel);
    }
}
