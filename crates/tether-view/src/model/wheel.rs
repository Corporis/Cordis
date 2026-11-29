//! Wheel travel: whole lines from a trackpad's points or a wheel's rows,
//! and a wheel reported to the program under the pointer.

use tether_core::TerminalSession;
use tether_core::terminal::{Input, Modifiers, PointerButton, PointerPhase};

/// The most presses one wheel event reports to a program.
const MOST_REPORTED: u32 = 3;

/// Wheel travel short of a whole line, carried to the next event.
#[derive(Debug, Default)]
pub(crate) struct Carry(f32);

impl Carry {
    /// Whole lines of travel, positive toward history, carrying the rest.
    /// `None` until a line has accumulated.
    pub(crate) fn take_lines(&mut self, rows: f32) -> Option<i32> {
        if !rows.is_finite() {
            return None;
        }
        self.0 += rows;
        let lines = self.0.trunc();
        if lines == 0.0 {
            return None;
        }
        self.0 -= lines;
        Some(lines as i32)
    }
}

/// Reports a wheel to the program under the pointer, at `column` and `row`:
/// at most three presses, and positive `lines` goes back.
pub fn report_wheel(
    session: &TerminalSession,
    lines: i32,
    column: u16,
    row: u16,
) -> Result<(), tether_core::SessionError> {
    let button = if lines > 0 { PointerButton::WheelUp } else { PointerButton::WheelDown };
    let input = Input::Pointer {
        button,
        phase: PointerPhase::Press,
        column,
        row,
        modifiers: Modifiers::NONE,
    };
    for _ in 0..lines.unsigned_abs().min(MOST_REPORTED) {
        session.send(&input)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn travel_short_of_a_line_is_carried_to_the_next_event() {
        let mut carry = Carry::default();
        assert_eq!(carry.take_lines(0.4), None);
        assert_eq!(carry.take_lines(0.4), None);
        assert_eq!(carry.take_lines(0.4), Some(1));
        assert_eq!(carry.take_lines(-2.5), Some(-2));
        assert_eq!(carry.take_lines(f32::NAN), None);
        assert_eq!(carry.take_lines(3.0), Some(2));
    }
}
