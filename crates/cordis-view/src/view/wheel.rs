//! The wheel over a terminal: a trackpad's travel is points, divided by
//! the row; a wheel's is rows. Shift is this terminal's history; anything
//! else is offered to the host first (`claim_wheel`).

use gpui::{Context, ScrollDelta, ScrollEvent, Window};

use super::{TerminalView, Wheel, WheelRoute};
use crate::report_wheel;

impl TerminalView {
    pub(super) fn scrolled(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.grid.metrics.is_none() {
            return;
        }
        if self.touch_panned(event) {
            cx.stop_propagation();
            return;
        }
        let rows = match event.delta {
            ScrollDelta::Pixels(delta) => match self.grid.line_points() {
                Some(line) => f32::from(delta.y) / line,
                None => return,
            },
            ScrollDelta::Lines(delta) => delta.y,
        };
        let shift = event.modifiers.shift;
        #[cfg(windows)]
        let (rows, shift) = match event.delta {
            ScrollDelta::Lines(_) => {
                crate::platform::windows_wheel::vertical(_window, self.grid.size.1)
                    .unwrap_or((rows, shift))
            }
            ScrollDelta::Pixels(_) => (rows, shift),
        };
        let shift = shift || self.dimmed;
        #[cfg(windows)]
        let carry = if shift { &mut self.history_carry } else { &mut self.carry };
        #[cfg(not(windows))]
        let carry = &mut self.carry;
        let Some(lines) = carry.take_lines(rows) else { return };
        let (x, y) = (
            f32::from(event.position.x - self.bounds.origin.x),
            f32::from(event.position.y - self.bounds.origin.y),
        );
        let (row, column) = self.grid.cell_at(x, y);
        let route = match (&mut self.wheel_claim, shift) {
            (Some(claim), false) => claim(Wheel { lines, row, column }, cx),
            _ => WheelRoute::Pass,
        };
        let sent = match route {
            // The engine's positive is toward the live screen; `lines` is toward history.
            WheelRoute::Pass => self.session.wheel(-lines, row, column, shift),
            WheelRoute::Taken => Ok(()),
            WheelRoute::Report => report_wheel(&self.session, lines, column, row),
        };
        if let Err(error) = sent {
            eprintln!("cordis-view: wheel: {error}");
        }
        cx.stop_propagation();
    }
}
